//! Turns commands into recordings and hands them to the worker.
//!
//! Recording and transcribing run separately, so you can start talking again
//! while the last dictation is still being transcribed.

use crate::{
    audio::{self, Microphone},
    ipc::IpcServer,
    levels::Analyzer,
    window,
    worker::{self, Job},
};
use anyhow::Result;
use murmur_core::{
    config::Config,
    ipc::{Command, Event},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    signal::unix::{signal, SignalKind},
    sync::mpsc,
};

const LEVEL_INTERVAL: Duration = Duration::from_millis(33);

/// A recording in progress.
struct Take {
    microphone: Microphone,
    analyzer: Analyzer,
}

pub async fn run(cfg: Config) -> Result<()> {
    let (command_tx, mut commands) = mpsc::channel(16);
    let ipc = Arc::new(IpcServer::new(command_tx));
    let listener = ipc.bind(&cfg.ipc.socket_path)?;
    tokio::spawn({
        let ipc = Arc::clone(&ipc);
        async move { ipc.serve(listener).await }
    });

    tokio::spawn(window::run(cfg.window.clone(), ipc.subscribe()));

    let max = Duration::from_secs(cfg.max_recording_secs);
    let jobs = worker::spawn(cfg, Arc::clone(&ipc)).await?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut tick = tokio::time::interval(LEVEL_INTERVAL);
    // Ticks missed while idle would otherwise all fire when recording starts.
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut take: Option<Take> = None;
    tracing::info!("ready");

    loop {
        let command = tokio::select! {
            command = commands.recv() => match command {
                Some(command) => command,
                None => return Ok(()),
            },
            _ = tick.tick(), if take.is_some() => {
                let Some(take) = &mut take else { continue };
                if !take.microphone.ended() {
                    let bands = take.analyzer.step(&take.microphone.samples.lock().unwrap());
                    ipc.send(Event::Levels { bands });
                    continue;
                }
                Command::Stop
            }
            _ = tokio::signal::ctrl_c() => return Ok(()),
            _ = terminate.recv() => return Ok(()),
        };

        match (command, take.take()) {
            (Command::Start | Command::Toggle, None) => match Microphone::open(max) {
                Ok(microphone) => {
                    take = Some(Take {
                        microphone,
                        analyzer: Analyzer::new(),
                    });
                    ipc.set_recording(true);
                }
                Err(error) => ipc.error(&error),
            },
            (Command::Stop | Command::Toggle, Some(Take { microphone, .. })) => {
                match microphone.close().await {
                    Ok(samples) if audio::has_speech(&samples) => {
                        ipc.hand_over();
                        jobs.send(Job::Dictation(samples))?;
                    }
                    Ok(_) => {
                        tracing::info!("no speech in that recording");
                        ipc.set_recording(false);
                    }
                    Err(error) => {
                        ipc.set_recording(false);
                        ipc.error(&error);
                    }
                }
            }
            (Command::Cancel, Some(_)) => ipc.set_recording(false),
            (Command::Start, running) => take = running,
            (Command::Stop | Command::Cancel, None) => {}
            (Command::Transcribe { path }, running) => {
                take = running;
                jobs.send(Job::File(path))?;
            }
        }
    }
}
