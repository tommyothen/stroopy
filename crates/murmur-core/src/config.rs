use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub pipeline: PipelineConfig,
    pub hotkey: HotkeyConfig,
    pub audio: AudioConfig,
    pub asr: AsrConfig,
    pub llm: LlmConfig,
    pub screen: ScreenConfig,
    pub knowledge: KnowledgeConfig,
    pub overlay: OverlayConfig,
    pub inject: InjectConfig,
    pub ipc: IpcConfig,
}

pub fn config_path() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_default();
            PathBuf::from(home).join(".config")
        });
    base.join("murmur/config.toml")
}

pub fn config_dir() -> PathBuf {
    config_path()
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn profiles_dir() -> PathBuf {
    config_dir().join("profiles")
}

pub fn profile_path(profile: &str) -> PathBuf {
    profiles_dir().join(format!("{profile}.toml"))
}

pub fn load_or_default() -> anyhow::Result<Config> {
    let path = config_path();
    let mut value = toml::Value::try_from(Config::default())?;

    if path.exists() {
        let raw = std::fs::read_to_string(&path)?;
        let user_value = raw.parse::<toml::Value>()?;
        merge_toml(&mut value, user_value);
    }

    let base_cfg: Config = value.clone().try_into()?;
    let active_profile = std::env::var("MURMUR_PROFILE")
        .ok()
        .filter(|profile| !profile.trim().is_empty())
        .unwrap_or_else(|| base_cfg.pipeline.profile.clone());

    if active_profile != "default" {
        let profile_path = profile_path(&active_profile);
        if profile_path.exists() {
            let raw = std::fs::read_to_string(&profile_path)?;
            let profile_value = raw.parse::<toml::Value>()?;
            merge_toml(&mut value, profile_value);
        }
    }

    let mut cfg: Config = value.try_into()?;
    cfg.pipeline.profile = active_profile;
    normalize_paths(&mut cfg);
    Ok(cfg)
}

fn merge_toml(base: &mut toml::Value, overlay: toml::Value) {
    match (base, overlay) {
        (toml::Value::Table(base), toml::Value::Table(overlay)) => {
            for (key, value) in overlay {
                match base.get_mut(&key) {
                    Some(existing) => merge_toml(existing, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (base, overlay) => *base = overlay,
    }
}

fn normalize_paths(cfg: &mut Config) {
    expand_home(&mut cfg.asr.model_path);
    expand_home(&mut cfg.llm.model_path);
    if cfg
        .llm
        .mmproj_path
        .as_ref()
        .is_some_and(|path| path.as_os_str().is_empty())
    {
        cfg.llm.mmproj_path = None;
    } else if let Some(path) = &mut cfg.llm.mmproj_path {
        expand_home(path);
    }
    expand_home(&mut cfg.screen.detection_model_path);
    expand_home(&mut cfg.screen.recognition_model_path);
    expand_home(&mut cfg.knowledge.vocabulary_path);
    expand_home(&mut cfg.ipc.socket_path);
}

fn expand_home(path: &mut PathBuf) {
    let value = path.to_string_lossy();
    let Some(rest) = value.strip_prefix("~/") else {
        return;
    };
    let Ok(home) = std::env::var("HOME") else {
        return;
    };
    *path = PathBuf::from(home).join(rest);
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PipelineConfig {
    /// Active profile under ~/.config/murmur/profiles/<profile>.toml.
    pub profile: String,
    /// Speech-to-text backend.
    pub transcription: TranscriptionBackend,
    /// Transcript cleanup/context backend.
    pub cleanup: CleanupBackend,
    /// Screen context strategy used by ASR prompts and cleanup engines.
    pub screen_context: ScreenContextMode,
}

impl Default for PipelineConfig {
    fn default() -> Self {
        Self {
            profile: "desktop-gemma4".into(),
            transcription: TranscriptionBackend::LlamaMtmd,
            cleanup: CleanupBackend::None,
            screen_context: ScreenContextMode::Screenshot,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptionBackend {
    WhisperCpp,
    /// llama.cpp MTMD audio transcription for Gemma-style any-to-any models.
    LlamaMtmd,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CleanupBackend {
    LlamaCpp,
    FastLocal,
    None,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ScreenContextMode {
    None,
    Ocr,
    Screenshot,
    OcrAndScreenshot,
}

impl ScreenContextMode {
    pub fn includes_ocr(self) -> bool {
        matches!(self, Self::Ocr | Self::OcrAndScreenshot)
    }

    pub fn includes_screenshot(self) -> bool {
        matches!(self, Self::Screenshot | Self::OcrAndScreenshot)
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
        Self {
            bind: "SUPER, Space".into(),
        }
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
        Self {
            sample_rate: 16000,
            max_duration_secs: 120,
        }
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
            model_path: models_dir().join("ggml-large-v3-turbo.bin"),
            threads: 4,
            cuda: true,
            language: String::new(),
        }
    }
}

pub fn data_dir() -> PathBuf {
    std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_default();
            PathBuf::from(home).join(".local/share")
        })
        .join("murmur")
}

pub fn models_dir() -> PathBuf {
    data_dir().join("models")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmConfig {
    /// Enables llama.cpp cleanup for split profiles. MTMD transcription still
    /// loads this model whenever pipeline.transcription = "llama_mtmd".
    pub enabled: bool,
    pub model_path: PathBuf,
    /// Optional multimodal projector GGUF for llama.cpp MTMD image/audio input.
    pub mmproj_path: Option<PathBuf>,
    /// GPU layers to offload (-1 = all)
    pub gpu_layers: i32,
    /// Allow CPU llama.cpp inference without MURMUR_ALLOW_CPU_LLM.
    pub allow_cpu: bool,
    pub context_size: u32,
    pub max_tokens: u32,
    /// Override the model's baked chat template. Empty = use the GGUF template.
    pub chat_template: String,
    /// Wall-clock budget for cleanup before falling back to fast local cleanup.
    pub cleanup_timeout_ms: u64,
    /// Wall-clock budget for llama.cpp MTMD transcription.
    pub transcription_timeout_ms: u64,
    /// Worker threads for MTMD media preprocessing.
    pub mtmd_threads: i32,
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            model_path: models_dir().join("gemma-4-E4B-it.Q4_K_M.gguf"),
            mmproj_path: Some(models_dir().join("gemma-4-E4B-it.mmproj-Q8_0.gguf")),
            gpu_layers: -1,
            allow_cpu: false,
            context_size: 8192,
            max_tokens: 192,
            chat_template: String::new(),
            cleanup_timeout_ms: 2500,
            transcription_timeout_ms: 7000,
            mtmd_threads: 4,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenConfig {
    /// If false, skip screen OCR; ASR and LLM cleanup get no screen context.
    pub enabled: bool,
    pub detection_model_path: PathBuf,
    pub recognition_model_path: PathBuf,
    /// Capture only the focused Hyprland window instead of the whole monitor.
    pub focused_window_only: bool,
    /// Maximum OCR characters kept after whitespace cleanup.
    pub max_chars: usize,
    /// Time budget for the grim screencopy subprocess.
    pub capture_timeout_ms: u64,
    /// Time budget for OCR inference.
    pub ocr_timeout_ms: u64,
    /// Extra time to wait for OCR after ASR finishes.
    pub completion_wait_ms: u64,
    /// Downscale screenshot context before sending it to a vision model.
    pub screenshot_max_width: u32,
}

impl Default for ScreenConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            detection_model_path: models_dir().join("text-detection.rten"),
            recognition_model_path: models_dir().join("text-recognition.rten"),
            focused_window_only: true,
            max_chars: 1600,
            capture_timeout_ms: 900,
            ocr_timeout_ms: 5000,
            completion_wait_ms: 250,
            screenshot_max_width: 1280,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct KnowledgeConfig {
    /// Persist useful words/identifiers from successful insertions.
    pub enabled: bool,
    /// JSON file containing the local learned vocabulary.
    pub vocabulary_path: PathBuf,
    /// Maximum learned terms included in transcription context.
    pub max_prompt_terms: usize,
    /// Maximum vocabulary entries retained on disk.
    pub max_entries: usize,
    /// Minimum count before a term is eligible for prompt context.
    pub min_count: u32,
}

impl Default for KnowledgeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            vocabulary_path: data_dir().join("knowledge/vocabulary.json"),
            max_prompt_terms: 64,
            max_entries: 2000,
            min_count: 1,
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
            theme: "murmur".into(),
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
        Self {
            top: 0,
            bottom: 24,
            left: 0,
            right: 0,
        }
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
        Self {
            method: "wtype".into(),
        }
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
        Self {
            socket_path: runtime.join("murmur.sock"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn profile_overlay_can_clear_default_mmproj_path() {
        let suffix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before unix epoch")
            .as_nanos();
        let temp = std::env::temp_dir().join(format!("murmur-config-test-{suffix}"));
        let config_home = temp.join("config");
        let data_home = temp.join("data");

        let old_config_home = std::env::var_os("XDG_CONFIG_HOME");
        let old_data_home = std::env::var_os("XDG_DATA_HOME");
        let old_profile = std::env::var_os("MURMUR_PROFILE");

        std::env::set_var("XDG_CONFIG_HOME", &config_home);
        std::env::set_var("XDG_DATA_HOME", &data_home);
        std::env::set_var("MURMUR_PROFILE", "local-split-test");

        std::fs::create_dir_all(profiles_dir()).expect("create profile dir");
        std::fs::write(config_path(), "[pipeline]\nprofile = \"desktop-gemma4\"\n")
            .expect("write config");
        std::fs::write(
            profile_path("local-split-test"),
            r#"
[pipeline]
transcription = "whisper_cpp"
cleanup = "llama_cpp"
screen_context = "ocr"

[llm]
model_path = "~/models/qwen.gguf"
mmproj_path = ""
"#,
        )
        .expect("write profile");

        let cfg = load_or_default().expect("load config");
        assert_eq!(cfg.pipeline.profile, "local-split-test");
        assert_eq!(cfg.pipeline.transcription, TranscriptionBackend::WhisperCpp);
        assert_eq!(cfg.pipeline.cleanup, CleanupBackend::LlamaCpp);
        assert_eq!(cfg.pipeline.screen_context, ScreenContextMode::Ocr);
        assert!(cfg.llm.model_path.ends_with("models/qwen.gguf"));
        assert!(cfg.llm.mmproj_path.is_none());

        restore_env("XDG_CONFIG_HOME", old_config_home);
        restore_env("XDG_DATA_HOME", old_data_home);
        restore_env("MURMUR_PROFILE", old_profile);
    }

    fn restore_env(key: &str, value: Option<std::ffi::OsString>) {
        if let Some(value) = value {
            std::env::set_var(key, value);
        } else {
            std::env::remove_var(key);
        }
    }
}
