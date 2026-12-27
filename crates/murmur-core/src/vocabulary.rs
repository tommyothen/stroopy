//! Fixes names and jargon the speech model mishears, such as "Quen" for Qwen.
//! Neither local model accepts a word list, so this edits their text instead.

use crate::config::{data_dir, VocabularyConfig};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::LazyLock,
};

/// Word lists from SCOWL. Names keep their capital letter.
static COMMON: LazyLock<HashSet<&str>> =
    LazyLock::new(|| include_str!("../words/common.txt").lines().collect());
static RARE: LazyLock<HashSet<&str>> =
    LazyLock::new(|| include_str!("../words/rare.txt").lines().collect());

/// Most spoken words that one written word can turn into.
const MAX_WORDS: usize = 3;

/// What `learn` found in your chats.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Learned {
    /// Written the way they should be pasted.
    pub words: Vec<String>,
    /// Other unusual words you type, which must not be "corrected".
    pub leave_alone: Vec<String>,
}

impl Learned {
    pub fn path() -> PathBuf {
        data_dir().join("vocabulary.toml")
    }

    pub fn load() -> Result<Self> {
        match std::fs::read_to_string(Self::path()) {
            Ok(raw) => Ok(toml::from_str(&raw)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }
}

struct Term {
    text: String,
    key: String,
}

impl Term {
    /// Like OpenWrt or Cloudflare, unlike todo or README.
    fn is_name(&self) -> bool {
        self.text.contains(char::is_uppercase) && self.text.contains(char::is_lowercase)
    }
}

#[derive(Default)]
pub struct Vocabulary {
    terms: Vec<Term>,
    by_key: HashMap<String, usize>,
    by_sound: HashMap<String, Vec<usize>>,
    replace: HashMap<String, String>,
    leave_alone: HashSet<String>,
}

impl Vocabulary {
    pub fn new(cfg: &VocabularyConfig, learned: Learned) -> Self {
        let ignored: HashSet<String> = cfg.ignore.iter().map(|word| key(word)).collect();
        let mut vocabulary = Self {
            replace: cfg
                .replace
                .iter()
                .map(|(k, v)| (key(k), v.clone()))
                .collect(),
            leave_alone: learned.leave_alone.iter().map(|word| key(word)).collect(),
            ..Self::default()
        };
        // Your own words come first, so their spelling wins.
        for text in cfg.words.iter().cloned().chain(learned.words) {
            let key = key(&text);
            if key.is_empty() || ignored.contains(&key) || vocabulary.by_key.contains_key(&key) {
                continue;
            }
            let id = vocabulary.terms.len();
            vocabulary.by_key.insert(key.clone(), id);
            vocabulary.by_sound.entry(sound(&key)).or_default().push(id);
            vocabulary.terms.push(Term { text, key });
        }
        vocabulary
    }

    pub fn words(&self) -> impl Iterator<Item = &str> {
        self.terms.iter().map(|term| term.text.as_str())
    }

    pub fn fix(&self, text: &str) -> String {
        let words = spans(text);
        let mut fixed = String::with_capacity(text.len());
        let mut copied = 0;
        let mut i = 0;
        while i < words.len() {
            // Longest first, so "Claude Code" wins over "Claude".
            let longest = (1..=MAX_WORDS.min(words.len() - i)).rev().find_map(|n| {
                let run = &words[i..i + n];
                let joined = run
                    .windows(2)
                    .all(|pair| matches!(&text[pair[0].1..pair[1].0], " " | "-"));
                let parts: Vec<&str> = run.iter().map(|&(a, b)| &text[a..b]).collect();
                joined
                    .then(|| self.lookup(&parts))
                    .flatten()
                    .map(|word| (n, word))
            });
            let Some((n, word)) = longest else {
                i += 1;
                continue;
            };
            fixed.push_str(&text[copied..words[i].0]);
            fixed.push_str(word);
            copied = words[i + n - 1].1;
            i += n;
        }
        fixed.push_str(&text[copied..]);
        fixed
    }

    fn lookup(&self, parts: &[&str]) -> Option<&str> {
        let heard = key(&parts.concat());
        if let Some(text) = self.replace.get(&heard) {
            return Some(text);
        }
        let ordinary = parts.iter().all(|part| is_common(part));
        if let Some(&id) = self.by_key.get(&heard) {
            let term = &self.terms[id];
            // "to do" is not a todo and "so C" is not an SoC, but "cloud flare"
            // is Cloudflare and "hypr use" is hypr-use.
            let joins = term.is_name() || (term.text.contains('-') && !ordinary);
            if parts.len() > 1 && (!joins || parts.iter().any(|part| part.len() < 2)) {
                return None;
            }
            // Keeps the capital of a sentence that starts with "sudo".
            let recased = parts.len() == 1 && !term.text.contains(char::is_uppercase);
            return (!recased).then_some(term.text.as_str());
        }
        if parts.iter().any(|part| self.is_known(part)) || (parts.len() == 1 && ordinary) {
            return None;
        }

        let sound = sound(&heard);
        let needed = match parts {
            [_] if sound.len() < 2 => return None,
            [word] if RARE.contains(word.to_lowercase().as_str()) => 0.8,
            [_] if heard.len() < 5 => 0.75,
            [_] => 0.6,
            _ if sound.len() < 3 || heard.len() < 6 => return None,
            _ => 0.8,
        };
        self.by_sound
            .get(&sound)?
            .iter()
            .map(|&id| (&self.terms[id], similarity(&heard, &self.terms[id].key)))
            .filter(|(term, score)| {
                *score >= needed
                    && term.is_name()
                    && term.key.len() >= 4
                    && !is_plural(&heard, &term.key)
            })
            .max_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(term, _)| term.text.as_str())
    }

    /// Already right, so it can't be a mishearing of something else.
    fn is_known(&self, word: &str) -> bool {
        let key = key(word);
        self.by_key.contains_key(&key) || self.leave_alone.contains(&key) || is_name(word)
    }
}

pub(crate) fn is_common(word: &str) -> bool {
    // One letter is never a name.
    word.len() < 2 || COMMON.contains(word) || COMMON.contains(word.to_lowercase().as_str())
}

/// A name the dictionary knows, such as Theo.
pub(crate) fn is_name(word: &str) -> bool {
    let mut letters = word.chars();
    let Some(first) = letters.next() else {
        return false;
    };
    let name = first.to_uppercase().collect::<String>() + &letters.as_str().to_lowercase();
    COMMON.contains(name.as_str()) || RARE.contains(name.as_str())
}

fn is_plural(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    matches!(long.strip_prefix(short), Some("s" | "es"))
}

/// Letters and digits only, in lower case.
pub(crate) fn key(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Byte ranges of the words in `text`, leaving out paths and addresses.
pub(crate) fn spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut at = 0;
    for chunk in text.split_inclusive(char::is_whitespace) {
        let from = at;
        at += chunk.len();
        let inside = chunk
            .trim_end()
            .trim_end_matches(|c: char| !c.is_alphanumeric());
        if inside.contains(['/', '\\', '_', '@', '.']) {
            continue;
        }
        let mut start = None;
        for (i, c) in chunk.char_indices().chain([(chunk.len(), ' ')]) {
            match (c.is_alphanumeric(), start) {
                (true, None) => start = Some(from + i),
                (false, Some(begin)) => {
                    spans.push((begin, from + i));
                    start = None;
                }
                _ => {}
            }
        }
    }
    spans
}

/// Roughly how a word sounds: its consonants, with similar ones merged. Words
/// that share this are easily confused.
fn sound(key: &str) -> String {
    let letters: Vec<char> = key.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < letters.len() {
        let next = letters.get(i + 1).copied().unwrap_or(' ');
        let (code, used) = match (letters[i], next) {
            ('p', 'h') => ("f", 2),
            ('s', 'h') => ("x", 2),
            ('c', 'h') => ("c", 2),
            ('c', 'k') => ("k", 2),
            ('g', 'h') => ("", 2),
            ('c', 'e' | 'i' | 'y') => ("s", 1),
            ('c' | 'q' | 'k', _) => ("k", 1),
            ('g', 'e' | 'i') | ('j', _) => ("j", 1),
            ('x', _) => ("ks", 1),
            ('z' | 's', _) => ("s", 1),
            ('d' | 't', _) => ("t", 1),
            ('v' | 'f', _) => ("f", 1),
            ('a' | 'e' | 'i' | 'o' | 'u' | 'y', _) if i == 0 => ("a", 1),
            ('w', _) if i == 0 => ("w", 1),
            ('a' | 'e' | 'i' | 'o' | 'u' | 'y' | 'h' | 'w', _) => ("", 1),
            (other, _) => {
                if !out.ends_with(other) {
                    out.push(other);
                }
                ("", 1)
            }
        };
        if !out.ends_with(code) || code.is_empty() {
            out.push_str(code);
        }
        i += used;
    }
    out
}

/// 1 for the same spelling, 0 for nothing in common.
fn similarity(a: &str, b: &str) -> f32 {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    let mut longest = b.len();
    for (i, x) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let swap = diagonal + usize::from(x != *y);
            diagonal = row[j + 1];
            row[j + 1] = swap.min(row[j] + 1).min(diagonal + 1);
        }
        longest = longest.max(i + 1);
    }
    1.0 - row[b.len()] as f32 / longest.max(1) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fix(text: &str) -> String {
        let cfg = VocabularyConfig {
            replace: HashMap::from([("Mirma".into(), "Murmur".into())]),
            ..VocabularyConfig::default()
        };
        let words = [
            "Codex",
            "Qwen",
            "OpenWrt",
            "Superwhisper",
            "Claude",
            "Claude Code",
            "Cloudflare",
            "todo",
            "README",
            "t3code",
            "workspace",
            "auth",
            "SoC",
            "hypr-use",
            "Tailscale",
        ];
        let learned = Learned {
            words: words.map(String::from).to_vec(),
            leave_alone: vec!["kwen".into()],
        };
        Vocabulary::new(&cfg, learned).fix(text)
    }

    #[test]
    fn fixes_what_the_speech_model_really_heard() {
        assert_eq!(
            fix("cleanup into codecs or anything"),
            "cleanup into Codex or anything"
        );
        assert_eq!(fix("use Quen, or Gemma."), "use Qwen, or Gemma.");
        assert_eq!(
            fix("testing Super Whisperer now"),
            "testing Superwhisper now"
        );
        assert_eq!(fix("I started Mirma."), "I started Murmur.");
        assert_eq!(
            fix("open wrt's cloud code, tail scale"),
            "OpenWrt's Claude Code, Tailscale"
        );
    }

    #[test]
    fn leaves_ordinary_words_alone() {
        for text in [
            "The cloud is where I keep my code.",
            "Things to do: read me the list.",
            "T3 Code has workspaces, OAuth and Wi-Fi, so C is fine.",
            "Codexes are in /home/openwrt/claude.rs",
            "Kwen asked Theo about the quad.",
            "a - b, naïve café 👍",
            "",
        ] {
            assert_eq!(fix(text), text);
        }
    }
}
