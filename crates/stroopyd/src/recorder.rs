//! Turns commands into recordings and hands them to the worker.
//!
//! Recording and transcribing run separately, so you can start talking again
//! while the last dictation is still being transcribed.

use crate::{
    audio::{self, Microphone},
    cleanup,
    delivery::{self, Target},
    engine::Client,
    focus::{self, Window},
    ipc::{IpcServer, Reply},
    kept::{self, Kept},
    levels::Analyzer,
    live::Live,
    mute::Mute,
    rewind::{Keys, Tape, Update},
    screen::Screen,
    sounds::Sounds,
    terminal,
    textbox::TextBox,
    transcriber::Transcriber,
    window,
    words::Words,
    worker::{self, Busy, Job},
};
use anyhow::{anyhow, Context, Result};
use std::{sync::Arc, time::Duration};
use stroopy_core::{
    config::{self, Config, Place},
    ipc::{Command, Event, Outcome},
    COMMAND, NAME,
};
use tokio::{
    signal::unix::{signal, SignalKind},
    sync::{mpsc, watch},
    task::{AbortHandle, JoinHandle},
    time::Instant,
};

const LEVEL_INTERVAL: Duration = Duration::from_millis(33);

/// A recording in progress.
struct Take {
    microphone: Microphone,
    mute: Mute,
    muted: bool,
    analyzer: Analyzer,
    purpose: Purpose,
}

enum Purpose {
    Dictation {
        live: Live,
        tape: Tape,
        started_in: JoinHandle<(Option<Window>, Option<Box<Screen>>)>,
    },
    /// Only for whoever asked. It stays out of text boxes and off the disk.
    Practice(Reply),
}

enum News {
    Words(Update),
    Muted(bool),
}

impl Take {
    async fn news(&mut self) -> Option<News> {
        let words = async {
            match &mut self.purpose {
                Purpose::Dictation { live, .. } => live.updates.recv().await,
                Purpose::Practice(_) => None,
            }
        };
        tokio::select! {
            Some(words) = words => Some(News::Words(words)),
            Some(muted) = self.mute.changes.recv() => Some(News::Muted(muted)),
            else => None,
        }
    }

    /// The text box it goes into, if it goes into one.
    fn textbox<'a>(&self, textbox: Option<&'a TextBox>) -> Option<&'a TextBox> {
        textbox.filter(|_| matches!(self.purpose, Purpose::Dictation { .. }))
    }
}

/// The loaded models. Changing one in the settings swaps the whole set.
struct Models {
    transcriber: Arc<Transcriber>,
    cleanup: Arc<Client>,
    sounds: Arc<Sounds>,
    jobs: mpsc::UnboundedSender<(Job, Busy)>,
    /// Everything using or loading the models holds a copy.
    busy: Busy,
}

impl Models {
    async fn load(
        cfg: Config,
        ipc: Arc<IpcServer>,
        words: Arc<Words>,
        sounds: Arc<Sounds>,
        textbox: Option<TextBox>,
    ) -> Result<Self> {
        let transcriber = Arc::new(Transcriber::new(&cfg, words));
        let cleanup = Arc::new(Client::new(
            cfg.cleanup.engine.clone(),
            cfg.llama_server.clone(),
            cleanup::CONTEXT,
        ));
        let jobs = worker::spawn(
            cfg,
            ipc,
            Arc::clone(&transcriber),
            Arc::clone(&cleanup),
            Arc::clone(&sounds),
            textbox,
        )
        .await?;
        Ok(Self {
            transcriber,
            cleanup,
            sounds,
            jobs,
            busy: Busy::default(),
        })
    }

    fn give(&self, job: Job) -> Result<()> {
        Ok(self.jobs.send((job, Arc::clone(&self.busy)))?)
    }

    /// Unloading now would cut something off, or have to wait for it.
    fn in_use(&self) -> bool {
        Arc::strong_count(&self.busy) > 1 || self.sounds.in_use()
    }

    /// Loads whatever isn't loaded, without making you wait. Anything that fails
    /// is tried again, and reported, by the dictation that needs it.
    fn wake(&self, tidy: bool) {
        let transcriber = Arc::clone(&self.transcriber);
        let (cleanup, sounds) = (Arc::clone(&self.cleanup), Arc::clone(&self.sounds));
        let busy = Arc::clone(&self.busy);
        tokio::spawn(async move {
            let _busy = busy;
            // One at a time in the order they're needed, as they'd slow each other
            // down and words should show up as soon as they can.
            let _ = transcriber.speech.warm_up().await;
            let _ = sounds.load().await;
            if tidy {
                let _ = cleanup.warm_up().await;
            }
        });
    }

    async fn unload(&self) {
        tokio::join!(
            self.transcriber.speech.unload(),
            self.cleanup.unload(),
            self.sounds.unload()
        );
    }
}

/// Never, if there's no time to wait for.
async fn until(time: Option<Instant>) {
    match time {
        Some(time) => tokio::time::sleep_until(time).await,
        None => std::future::pending().await,
    }
}

pub async fn run(mut cfg: Config) -> Result<()> {
    let (command_tx, mut commands) = mpsc::channel(16);
    let ipc = Arc::new(IpcServer::new(command_tx.clone()));
    let rewind_keys = Keys::start(command_tx);
    let listener = ipc.bind(&cfg.ipc.socket_path).await?;
    tokio::spawn({
        let ipc = Arc::clone(&ipc);
        async move { ipc.serve(listener).await }
    });

    let textbox = TextBox::start()
        .inspect_err(|error| {
            tracing::warn!("can't type into text boxes, pasting: {error:#}");
            terminal::problem("This desktop won't let it type for you, so it will paste instead. You won't see words as you talk.");
        })
        .ok();
    let (look, looks) = watch::channel(cfg.recorder.clone());
    tokio::spawn(window::run(
        cfg.window.clone(),
        looks,
        ipc.subscribe(),
        textbox.clone(),
    ));

    let (words, learner) = Words::start(cfg.vocabulary.clone());
    let sounds = Arc::new(Sounds::new(cfg.sounds.clone()));
    tokio::spawn({
        let sounds = Arc::clone(&sounds);
        async move { sounds.warm_up().await }
    });
    let load = |cfg: &Config| {
        Models::load(
            cfg.clone(),
            Arc::clone(&ipc),
            Arc::clone(&words),
            Arc::clone(&sounds),
            textbox.clone(),
        )
    };
    let mut models = load(&cfg).await?;
    // New models load in the background while the old ones keep working.
    let (loaded, mut swaps) = mpsc::unbounded_channel();
    let mut loading: Option<AbortHandle> = None;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut tick = tokio::time::interval(LEVEL_INTERVAL);
    // Ticks missed while idle would otherwise all fire when recording starts.
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut take: Option<Take> = None;
    // Whoever last asked to practise. It's over once they've gone.
    let mut practice: Option<Reply> = None;
    // When to free the models' memory. None once that's done.
    let after = |cfg: &Config| match cfg.unload_after_secs {
        0 => None,
        secs => Some(Instant::now() + Duration::from_secs(secs)),
    };
    let mut unload_at = after(&cfg);
    // The message stays up a moment after you let go.
    let mut warned = false;
    match kept::cut_off() {
        Ok(0) => {}
        Ok(n) => ipc.error(&anyhow!(
            "{NAME} stopped before finishing {n} of your recordings. Get them back with `{COMMAND} recover`"
        )),
        Err(error) => tracing::warn!("can't look for unfinished recordings: {error:#}"),
    }
    let show = |tape: &Tape| {
        let text = tape.text();
        if let Some(textbox) = &textbox {
            textbox.show(text.clone());
        }
        ipc.send(Event::Words { text });
    };
    tracing::info!("ready");
    terminal::ready().await;

    loop {
        rewind_keys.set(take.is_some());
        let mut reply = None;
        let command = tokio::select! {
            request = commands.recv() => match request {
                Some(request) => {
                    reply = Some(request.reply);
                    request.command
                }
                None => break,
            },
            Some(news) = async { take.as_mut()?.news().await } => {
                let Some(take) = &mut take else { continue };
                match news {
                    News::Words(update) => {
                        if let Purpose::Dictation { tape, .. } = &mut take.purpose {
                            tape.show(update);
                            show(tape);
                        }
                    }
                    News::Muted(muted) => {
                        take.muted = muted;
                        warned = muted;
                        if muted {
                            tracing::info!("the microphone is muted");
                            terminal::problem("Your microphone is muted");
                        }
                        if let Some(textbox) = take.textbox(textbox.as_ref()) {
                            textbox.hide(muted);
                        }
                        ipc.send(Event::Muted { on: muted });
                    }
                }
                continue;
            }
            _ = tick.tick(), if take.is_some() => {
                let Some(take) = &mut take else { continue };
                if !take.microphone.ended() {
                    if take.muted {
                        continue;
                    }
                    let bands = take.analyzer.step(&take.microphone.samples.lock().unwrap());
                    if let Some(textbox) = take.textbox(textbox.as_ref()) {
                        textbox.levels(bands.clone());
                    }
                    ipc.send(Event::Levels { bands });
                    continue;
                }
                Command::Stop
            }
            Some(swap) = swaps.recv() => {
                match swap {
                    Ok(new) => {
                        models = new;
                        unload_at = after(&cfg);
                        ipc.forget_speed();
                    }
                    Err(error) => ipc.error(&error),
                }
                continue;
            }
            () = until(unload_at), if take.is_none() => {
                if models.in_use() {
                    unload_at = after(&cfg);
                    continue;
                }
                unload_at = None;
                models.unload().await;
                tracing::info!("unloaded the models until you next talk");
                continue;
            }
            _ = tokio::signal::ctrl_c() => break,
            _ = terminate.recv() => break,
        };

        unload_at = after(&cfg);
        match (command, take.take()) {
            (Command::Start | Command::Toggle, None) => {
                if std::mem::take(&mut warned) {
                    ipc.send(Event::Muted { on: false });
                }
                match Microphone::open(Duration::from_secs(cfg.max_recording_secs)) {
                    Ok(microphone) => {
                        practice = practice.filter(|reply| !reply.is_closed());
                        models.wake(cfg.cleanup.enabled && practice.is_none());
                        let purpose = if let Some(reply) = &practice {
                            Purpose::Practice(reply.clone())
                        } else {
                            let screen = cfg.screen.clone();
                            let started_in = tokio::spawn(async move {
                                let window = focus::focused().await;
                                let screen = Screen::look(&screen, window.as_ref());
                                (window, screen)
                            });
                            if let (Some(textbox), Place::Cursor) = (&textbox, cfg.recorder.place) {
                                textbox.open(cfg.recorder.size);
                            }
                            Purpose::Dictation {
                                live: Live::start(
                                    Arc::clone(&models.transcriber),
                                    Arc::clone(&sounds),
                                    Arc::clone(&microphone.samples),
                                    0,
                                ),
                                tape: Tape::default(),
                                started_in,
                            }
                        };
                        take = Some(Take {
                            mute: Mute::watch(microphone.tag.clone()),
                            microphone,
                            muted: false,
                            analyzer: Analyzer::new(),
                            purpose,
                        });
                        ipc.recording(practice.is_some());
                    }
                    Err(error) => ipc.error(&error),
                }
            }
            (command @ (Command::Rewind | Command::Forward), mut running) => {
                if let Some(Take {
                    microphone,
                    purpose: Purpose::Dictation { live, tape, .. },
                    ..
                }) = &mut running
                {
                    let samples = &microphone.samples;
                    let back = command == Command::Rewind;
                    let from = tape.turn(back, &mut samples.lock().unwrap());
                    if let Some(from) = from {
                        let transcriber = Arc::clone(&models.transcriber);
                        *live = Live::start(
                            transcriber,
                            Arc::clone(&sounds),
                            Arc::clone(samples),
                            from,
                        );
                        if let Some(textbox) = &textbox {
                            textbox.rewind(back);
                        }
                        show(tape);
                    }
                }
                take = running;
            }
            (
                Command::Stop | Command::Toggle,
                Some(Take {
                    microphone,
                    purpose: Purpose::Practice(reply),
                    ..
                }),
            ) => {
                let give_up = |result| {
                    ipc.finished(result);
                    ipc.stopped();
                };
                match microphone.close().await {
                    Ok(samples) if audio::has_speech(&samples) => {
                        ipc.hand_over();
                        models.give(Job::Practice(samples, reply))?;
                    }
                    Ok(_) => {
                        let text = String::new();
                        let _ = reply.send(Event::Heard { text });
                        give_up(Outcome::Nothing);
                    }
                    Err(error) => {
                        ipc.error(&error);
                        give_up(Outcome::Failed);
                    }
                }
            }
            (
                Command::Stop | Command::Toggle,
                Some(Take {
                    microphone,
                    purpose:
                        Purpose::Dictation {
                            live,
                            tape,
                            started_in,
                        },
                    ..
                }),
            ) => {
                drop(live);
                let edit = tape.finish();
                let give_up = |result| {
                    if let Some(textbox) = &textbox {
                        textbox.close();
                    }
                    ipc.finished(result);
                    ipc.stopped();
                };
                let (started_in, screen) = started_in.await.unwrap_or_default();
                let target = Target::of(started_in, textbox.as_ref()).await;
                match microphone.close().await {
                    Ok(samples) if !edit.kept.is_empty() || audio::has_speech(&samples) => {
                        if let Some(textbox) = &textbox {
                            textbox.calm(true);
                        }
                        ipc.hand_over();
                        let kept = Kept::save(&samples)
                            .inspect_err(|error| ipc.error(error))
                            .ok();
                        models.give(Job::Dictation {
                            samples,
                            edit,
                            screen,
                            target,
                            kept,
                        })?;
                    }
                    Ok(_) => {
                        tracing::info!("no speech in that recording");
                        terminal::quietly("Didn't hear anything");
                        give_up(Outcome::Nothing);
                    }
                    Err(error) => {
                        ipc.error(&error);
                        give_up(Outcome::Failed);
                    }
                }
            }
            (Command::Cancel, Some(cancelled)) => {
                if cancelled.muted {
                    ipc.send(Event::Muted { on: false });
                }
                if let Some(textbox) = cancelled.textbox(textbox.as_ref()) {
                    textbox.close();
                }
                ipc.finished(Outcome::Cancelled);
                ipc.stopped();
            }
            (Command::Start, running) => take = running,
            // The socket deals with this one itself.
            (Command::Subscribe { .. }, running) => take = running,
            (Command::Stop | Command::Cancel, None) => {}
            (Command::Paste, running) => {
                take = running;
                delivery::paste_here();
            }
            (Command::Transcribe { path }, running) => {
                take = running;
                if let Some(reply) = reply {
                    models.give(Job::File(path, reply))?;
                }
            }
            (Command::Practice, running) => {
                if let Some(reply) = reply {
                    take_on(&mut practice, reply, running.is_some());
                }
                take = running;
            }
            (Command::Recover, running) => {
                take = running;
                if let Some(reply) = reply {
                    models.give(Job::Recover(reply))?;
                }
            }
            (Command::Reload, running) => {
                take = running;
                let new = match config::load() {
                    Ok(new) => new,
                    Err(error) => {
                        ipc.error(&error);
                        continue;
                    }
                };
                if new.vocabulary != cfg.vocabulary {
                    words.set(new.vocabulary.clone());
                    learner.unpark();
                }
                if new.sounds != cfg.sounds {
                    let (sounds, cfg) = (Arc::clone(&sounds), new.sounds.clone());
                    tokio::spawn(async move { sounds.set(cfg).await });
                }
                look.send_if_modified(|look| {
                    std::mem::replace(look, new.recorder.clone()) != new.recorder
                });
                if new.speech != cfg.speech || new.cleanup != cfg.cleanup {
                    if let Some(old) = loading.take() {
                        old.abort();
                    }
                    let (models, loaded) = (load(&new), loaded.clone());
                    let task = tokio::spawn(async move {
                        let _ = loaded.send(models.await);
                    });
                    loading = Some(task.abort_handle());
                }
                unload_at = after(&new);
                cfg = new;
            }
        }
    }
    // Stopped while you were talking, so keep what there is for next time.
    if let Some(Take {
        microphone,
        purpose: Purpose::Dictation { .. },
        ..
    }) = take
    {
        let samples = microphone.close().await?;
        if audio::has_speech(&samples) {
            Kept::save(&samples).context("could not keep your last recording")?;
            terminal::problem(&format!(
                "You were still talking, so that's saved. `{COMMAND} recover` gets it back."
            ));
        }
    }
    Ok(())
}

/// Whoever is practising keeps it until they've gone, so what they say can't end
/// up with someone else. Nor can it start while you're `busy` dictating, as that
/// still gets typed.
fn take_on(practice: &mut Option<Reply>, reply: Reply, busy: bool) {
    let on = !busy && practice.as_ref().is_none_or(Reply::is_closed);
    let _ = reply.send(Event::Practising { on });
    if on {
        *practice = Some(reply);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn practice_waits_for_you_and_is_never_taken_from_someone() {
        let mut practice = None;
        let mut ask = |busy| {
            let (reply, mut answers) = mpsc::unbounded_channel();
            take_on(&mut practice, reply, busy);
            let on = answers.try_recv() == Ok(Event::Practising { on: true });
            (on, answers)
        };
        assert!(!ask(true).0);
        let first = ask(false);
        assert!(first.0 && !ask(false).0);
        drop(first);
        assert!(ask(false).0);
    }
}
