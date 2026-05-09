use anyhow::Result;
use murmur_core::{config::{Config, OverlayStyle}, ipc::Event};
use std::sync::Arc;
use tokio::sync::oneshot;

use crate::{
    asr::Asr,
    audio::{self, LiveBuffer},
    chime::ChimePlayer,
    hotkey::HotkeyEvent,
    inject::Injector,
    ipc::IpcServer,
    levels::{Analyzer, FFT_SIZE},
    llm::Llm,
    mode::Mode,
    overlay,
};

pub async fn run(cfg: Config) -> Result<()> {
    // Both models load eagerly at startup. Simple, predictable, and avoids
    // CUDA contention from loading Qwen while Whisper is mid-inference.
    let asr = Asr::load(&cfg.asr)?;

    let llm: Option<Arc<Llm>> = if cfg.llm.enabled {
        tracing::info!("Loading LLM (Qwen 2.5 7B Q4_K_M)…");
        Some(Arc::new(Llm::load(&cfg.llm)?))
    } else {
        tracing::info!("LLM cleanup disabled — raw Whisper output will be injected");
        None
    };

    let injector = Injector::new(&cfg.inject);
    let ipc = IpcServer::new();
    let chime = if cfg.overlay.sounds {
        ChimePlayer::new()
    } else {
        None
    };

    // Spawn IPC server
    let socket_path = cfg.ipc.socket_path.clone();
    let ipc2 = IpcServer { event_tx: ipc.event_tx.clone() };
    tokio::spawn(async move {
        if let Err(e) = ipc2.serve(&socket_path).await {
            tracing::error!("IPC server error: {}", e);
        }
    });

    // Auto-spawn the overlay process unless disabled
    if cfg.overlay.style != OverlayStyle::None
        && std::env::var("MURMUR_NO_OVERLAY").is_err()
    {
        if let Err(e) = overlay::spawn() {
            tracing::warn!("Failed to spawn overlay: {}", e);
        }
    }

    let mut hotkey_rx = hotkey::spawn_listener()?;
    ipc.emit(Event::Idle);

    tracing::info!("Ready — waiting for hotkey");

    loop {
        // Wait for press
        match hotkey_rx.recv().await {
            Some(HotkeyEvent::Pressed) => {}
            Some(HotkeyEvent::Released) | None => continue,
        }

        ipc.emit(Event::Recording { duration_ms: 0 });
        tracing::info!("Recording started");
        if let Some(c) = &chime { c.start(); }

        // Start audio capture with a live ring buffer for spectrum analysis
        let (stop_tx, stop_rx) = oneshot::channel();
        let live: LiveBuffer = audio::new_live_buffer(FFT_SIZE * 2);

        let audio_task = tokio::spawn(audio::record(
            stop_rx,
            cfg.audio.max_duration_secs,
            Some(Arc::clone(&live)),
        ));

        // Spawn level streaming task at 30Hz. We always emit 32 bands; the
        // overlay can downsample / interpolate based on its theme.
        let (lvl_stop_tx, mut lvl_stop_rx) = tokio::sync::oneshot::channel::<()>();
        let live_for_lvl = Arc::clone(&live);
        let event_tx = ipc.event_tx.clone();
        tokio::spawn(async move {
            let mut analyzer = Analyzer::new(32);
            let mut interval = tokio::time::interval(std::time::Duration::from_millis(33));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = &mut lvl_stop_rx => break,
                    _ = interval.tick() => {
                        let bands = analyzer.step(&live_for_lvl);
                        let _ = event_tx.send(Event::AudioLevels { bands });
                    }
                }
            }
        });

        // Wait for release
        loop {
            match hotkey_rx.recv().await {
                Some(HotkeyEvent::Released) => {
                    let _ = stop_tx.send(());
                    let _ = lvl_stop_tx.send(());
                    break;
                }
                Some(HotkeyEvent::Pressed) => {}
                None => break,
            }
        }
        if let Some(c) = &chime { c.stop(); }

        let recording = match audio_task.await? {
            Ok(r) => r,
            Err(e) => {
                tracing::error!("Audio capture failed: {}", e);
                ipc.emit(Event::Error { message: e.to_string() });
                ipc.emit(Event::Idle);
                continue;
            }
        };

        tracing::info!("Recorded {}ms of audio", recording.duration_ms);

        // Reject accidental taps (< 200ms) and silence — both cause Whisper to
        // hallucinate things like "Thank you." or "Thanks for watching!".
        if recording.duration_ms < 200 {
            tracing::info!("Recording too short ({}ms), skipping", recording.duration_ms);
            ipc.emit(Event::Idle);
            continue;
        }
        let rms = audio_rms(&recording.samples);
        if rms < 0.005 {
            tracing::info!("Audio below speech threshold (rms={:.4}), skipping", rms);
            ipc.emit(Event::Idle);
            continue;
        }

        ipc.emit(Event::Processing);

        // Transcribe
        let text = match asr.transcribe(&recording.samples) {
            Ok(t) if t.is_empty() => {
                tracing::info!("Empty transcription");
                ipc.emit(Event::Idle);
                continue;
            }
            Ok(t) => t,
            Err(e) => {
                tracing::error!("Transcription failed: {}", e);
                ipc.emit(Event::Error { message: e.to_string() });
                ipc.emit(Event::Idle);
                continue;
            }
        };

        tracing::info!("Transcribed: {:?}", text);

        // LLM cleanup pass (filler removal, punctuation, inline corrections).
        // Mode is detected per-press from the focused window's WM class so the
        // prompt matches the target app (terminal vs editor vs general).
        let final_text = if let Some(llm) = &llm {
            let mode = Mode::detect();
            let prompt = mode.system_prompt();
            tracing::info!("Cleanup mode: {:?}", mode);
            let llm = Arc::clone(llm);
            let raw = text.clone();
            match tokio::task::spawn_blocking(move || llm.cleanup(prompt, &raw)).await {
                Ok(Ok(cleaned)) if !cleaned.is_empty() => {
                    tracing::info!("Cleaned: {:?}", cleaned);
                    cleaned
                }
                Ok(Ok(_)) => {
                    tracing::warn!("LLM returned empty, falling back to raw transcript");
                    text.clone()
                }
                Ok(Err(e)) => {
                    tracing::error!("LLM cleanup failed: {} — falling back to raw", e);
                    text.clone()
                }
                Err(e) => {
                    tracing::error!("LLM cleanup task panicked: {} — falling back to raw", e);
                    text.clone()
                }
            }
        } else {
            text.clone()
        };

        // Inject text at cursor
        if let Err(e) = injector.inject(&final_text) {
            tracing::error!("Injection failed: {}", e);
            ipc.emit(Event::Error { message: e.to_string() });
        } else {
            ipc.emit(Event::Done { text: final_text.clone() });
        }

        ipc.emit(Event::Idle);
    }
}

// bring hotkey into scope for spawn_listener call
use crate::hotkey;

fn audio_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = samples.iter().map(|x| x * x).sum();
    (sum_sq / samples.len() as f32).sqrt()
}
