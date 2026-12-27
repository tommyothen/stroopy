//! Messages on the daemon's Unix socket, one JSON object per line.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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
}

/// Sent by the daemon. A new client first gets the current state. What you said
/// only goes to the recorder window and to whoever asked for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Idle,
    Recording,
    /// Loudness per frequency band, 0 to 1, low to high. About 30 a second.
    Levels {
        bands: Vec<f32>,
    },
    Processing,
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
}
