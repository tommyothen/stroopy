//! Messages on the daemon's Unix socket, one JSON object per line. Other programs
//! use it too, so keep `docs/socket.md` in step with this.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Goes up when something a client relies on is changed or removed, but not when
/// something is added.
pub const PROTOCOL: u32 = 1;

/// Kinds of event a client can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Topic {
    /// What it's doing, how each dictation ended, and errors.
    State,
    Levels,
    Speed,
}

/// How a dictation ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The text is where it belongs.
    Typed,
    /// You moved, so the text goes in when you come back. Another one follows.
    Waiting,
    Cancelled,
    /// There was no speech in it.
    Nothing,
    /// An `error` just before it says why.
    Failed,
    /// It went to whoever asked for `Practice`, and nowhere else.
    Practised,
}

/// Sent by clients: the key bindings, the CLI and the recorder window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    /// Start recording.
    Start,
    /// Stop recording, then transcribe and paste.
    Stop,
    Toggle,
    /// Take back the last word on screen.
    Rewind,
    /// Bring back a word you took back.
    Forward,
    /// Stop recording and throw it away.
    Cancel,
    /// Put waiting text where you are now.
    Paste,
    /// Read the config file again and apply what changed.
    Reload,
    /// Transcribe a WAV file and return the text without pasting it.
    Transcribe {
        path: PathBuf,
    },
    /// Finish the newest recording whose text never landed.
    Recover,
    /// Send what you say here instead of typing it, until this client leaves.
    /// Only one client can at a time.
    Practice,
    /// Choose which events this client gets, instead of `state` and `speed`.
    Subscribe {
        to: Vec<Topic>,
    },
}

/// Sent by the daemon. A new client first gets the current state. What you said
/// only goes to the recorder window and to whoever asked for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// Always the first one.
    Hello {
        protocol: u32,
        app: String,
        version: String,
    },
    Idle,
    /// Listening.
    Recording {
        /// For how long so far.
        ms: u64,
        /// It's for whoever asked for `Practice`, so nothing will be typed.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        practice: bool,
    },
    /// Whether the microphone turned out to be muted. It keeps listening, in case
    /// you unmute it.
    Muted {
        on: bool,
    },
    /// Loudness per frequency band, 0 to 1, low to high. About 30 a second.
    Levels {
        bands: Vec<f32>,
    },
    /// Transcribing and tidying up.
    Processing,
    Finished {
        result: Outcome,
    },
    /// Everything heard so far in this recording, before cleanup. Only for the
    /// recorder window.
    Words {
        text: String,
    },
    /// The answer to `Transcribe`.
    Done {
        /// The finished text.
        text: String,
        /// What the speech model heard, before cleanup.
        raw: String,
        speech_ms: u64,
        cleanup_ms: u64,
    },
    /// The first answer to `Practice`. False if you're recording or another
    /// client is practising, so ask again.
    Practising {
        on: bool,
    },
    /// Then one of these for each recording. It's what the speech
    /// model heard, before your words are fixed. Empty if there was no speech.
    Heard {
        text: String,
    },
    /// The answer to `Recover`. The text is on the clipboard too.
    Recovered {
        text: String,
        /// How many more there are.
        left: usize,
    },
    /// How long the last dictation took. New clients get the latest one too.
    Speed {
        speech_ms: u64,
        cleanup_ms: u64,
    },
    Error {
        message: String,
    },
    /// Something newer than this client.
    #[serde(other)]
    Unknown,
}

impl Event {
    /// None if it has what you said in it, so only whoever asked may have it.
    pub fn topic(&self) -> Option<Topic> {
        match self {
            Self::Words { .. }
            | Self::Done { .. }
            | Self::Practising { .. }
            | Self::Heard { .. }
            | Self::Recovered { .. }
            | Self::Unknown => None,
            Self::Levels { .. } => Some(Topic::Levels),
            Self::Speed { .. } => Some(Topic::Speed),
            Self::Hello { .. }
            | Self::Idle
            | Self::Recording { .. }
            | Self::Muted { .. }
            | Self::Processing
            | Self::Finished { .. }
            | Self::Error { .. } => Some(Topic::State),
        }
    }
}
