//! `~/.config/stroopy/config.toml`. Every field has a default, so the file is optional.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub speech: SpeechConfig,
    pub cleanup: CleanupConfig,
    pub vocabulary: VocabularyConfig,
    pub sounds: SoundsConfig,
    pub screen: ScreenConfig,
    pub ipc: IpcConfig,
    /// Recording stops by itself after this long.
    pub max_recording_secs: u64,
    /// Local models leave memory after this long without a dictation, and load
    /// again when you next talk. 0 keeps them loaded.
    pub unload_after_secs: u64,
    pub recorder: RecorderConfig,
    pub notes: NotesConfig,
    /// The recorder window. Dictation works without it.
    pub window: PathBuf,
    /// The window `stroopy settings` opens.
    pub settings: PathBuf,
    /// The llama.cpp server that runs `local` models.
    pub llama_server: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            speech: SpeechConfig::default(),
            cleanup: CleanupConfig::default(),
            vocabulary: VocabularyConfig::default(),
            sounds: SoundsConfig::default(),
            screen: ScreenConfig::default(),
            ipc: IpcConfig::default(),
            max_recording_secs: 600,
            unload_after_secs: 300,
            recorder: RecorderConfig::default(),
            notes: NotesConfig::default(),
            window: "stroopy-window".into(),
            settings: "stroopy-settings".into(),
            llama_server: "llama-server".into(),
        }
    }
}

/// Where a model runs. Both kinds speak the OpenAI HTTP API, so the rest of
/// Stroopy doesn't need to know which one it has.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Engine {
    /// A GGUF file that Stroopy runs itself with `llama_server`.
    Local {
        model: PathBuf,
        /// The audio encoder. Speech models need one.
        #[serde(default)]
        mmproj: Option<PathBuf>,
    },
    /// Any OpenAI-style server, such as `http://desktop:8080/v1`.
    Api {
        url: String,
        #[serde(default)]
        model: String,
        /// Name of the environment variable holding the key. The key itself
        /// never goes in the config file.
        #[serde(default)]
        api_key_env: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpeechConfig {
    pub engine: Engine,
    /// Language code. Empty lets the model detect it.
    pub language: String,
}

impl Default for SpeechConfig {
    fn default() -> Self {
        Self {
            engine: Engine::Local {
                model: models_dir().join("cohere-transcribe-2.0-nano-Q8_0.gguf"),
                mmproj: Some(models_dir().join("mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf")),
            },
            language: "en".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CleanupConfig {
    /// False pastes the raw transcript.
    pub enabled: bool,
    pub engine: Engine,
    pub prompt: PromptFormat,
    pub styling: Styling,
    /// Paste the raw transcript if cleanup takes longer than this.
    pub timeout_ms: u64,
}

impl Default for CleanupConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            engine: Engine::Local {
                model: models_dir().join("s1-mini-q4_k_m.gguf"),
                mmproj: None,
            },
            prompt: PromptFormat::S1Mini,
            styling: Styling::SemiFormal,
            timeout_ms: 5000,
        }
    }
}

/// How you see that Stroopy is listening.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RecorderConfig {
    pub place: Place,
    pub size: Size,
    /// Where the window sits on the screen.
    pub position: Position,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Place {
    /// Words go straight into the text box, with silk under the cursor. Apps
    /// that don't offer their text box get the window.
    #[default]
    Cursor,
    /// Always the window. The text is pasted at the end.
    Window,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Size {
    #[default]
    Small,
    Medium,
    Large,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Position {
    Top,
    TopLeft,
    TopRight,
    #[default]
    Bottom,
    BottomLeft,
    BottomRight,
}

/// The notes window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NotesConfig {
    /// Corrected words settle out of silk dust. Only for show.
    pub dust: bool,
}

impl Default for NotesConfig {
    fn default() -> Self {
        Self { dust: true }
    }
}

/// Names and jargon to spell properly.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VocabularyConfig {
    /// Pick words out of your Claude Code and Codex chats once a day. It all
    /// happens on this machine.
    pub learn: bool,
    /// Extra words, spelt the way you want them.
    pub words: Vec<String>,
    /// Learned words to leave out.
    pub ignore: Vec<String>,
    /// Exact swaps, from what gets heard to what you meant.
    pub replace: HashMap<String, String>,
    /// Your other computers, the way you'd write them after `ssh`. Stroopy
    /// copies their words once an hour.
    pub sync_with: Vec<String>,
}

impl Default for VocabularyConfig {
    fn default() -> Self {
        Self {
            learn: true,
            words: Vec::new(),
            ignore: Vec::new(),
            replace: HashMap::new(),
            sync_with: Vec::new(),
        }
    }
}

/// Sounds you make with your mouth, found by "S2-Bonk" by "Superwhisper".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SoundsConfig {
    pub spot: bool,
    pub write: SoundText,
    /// Apps that take a pasted sound file, by part of their window class. Other
    /// apps get the tag.
    pub clip_apps: Vec<String>,
    /// The program that finds them.
    pub program: PathBuf,
    /// The Nano Head, as 32-bit safetensors.
    pub head: PathBuf,
    /// It only works on top of Cohere Transcribe 2 Nano, whichever model does
    /// your speech.
    pub model: PathBuf,
    pub mmproj: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SoundText {
    /// Attaches the sound itself where you made it, followed by the tag.
    Clip,
    /// Such as `[kablow]`, or `[sound]` if it isn't clear how to spell it.
    Tag,
    /// Leaves them out.
    Nothing,
}

impl Default for SoundsConfig {
    fn default() -> Self {
        Self {
            spot: false,
            write: SoundText::Clip,
            clip_apps: vec!["t3code".into(), "obsidian".into()],
            program: "stroopy-bonk".into(),
            head: models_dir().join("s2-bonk-nano-head-fp32.safetensors"),
            model: models_dir().join("cohere-transcribe-2.0-nano-Q8_0.gguf"),
            mmproj: models_dir().join("mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf"),
        }
    }
}

/// Experimental. Spells words the way the window you're talking into does, all
/// on this machine. It can pick the wrong word, and can't promise to leave out
/// every private one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScreenConfig {
    pub enabled: bool,
    /// Windows it never looks at, by any part of their class or title.
    pub skip: Vec<String>,
    /// The program that does the looking.
    pub program: PathBuf,
    /// The folder with `model.onnx` and `tokenizer.json`.
    pub model: PathBuf,
}

impl Default for ScreenConfig {
    fn default() -> Self {
        let skip = [
            // Passwords.
            "1password",
            "authenticator",
            "bitwarden",
            "dashlane",
            "enpass",
            "gcr-prompter",
            "keepass",
            "kwallet",
            "lastpass",
            "pass",
            "pinentry",
            "polkit",
            "seahorse",
            "vault",
            // Money.
            "bank",
            "barclays",
            "halifax",
            "hsbc",
            "lloyds",
            "monzo",
            "natwest",
            "paypal",
            "revolut",
            "santander",
            "starling",
            // Private windows that say so.
            "incognito",
            "inprivate",
            "private browsing",
            "private tab",
            // These don't say so, so it has to skip all of their windows.
            "brave",
            "chrome",
            "chromium",
            "helium",
            "microsoft-edge",
            "opera",
            "vivaldi",
        ];
        Self {
            enabled: false,
            skip: skip.map(Into::into).to_vec(),
            program: "stroopy-screen".into(),
            model: models_dir().join("screen-words"),
        }
    }
}

/// How to ask the cleanup model for its work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PromptFormat {
    /// The fixed format "S1-mini" by "Superwhisper" was trained on.
    S1Mini,
    /// Written instructions for general chat models.
    Chat,
}

/// The registers S1-mini knows. Any other value makes it produce nonsense.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Styling {
    Casual,
    SemiCasual,
    SemiFormal,
    Formal,
}

impl Styling {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Casual => "casual",
            Self::SemiCasual => "semi-casual",
            Self::SemiFormal => "semi-formal",
            Self::Formal => "formal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IpcConfig {
    pub socket_path: PathBuf,
}

impl Default for IpcConfig {
    fn default() -> Self {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
        Self {
            socket_path: runtime.join("stroopy.sock"),
        }
    }
}

pub fn load() -> anyhow::Result<Config> {
    let path = config_path();
    if !path.exists() {
        return Ok(Config::default());
    }
    let raw = std::fs::read_to_string(&path)?;
    parse(&raw).with_context(|| format!("invalid config: {}", path.display()))
}

pub fn parse(raw: &str) -> anyhow::Result<Config> {
    let mut cfg: Config = toml::from_str(raw)?;
    for engine in [&mut cfg.speech.engine, &mut cfg.cleanup.engine] {
        if let Engine::Local { model, mmproj } = engine {
            expand_home(model);
            if let Some(path) = mmproj {
                expand_home(path);
            }
        }
    }
    let sounds = &mut cfg.sounds;
    expand_home(&mut sounds.program);
    expand_home(&mut sounds.head);
    expand_home(&mut sounds.model);
    expand_home(&mut sounds.mmproj);
    expand_home(&mut cfg.screen.program);
    expand_home(&mut cfg.screen.model);
    expand_home(&mut cfg.window);
    expand_home(&mut cfg.settings);
    expand_home(&mut cfg.llama_server);
    expand_home(&mut cfg.ipc.socket_path);
    Ok(cfg)
}

pub fn config_path() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("stroopy/config.toml")
}

pub fn data_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("stroopy")
}

/// Only you can read the file, as your words say what you work on.
pub(crate) fn write_private(path: &Path, value: &impl Serialize) -> Result<()> {
    let temporary = path.with_extension("tmp");
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&temporary)?
        .write_all(toml::to_string_pretty(value)?.as_bytes())?;
    fs::rename(temporary, path)?;
    Ok(())
}

pub fn models_dir() -> PathBuf {
    data_dir().join("models")
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var).map_or_else(|| home().join(fallback), PathBuf::from)
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn expand_home(path: &mut PathBuf) {
    if let Ok(rest) = path.strip_prefix("~") {
        *path = home().join(rest);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_slot_can_move_to_an_api_without_touching_the_other() {
        let cfg = parse(
            r#"
            [speech.engine]
            kind = "api"
            url = "http://desktop:8080/v1"
            "#,
        )
        .unwrap();
        assert!(
            matches!(cfg.speech.engine, Engine::Api { ref url, .. } if url == "http://desktop:8080/v1")
        );
        assert!(matches!(cfg.cleanup.engine, Engine::Local { .. }));
        assert_eq!(cfg.speech.language, "en");
    }

    #[test]
    fn typos_are_errors() {
        assert!(parse("[cleanup]\nstyling = \"semiformal\"").is_err());
        assert!(parse("[cleanup]\nstylin = \"formal\"").is_err());
    }
}
