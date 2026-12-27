//! The Unix socket that key bindings, the CLI and the recorder window use.

use anyhow::{bail, Result};
use murmur_core::ipc::{Command, Event};
use std::path::Path;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::{broadcast, mpsc, watch},
};

/// Both can be true: you can record while the last dictation is transcribed.
#[derive(Clone, Copy, Default)]
struct State {
    recording: bool,
    processing: bool,
}

impl State {
    fn event(self) -> Event {
        match self {
            State {
                recording: true, ..
            } => Event::Recording,
            State {
                processing: true, ..
            } => Event::Processing,
            _ => Event::Idle,
        }
    }
}

pub struct IpcServer {
    events: broadcast::Sender<Event>,
    state: watch::Sender<State>,
    commands: mpsc::Sender<Command>,
}

impl IpcServer {
    pub fn new(commands: mpsc::Sender<Command>) -> Self {
        Self {
            events: broadcast::channel(64).0,
            state: watch::channel(State::default()).0,
            commands,
        }
    }

    /// Refuses to take the socket from a daemon that is still running.
    pub fn bind(&self, path: &Path) -> Result<UnixListener> {
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            bail!("murmurd is already running on {}", path.display());
        }
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        Ok(UnixListener::bind(path)?)
    }

    pub async fn serve(&self, listener: UnixListener) {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let events = self.events.subscribe();
                    let first = self.state.borrow().event();
                    tokio::spawn(client(stream, first, events, self.commands.clone()));
                }
                Err(error) => tracing::warn!("could not accept a client: {error}"),
            }
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub fn set_recording(&self, on: bool) {
        self.update(|state| state.recording = on);
    }

    pub fn set_processing(&self, on: bool) {
        self.update(|state| state.processing = on);
    }

    /// Goes straight from recording to processing, with no idle moment between.
    pub fn hand_over(&self) {
        self.update(|state| {
            state.recording = false;
            state.processing = true;
        });
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        self.state.send_modify(change);
        self.send(self.state.borrow().event());
    }

    pub fn send(&self, event: Event) {
        // Fails only when no client is connected.
        let _ = self.events.send(event);
    }

    pub fn error(&self, error: &anyhow::Error) {
        tracing::error!("{error:#}");
        self.send(Event::Error {
            message: format!("{error:#}"),
        });
    }
}

async fn client(
    stream: UnixStream,
    first: Event,
    mut events: broadcast::Receiver<Event>,
    commands: mpsc::Sender<Command>,
) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    let mut next = Some(first);
    // `murmur start` sends its command and leaves without reading any events,
    // so a failed write must not stop us reading what it said.
    let mut listening = true;
    loop {
        if let Some(event) = next.take() {
            let Ok(mut line) = serde_json::to_string(&event) else {
                continue;
            };
            line.push('\n');
            listening = writer.write_all(line.as_bytes()).await.is_ok();
        }
        tokio::select! {
            event = events.recv(), if listening => match event {
                Ok(event) => next = Some(event),
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            },
            line = lines.next_line() => {
                let Ok(Some(line)) = line else { return };
                match serde_json::from_str(&line) {
                    Ok(command) => {
                        if commands.send(command).await.is_err() {
                            return;
                        }
                    }
                    Err(error) => tracing::warn!("ignored a bad command: {error}"),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[tokio::test]
    async fn a_command_arrives_after_its_sender_has_left() {
        let (tx, mut commands) = mpsc::channel(1);
        let (_events, rx) = broadcast::channel(1);
        let (mut sender, daemon) = std::os::unix::net::UnixStream::pair().unwrap();
        sender.write_all(b"{\"cmd\":\"start\"}\n").unwrap();
        drop(sender);
        daemon.set_nonblocking(true).unwrap();
        client(UnixStream::from_std(daemon).unwrap(), Event::Idle, rx, tx).await;
        assert_eq!(commands.recv().await, Some(Command::Start));
    }
}
