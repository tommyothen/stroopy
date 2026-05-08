use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub hotkey: HotkeyConfig,
    pub audio: AudioConfig,
    pub asr: AsrConfig,
    pub llm: LlmConfig,
    pub overlay: OverlayConfig,
    pub inject: InjectConfig,
    pub ipc: IpcConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            hotkey: HotkeyConfig::default(),
            audio: AudioConfig::default(),
            asr: AsrConfig::default(),
            llm: LlmConfig::default(),
            overlay: OverlayConfig::default(),
            inject: InjectConfig::default(),
            ipc: IpcConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    /// Hyprland bind key combo, e.g. "SUPER, Space"
    pub bind: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self { bind: "SUPER, Space".into() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioConfig {
    /// Sample rate for ASR (whisper.cpp expects 16kHz)
    pub sample_rate: u32,
    /// Max recording duration in seconds (safety cap)
    pub max_duration_secs: u32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self { sample_rate: 16000, max_duration_secs: 120 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AsrConfig {
    pub model_path: PathBuf,
    /// Number of threads for whisper.cpp
    pub threads: u32,
    /// Use CUDA acceleration
    pub cuda: bool,
    /// Language hint (empty = auto-detect)
    pub language: String,
}

impl Default for AsrConfig {
    fn default() -> Self {
        Self {
            model_path: dirs_next(),
            threads: 4,
            cuda: true,
            language: String::new(),
        }
    }
}

fn dirs_next() -> PathBuf {
    let base = std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_default();
            PathBuf::from(home).join(".local/share")
        });
    base.join("murmur/models/ggml-large-v3-turbo.bin")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmConfig {
    /// If false, skip LLM cleanup and inject raw Whisper output.
    pub enabled: bool,
    pub model_path: PathBuf,
    /// GPU layers to offload (-1 = all)
    pub gpu_layers: i32,
    pub context_size: u32,
    pub max_tokens: u32,
    /// Unload model from VRAM after this many seconds of idle.
    /// 0 = never unload (keep loaded indefinitely).
    pub idle_unload_secs: u64,
}

impl Default for LlmConfig {
    fn default() -> Self {
        let base = std::env::var("XDG_DATA_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                let home = std::env::var("HOME").unwrap_or_default();
                PathBuf::from(home).join(".local/share")
            });
        Self {
            enabled: true,
            model_path: base.join("murmur/models/qwen2.5-7b-instruct-q4_k_m.gguf"),
            gpu_layers: -1,
            context_size: 4096,
            max_tokens: 512,
            idle_unload_secs: 600, // 10 min default — gaming-friendly
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayConfig {
    /// Style: pulse | waveform | spectrum | bar | none
    pub style: OverlayStyle,
    /// Path to a theme TOML file, or inline theme key from shipped themes
    pub theme: String,
    pub anchor: OverlayAnchor,
    pub margin: OverlayMargin,
    pub opacity: f32,
    /// Play start/stop chimes
    pub sounds: bool,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            style: OverlayStyle::Pulse,
            theme: "tommy".into(),
            anchor: OverlayAnchor::BottomCenter,
            margin: OverlayMargin::default(),
            opacity: 0.92,
            sounds: true,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OverlayStyle {
    Pulse,
    Waveform,
    Spectrum,
    Bar,
    None,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OverlayAnchor {
    TopLeft,
    TopCenter,
    TopRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
    Center,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayMargin {
    pub top: i32,
    pub bottom: i32,
    pub left: i32,
    pub right: i32,
}

impl Default for OverlayMargin {
    fn default() -> Self {
        Self { top: 0, bottom: 24, left: 0, right: 0 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InjectConfig {
    /// "wtype" | "clipboard" — wtype is tried first; clipboard is fallback
    pub method: String,
}

impl Default for InjectConfig {
    fn default() -> Self {
        Self { method: "wtype".into() }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct IpcConfig {
    pub socket_path: PathBuf,
}

impl Default for IpcConfig {
    fn default() -> Self {
        let runtime = std::env::var("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/tmp"));
        Self { socket_path: runtime.join("murmur.sock") }
    }
}
