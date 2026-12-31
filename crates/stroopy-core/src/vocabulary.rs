//! Fixes names and jargon the speech model mishears, such as "Quen" for Qwen.
//! Neither local model accepts a word list, so this edits their text instead.

use crate::{
    config::{data_dir, VocabularyConfig},
    shared::Shared,
};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
    sync::LazyLock,
};

/// Word lists from SCOWL. Names keep their capital letter.
pub static COMMON: LazyLock<HashSet<&str>> =
    LazyLock::new(|| include_str!("../words/common.txt").lines().collect());
pub static RARE: LazyLock<HashSet<&str>> =
    LazyLock::new(|| include_str!("../words/rare.txt").lines().collect());

/// Names programmers use, with other ways they get heard.
const TECH: &str = include_str!("../words/tech.txt");
/// Many more names, too many to guess at. They only get their spelling fixed.
const BRANDS: &str = include_str!("../words/brands.txt");

/// Most spoken words that one written word can turn into.
const MAX_WORDS: usize = 3;

/// How alike a word and a built-in name have to be.
const BUILT_IN: f32 = 0.8;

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

#[derive(Clone, Copy, PartialEq)]
enum Source {
    /// The config or your chats.
    You,
    Tech,
    Brands,
}

struct Term {
    text: String,
    key: String,
    source: Source,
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
    /// Other ways built-in names get heard, such as "11 labs".
    heard_as: HashMap<String, usize>,
    replace: HashMap<String, String>,
    leave_alone: HashSet<String>,
}

impl Vocabulary {
    /// What you added by hand here beats anything from your other computers.
    pub fn new(cfg: &VocabularyConfig, learned: Learned, shared: &Shared) -> Self {
        let shared = || cfg.sync_with.iter().filter_map(|name| shared.0.get(name));
        let added = cfg.words.iter().chain(cfg.replace.values());
        let added: HashSet<String> = added.map(|word| key(word)).collect();
        let their_ignored = shared()
            .flat_map(|theirs| &theirs.vocabulary.ignore)
            .map(|word| key(word))
            .filter(|word| !added.contains(word));
        let ignored: HashSet<String> = cfg
            .ignore
            .iter()
            .map(|word| key(word))
            .chain(their_ignored)
            .collect();
        let mut vocabulary = Self {
            // The last of two swaps for the same thing is the one that stays.
            replace: shared()
                .flat_map(|theirs| &theirs.vocabulary.replace)
                .filter(|(heard, _)| !added.contains(&key(heard)))
                .chain(&cfg.replace)
                .filter(|(_, meant)| !ignored.contains(&key(meant)))
                .map(|(k, v)| (key(k), v.clone()))
                .collect(),
            leave_alone: shared()
                .flat_map(|theirs| &theirs.leave_alone)
                .chain(&learned.leave_alone)
                .map(|word| key(word))
                .collect(),
            ..Self::default()
        };
        // Your own words come first, so their spelling wins.
        let theirs =
            shared().flat_map(|theirs| theirs.vocabulary.words.iter().chain(&theirs.words));
        let words = cfg.words.iter().chain(&learned.words).chain(theirs);
        for text in words.cloned() {
            if !ignored.contains(&key(&text)) {
                vocabulary.add(text, Source::You);
            }
        }
        let tech = TECH.lines().map(|line| (line, Source::Tech));
        let brands = BRANDS.lines().map(|line| (line, Source::Brands));
        for (line, source) in tech
            .chain(brands)
            .filter(|(line, _)| !line.starts_with('#'))
        {
            let (text, heard) = line.split_once(" = ").unwrap_or((line, ""));
            let name = key(text);
            // Said on its own, an ordinary word is probably just that word.
            let ordinary = !text.contains(' ') && is_common(&name);
            let unwanted = ignored.contains(&name) || vocabulary.leave_alone.contains(&name);
            if ordinary || unwanted {
                continue;
            }
            let Some(id) = vocabulary.add(text.to_owned(), source) else {
                continue;
            };
            for heard in heard.split(", ").filter(|heard| !heard.is_empty()) {
                vocabulary.heard_as.entry(key(heard)).or_insert(id);
            }
        }
        vocabulary
    }

    /// Knows this one swap and nothing else.
    pub fn swap(heard: &str, meant: &str) -> Self {
        Self {
            replace: HashMap::from([(key(heard), meant.to_owned())]),
            ..Self::default()
        }
    }

    /// Whether swaps lead into each other that didn't `before`. Dictation gets
    /// fixed twice, so they'd come out as something else.
    pub fn adds_chains(&self, before: &Self) -> bool {
        !self.chains().is_subset(&before.chains())
    }

    /// What was heard, what it's swapped for, and what that turns into.
    fn chains(&self) -> HashSet<(&str, &str, String)> {
        let swaps = self.replace.iter();
        swaps
            .map(|(heard, meant)| (heard.as_str(), meant.as_str(), self.fix(meant)))
            .filter(|(_, meant, end)| meant != end)
            .collect()
    }

    /// None if it's already there, whoever added it.
    fn add(&mut self, text: String, source: Source) -> Option<usize> {
        let key = key(&text);
        if key.is_empty() || self.by_key.contains_key(&key) {
            return None;
        }
        let id = self.terms.len();
        self.by_key.insert(key.clone(), id);
        self.by_sound.entry(sound(&key)).or_default().push(id);
        self.terms.push(Term { text, key, source });
        Some(id)
    }

    /// Yours, without the built-in ones.
    pub fn words(&self) -> impl Iterator<Item = &str> {
        let yours = self.terms.iter().filter(|term| term.source == Source::You);
        yours.map(|term| term.text.as_str())
    }

    pub fn fix(&self, text: &str) -> String {
        let mut fixed = String::with_capacity(text.len());
        let mut copied = 0;
        for (at, word) in self.fixes(text) {
            fixed.push_str(&text[copied..at.start]);
            fixed.push_str(word);
            copied = at.end;
        }
        fixed.push_str(&text[copied..]);
        fixed
    }

    /// What `fix` changes, and into what.
    pub fn fixes(&self, text: &str) -> Vec<(Range<usize>, &str)> {
        let words = spans(text);
        let mut fixes = Vec::new();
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
            fixes.push((words[i].0..words[i + n - 1].1, word));
            i += n;
        }
        fixes
    }

    fn lookup(&self, parts: &[&str]) -> Option<&str> {
        let heard = key(&parts.concat());
        if let Some(text) = self.replace.get(&heard) {
            return Some(text);
        }
        let ordinary = parts.iter().all(|part| is_common(part));
        if let Some(&id) = self.by_key.get(&heard) {
            let term = &self.terms[id];
            let built_in = term.source != Source::You;
            // The list says outright that "data dog" is Datadog.
            if parts.len() > 1 && self.heard_as.contains_key(&heard) {
                return Some(&term.text);
            }
            // "to do" is not a todo and "so C" is not an SoC, but "cloud flare"
            // is Cloudflare and "hypr use" is hypr-use.
            let joins = term.is_name() || (term.text.contains('-') && !ordinary);
            if parts.len() > 1 && (!joins || parts.iter().any(|part| part.len() < 2)) {
                return None;
            }
            // Nor is "red is" Redis, or a help desk HelpDesk. Tech names like GitHub
            // show where they split.
            let one_word = !term
                .text
                .chars()
                .skip(1)
                .any(|c| c == ' ' || c.is_uppercase());
            let brand = term.source == Source::Brands;
            if parts.len() > 1 && ordinary && (brand || (one_word && built_in)) {
                return None;
            }
            // Keeps the capital of a sentence that starts with "sudo", but PNPM is
            // pnpm. Your own "api" says nothing about how you'd write API.
            let shouted = built_in && parts[0].chars().skip(1).any(char::is_uppercase);
            let recased = parts.len() == 1 && !term.text.contains(char::is_uppercase) && !shouted;
            return (!recased).then_some(term.text.as_str());
        }
        if let Some(&id) = self.heard_as.get(&heard) {
            return Some(&self.terms[id].text);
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
        let close = |source: Source, needed: f32| {
            let ids = self.by_sound.get(&sound)?;
            ids.iter()
                .map(|&id| (&self.terms[id], similarity(&heard, &self.terms[id].key)))
                .filter(|(term, score)| {
                    *score >= needed
                        && term.source == source
                        && term.is_name()
                        && term.key.len() >= 4
                        && !is_plural(&heard, &term.key)
                })
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(term, _)| term.text.as_str())
        };
        close(Source::You, needed).or_else(|| {
            // "Been to" sounds like Bento, so only guess at single, longer words.
            let long = parts.len() == 1 && heard.len() >= 6;
            long.then(|| close(Source::Tech, needed.max(BUILT_IN)))?
        })
    }

    /// Already right, so it can't be a mishearing of something else.
    fn is_known(&self, word: &str) -> bool {
        let key = key(word);
        self.by_key.contains_key(&key) || self.leave_alone.contains(&key) || is_name(word)
    }
}

/// Whether a swap from this could ever happen. It can't if it's too long, or has
/// symbols in it that words get split at.
pub fn can_swap(heard: &str) -> bool {
    !key(heard).is_empty() && Vocabulary::swap(heard, "").fix(heard).is_empty()
}

/// Nothing but ordinary words or names, so a swap from this would change things
/// you really meant to say.
pub fn is_ordinary(text: &str) -> bool {
    let mut words = text.split(|c: char| !c.is_alphanumeric());
    words.all(|word| {
        let mut letters = word.chars();
        let first = letters.next().into_iter().flat_map(char::to_uppercase);
        is_common(word) || is_common(&first.chain(letters).collect::<String>())
    })
}

pub fn is_common(word: &str) -> bool {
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
pub fn key(text: &str) -> String {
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
    use crate::shared::tests::shared;

    fn fix(text: &str) -> String {
        let cfg = VocabularyConfig {
            replace: HashMap::from([("Stroopie".into(), "Stroopy".into())]),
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
        Vocabulary::new(&cfg, learned, &Shared::default()).fix(text)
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
        assert_eq!(fix("I started Stroopie."), "I started Stroopy.");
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

    fn built_in(cfg: &VocabularyConfig, yours: &[&str], text: &str) -> String {
        let learned = Learned {
            words: yours.iter().map(|word| word.to_string()).collect(),
            ..Learned::default()
        };
        Vocabulary::new(cfg, learned, &Shared::default()).fix(text)
    }

    #[test]
    fn knows_tech_names_before_you_teach_it() {
        for (heard, written) in [
            ("ask the 11 labs one", "ask the ElevenLabs one"),
            ("Eleven at Labs", "ElevenLabs"),
            ("data dog and Llama CPP", "Datadog and llama.cpp"),
            ("PNPM on github", "pnpm on GitHub"),
        ] {
            assert_eq!(built_in(&VocabularyConfig::default(), &[], heard), written);
        }
    }

    #[test]
    fn built_in_names_leave_ordinary_speech_alone() {
        for text in [
            "I've been to the help desk, and the light is red is it?",
            "You could've at least sent a message to my cursor.",
            "Go and get the rust off that, then we can react.",
            "She wore a red hat by the lily pond.",
            "Put the tea caddy back on the shelf.",
            "Apple crumble and custard for pudding.",
        ] {
            assert_eq!(built_in(&VocabularyConfig::default(), &[], text), text);
        }
    }

    #[test]
    fn knows_the_words_from_your_other_computers() {
        let theirs = Learned {
            words: vec!["Cachybara".into(), "github".into()],
            leave_alone: vec!["terraform".into()],
        };
        let shared = shared(
            "laptop",
            &theirs,
            "[vocabulary]\nwords = [\"OpenWRT\"]\nignore = [\"MAC\", \"Hestia\"]\n\
             [vocabulary.replace]\n\"cashy tommy\" = \"CachyTommy\"\nmirma = \"Mirma\"\nHestia = \"Hester\"\n",
        );
        let mut cfg = VocabularyConfig {
            words: vec!["Hestia".into()],
            replace: HashMap::from([("Mirma".into(), "Murmur".into())]),
            sync_with: vec!["laptop".into()],
            ..VocabularyConfig::default()
        };
        let mine = || Learned {
            words: vec!["OpenWrt".into(), "MAC".into()],
            ..Learned::default()
        };
        let heard = "cashy tommy, mirma, open wrt, hestia, cachybarra, mac, terraform";
        assert_eq!(
            Vocabulary::new(&cfg, mine(), &shared).fix(heard),
            "CachyTommy, Murmur, OpenWrt, Hestia, Cachybara, mac, terraform"
        );
        // Taken off the list, though its last answer is still saved.
        cfg.sync_with.clear();
        let alone = Vocabulary::new(&cfg, mine(), &shared).fix("cashy tommy, cachybarra");
        assert_eq!(alone, "cashy tommy, cachybarra");
    }

    #[test]
    fn a_word_that_is_off_is_not_swapped_in() {
        let mut cfg = VocabularyConfig {
            replace: HashMap::from([("Kashi Barrow".into(), "Cachybara".into())]),
            ..VocabularyConfig::default()
        };
        assert_eq!(built_in(&cfg, &[], "a kashi barrow."), "a Cachybara.");
        cfg.ignore = vec!["Cachybara".into()];
        assert_eq!(built_in(&cfg, &[], "a kashi barrow."), "a kashi barrow.");
    }

    #[test]
    fn notices_swaps_that_lead_into_each_other() {
        let theirs = "[vocabulary.replace]\nMirma = \"Mirna\"\n";
        let shared = shared("laptop", &Learned::default(), theirs);
        let known = |swaps: &[(&str, &str)], sync_with: &[&str]| {
            let swaps = swaps.iter().map(|(a, b)| (a.to_string(), b.to_string()));
            let cfg = VocabularyConfig {
                replace: swaps.collect(),
                sync_with: sync_with.iter().map(|name| name.to_string()).collect(),
                ..VocabularyConfig::default()
            };
            Vocabulary::new(&cfg, Learned::default(), &shared)
        };
        let (none, laptop) = (known(&[], &[]), known(&[], &["laptop"]));
        let chain = known(&[("Mirma", "Mirna"), ("Mirna", "Murmur")], &[]);
        assert!(chain.adds_chains(&none));
        assert!(!known(&[("Mirma", "Murmur"), ("Mumur", "Murmur")], &[]).adds_chains(&none));
        assert!(known(&[("Mirna", "Murmur")], &["laptop"]).adds_chains(&laptop));
        assert!(!known(&[("Mumur", "Mirma")], &["laptop"]).adds_chains(&laptop));

        // One that was there already is no reason to refuse something else, but
        // swapping it for another one is.
        let tibo = ("Tebow", "Tibo");
        let before = known(&[("Mirma", "Mirna"), ("Mirna", "Murmur"), tibo], &[]);
        assert!(!before.adds_chains(&chain));
        let after = known(&[("Mirma", "Tebow"), ("Mirna", "Murmur"), tibo], &[]);
        assert!(after.adds_chains(&before));
    }

    #[test]
    fn knows_which_swaps_are_no_good() {
        for heard in ["Kashi Barrow", "cachy-bara", "K8s", "one two three"] {
            assert!(can_swap(heard), "{heard}");
        }
        for heard in ["one two three four", "Cachy's", "cachy.bara", ""] {
            assert!(!can_swap(heard), "{heard}");
        }
        for (heard, ordinary) in [("Cash back", true), ("john", true), ("cashy", false)] {
            assert_eq!(is_ordinary(heard), ordinary, "{heard}");
        }
    }

    #[test]
    fn your_words_beat_the_built_in_ones() {
        let cfg = VocabularyConfig {
            ignore: vec!["Terraform".into()],
            ..VocabularyConfig::default()
        };
        assert_eq!(
            built_in(&cfg, &["Github"], "github can terraform"),
            "Github can terraform"
        );
    }
}
