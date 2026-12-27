//! Finds the names and jargon you use in your own coding agent chats.
//!
//! It only reads files on this machine, and keeps words, never sentences.

use crate::vocabulary::{is_common, is_name, key, spans, Learned};
use anyhow::Result;
use memchr::memmem;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

/// You must have typed a word in this many chats, so one-off pastes don't count.
const YOUR_CHATS: usize = 3;
/// The agent must have written it in this many, which leaves out typos and slang.
const AGENT_CHATS: usize = 2;
/// Longer messages are pasted documents and agent briefs.
const TYPED_CHARS: usize = 3000;
/// The same opening in this many chats is a template.
const TEMPLATE_CHATS: usize = 4;

/// Contractions typed without their apostrophe.
const CONTRACTIONS: [&str; 12] = [
    "dont", "cant", "wont", "didnt", "doesnt", "isnt", "wasnt", "ive", "youre", "thats", "whats",
    "theres",
];

/// Where Claude Code and Codex keep their chats. T3 Code's are in the same places.
pub fn chat_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    vec![home.join(".claude/projects"), home.join(".codex/sessions")]
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Author {
    You,
    Agent,
}

#[derive(Default)]
struct Spelling {
    forms: HashMap<String, u32>,
    chats: usize,
    last_chat: usize,
}

impl Spelling {
    fn add(&mut self, form: &str, chat: usize) {
        *self.forms.entry(form.to_owned()).or_default() += 1;
        if self.chats == 0 || self.last_chat != chat {
            self.chats += 1;
            self.last_chat = chat;
        }
    }

    /// The most used form. Ties go to the first in the alphabet, so runs agree.
    fn usual(&self) -> &str {
        self.forms
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
            .map_or("", |(form, _)| form)
    }
}

/// Reads every chat under `dirs`. Slow: run it in the background.
pub fn learn(dirs: &[PathBuf]) -> Learned {
    let mut files = Vec::new();
    for dir in dirs {
        chats_in(dir, &mut files);
    }
    files.sort();

    let mut typed: Vec<(usize, String)> = Vec::new();
    let mut agent: HashMap<String, Spelling> = HashMap::new();
    for (chat, path) in files.iter().enumerate() {
        // A chat can be deleted or half-written while this runs.
        let Ok(file) = File::open(path) else { continue };
        for line in BufReader::with_capacity(1 << 20, file).split(b'\n') {
            let Ok(line) = line else { break };
            let Some((author, texts)) = message(&line) else {
                continue;
            };
            for text in texts {
                match author {
                    Author::You if is_typed(&text) => typed.push((chat, text)),
                    Author::You => {}
                    Author::Agent => candidates(&text, |form| {
                        agent.entry(key(form)).or_default().add(form, chat);
                    }),
                }
            }
        }
    }

    let mut openings: HashMap<String, HashSet<usize>> = HashMap::new();
    for (chat, text) in &typed {
        openings.entry(opening(text)).or_default().insert(*chat);
    }
    let mut yours: HashMap<String, Spelling> = HashMap::new();
    for (chat, text) in &typed {
        if openings[&opening(text)].len() < TEMPLATE_CHATS {
            candidates(text, |form| {
                yours.entry(key(form)).or_default().add(form, *chat)
            });
        }
    }
    yours.retain(|_, spelling| spelling.chats >= YOUR_CHATS);

    let mut ranked: Vec<(String, Spelling)> = yours.into_iter().collect();
    ranked.sort_by(|a, b| b.1.chats.cmp(&a.1.chats).then(a.0.cmp(&b.0)));
    let mut learned = Learned::default();
    for (key, spelling) in ranked {
        // You may well type "tailscale", but agents write "Tailscale".
        let written = agent.get(&key).filter(|word| word.chats >= AGENT_CHATS);
        let written = written.map(Spelling::usual);
        let phrase = written.unwrap_or(spelling.usual()).contains(' ');
        match written {
            // A pair has to be a name in its own right, like Claude Code.
            Some(word) if phrase => {
                if spelling.chats >= YOUR_CHATS * 2 && word.split(' ').all(starts_upper) {
                    learned.words.push(word.to_owned());
                }
            }
            // The dictionary already spells these: "Mac" is not a MAC address.
            Some(word) if is_name(word) && word[1..].contains(char::is_uppercase) => {}
            Some(word) if is_name(word) && !starts_upper(word) => {}
            Some(word) => learned.words.push(word.to_owned()),
            None if phrase => {}
            None => learned.leave_alone.push(spelling.usual().to_owned()),
        }
    }
    learned
}

/// Only you can read the file, as it says what you work on.
pub fn save(learned: &Learned) -> Result<()> {
    let path = Learned::path();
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
        .write_all(toml::to_string_pretty(learned)?.as_bytes())?;
    fs::rename(temporary, path)?;
    Ok(())
}

fn chats_in(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => chats_in(&path, files),
            Ok(kind) if kind.is_file() && path.extension().is_some_and(|ext| ext == "jsonl") => {
                files.push(path);
            }
            _ => {}
        }
    }
}

/// The author and text of one line of a Claude Code or Codex chat.
fn message(line: &[u8]) -> Option<(Author, Vec<String>)> {
    // Most lines are tool output, so look before parsing.
    let has = |needle: &str| memmem::find(line, needle.as_bytes()).is_some();
    if !(has("\"role\":\"user\"") || has("\"role\":\"assistant\"")) || has("\"tool_result\"") {
        return None;
    }
    let line: Value = serde_json::from_slice(line).ok()?;
    let is = |field: &str| line[field].as_bool() == Some(true);
    if is("isMeta") || is("isSidechain") || is("isCompactSummary") {
        return None;
    }
    let message = match line["type"].as_str()? {
        "user"
            if line["origin"]["kind"]
                .as_str()
                .is_some_and(|kind| kind != "human") =>
        {
            return None
        }
        "user" | "assistant" => &line["message"],
        "response_item" if line["payload"]["type"] == "message" => &line["payload"],
        _ => return None,
    };
    let author = match message["role"].as_str()? {
        "user" => Author::You,
        "assistant" => Author::Agent,
        _ => return None,
    };
    let texts = match &message["content"] {
        Value::String(text) => vec![text.clone()],
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| Some(part["text"].as_str()?.to_owned()))
            .collect(),
        _ => return None,
    };
    Some((author, texts))
}

/// Harnesses also send text as you. Theirs is long or opens with a tag or heading.
fn is_typed(text: &str) -> bool {
    text.len() < TYPED_CHARS && !text.trim_start().starts_with(['<', '#', '['])
}

fn opening(text: &str) -> String {
    text.trim_start().chars().take(40).collect()
}

fn starts_upper(word: &str) -> bool {
    word.starts_with(char::is_uppercase)
}

/// Calls `found` with every unusual word, and with pairs like "Claude Code"
/// where one word alone would be too ordinary to fix.
fn candidates(text: &str, mut found: impl FnMut(&str)) {
    let mut in_code = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            continue;
        }
        // Every other piece is `inline code`.
        for prose in line.split('`').step_by(2) {
            let mut previous: Option<&str> = None;
            for chunk in prose.split(' ') {
                let word = chunk.trim_matches(|c: char| !c.is_alphanumeric());
                let word = word
                    .strip_suffix("'s")
                    .or(word.strip_suffix("’s"))
                    .unwrap_or(word);
                let name = is_word(word) && (!is_common(word) || is_name(word));
                if name {
                    found(word);
                }
                if let Some(before) = previous {
                    if is_word(word) && name != is_unusual(before) {
                        found(&format!("{before} {word}"));
                    }
                }
                // Punctuation after a word ends the pair.
                previous = (is_word(word) && chunk.ends_with(word)).then_some(word);
            }
        }
    }
}

fn is_unusual(word: &str) -> bool {
    !is_common(word) || is_name(word)
}

/// False for paths, file names, keys and compounds of ordinary words.
fn is_word(word: &str) -> bool {
    let plain = word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let letters = word.chars().filter(char::is_ascii_alphabetic).count();
    let compound = word.contains('-')
        && spans(word)
            .iter()
            .all(|&(a, b)| b - a < 3 || is_common(&word[a..b]));
    let contraction = CONTRACTIONS.contains(&word.to_lowercase().as_str());
    plain && !compound && !contraction && (3..=20).contains(&word.len()) && letters >= 3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learns_your_words_with_the_agents_spelling() {
        let dir = std::env::temp_dir().join(format!("stroopy-learn-{}", std::process::id()));
        fs::create_dir_all(dir.join("project")).unwrap();
        for chat in 0..6 {
            let lines = [
                // Claude Code's format, then Codex's.
                format!(r#"{{"type":"user","message":{{"role":"user","content":"{chat} put tailscale on claude code pls, defo the best"}}}}"#),
                r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"Tailscale is on. Claude Code uses `hiddenname`."}]}}"#.into(),
                r#"{"type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"Act as the Zyxbot reviewer for this whole task"}]}}"#.into(),
                r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Zyxbot reviewed it."}]}}"#.into(),
                r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"secretword"}]}}"#.into(),
            ];
            fs::write(dir.join(format!("project/{chat}.jsonl")), lines.join("\n")).unwrap();
        }
        let learned = learn(std::slice::from_ref(&dir));
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(learned.words, ["Claude", "Claude Code", "Tailscale"]);
        // Slang is remembered so it's never "corrected". Templates are not yours.
        assert_eq!(learned.leave_alone, ["defo", "pls"]);
    }
}
