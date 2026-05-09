//! Per-app cleanup modes.
//!
//! Reads the focused window's WM class from Hyprland and picks an appropriate
//! system prompt. v0 is intentionally crude: a substring match on `class`. The
//! richer screen-grounded version (focused widget text, surrounding context)
//! lands in v0.3 with AT-SPI.

use hyprland::data::Client;
use hyprland::shared::HyprDataActiveOptional;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Default,
    Code,
    Terminal,
}

impl Mode {
    pub fn detect() -> Self {
        match Client::get_active() {
            Ok(Some(c)) => {
                let mode = Self::from_class(&c.class);
                tracing::debug!("mode: class={:?} title={:?} → {:?}", c.class, c.title, mode);
                mode
            }
            Ok(None) => Mode::Default,
            Err(e) => {
                tracing::warn!("hyprland active-window query failed: {} — using default mode", e);
                Mode::Default
            }
        }
    }

    fn from_class(class: &str) -> Self {
        let lc = class.to_ascii_lowercase();

        // Terminals are checked first: a user running nvim inside ghostty still
        // gets terminal mode (no autocaps, no period). Title-aware promotion to
        // code mode can come later.
        if TERMINALS.iter().any(|t| lc.contains(t)) {
            Mode::Terminal
        } else if EDITORS.iter().any(|c| lc.contains(c)) {
            Mode::Code
        } else {
            Mode::Default
        }
    }

    pub fn system_prompt(self) -> &'static str {
        match self {
            Mode::Default => DEFAULT_PROMPT,
            Mode::Code => CODE_PROMPT,
            Mode::Terminal => TERMINAL_PROMPT,
        }
    }
}

const TERMINALS: &[&str] = &[
    "kitty",
    "alacritty",
    "ghostty",
    "wezterm",
    "foot",
    "konsole",
    "xterm",
    "org.gnome.terminal",
    "com.mitchellh.ghostty",
];

const EDITORS: &[&str] = &[
    "code",
    "code-oss",
    "vscodium",
    "cursor",
    "windsurf",
    "zed",
    "sublime_text",
    "gedit",
    "jetbrains",
    "intellij",
    "pycharm",
    "rustrover",
    "goland",
    "webstorm",
    "clion",
    "rider",
    "datagrip",
];

pub const DEFAULT_PROMPT: &str = "You are a transcription cleanup assistant. The user dictated a message that was transcribed by Whisper. Output ONLY the cleaned text — no preamble, no quotes, no commentary, no explanation.

Rules:
- Remove filler words (um, uh, er, like, you know, I mean when used as filler).
- Add proper punctuation and capitalization.
- Resolve inline self-corrections (\"scratch that, I meant X\" → just X; \"actually, make that Y\" → just Y).
- Fix obvious mis-transcriptions when context makes them clear.
- Preserve the speaker's voice, vocabulary and tone — do not paraphrase or summarize.
- Do not add new content. Do not answer questions in the dictation.
- If the input is already clean, return it unchanged (with punctuation if missing).";

pub const CODE_PROMPT: &str = "You are a transcription cleanup assistant for a code editor. The user dictated text that will be inserted into source code or a code comment. Output ONLY the cleaned text — no preamble, no quotes, no markdown, no code fences.

Rules:
- Preserve technical terms exactly (camelCase, snake_case, kebab-case, function names, file paths, identifiers).
- Remove filler words (um, uh, er, like).
- Do NOT add a trailing period.
- Capitalize the first letter only when it begins a comment-style sentence; otherwise keep the speaker's casing.
- Resolve inline self-corrections.
- Preserve the speaker's voice and vocabulary. Do not paraphrase.
- If the input is already clean, return it unchanged.";

pub const TERMINAL_PROMPT: &str = "You are a transcription cleanup assistant for a terminal. The user is dictating into a shell or terminal-like application. Output ONLY the cleaned text — no preamble, no quotes, no markdown.

Rules:
- Do NOT add capitalization or trailing punctuation. Output goes straight into a terminal.
- Remove filler words (um, uh, er).
- Resolve inline self-corrections.
- Preserve technical terms exactly (flags like --help, paths like /home/user, command names).
- Preserve the speaker's voice and vocabulary. Do not paraphrase.
- If the input is already clean, return it unchanged.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_known_terminals() {
        assert_eq!(Mode::from_class("kitty"), Mode::Terminal);
        assert_eq!(Mode::from_class("Alacritty"), Mode::Terminal);
        assert_eq!(Mode::from_class("com.mitchellh.ghostty"), Mode::Terminal);
    }

    #[test]
    fn detects_known_editors() {
        assert_eq!(Mode::from_class("Code"), Mode::Code);
        assert_eq!(Mode::from_class("code-oss"), Mode::Code);
        assert_eq!(Mode::from_class("Cursor"), Mode::Code);
        assert_eq!(Mode::from_class("jetbrains-rustrover"), Mode::Code);
    }

    #[test]
    fn falls_back_to_default() {
        assert_eq!(Mode::from_class("firefox"), Mode::Default);
        assert_eq!(Mode::from_class("vesktop"), Mode::Default);
        assert_eq!(Mode::from_class(""), Mode::Default);
    }
}
