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
    Recording {
        duration_ms: u64,
    },
    /// Live audio levels for the spectrum overlay. 0..1 normalized,
    /// log-spaced bands. Streamed at ~30Hz during recording.
    AudioLevels {
        bands: Vec<f32>,
    },
    Processing,
    Done {
        text: String,
    },
    Error {
        message: String,
    },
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
    pub fn from_event(event: &Event) -> Self {
        match event {
            Event::Idle | Event::ConfigReloaded => Self::idle(),
            Event::Recording { duration_ms } => Self::recording(*duration_ms),
            Event::AudioLevels { .. } => Self::recording(0),
            Event::Processing => Self::processing(),
            Event::Done { text } => Self {
                state: "done".into(),
                text: Some("󰍬".into()),
                tooltip: Some(text.clone()),
                class: Some("done".into()),
            },
            Event::Error { message } => Self {
                state: "error".into(),
                text: Some("".into()),
                tooltip: Some(format!("Murmur — {}", message)),
                class: Some("error".into()),
            },
        }
    }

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

    pub fn offline() -> Self {
        Self {
            state: "offline".into(),
            text: Some("".into()),
            tooltip: Some("Murmur — not running".into()),
            class: Some("offline".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_json_reflects_event_state() {
        assert_eq!(StatusJson::from_event(&Event::Idle).state, "idle");
        assert_eq!(
            StatusJson::from_event(&Event::Recording { duration_ms: 1500 }).state,
            "recording"
        );
        assert_eq!(
            StatusJson::from_event(&Event::Processing).state,
            "processing"
        );
        assert_eq!(
            StatusJson::from_event(&Event::Error {
                message: "boom".into()
            })
            .state,
            "error"
        );
    }
}
