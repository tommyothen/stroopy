use anyhow::Result;
use murmur_core::{
    config::{Config, OverlayStyle},
    ipc::{Command, Event},
};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

/// Handle to the background screen-context task. Aborts on drop, so any early-exit path
/// in the pipeline (short recording, silent audio, transcribe error) cancels
/// the in-flight `grim`/OCR work instead of leaking it.
struct ScreenHandle(Option<JoinHandle<crate::screen::ScreenCapture>>);

impl ScreenHandle {
    fn take(&mut self) -> Option<JoinHandle<crate::screen::ScreenCapture>> {
        self.0.take()
    }

    async fn take_finished(&mut self) -> Option<crate::screen::ScreenCapture> {
        if self.0.as_ref().is_some_and(|handle| handle.is_finished()) {
            self.take()?.await.ok()
        } else {
            None
        }
    }

    async fn take_with_timeout(&mut self, timeout_ms: u64) -> Option<crate::screen::ScreenCapture> {
        let mut handle = self.take()?;
        tokio::select! {
            result = &mut handle => result.ok(),
            _ = tokio::time::sleep(Duration::from_millis(timeout_ms.max(1))) => {
                tracing::debug!(
                    "Screen context still pending after {}ms; skipping context",
                    timeout_ms
                );
                handle.abort();
                None
            }
        }
    }
}

impl Drop for ScreenHandle {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            h.abort();
        }
    }
}

use crate::{
    audio::{self, LiveBuffer},
    chime::ChimePlayer,
    config,
    engine::{self, Engines},
    hotkey::HotkeyEvent,
    inject::Injector,
    ipc::IpcServer,
    knowledge::VocabularyMemory,
    levels::{Analyzer, FFT_SIZE},
    mode::Mode,
    overlay,
    screen::{self, ScreenCapture, ScreenOcr},
};

pub async fn run(mut cfg: Config) -> Result<()> {
    // Runtime engines load eagerly at startup. This keeps the hotkey path
    // predictable and makes backend/profile changes an explicit restart boundary.
    let engines = Engines::load(&cfg)?;

    // Screen OCR engine (pure-Rust ocrs). Loaded only for OCR profiles. The
    // default Gemma desktop path is screenshot-only because OCR is brittle
    // across Wayland compositors and apps.
    let mut screen_ocr = load_screen_ocr(&cfg);
    let mut vocabulary = VocabularyMemory::load(&cfg.knowledge);

    let mut injector = Injector::new(&cfg.inject);
    let (command_tx, mut command_rx) = mpsc::channel(16);
    let ipc = IpcServer::new(command_tx);
    let mut chime = if cfg.overlay.sounds {
        ChimePlayer::new()
    } else {
        None
    };

    // Spawn IPC server
    let socket_path = cfg.ipc.socket_path.clone();
    let ipc2 = ipc.clone_for_task();
    tokio::spawn(async move {
        if let Err(e) = ipc2.serve(&socket_path).await {
            tracing::error!("IPC server error: {}", e);
        }
    });

    // Auto-spawn the overlay process unless disabled
    if cfg.overlay.style != OverlayStyle::None && std::env::var("MURMUR_NO_OVERLAY").is_err() {
        if let Err(e) = overlay::spawn() {
            tracing::warn!("Failed to spawn overlay: {}", e);
        }
    }

    let mut hotkey_rx = hotkey::spawn_listener(&cfg.hotkey.bind)?;
    ipc.emit(Event::Idle);

    tracing::info!("Ready — waiting for hotkey");

    loop {
        // Wait for press
        tokio::select! {
            event = hotkey_rx.recv() => {
                match event {
                    Some(HotkeyEvent::Pressed) => {}
                    Some(HotkeyEvent::Released) => continue,
                    None => anyhow::bail!("Hyprland hotkey listener stopped"),
                }
            }
            command = command_rx.recv() => {
                match command {
                    Some(Command::Reload) => {
                        reload_runtime_config(
                            &mut cfg,
                            &mut injector,
                            &mut chime,
                            &mut screen_ocr,
                            &mut vocabulary,
                            &ipc,
                        );
                    }
                    Some(Command::Stop) => {
                        ipc.emit(Event::Idle);
                    }
                    Some(Command::Status) => {}
                    None => anyhow::bail!("IPC command channel closed"),
                }
                continue;
            }
        }

        ipc.emit(Event::Recording { duration_ms: 0 });
        tracing::info!("Recording started");
        if let Some(c) = &chime {
            c.start();
        }

        // Snapshot mode + screen context at PRESS time. Mode detection is
        // sub-ms; screen capture (grim + optional ocrs) runs in parallel with
        // audio recording, so it's typically ready before the user releases.
        let app_context = Mode::detect_context();
        let mut screen_task = ScreenHandle(
            if cfg.screen.enabled
                && cfg.pipeline.screen_context != murmur_core::config::ScreenContextMode::None
            {
                let ocr = screen_ocr.as_ref().map(Arc::clone);
                let screen_cfg = cfg.screen.clone();
                let screen_mode = cfg.pipeline.screen_context;
                Some(tokio::spawn(screen::capture_context(
                    ocr,
                    screen_cfg,
                    screen_mode,
                )))
            } else {
                None
            },
        );

        // Start audio capture with a live ring buffer for spectrum analysis
        let (stop_tx, stop_rx) = oneshot::channel();
        let live: LiveBuffer = audio::new_live_buffer(FFT_SIZE * 2);

        let mut audio_task = tokio::spawn(audio::record(
            stop_rx,
            cfg.audio.sample_rate,
            cfg.audio.max_duration_secs,
            Some(Arc::clone(&live)),
        ));

        // Spawn level streaming task at 30Hz. We always emit 32 bands; the
        // overlay can downsample / interpolate based on its theme.
        let (lvl_stop_tx, mut lvl_stop_rx) = tokio::sync::oneshot::channel::<()>();
        let mut lvl_stop_tx = Some(lvl_stop_tx);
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

        // Wait for release, explicit stop, or the audio safety cap.
        let mut recording_result = None;
        let mut stop_tx = Some(stop_tx);
        loop {
            tokio::select! {
                event = hotkey_rx.recv() => match event {
                    Some(HotkeyEvent::Released) => {
                        if let Some(stop_tx) = stop_tx.take() {
                            let _ = stop_tx.send(());
                        }
                        if let Some(lvl_stop_tx) = lvl_stop_tx.take() {
                            let _ = lvl_stop_tx.send(());
                        }
                        break;
                    }
                    Some(HotkeyEvent::Pressed) => {}
                    None => {
                        if let Some(stop_tx) = stop_tx.take() {
                            let _ = stop_tx.send(());
                        }
                        if let Some(lvl_stop_tx) = lvl_stop_tx.take() {
                            let _ = lvl_stop_tx.send(());
                        }
                        anyhow::bail!("Hyprland hotkey listener stopped");
                    }
                },
                command = command_rx.recv() => match command {
                    Some(Command::Stop) => {
                        if let Some(stop_tx) = stop_tx.take() {
                            let _ = stop_tx.send(());
                        }
                        if let Some(lvl_stop_tx) = lvl_stop_tx.take() {
                            let _ = lvl_stop_tx.send(());
                        }
                        break;
                    }
                    Some(Command::Reload) => {
                        reload_runtime_config(
                            &mut cfg,
                            &mut injector,
                            &mut chime,
                            &mut screen_ocr,
                            &mut vocabulary,
                            &ipc,
                        );
                    }
                    Some(Command::Status) => {}
                    None => {
                        if let Some(stop_tx) = stop_tx.take() {
                            let _ = stop_tx.send(());
                        }
                        if let Some(lvl_stop_tx) = lvl_stop_tx.take() {
                            let _ = lvl_stop_tx.send(());
                        }
                        anyhow::bail!("IPC command channel closed");
                    }
                },
                result = &mut audio_task => {
                    recording_result = Some(result);
                    if let Some(lvl_stop_tx) = lvl_stop_tx.take() {
                        let _ = lvl_stop_tx.send(());
                    }
                    break;
                }
            }
        }
        if let Some(c) = &chime {
            c.stop();
        }

        let joined = match recording_result {
            Some(result) => result?,
            None => audio_task.await?,
        };

        let recording = match joined {
            Ok(r) => r,
            Err(e) => {
                tracing::error!("Audio capture failed: {}", e);
                ipc.emit(Event::Error {
                    message: e.to_string(),
                });
                ipc.emit(Event::Idle);
                continue;
            }
        };

        tracing::info!("Recorded {}ms of audio", recording.duration_ms);

        // Reject accidental taps (< 200ms) and silence before handing audio to
        // the selected speech model.
        if recording.duration_ms < 200 {
            tracing::info!(
                "Recording too short ({}ms), skipping",
                recording.duration_ms
            );
            ipc.emit(Event::Idle);
            continue;
        }
        let activity = audio_activity(&recording.samples, cfg.audio.sample_rate);
        tracing::debug!(
            "Audio activity: rms={:.4}, peak={:.4}, noise={:.4}, active={:.1}%",
            activity.rms,
            activity.peak,
            activity.noise_floor,
            activity.active_ratio * 100.0
        );
        if !activity.has_speech() {
            tracing::info!(
                "Audio below speech threshold (rms={:.4}, peak={:.4}, active={:.1}%), skipping",
                activity.rms,
                activity.peak,
                activity.active_ratio * 100.0
            );
            ipc.emit(Event::Idle);
            continue;
        }

        ipc.emit(Event::Processing);

        let mut screen_capture = screen_task.take_finished().await.unwrap_or_default();
        if screen_capture.text.is_none()
            || (engines.transcription_accepts_screen_image() && screen_capture.image_png.is_none())
        {
            if let Some(capture) = screen_task
                .take_with_timeout(cfg.screen.completion_wait_ms)
                .await
            {
                screen_capture = merge_screen_capture(screen_capture, capture);
            }
        }

        let visible_terms = screen_capture
            .text
            .as_deref()
            .map(|screen| crate::screen::whisper_bias_terms(screen, 512));
        let learned_terms = vocabulary.prompt_terms(&app_context, visible_terms.as_deref());
        let asr_prompt = Mode::build_asr_prompt(
            &app_context,
            visible_terms.as_deref(),
            learned_terms.as_deref(),
        );

        // Transcribe
        let text = match engines
            .transcribe(
                &cfg,
                &app_context,
                &recording.samples,
                asr_prompt.as_deref(),
                screen_capture.text.as_deref(),
                screen_capture.image_png.as_deref(),
            )
            .await
        {
            Ok(t) if t.is_empty() => {
                tracing::info!("Empty transcription");
                ipc.emit(Event::Idle);
                continue;
            }
            Ok(t) => {
                let cleaned = sanitize_transcription_output(&t);
                if cleaned.is_empty() {
                    tracing::info!("Empty transcription after sanitizing model wrappers");
                    ipc.emit(Event::Idle);
                    continue;
                }
                if looks_like_prompt_metadata_leakage(&cleaned) {
                    tracing::warn!("Rejected prompt-metadata transcription: {:?}", t);
                    ipc.emit(Event::Idle);
                    continue;
                }
                cleaned
            }
            Err(e) => {
                tracing::error!("Transcription failed: {}", e);
                ipc.emit(Event::Error {
                    message: e.to_string(),
                });
                ipc.emit(Event::Idle);
                continue;
            }
        };

        tracing::info!("Transcribed: {:?}", text);

        // Cleanup/context pass. The screen task was started on press; wait a
        // tiny extra budget here only if it was not ready after ASR.
        if screen_capture.text.is_none()
            || (engines.cleanup_accepts_image() && screen_capture.image_png.is_none())
        {
            if let Some(capture) = screen_task
                .take_with_timeout(cfg.screen.completion_wait_ms)
                .await
            {
                screen_capture = merge_screen_capture(screen_capture, capture);
            }
        }

        let screen_text = screen_capture
            .text
            .as_deref()
            .map(|screen| crate::screen::condense_screen_text(screen, &text, cfg.screen.max_chars));
        tracing::info!(
            "Cleanup mode: {:?} (screen text: {} chars, screenshot: {} bytes)",
            app_context.mode,
            screen_text.as_deref().map(str::len).unwrap_or(0),
            screen_capture
                .image_png
                .as_ref()
                .map(|png| png.len())
                .unwrap_or(0)
        );
        if let Some(s) = screen_text.as_deref() {
            let preview = s.chars().take(400).collect::<String>();
            tracing::info!("OCR raw (first 400): {:?}", preview);
        }

        let final_text = engines
            .cleanup(
                &cfg,
                &app_context,
                &text,
                screen_text.as_deref(),
                screen_capture.image_png.as_deref(),
            )
            .await;

        // Inject text at cursor
        if let Err(e) = injector.inject(&final_text) {
            tracing::error!("Injection failed: {}", e);
            ipc.emit(Event::Error {
                message: e.to_string(),
            });
        } else {
            vocabulary.learn_success(&app_context, &final_text);
            ipc.emit(Event::Done {
                text: final_text.clone(),
            });
        }

        ipc.emit(Event::Idle);
    }
}

// bring hotkey into scope for spawn_listener call
use crate::hotkey;

fn load_screen_ocr(cfg: &Config) -> Option<Arc<ScreenOcr>> {
    if !cfg.screen.enabled || !cfg.pipeline.screen_context.includes_ocr() {
        return None;
    }

    match ScreenOcr::load(&cfg.screen) {
        Ok(s) => {
            tracing::info!("Screen OCR ready (ocrs)");
            Some(Arc::new(s))
        }
        Err(e) => {
            tracing::warn!(
                "Screen OCR unavailable: {} — running without screen context",
                e
            );
            None
        }
    }
}

fn reload_runtime_config(
    cfg: &mut Config,
    injector: &mut Injector,
    chime: &mut Option<ChimePlayer>,
    screen_ocr: &mut Option<Arc<ScreenOcr>>,
    vocabulary: &mut VocabularyMemory,
    ipc: &IpcServer,
) {
    match config::load_or_default() {
        Ok(new_cfg) => {
            if engine::engine_restart_required(cfg, &new_cfg) {
                tracing::warn!(
                    "Engine, model, llama.cpp runtime, and IPC socket changes require restarting murmurd"
                );
            }

            if new_cfg.hotkey.bind != cfg.hotkey.bind {
                hotkey::install_hyprland_bind(&new_cfg.hotkey.bind);
            }

            *injector = Injector::new(&new_cfg.inject);
            if new_cfg.overlay.sounds != cfg.overlay.sounds {
                *chime = if new_cfg.overlay.sounds {
                    ChimePlayer::new()
                } else {
                    None
                };
            }
            if new_cfg.screen.enabled != cfg.screen.enabled
                || new_cfg.screen.detection_model_path != cfg.screen.detection_model_path
                || new_cfg.screen.recognition_model_path != cfg.screen.recognition_model_path
                || new_cfg.screen.focused_window_only != cfg.screen.focused_window_only
                || new_cfg.screen.max_chars != cfg.screen.max_chars
                || new_cfg.screen.capture_timeout_ms != cfg.screen.capture_timeout_ms
                || new_cfg.screen.ocr_timeout_ms != cfg.screen.ocr_timeout_ms
                || new_cfg.screen.screenshot_max_width != cfg.screen.screenshot_max_width
                || new_cfg.pipeline.screen_context != cfg.pipeline.screen_context
            {
                *screen_ocr = load_screen_ocr(&new_cfg);
            }
            if new_cfg.knowledge != cfg.knowledge {
                vocabulary.reload(&new_cfg.knowledge);
            }

            *cfg = new_cfg;
            ipc.emit(Event::ConfigReloaded);
            tracing::info!("Runtime config reloaded");
        }
        Err(e) => {
            tracing::error!("Config reload failed: {}", e);
            ipc.emit(Event::Error {
                message: format!("Config reload failed: {e}"),
            });
        }
    }
}

fn merge_screen_capture(mut current: ScreenCapture, next: ScreenCapture) -> ScreenCapture {
    if current.text.is_none() {
        current.text = next.text;
    }
    if current.image_png.is_none() {
        current.image_png = next.image_png;
    }
    current
}

#[derive(Debug, Clone, Copy)]
struct AudioActivity {
    rms: f32,
    peak: f32,
    noise_floor: f32,
    active_ratio: f32,
    peak_frame_rms: f32,
}

impl AudioActivity {
    fn has_speech(self) -> bool {
        if self.rms < 0.0035 || self.peak < 0.018 {
            return false;
        }

        if self.active_ratio < 0.025 && self.peak_frame_rms < 0.015 {
            return false;
        }

        if self.active_ratio == 0.0 && self.rms < 0.010 {
            return false;
        }

        true
    }
}

fn audio_activity(samples: &[f32], sample_rate: u32) -> AudioActivity {
    if samples.is_empty() {
        return AudioActivity {
            rms: 0.0,
            peak: 0.0,
            noise_floor: 0.0,
            active_ratio: 0.0,
            peak_frame_rms: 0.0,
        };
    }
    let sum_sq: f32 = samples.iter().map(|x| x * x).sum();
    let rms = (sum_sq / samples.len() as f32).sqrt();
    let peak = samples.iter().map(|x| x.abs()).fold(0.0, f32::max);
    let frame_len = ((sample_rate.max(1) as usize) * 30 / 1000).max(160);
    let mut frame_rms = samples
        .chunks(frame_len)
        .filter(|frame| frame.len() >= frame_len / 2)
        .map(|frame| {
            let sum_sq: f32 = frame.iter().map(|x| x * x).sum();
            (sum_sq / frame.len() as f32).sqrt()
        })
        .collect::<Vec<_>>();

    if frame_rms.is_empty() {
        return AudioActivity {
            rms,
            peak,
            noise_floor: rms,
            active_ratio: if rms >= 0.006 { 1.0 } else { 0.0 },
            peak_frame_rms: rms,
        };
    }

    frame_rms.sort_by(|a, b| a.total_cmp(b));
    let noise_idx = ((frame_rms.len() as f32 * 0.2).floor() as usize).min(frame_rms.len() - 1);
    let noise_floor = frame_rms[noise_idx];
    let threshold = (noise_floor * 3.0).clamp(0.006, 0.025);
    let active_frames = frame_rms.iter().filter(|rms| **rms >= threshold).count();
    let peak_frame_rms = frame_rms.last().copied().unwrap_or(rms);

    AudioActivity {
        rms,
        peak,
        noise_floor,
        active_ratio: active_frames as f32 / frame_rms.len() as f32,
        peak_frame_rms,
    }
}

fn sanitize_transcription_output(text: &str) -> String {
    let mut cleaned = text.trim().trim_matches('"').trim().to_string();
    if cleaned.is_empty() {
        return cleaned;
    }

    let lower = cleaned.to_ascii_lowercase();
    if let Some(idx) = LEAK_SUFFIX_MARKERS
        .iter()
        .filter_map(|marker| lower.find(marker))
        .min()
    {
        cleaned.truncate(idx);
    }

    for marker in LEAK_SUFFIX_MARKERS {
        cleaned = replace_ascii_case_insensitive(&cleaned, marker, "");
    }

    cleaned.trim().to_string()
}

fn looks_like_prompt_metadata_leakage(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return false;
    }

    let lower = trimmed.to_ascii_lowercase();
    if ["instructions:", "user input:"]
        .iter()
        .any(|marker| lower.contains(marker))
    {
        return true;
    }

    let lines = lower
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    let metadata_lines = lines
        .iter()
        .copied()
        .filter(|line| {
            line.starts_with("mode=")
                || line.starts_with("mode:")
                || line.starts_with("- mode:")
                || line.starts_with("app_class=")
                || line.starts_with("apclass=")
                || line.starts_with("app:")
                || line.starts_with("- app:")
                || line.starts_with("window_title=")
                || line.starts_with("windotitle=")
                || line.starts_with("window title:")
                || line.starts_with("- window title:")
        })
        .count();

    metadata_lines >= 2 || (metadata_lines == 1 && lines.len() <= 2)
}

fn replace_ascii_case_insensitive(haystack: &str, needle: &str, replacement: &str) -> String {
    if needle.is_empty() {
        return haystack.to_string();
    }

    let mut result = String::with_capacity(haystack.len());
    let lower_haystack = haystack.to_ascii_lowercase();
    let lower_needle = needle.to_ascii_lowercase();
    let mut cursor = 0;

    while let Some(relative_idx) = lower_haystack[cursor..].find(&lower_needle) {
        let idx = cursor + relative_idx;
        result.push_str(&haystack[cursor..idx]);
        result.push_str(replacement);
        cursor = idx + needle.len();
    }

    result.push_str(&haystack[cursor..]);
    result
}

const LEAK_SUFFIX_MARKERS: &[&str] = &[
    "<|im_end|>",
    "<end_of_turn>",
    "</end_of_turn>",
    "<start_of_turn>",
    "</start_of_turn>",
    "</staroturn>",
    "<|end_of_text|>",
    "<target",
    "</target",
    "<audio",
    "</audio",
    "<screen",
    "</screen",
    "<visible_text",
    "</visible_text",
    "<|audio",
    "<|image",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_leakage_filter_rejects_target_metadata() {
        assert!(looks_like_prompt_metadata_leakage(
            "mode=Default\napclass=obsidian\nwindotitle=Murmur Tests"
        ));
        assert!(!looks_like_prompt_metadata_leakage(
            "My name is Jordan Vale, and I come from Northbridge."
        ));
    }

    #[test]
    fn transcription_sanitizer_keeps_content_before_turn_marker() {
        assert_eq!(
            sanitize_transcription_output("console.log Hello\n</start_of_turn>"),
            "console.log Hello"
        );
        assert_eq!(
            sanitize_transcription_output("class WorkerEvent extends Event {"),
            "class WorkerEvent extends Event {"
        );
    }

    #[test]
    fn audio_activity_rejects_flat_background_noise() {
        let samples = vec![0.004; 16_000 * 3];
        let activity = audio_activity(&samples, 16_000);
        assert!(!activity.has_speech());
    }

    #[test]
    fn audio_activity_accepts_short_speech_burst() {
        let mut samples = vec![0.001; 16_000 * 3];
        for sample in samples.iter_mut().skip(16_000).take(8_000) {
            *sample = 0.025;
        }
        let activity = audio_activity(&samples, 16_000);
        assert!(activity.has_speech());
    }
}
