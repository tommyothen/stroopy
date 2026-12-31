//! The Unix socket that key bindings, the CLI and the recorder window use.

use crate::terminal;
use anyhow::{bail, Result};
use std::{
    collections::VecDeque, fs::Permissions, os::unix::fs::PermissionsExt, path::Path, sync::Mutex,
    time::Instant,
};
use stroopy_core::{
    ipc::{Command, Event, Outcome, Topic, PROTOCOL},
    NAME,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    sync::{broadcast, mpsc, watch},
};

/// Both can be true: you can record while the last dictation is transcribed.
#[derive(Clone, Copy, Default)]
struct State {
    recording: Option<Instant>,
    /// What's being recorded won't be typed.
    practice: bool,
    processing: bool,
}

impl State {
    fn event(self) -> Event {
        match self {
            State {
                recording: Some(since),
                practice,
                ..
            } => Event::Recording {
                ms: since.elapsed().as_millis() as u64,
                practice,
            },
            State {
                processing: true, ..
            } => Event::Processing,
            _ => Event::Idle,
        }
    }
}

/// A command, and the way to answer whoever sent it.
#[derive(Debug)]
pub struct Request {
    pub command: Command,
    pub reply: Reply,
}

pub type Reply = mpsc::UnboundedSender<Event>;

pub struct IpcServer {
    events: broadcast::Sender<Event>,
    state: watch::Sender<State>,
    speed: Mutex<Option<Event>>,
    commands: mpsc::Sender<Request>,
}

impl IpcServer {
    pub fn new(commands: mpsc::Sender<Request>) -> Self {
        Self {
            events: broadcast::channel(64).0,
            state: watch::channel(State::default()).0,
            speed: Mutex::new(None),
            commands,
        }
    }

    /// Refuses to take the socket from a daemon that is still running.
    pub async fn bind(&self, path: &Path) -> Result<UnixListener> {
        if std::os::unix::net::UnixStream::connect(path).is_ok() {
            if let Some(how) = terminal::already_running().await {
                bail!(how);
            }
            bail!("stroopyd is already running on {}", path.display());
        }
        if path.exists() {
            std::fs::remove_file(path)?;
        }
        let listener = UnixListener::bind(path)?;
        // Only for you, whatever folder it is in.
        std::fs::set_permissions(path, Permissions::from_mode(0o600))?;
        Ok(listener)
    }

    pub async fn serve(&self, listener: UnixListener) {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let events = self.events.subscribe();
                    let mut first = vec![
                        Event::Hello {
                            protocol: PROTOCOL,
                            app: NAME.to_owned(),
                            version: env!("CARGO_PKG_VERSION").to_owned(),
                        },
                        self.state.borrow().event(),
                    ];
                    first.extend(self.speed.lock().unwrap().clone());
                    tokio::spawn(client(stream, first, events, self.commands.clone()));
                }
                Err(error) => tracing::warn!("could not accept a client: {error}"),
            }
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    pub fn recording(&self, practice: bool) {
        self.update(|state| {
            state.recording = Some(Instant::now());
            state.practice = practice;
        });
    }

    pub fn stopped(&self) {
        self.update(|state| state.recording = None);
    }

    pub fn set_processing(&self, on: bool) {
        self.update(|state| state.processing = on);
    }

    /// Goes straight from recording to processing, with no idle moment between.
    pub fn hand_over(&self) {
        self.update(|state| {
            state.recording = None;
            state.processing = true;
        });
    }

    /// Call it before the state changes to idle.
    pub fn finished(&self, result: Outcome) {
        self.send(Event::Finished { result });
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        self.state.send_modify(change);
        self.send(self.state.borrow().event());
    }

    pub fn set_speed(&self, speech_ms: u64, cleanup_ms: u64) {
        let speed = Event::Speed {
            speech_ms,
            cleanup_ms,
        };
        *self.speed.lock().unwrap() = Some(speed.clone());
        self.send(speed);
    }

    /// The old timings say nothing about a new model.
    pub fn forget_speed(&self) {
        *self.speed.lock().unwrap() = None;
    }

    pub fn send(&self, event: Event) {
        // Fails only when no client is connected.
        let _ = self.events.send(event);
    }

    pub fn error(&self, error: &anyhow::Error) {
        tracing::error!("{error:#}");
        terminal::error(error);
        self.send(Event::Error {
            message: format!("{error:#}"),
        });
    }
}

async fn client(
    stream: UnixStream,
    first: Vec<Event>,
    mut events: broadcast::Receiver<Event>,
    commands: mpsc::Sender<Request>,
) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    let mut next = VecDeque::from(first);
    let (reply, mut replies) = mpsc::unbounded_channel();
    // `stroopy start` sends its command and leaves without reading any events,
    // so a failed write must not stop us reading what it said.
    let mut listening = true;
    let mut wanted = vec![Topic::State, Topic::Speed];
    loop {
        while let Some(event) = next.pop_front() {
            let Ok(mut line) = serde_json::to_string(&event) else {
                continue;
            };
            line.push('\n');
            listening = writer.write_all(line.as_bytes()).await.is_ok();
        }
        tokio::select! {
            event = events.recv(), if listening => match event {
                Ok(event) => {
                    if event.topic().is_some_and(|topic| wanted.contains(&topic)) {
                        next.push_back(event);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return,
            },
            Some(answer) = replies.recv(), if listening => next.push_back(answer),
            line = lines.next_line() => {
                let Ok(Some(line)) = line else { return };
                match serde_json::from_str(&line) {
                    Ok(Command::Subscribe { to }) => wanted = to,
                    Ok(command) => {
                        let reply = reply.clone();
                        if commands.send(Request { command, reply }).await.is_err() {
                            return;
                        }
                    }
                    Err(error) => {
                        tracing::warn!("ignored a bad command: {error}");
                        next.push_back(Event::Error {
                            message: format!("not a command: {error}"),
                        });
                    }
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
        client(
            UnixStream::from_std(daemon).unwrap(),
            vec![Event::Idle],
            rx,
            tx,
        )
        .await;
        assert_eq!(commands.recv().await.unwrap().command, Command::Start);
    }

    #[tokio::test]
    async fn only_the_client_that_asked_gets_the_words() {
        let (tx, mut commands) = mpsc::channel(1);
        let events = broadcast::channel(8).0;
        let connect = || {
            let (near, far) = UnixStream::pair().unwrap();
            tokio::spawn(client(far, Vec::new(), events.subscribe(), tx.clone()));
            BufReader::new(near).lines()
        };
        let (mut asker, mut other) = (connect(), connect());
        let ask = b"{\"cmd\":\"transcribe\",\"path\":\"/a.wav\"}\n";
        asker.get_mut().get_mut().write_all(ask).await.unwrap();
        let text = String::from("private");
        let answer = Event::Recovered { text, left: 0 };
        let request = commands.recv().await.unwrap();
        request.reply.send(answer.clone()).unwrap();
        let line = asker.next_line().await.unwrap().unwrap();
        assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), answer);

        let text = String::from("private");
        events.send(Event::Words { text }).unwrap();
        events.send(Event::Levels { bands: vec![] }).unwrap();
        events.send(Event::Idle).unwrap();
        for client in [&mut asker, &mut other] {
            let line = client.next_line().await.unwrap().unwrap();
            assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), Event::Idle);
        }
    }

    #[tokio::test]
    async fn practice_ends_when_its_client_leaves() {
        let (tx, mut commands) = mpsc::channel(1);
        let (_events, rx) = broadcast::channel(1);
        let (mut window, far) = UnixStream::pair().unwrap();
        tokio::spawn(client(far, Vec::new(), rx, tx));
        window.write_all(b"{\"cmd\":\"practice\"}\n").await.unwrap();
        let request = commands.recv().await.unwrap();
        assert_eq!(request.command, Command::Practice);
        drop(window);
        request.reply.closed().await;
    }

    #[tokio::test]
    async fn a_client_only_gets_what_it_asked_for() {
        let (tx, _commands) = mpsc::channel(1);
        let events = broadcast::channel(8).0;
        let (near, far) = UnixStream::pair().unwrap();
        tokio::spawn(client(far, Vec::new(), events.subscribe(), tx));
        let mut near = BufReader::new(near).lines();
        // The answer to the bad one shows that the first has been read.
        let ask = b"{\"cmd\":\"subscribe\",\"to\":[\"levels\"]}\nnonsense\n";
        near.get_mut().get_mut().write_all(ask).await.unwrap();
        let answer = near.next_line().await.unwrap().unwrap();
        assert!(answer.contains("not a command"), "{answer}");
        let levels = Event::Levels { bands: vec![0.5] };
        events.send(Event::Idle).unwrap();
        events.send(levels.clone()).unwrap();
        let line = near.next_line().await.unwrap().unwrap();
        assert_eq!(serde_json::from_str::<Event>(&line).unwrap(), levels);
    }

    #[test]
    fn clients_can_skip_events_they_do_not_know() {
        let newer = r#"{"event":"from_the_future","extra":1}"#;
        assert_eq!(
            serde_json::from_str::<Event>(newer).unwrap(),
            Event::Unknown
        );
    }
}
