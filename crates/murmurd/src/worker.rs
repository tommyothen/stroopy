//! Transcribes, cleans up and pastes recordings, one at a time and in order.

use crate::{cleanup, engine::Client, ipc::IpcServer, paste, speech};
use anyhow::{Context, Result};
use murmur_core::{
    config::{data_dir, Config},
    ipc::Event,
};
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::mpsc;

pub enum Job {
    /// 16 kHz mono samples to transcribe and paste.
    Dictation(Vec<f32>),
    /// A WAV file to transcribe without pasting.
    File(PathBuf),
}

struct Worker {
    cfg: Config,
    ipc: Arc<IpcServer>,
    speech: Client,
    cleanup: Client,
}

/// Loads the models, then starts the worker.
pub async fn spawn(cfg: Config, ipc: Arc<IpcServer>) -> Result<mpsc::UnboundedSender<Job>> {
    let worker = Worker {
        speech: Client::new(cfg.speech.engine.clone(), cfg.llama_server.clone()),
        cleanup: Client::new(cfg.cleanup.engine.clone(), cfg.llama_server.clone()),
        cfg,
        ipc,
    };
    tokio::try_join!(worker.speech.warm_up(), async {
        // Dictation still works without cleanup, so don't refuse to start.
        if worker.cfg.cleanup.enabled {
            if let Err(error) = worker.cleanup.warm_up().await {
                tracing::warn!("cleanup model unavailable: {error:#}");
            }
        }
        Ok(())
    })?;

    let (tx, mut jobs) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(job) = jobs.recv().await {
            worker.ipc.set_processing(true);
            if let Err(error) = worker.run(job).await {
                worker.ipc.error(&error);
            }
            worker.ipc.set_processing(false);
        }
    });
    Ok(tx)
}

impl Worker {
    async fn run(&self, job: Job) -> Result<()> {
        let (wav, dictation) = match job {
            Job::Dictation(samples) => (speech::to_wav(&samples)?, true),
            Job::File(path) => (
                std::fs::read(&path).with_context(|| path.display().to_string())?,
                false,
            ),
        };

        let started = Instant::now();
        let raw =
            match speech::transcribe(&self.speech, wav.clone(), &self.cfg.speech.language).await {
                Ok(raw) => raw,
                Err(error) if dictation => {
                    let path = save_failed(&wav)?;
                    return Err(error.context(format!("kept your recording at {}", path.display())));
                }
                Err(error) => return Err(error),
            };
        let speech_ms = started.elapsed().as_millis() as u64;

        let started = Instant::now();
        let text = self.clean(&raw).await;
        let cleanup_ms = started.elapsed().as_millis() as u64;

        if dictation && !text.is_empty() {
            paste::paste(&text).await?;
        }
        // Times only: the log must never hold what was said.
        tracing::info!("done: speech {speech_ms} ms, cleanup {cleanup_ms} ms");
        self.ipc.send(Event::Done {
            text,
            raw,
            speech_ms,
            cleanup_ms,
        });
        Ok(())
    }

    /// Falls back to the raw transcript, because rough text beats no text.
    async fn clean(&self, raw: &str) -> String {
        let cfg = &self.cfg.cleanup;
        if !cfg.enabled || raw.is_empty() {
            return raw.to_owned();
        }
        let request = cleanup::clean(&self.cleanup, cfg, raw);
        match tokio::time::timeout(Duration::from_millis(cfg.timeout_ms), request).await {
            Ok(Ok(text)) => return text,
            Ok(Err(error)) => tracing::warn!("cleanup failed, using the raw text: {error:#}"),
            Err(_) => tracing::warn!("cleanup timed out, using the raw text"),
        }
        raw.to_owned()
    }
}

fn save_failed(wav: &[u8]) -> Result<PathBuf> {
    let dir = data_dir().join("failed");
    std::fs::create_dir_all(&dir)?;
    let secs = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let path = dir.join(format!("{secs}.wav"));
    std::fs::write(&path, wav)?;
    Ok(path)
}
