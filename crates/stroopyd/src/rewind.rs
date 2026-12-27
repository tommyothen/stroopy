//! Taking words back while you're still talking. Each press removes the last
//! word on screen, and what you say next replaces it.

use crate::{
    audio::{self, SAMPLE_RATE},
    focus::Events,
    ipc::Request,
    terminal,
};
use anyhow::{ensure, Result};
use std::collections::HashSet;
use stroopy_core::ipc::Command;
use tokio::sync::{mpsc, watch};

/// A word, and where in the recording it ends.
pub struct Word {
    pub text: String,
    pub end: usize,
}

/// What a live pass heard. It replaces everything after `from`.
pub struct Update {
    from: usize,
    words: Vec<Word>,
}

impl Update {
    pub fn new(from: usize) -> Self {
        Self {
            from,
            words: Vec::new(),
        }
    }

    /// `from` is where `samples` start in the recording.
    pub fn append(&mut self, text: &str, samples: &[f32], from: usize) {
        let words: Vec<&str> = text.split_whitespace().collect();
        let ends = ends(&words, samples);
        self.words
            .extend(words.iter().zip(ends).map(|(word, end)| Word {
                text: (*word).to_owned(),
                end: from + end,
            }));
    }
}

/// Roughly where each word ends. The speech model doesn't say, so this shares the
/// sound out by length and looks for a dip nearby. Too rough to transcribe again
/// from, so words you keep are never heard twice.
fn ends(words: &[&str], samples: &[f32]) -> Vec<usize> {
    const FRAME: usize = SAMPLE_RATE / 100;
    let levels: Vec<f32> = samples
        .chunks(FRAME)
        .map(|frame| (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt())
        .collect();
    let voiced: Vec<usize> = (0..levels.len()).filter(|&i| levels[i] > 0.006).collect();
    let size = |word: &&str| word.chars().count() + 2;
    let total: usize = words.iter().map(size).sum();
    let (mut passed, mut last) = (0, 0);
    let end = |word: &&str| {
        passed += size(word);
        last = if passed == total || voiced.is_empty() {
            samples.len() * passed / total
        } else {
            let guess = voiced[voiced.len() * passed / total];
            let cost = |i: usize| {
                let near = &levels[i.saturating_sub(1)..(i + 2).min(levels.len())];
                near.iter().sum::<f32>().min(0.08) + 0.002 * i.abs_diff(guess) as f32
            };
            let dip = (guess.saturating_sub(11)..(guess + 12).min(levels.len()))
                .min_by(|&a, &b| cost(a).total_cmp(&cost(b)));
            (dip.unwrap_or(guess) * FRAME).max(last).min(samples.len())
        };
        last
    };
    words.iter().map(end).collect()
}

/// Words you kept by rewinding to them, and the ones you took back.
#[derive(Default)]
pub struct Edit {
    pub kept: Vec<Word>,
    pub unsaid: Vec<String>,
}

impl Edit {
    pub fn is_empty(&self) -> bool {
        self.kept.is_empty() && self.unsaid.is_empty()
    }

    /// Cleanup sometimes adds a word to mend the grammar. Takes it out again if
    /// it's one you took back.
    pub fn enforce(&self, heard: &str, cleaned: &str) -> String {
        let mut unsaid: HashSet<String> = self.unsaid.iter().map(|word| plain(word)).collect();
        // A noise you took back has no letters in it.
        unsaid.remove("");
        let heard: Vec<String> = heard.split_whitespace().map(plain).collect();
        let words: Vec<&str> = cleaned.split_whitespace().collect();
        let plain: Vec<String> = words.iter().map(|word| plain(word)).collect();
        if !plain.iter().any(|word| unsaid.contains(word)) {
            return cleaned.to_owned();
        }
        // The longest run of words the two share, from each point on.
        let mut shared = vec![vec![0u32; heard.len() + 1]; plain.len() + 1];
        for i in (0..plain.len()).rev() {
            for j in (0..heard.len()).rev() {
                shared[i][j] = if plain[i] == heard[j] {
                    shared[i + 1][j + 1] + 1
                } else {
                    shared[i + 1][j].max(shared[i][j + 1])
                };
            }
        }
        let mut j = 0;
        let mut kept = Vec::new();
        for (i, word) in words.iter().enumerate() {
            while j < heard.len() && plain[i] != heard[j] && shared[i][j + 1] == shared[i][j] {
                j += 1;
            }
            let said = j < heard.len() && plain[i] == heard[j];
            j += usize::from(said);
            if said || !unsaid.contains(&plain[i]) {
                kept.push(*word);
            }
        }
        kept.join(" ")
    }
}

fn plain(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase()
}

/// The words on screen, and how to get back the ones you took off it.
#[derive(Default)]
pub struct Tape {
    words: Vec<Word>,
    /// How many of them you kept by rewinding to them.
    kept: usize,
    /// Latest last, with its sound.
    undone: Vec<(Word, Vec<f32>)>,
    unsaid: Vec<String>,
}

impl Tape {
    pub fn show(&mut self, update: Update) {
        self.forget();
        self.words.truncate(
            self.words
                .partition_point(|word| word.end <= update.from)
                .max(self.kept),
        );
        self.words.extend(update.words);
    }

    /// You've said something else, so there's no bringing those words back.
    fn forget(&mut self) {
        self.unsaid
            .extend(self.undone.drain(..).map(|(word, _)| word.text));
    }

    pub fn text(&self) -> String {
        let words: Vec<&str> = self.words.iter().map(|word| &word.text[..]).collect();
        words.join(" ")
    }

    fn end(&self) -> usize {
        self.words.last().map_or(0, |word| word.end)
    }

    /// Takes back a word or restores one, and its sound with it. Returns where to
    /// listen from, or None if there is nothing to do.
    pub fn turn(&mut self, back: bool, samples: &mut Vec<f32>) -> Option<usize> {
        if !self.undone.is_empty() && audio::has_speech(&samples[self.end()..]) {
            self.forget();
        }
        if back {
            let word = self.words.pop()?;
            samples.truncate(word.end);
            let sound = samples.split_off(self.end());
            self.undone.push((word, sound));
        } else {
            let (word, sound) = self.undone.pop()?;
            samples.truncate(self.end());
            samples.extend(sound);
            self.words.push(word);
        }
        self.kept = self.words.len();
        Some(self.end())
    }

    /// Call it when you stop talking.
    pub fn finish(mut self) -> Edit {
        self.forget();
        self.words.truncate(self.kept);
        Edit {
            kept: self.words,
            unsaid: self.unsaid,
        }
    }
}

/// The keys that rewind, and Escape to cancel. They only exist while you're talking.
pub struct Keys(watch::Sender<bool>);

impl Keys {
    /// Presses arrive as commands, in order with the rest.
    pub fn start(commands: mpsc::Sender<Request>) -> Self {
        let (on, mut wanted) = watch::channel(false);
        tokio::spawn(async move {
            // One at a time, so a quick tap can't leave them on.
            while wanted.changed().await.is_ok() {
                let on = *wanted.borrow_and_update();
                if let Err(error) = bind(on).await {
                    tracing::warn!("no rewind keys: {error:#}");
                    if on {
                        terminal::problem("Backspace can't take words back here. That needs Hyprland with its Lua config.");
                    }
                }
            }
        });
        tokio::spawn(async move {
            if let Err(error) = listen(commands).await {
                tracing::warn!("rewind keys don't work: {error:#}");
            }
        });
        Self(on)
    }

    pub fn set(&self, on: bool) {
        self.0
            .send_if_modified(|was| std::mem::replace(was, on) != on);
    }
}

async fn bind(on: bool) -> Result<()> {
    let lua = if on {
        include_str!("rewind.lua").replace("DAEMON_PID", &std::process::id().to_string())
    } else {
        "if stroopy_rewind then stroopy_rewind() end".to_owned()
    };
    let output = tokio::process::Command::new("hyprctl")
        .args(["eval", &lua])
        .output()
        .await?;
    let answer = String::from_utf8_lossy(&output.stdout);
    ensure!(answer.trim() == "ok", "{}", answer.trim());
    Ok(())
}

async fn listen(commands: mpsc::Sender<Request>) -> Result<()> {
    let mut events = Events::listen().await?;
    let prefix = format!("custom>>stroopy-{}-", std::process::id());
    loop {
        let command = match events.next().await?.strip_prefix(&prefix) {
            Some("back") => Command::Rewind,
            Some("forward") => Command::Forward,
            Some("cancel") => Command::Cancel,
            _ => continue,
        };
        let (reply, _) = mpsc::unbounded_channel();
        if commands.send(Request { command, reply }).await.is_err() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn update(text: &str, from: usize, samples: &[f32]) -> Update {
        let mut update = Update::new(from);
        update.append(text, &samples[from..], from);
        update
    }

    #[test]
    fn takes_words_back_and_restores_them_until_you_say_something_else() {
        let mut tape = Tape::default();
        let mut samples = vec![0.1; SAMPLE_RATE];
        tape.show(update("tea or", 0, &samples));
        let first = samples.clone();
        samples.extend(vec![0.2; SAMPLE_RATE]);
        tape.show(update("coffee", SAMPLE_RATE, &samples));
        // Heard, but not on screen yet when you pressed it.
        samples.extend(vec![0.3; 100]);
        assert_eq!(tape.turn(true, &mut samples), Some(SAMPLE_RATE));
        assert_eq!(samples, first);
        tape.turn(true, &mut samples);
        assert_eq!(tape.text(), "tea");
        tape.turn(false, &mut samples);
        assert_eq!((tape.text(), &samples), ("tea or".into(), &first));

        samples.extend(vec![0.4; SAMPLE_RATE]);
        assert_eq!(tape.turn(false, &mut samples), None);
        tape.show(update("cake", SAMPLE_RATE, &samples));
        assert_eq!(tape.text(), "tea or cake");
        let edit = tape.finish();
        assert_eq!((edit.kept.len(), edit.unsaid), (2, vec!["coffee".into()]));
        assert_eq!(samples[SAMPLE_RATE..], [0.4; SAMPLE_RATE]);
    }

    #[test]
    fn stops_at_the_first_word() {
        let mut tape = Tape::default();
        let mut samples = vec![0.1; SAMPLE_RATE];
        tape.show(update("tea", 0, &samples));
        assert_eq!(tape.turn(true, &mut samples), Some(0));
        assert_eq!(tape.turn(true, &mut samples), None);
        assert!(samples.is_empty() && tape.finish().kept.is_empty());
    }

    #[test]
    fn cleanup_cannot_bring_words_back() {
        let edit = Edit {
            unsaid: vec!["to".into(), "Friday.".into()],
            ..Edit::default()
        };
        let heard = "I want to, uh, send the package The station.";
        let cleaned = "I want to send the package to the station.";
        let enforced = "I want to send the package the station.";
        assert_eq!(edit.enforce(heard, cleaned), enforced);
        assert_eq!(
            edit.enforce("See you Monday", "See you Monday."),
            "See you Monday."
        );
    }
}
