//! Transcribes, cleans up and pastes recordings, one at a time and in order.

use crate::{cleanup, engine::Client, ipc::IpcServer, long, paste, speech};
use anyhow::{Context, Result};
use murmur_core::{
    config::{data_dir, Config},
    ipc::Event,
    learn,
    vocabulary::{Learned, Vocabulary},
};
use std::{
    path::PathBuf,
    sync::{Arc, RwLock},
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
    vocabulary: Arc<RwLock<Vocabulary>>,
}

/// Loads the models, then starts the worker.
pub async fn spawn(cfg: Config, ipc: Arc<IpcServer>) -> Result<mpsc::UnboundedSender<Job>> {
    let worker = Worker {
        speech: Client::new(cfg.speech.engine.clone(), cfg.llama_server.clone()),
        cleanup: Client::new(cfg.cleanup.engine.clone(), cfg.llama_server.clone()),
        vocabulary: vocabulary(&cfg),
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
        let (samples, dictation) = match job {
            Job::Dictation(samples) => (samples, true),
            Job::File(path) => (
                speech::from_wav(&path).with_context(|| path.display().to_string())?,
                false,
            ),
        };

        let started = Instant::now();
        let raw = match self.transcribe(&samples).await {
            Ok(raw) => raw,
            Err(error) if dictation => {
                let path = save_failed(&speech::to_wav(&samples)?)?;
                return Err(error.context(format!("kept your recording at {}", path.display())));
            }
            Err(error) => return Err(error),
        };
        let speech_ms = started.elapsed().as_millis() as u64;

        let started = Instant::now();
        // Fixed again afterwards, as cleanup can change a word back.
        let text = self.fix(&self.clean(&self.fix(&raw)).await);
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

    async fn transcribe(&self, samples: &[f32]) -> Result<String> {
        let mut texts = Vec::new();
        for part in long::split(samples) {
            let wav = speech::to_wav(part)?;
            let text = speech::transcribe(&self.speech, wav, &self.cfg.speech.language).await?;
            texts.push(text);
        }
        texts.retain(|text| !text.is_empty());
        Ok(texts.join(" "))
    }

    fn fix(&self, text: &str) -> String {
        self.vocabulary.read().unwrap().fix(text)
    }

    /// Falls back to the raw transcript, because rough text beats no text.
    async fn clean(&self, raw: &str) -> String {
        let cfg = &self.cfg.cleanup;
        if !cfg.enabled || raw.is_empty() {
            return raw.to_owned();
        }
        // Long dictation has more to write, about 1000 characters a minute.
        let timeout = Duration::from_millis(cfg.timeout_ms * (1 + raw.len() as u64 / 500));
        let request = cleanup::clean(&self.cleanup, cfg, raw);
        match tokio::time::timeout(timeout, request).await {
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

/// Loads the learned words, and learns them again whenever they are a day old.
fn vocabulary(cfg: &Config) -> Arc<RwLock<Vocabulary>> {
    let cfg = cfg.vocabulary.clone();
    let learned = Learned::load().unwrap_or_else(|error| {
        tracing::warn!("learned words unreadable, ignoring them: {error:#}");
        Learned::default()
    });
    let vocabulary = Arc::new(RwLock::new(Vocabulary::new(&cfg, learned)));
    if cfg.learn {
        let vocabulary = Arc::clone(&vocabulary);
        std::thread::spawn(move || {
            // On Linux this only affects the calling thread.
            unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 19) };
            loop {
                if learned_today() {
                    std::thread::sleep(Duration::from_secs(3600));
                    continue;
                }
                let started = Instant::now();
                let learned = learn::learn(&learn::chat_dirs());
                if let Err(error) = learn::save(&learned) {
                    tracing::warn!("could not save the learned words: {error:#}");
                    std::thread::sleep(Duration::from_secs(3600));
                }
                let (count, secs) = (learned.words.len(), started.elapsed().as_secs());
                tracing::info!("learned {count} words from your chats in {secs}s");
                *vocabulary.write().unwrap() = Vocabulary::new(&cfg, learned);
            }
        });
    }
    vocabulary
}

fn learned_today() -> bool {
    std::fs::metadata(Learned::path())
        .and_then(|file| file.modified())
        .is_ok_and(|at| {
            at.elapsed()
                .is_ok_and(|age| age < Duration::from_secs(24 * 3600))
        })
}
