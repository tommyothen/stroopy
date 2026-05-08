use serde::{Deserialize, Serialize};

/// Commands sent from murmurctl / overlay → murmurd
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Command {
    Status,
    Stop,
    Reload,
}

/// Events streamed from murmurd → subscribers (overlay, murmurctl, Waybar poll)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Idle,
    Recording { duration_ms: u64 },
    /// Live audio levels for the spectrum overlay. 0..1 normalized,
    /// log-spaced bands. Streamed at ~30Hz during recording.
    AudioLevels { bands: Vec<f32> },
    Processing,
    Done { text: String },
    Error { message: String },
    ConfigReloaded,
}

/// JSON status response for `murmurctl status --json` (Waybar module)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusJson {
    pub state: String,
    pub text: Option<String>,
    pub tooltip: Option<String>,
    pub class: Option<String>,
}

impl StatusJson {
    pub fn idle() -> Self {
        Self {
            state: "idle".into(),
            text: Some("󰍬".into()),
            tooltip: Some("Murmur — idle".into()),
            class: Some("idle".into()),
        }
    }

    pub fn recording(duration_ms: u64) -> Self {
        Self {
            state: "recording".into(),
            text: Some("󰍬".into()),
            tooltip: Some(format!("Recording… ({:.1}s)", duration_ms as f32 / 1000.0)),
            class: Some("recording".into()),
        }
    }

    pub fn processing() -> Self {
        Self {
            state: "processing".into(),
            text: Some("󰍬".into()),
            tooltip: Some("Murmur — processing".into()),
            class: Some("processing".into()),
        }
    }
}
