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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppContext {
    pub mode: Mode,
    pub class: String,
    pub title: String,
}

impl Mode {
    pub fn detect_context() -> AppContext {
        match Client::get_active() {
            Ok(Some(c)) => {
                let mode = Self::from_class(&c.class);
                tracing::debug!("mode: class={:?} title={:?} → {:?}", c.class, c.title, mode);
                AppContext {
                    mode,
                    class: c.class,
                    title: c.title,
                }
            }
            Ok(None) => AppContext::default(),
            Err(e) => {
                tracing::warn!(
                    "hyprland active-window query failed: {} — using default mode",
                    e
                );
                AppContext::default()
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

    pub fn system_prompt(self, has_screen_context: bool) -> String {
        let base = match self {
            Mode::Default => DEFAULT_PROMPT,
            Mode::Code => CODE_PROMPT,
            Mode::Terminal => TERMINAL_PROMPT,
        };
        if has_screen_context {
            format!("{base}\n\n{SCREEN_CONTEXT_RULES}")
        } else {
            base.to_string()
        }
    }

    /// Builds the user-turn content. When `screen_text` is `Some`, the screen
    /// is wrapped in tagged delimiters BEFORE the transcript so the model can
    /// clearly separate reference material from the input it's cleaning.
    pub fn build_user_message(
        app: &AppContext,
        screen_text: Option<&str>,
        transcript: &str,
    ) -> String {
        let target = format!(
            "<target>\nmode={:?}\napp_class={}\nwindow_title={}\n</target>",
            app.mode,
            clean_meta(&app.class),
            clean_meta(&app.title)
        );
        match screen_text {
            Some(s) if !s.is_empty() => {
                format!("{target}\n\n<screen>\n{s}\n</screen>\n\n<transcript>\n{transcript}\n</transcript>")
            }
            _ => format!("{target}\n\n<transcript>\n{transcript}\n</transcript>"),
        }
    }

    pub fn build_asr_prompt(
        app: &AppContext,
        visible_terms: Option<&str>,
        learned_terms: Option<&str>,
    ) -> Option<String> {
        let mut parts = Vec::new();
        if !app.title.trim().is_empty() {
            parts.push(format!("Window title: {}", clean_meta(&app.title)));
        }
        if !app.class.trim().is_empty() {
            parts.push(format!("App: {}", clean_meta(&app.class)));
        }
        if let Some(terms) = visible_terms.filter(|s| !s.trim().is_empty()) {
            parts.push(format!("Visible terms: {}", clean_meta(terms)));
        }
        if let Some(terms) = learned_terms.filter(|s| !s.trim().is_empty()) {
            parts.push(format!("Learned terms: {}", clean_meta(terms)));
        }

        if parts.is_empty() {
            None
        } else {
            Some(parts.join(". "))
        }
    }
}

impl Default for AppContext {
    fn default() -> Self {
        Self {
            mode: Mode::Default,
            class: String::new(),
            title: String::new(),
        }
    }
}

fn clean_meta(value: &str) -> String {
    value.replace(['\n', '\r', '\0'], " ").trim().to_string()
}

pub fn fast_local_cleanup(mode: Mode, transcript: &str) -> String {
    let mut text = squash_spaces(transcript);
    if text.is_empty() {
        return text;
    }

    text = take_after_self_correction(&text);
    text = remove_simple_fillers(&text);
    text = apply_dictated_punctuation(mode, &text);
    text = squash_spaces_preserving_newlines(&text);

    match mode {
        Mode::Default => finish_default_sentence(&text),
        Mode::Code | Mode::Terminal => text.trim().to_string(),
    }
}

fn squash_spaces(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn squash_spaces_preserving_newlines(text: &str) -> String {
    text.lines()
        .map(squash_spaces)
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

fn take_after_self_correction(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut best: Option<(usize, usize)> = None;
    for marker in [
        "actually make that",
        "scratch that",
        "forget that",
        "make that",
        "i mean",
    ] {
        if let Some(idx) = lower.rfind(marker) {
            let end = idx + marker.len();
            let should_replace = match best {
                Some((best_idx, _)) => idx > best_idx,
                None => true,
            };
            if should_replace {
                best = Some((idx, end));
            }
        }
    }

    if let Some((_, end)) = best {
        text[end..]
            .trim_start_matches([' ', ',', '.', ':', ';', '-'])
            .trim()
            .to_string()
    } else {
        text.to_string()
    }
}

fn remove_simple_fillers(text: &str) -> String {
    let mut kept = Vec::new();
    for token in text.split_whitespace() {
        let clean = token
            .trim_matches(|ch: char| ch.is_ascii_punctuation())
            .to_ascii_lowercase();
        if matches!(clean.as_str(), "um" | "uh" | "er" | "erm") {
            continue;
        }
        if clean == "like" && kept.is_empty() {
            continue;
        }
        kept.push(token);
    }

    let mut result = kept.join(" ");
    for suffix in [" actually", ", actually", " you know", ", you know"] {
        if result.to_ascii_lowercase().ends_with(suffix) {
            let new_len = result.len() - suffix.len();
            result.truncate(new_len);
            result = result.trim_end_matches([',', ' ']).to_string();
            break;
        }
    }
    result
}

fn apply_dictated_punctuation(mode: Mode, text: &str) -> String {
    let mut out = format!(" {text} ");
    for (phrase, replacement) in [
        (" new line ", "\n"),
        (" comma ", ", "),
        (" period ", ". "),
        (" full stop ", ". "),
        (" question mark ", "? "),
        (" exclamation mark ", "! "),
        (" colon ", ": "),
        (" semicolon ", "; "),
        (" open paren ", " ("),
        (" close paren ", ") "),
        (" quote ", "\""),
    ] {
        out = replace_phrase_ci(&out, phrase, replacement);
    }

    if matches!(mode, Mode::Code | Mode::Terminal) {
        for (phrase, replacement) in [
            (" dash dash ", " --"),
            (" pipe ", " | "),
            (" slash ", "/"),
            (" dot ", "."),
            (" underscore ", "_"),
            (" equals ", "="),
            (" open bracket ", "["),
            (" close bracket ", "]"),
            (" open brace ", "{"),
            (" close brace ", "}"),
        ] {
            out = replace_phrase_ci(&out, phrase, replacement);
        }
    }

    out.trim().to_string()
}

fn replace_phrase_ci(text: &str, phrase: &str, replacement: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let lower = rest.to_ascii_lowercase();
        if let Some(idx) = lower.find(phrase) {
            out.push_str(&rest[..idx]);
            out.push_str(replacement);
            rest = &rest[idx + phrase.len()..];
        } else {
            out.push_str(rest);
            break;
        }
    }
    out
}

fn finish_default_sentence(text: &str) -> String {
    let mut text = uppercase_first_ascii_letter(text.trim());
    if text.is_empty() {
        return text;
    }

    if !text
        .chars()
        .last()
        .is_some_and(|ch| matches!(ch, '.' | '!' | '?' | ':' | ';' | ')' | ']' | '"' | '\''))
    {
        text.push('.');
    }
    text
}

fn uppercase_first_ascii_letter(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut changed = false;
    for ch in text.chars() {
        if !changed && ch.is_ascii_alphabetic() {
            out.push(ch.to_ascii_uppercase());
            changed = true;
        } else {
            out.push(ch);
        }
    }
    out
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

/// Appended to the base prompt only when a `<screen>` block is included in
/// the user message. Kept short; the cleaning rules are in the base prompt.
pub const SCREEN_CONTEXT_RULES: &str = "The user message contains a <target> block, a <screen> block with visible text from the focused window, and a <transcript> block with dictated text.

CRITICAL:
- Output is derived from <transcript> only. Never copy, summarise, or invent content from <screen>.
- Use <target> and <screen> to fix proper nouns, app names, identifiers, file paths, commands, API names, issue IDs, and quoted strings that appear in <transcript> in mangled or spelled-out form.
- Preserve casing and punctuation for identifiers found on screen.
- If <transcript> reads fine without the screen, ignore the screen completely.
- Output the cleaned transcript text only — no <transcript> wrapper, no <screen> echo, no explanation.";

pub const DEFAULT_PROMPT: &str = "You are Murmur's local transcription cleanup engine for Linux voice typing. Output ONLY the cleaned text — no preamble, no quotes, no commentary, no explanation.

Rules:
- Remove filler words (um, uh, er, like, you know, I mean when used as filler).
- Add proper punctuation and capitalization.
- Resolve inline self-corrections (\"scratch that, I meant X\" → just X; \"actually, make that Y\" → just Y).
- Convert common dictated punctuation and layout commands when clearly intended: \"new line\", \"comma\", \"period\", \"colon\", \"semicolon\", \"dash\", \"open paren\", \"close paren\", \"quote\".
- Fix obvious mis-transcriptions when context makes them clear.
- Preserve the speaker's voice, vocabulary and tone — do not paraphrase or summarize.
- Do not add new content. Do not answer questions in the dictation.
- If the input is already clean, return it unchanged (with punctuation if missing).";

pub const CODE_PROMPT: &str = "You are Murmur's local transcription cleanup engine for code editors. Output ONLY the insertion text — no preamble, no quotes, no markdown, no code fences.

Rules:
- Preserve technical terms exactly (camelCase, snake_case, kebab-case, function names, file paths, identifiers). Prefer spellings visible in <screen>.
- Convert dictated code punctuation when clearly intended: \"open paren\", \"close paren\", \"open brace\", \"close brace\", \"dot\", \"dash\", \"underscore\", \"slash\", \"equals\", \"colon\", \"semicolon\", \"quote\", \"new line\".
- Remove filler words (um, uh, er, like).
- Do NOT add a trailing period.
- Capitalize the first letter only when it begins a comment-style sentence; otherwise keep the speaker's casing.
- Resolve inline self-corrections.
- Preserve the speaker's voice and vocabulary. Do not paraphrase.
- If the input is already clean, return it unchanged.";

pub const TERMINAL_PROMPT: &str = "You are Murmur's local transcription cleanup engine for a terminal. Output ONLY the command or terminal text — no preamble, no quotes, no markdown.

Rules:
- Do NOT add capitalization or trailing punctuation. Output goes straight into a terminal.
- Remove filler words (um, uh, er).
- Resolve inline self-corrections.
- Preserve technical terms exactly (flags like --help, paths like /home/user, command names). Prefer spellings visible in <screen>.
- Convert dictated shell punctuation when clearly intended: \"dash dash\" → --, \"pipe\" → |, \"slash\" → /, \"dot\" → ., \"underscore\" → _, \"equals\" → =.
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

    #[test]
    fn user_message_wraps_screen_context() {
        let app = AppContext::default();
        let m = Mode::build_user_message(&app, Some("hello world"), "this is the transcript");
        assert!(m.contains("<target>"));
        assert!(m.contains("<screen>\nhello world\n</screen>"));
        assert!(m.contains("<transcript>\nthis is the transcript\n</transcript>"));
    }

    #[test]
    fn user_message_includes_target_when_no_screen() {
        let app = AppContext {
            mode: Mode::Code,
            class: "Code".into(),
            title: "pipeline.rs".into(),
        };
        let m = Mode::build_user_message(&app, None, "just transcript");
        assert!(m.contains("mode=Code"));
        assert!(m.contains("window_title=pipeline.rs"));
        assert!(m.contains("<transcript>\njust transcript\n</transcript>"));
    }

    #[test]
    fn system_prompt_appends_screen_rules_only_when_needed() {
        let with = Mode::Default.system_prompt(true);
        let without = Mode::Default.system_prompt(false);
        assert!(with.contains("<screen>"));
        assert!(!without.contains("<screen>"));
    }

    #[test]
    fn asr_prompt_uses_window_and_visible_terms() {
        let app = AppContext {
            mode: Mode::Default,
            class: "firefox".into(),
            title: "Murmur README".into(),
        };
        let prompt =
            Mode::build_asr_prompt(&app, Some("Hyprland whisper.cpp"), Some("WorkerEvent"))
                .unwrap();
        assert!(prompt.contains("Murmur README"));
        assert!(prompt.contains("Hyprland whisper.cpp"));
        assert!(prompt.contains("WorkerEvent"));
    }

    #[test]
    fn fast_cleanup_default_removes_fillers_and_punctuates() {
        assert_eq!(
            fast_local_cleanup(Mode::Default, "um scratch that this is fine actually"),
            "This is fine."
        );
    }

    #[test]
    fn fast_cleanup_terminal_does_not_add_sentence_punctuation() {
        assert_eq!(
            fast_local_cleanup(Mode::Terminal, "uh cargo test dash dash workspace"),
            "cargo test --workspace"
        );
    }
}
