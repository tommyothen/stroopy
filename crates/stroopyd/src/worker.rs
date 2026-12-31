//! Transcribes, cleans up and pastes recordings, one at a time and in order.

use crate::{
    cleanup,
    delivery::{Delivery, Target},
    engine::Client,
    ipc::{IpcServer, Reply},
    kept::{self, Kept},
    paste,
    rewind::Edit,
    screen::Screen,
    sounds::{Heard, Sounds},
    speech, terminal,
    textbox::TextBox,
    transcriber::Transcriber,
};
use anyhow::{anyhow, bail, Context, Result};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use stroopy_core::{
    config::Config,
    ipc::{Event, Outcome},
    COMMAND,
};
use tokio::sync::mpsc;

/// Held by a job until it's done, so the models it needs stay loaded.
pub type Busy = Arc<()>;

pub enum Job {
    Dictation {
        /// 16 kHz mono.
        samples: Vec<f32>,
        /// What you took back while talking.
        edit: Edit,
        /// None unless you turned it on.
        screen: Option<Box<Screen>>,
        target: Target,
        /// None if it couldn't be saved.
        kept: Option<Kept>,
    },
    /// A WAV file to transcribe without pasting.
    File(PathBuf, Reply),
    /// Finish the newest recording whose text never landed.
    Recover(Reply),
    /// 16 kHz mono, to answer with what the speech model heard. It's never
    /// typed, saved or fixed.
    Practice(Vec<f32>, Reply),
}

struct Worker {
    cfg: Config,
    ipc: Arc<IpcServer>,
    transcriber: Arc<Transcriber>,
    sounds: Arc<Sounds>,
    cleanup: Arc<Client>,
    textbox: Option<TextBox>,
}

/// Loads the models, then starts the worker.
pub async fn spawn(
    cfg: Config,
    ipc: Arc<IpcServer>,
    transcriber: Arc<Transcriber>,
    cleanup: Arc<Client>,
    sounds: Arc<Sounds>,
    textbox: Option<TextBox>,
) -> Result<mpsc::UnboundedSender<(Job, Busy)>> {
    let worker = Worker {
        transcriber,
        sounds,
        textbox,
        cleanup,
        cfg,
        ipc,
    };
    tokio::try_join!(worker.transcriber.speech.warm_up(), async {
        // Dictation still works without cleanup, so don't refuse to start.
        if worker.cfg.cleanup.enabled {
            if let Err(error) = worker.cleanup.warm_up().await {
                tracing::warn!("cleanup model unavailable: {error:#}");
                terminal::problem(&format!("The cleanup model isn't set up, so ums and stumbles will stay in. `{COMMAND} settings` can change it."));
            }
        }
        Ok(())
    })?;

    let (tx, mut jobs) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some((job, _busy)) = jobs.recv().await {
            worker.ipc.set_processing(true);
            worker.run(job).await;
            worker.ipc.set_processing(false);
        }
    });
    Ok(tx)
}

/// What came of a recording.
struct Finished {
    heard: Heard,
    /// Has a stand-in where each sound goes.
    cleaned: String,
    text: String,
    speech_ms: u64,
    cleanup_ms: u64,
}

impl Worker {
    async fn run(&self, job: Job) {
        let (answer, reply) = match job {
            Job::Dictation {
                samples,
                edit,
                screen,
                target,
                kept,
            } => return self.dictate(&samples, &edit, screen, target, kept).await,
            Job::File(path, reply) => (self.file(&path).await, reply),
            Job::Recover(reply) => (self.recover().await, reply),
            Job::Practice(samples, reply) => (self.practise(&samples).await, reply),
        };
        let answer = answer.unwrap_or_else(|error| Event::Error {
            message: format!("{error:#}"),
        });
        // Fails only if whoever asked has left.
        let _ = reply.send(answer);
    }

    async fn dictate(
        &self,
        samples: &[f32],
        edit: &Edit,
        screen: Option<Box<Screen>>,
        target: Target,
        kept: Option<Kept>,
    ) {
        let finished = match self.finish(samples, edit, screen).await {
            Ok(finished) if finished.heard.is_empty() => Err(anyhow!("no words in that")),
            finished => finished,
        };
        let finished = match finished {
            Ok(finished) => finished,
            Err(error) => {
                if let Some(textbox) = &self.textbox {
                    textbox.close();
                }
                return settle(&self.ipc, kept, Err(error));
            }
        };
        self.ipc.set_speed(finished.speech_ms, finished.cleanup_ms);
        let missed = finished.heard.missed;
        let millis = finished.speech_ms + finished.cleanup_ms;
        let text = finished.text.clone();
        let delivery = Delivery {
            target,
            textbox: self.textbox.clone(),
            heard: finished.heard,
            cleaned: finished.cleaned,
            text: finished.text,
        };
        let whole = move |()| match missed {
            true => Err(anyhow!("part of that came back empty")),
            false => {
                terminal::typed(&text, millis);
                Ok(())
            }
        };
        match delivery.run().await {
            Ok(None) => settle(&self.ipc, kept, whole(())),
            Ok(Some(waiting)) => {
                self.ipc.finished(Outcome::Waiting);
                let ipc = Arc::clone(&self.ipc);
                tokio::spawn(async move {
                    settle(&ipc, kept, waiting.wait().await.and_then(whole));
                });
            }
            Err(error) => settle(&self.ipc, kept, Err(error)),
        }
    }

    async fn file(&self, path: &Path) -> Result<Event> {
        let samples = speech::from_wav(path).with_context(|| path.display().to_string())?;
        let finished = self.finish(&samples, &Edit::default(), None).await?;
        self.ipc.set_speed(finished.speech_ms, finished.cleanup_ms);
        Ok(Event::Done {
            raw: finished.heard.raw(),
            text: finished.text,
            speech_ms: finished.speech_ms,
            cleanup_ms: finished.cleanup_ms,
        })
    }

    async fn practise(&self, samples: &[f32]) -> Result<Event> {
        let said = self.transcriber.hear(samples).await;
        self.ipc.finished(match said {
            Ok(_) => Outcome::Practised,
            Err(_) => Outcome::Failed,
        });
        Ok(Event::Heard { text: said?.text })
    }

    /// Finishes the newest recording that never landed and has words in it.
    async fn recover(&self) -> Result<Event> {
        let leftovers = kept::leftovers()?;
        for path in &leftovers {
            let Ok(samples) = speech::from_wav(path) else {
                tracing::warn!("a kept recording can't be read");
                continue;
            };
            let finished = self.finish(&samples, &Edit::default(), None).await?;
            if finished.heard.is_empty() {
                continue;
            }
            paste::copy(&finished.text).await?;
            // With a part missing, the recording is still worth having.
            if finished.heard.missed {
                bail!("part of it came back empty. The rest is on your clipboard");
            }
            std::fs::remove_file(path)?;
            return Ok(Event::Recovered {
                text: finished.text,
                left: leftovers.len() - 1,
            });
        }
        bail!(match leftovers.len() {
            0 => "nothing to recover".to_owned(),
            n => format!("no words found in {n} kept recordings"),
        })
    }

    async fn finish(
        &self,
        samples: &[f32],
        edit: &Edit,
        mut screen: Option<Box<Screen>>,
    ) -> Result<Finished> {
        let started = Instant::now();
        let mut heard = self
            .sounds
            .transcribe_after(&self.transcriber, &edit.kept, samples)
            .await?;
        if let Some(text) = respell(&mut screen, heard.text()).await {
            heard.respell(text);
        }
        let speech_ms = started.elapsed().as_millis() as u64;

        let started = Instant::now();
        // Fixed again afterwards, as cleanup can change a word back.
        let cleaned = self.clean(heard.text(), !edit.is_empty()).await;
        let mut cleaned = self.transcriber.fix(&cleaned);
        if let Some(text) = respell(&mut screen, &cleaned).await {
            cleaned = text;
        }
        let cleaned = edit.enforce(heard.text(), &cleaned);
        let text = heard.tag(&cleaned).unwrap_or_else(|| heard.raw());
        let cleanup_ms = started.elapsed().as_millis() as u64;

        // Times only: the log must never hold what was said.
        tracing::info!("done: speech {speech_ms} ms, cleanup {cleanup_ms} ms");
        Ok(Finished {
            heard,
            cleaned,
            text,
            speech_ms,
            cleanup_ms,
        })
    }

    /// Falls back to the raw transcript, because rough text beats no text.
    /// Text you `edited` always needs it, for the join between old and new.
    async fn clean(&self, raw: &str, edited: bool) -> String {
        let cfg = &self.cfg.cleanup;
        let skip = !edited && cleanup::is_clean(cfg, raw);
        if !cfg.enabled || raw.is_empty() || skip {
            return raw.to_owned();
        }
        // Loading isn't the model being slow, so it doesn't count towards the timeout.
        if let Err(error) = self.cleanup.warm_up().await {
            tracing::warn!("no cleanup model, using the raw text: {error:#}");
            return raw.to_owned();
        }
        let mut cleaned = Vec::new();
        for part in cleanup::parts(raw) {
            cleaned.push(self.clean_part(part).await);
        }
        cleaned.retain(|part| !part.is_empty());
        cleaned.join(" ")
    }

    async fn clean_part(&self, raw: &str) -> String {
        let cfg = &self.cfg.cleanup;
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

/// Gives up on the screen if it isn't ready, rather than hold up your text.
async fn respell(screen: &mut Option<Box<Screen>>, text: &str) -> Option<String> {
    let fixed = screen.as_mut()?.fix(text).await;
    fixed
        .inspect_err(|error| {
            tracing::info!("going without the screen: {error:#}");
            *screen = None;
        })
        .ok()
}

/// Deletes the recording if its text landed, and otherwise says how to get it back.
fn settle(ipc: &IpcServer, kept: Option<Kept>, landed: Result<()>) {
    let result = match landed {
        Ok(()) => Outcome::Typed,
        Err(_) => Outcome::Failed,
    };
    match (landed, kept) {
        (Ok(()), Some(kept)) => kept.landed(),
        (Ok(()), None) => {}
        (Err(error), Some(kept)) => {
            kept.leave();
            let how = format!("Recording kept, get it back with `{COMMAND} recover`");
            ipc.error(&error.context(how));
        }
        (Err(error), None) => ipc.error(&error),
    }
    ipc.finished(result);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cleanup::CONTEXT, words::Words};
    use stroopy_core::{config::Engine, vocabulary::Vocabulary};
    use tokio::{
        io::{copy, sink, AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    #[tokio::test]
    async fn practice_goes_unfixed_to_whoever_asked_and_nobody_else() {
        let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut cfg = Config::default();
        cfg.speech.engine = Engine::Api {
            url: format!("http://{}/v1", server.local_addr().unwrap()),
            model: String::new(),
            api_key_env: None,
        };
        // Hears the same thing whatever you say, once it has a second of sound.
        tokio::spawn(async move {
            let (mut client, _) = server.accept().await.unwrap();
            client.read_exact(&mut [0; 32_000]).await.unwrap();
            let answer =
                "HTTP/1.1 200 OK\r\ncontent-length: 24\r\n\r\n{\"text\":\"Kashi Barrow.\"}";
            client.write_all(answer.as_bytes()).await.unwrap();
            copy(&mut client, &mut sink()).await.unwrap();
        });
        let words = Words::only(Vocabulary::swap("Kashi Barrow", "Cachybara"));
        assert_eq!(words.fix("Kashi Barrow."), "Cachybara.");
        let ipc = Arc::new(IpcServer::new(mpsc::channel(1).0));
        let mut everyone = ipc.subscribe();
        let engine = cfg.cleanup.engine.clone();
        let worker = Worker {
            transcriber: Arc::new(Transcriber::new(&cfg, words)),
            sounds: Arc::new(Sounds::new(cfg.sounds.clone())),
            cleanup: Arc::new(Client::new(engine, cfg.llama_server.clone(), CONTEXT)),
            textbox: None,
            ipc,
            cfg,
        };

        let (reply, mut answers) = mpsc::unbounded_channel();
        worker.run(Job::Practice(vec![0.0; 16_000], reply)).await;
        let text = "Kashi Barrow.".to_owned();
        assert_eq!(answers.recv().await, Some(Event::Heard { text }));
        let result = Outcome::Practised;
        assert_eq!(everyone.try_recv().unwrap(), Event::Finished { result });
        assert!(everyone.try_recv().is_err());
    }
}
