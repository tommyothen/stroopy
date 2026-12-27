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
    /// Stop recording and throw it away.
    Cancel,
    /// Transcribe a WAV file and return the text without pasting it.
    Transcribe {
        path: PathBuf,
    },
}

/// Sent by the daemon to every client. A new client first gets the current state.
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
    Done {
        /// What was pasted.
        text: String,
        /// What the speech model heard, before cleanup.
        raw: String,
        speech_ms: u64,
        cleanup_ms: u64,
    },
    Error {
        message: String,
    },
}
