//! Finds sounds you make with your mouth, so "it goes kablow" said as a noise
//! becomes a sound clip or `[kablow]` instead of whatever the speech model made
//! of it.
//!
//! `stroopy-bonk` does the listening in its own process.

use crate::{
    audio,
    rewind::Word,
    terminal,
    transcriber::{Said, Transcriber},
};
use anyhow::{Context, Result};
use std::{
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use stroopy_core::{
    config::{SoundText, SoundsConfig},
    vocabulary::is_common,
    COMMAND,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
};

/// Cleanup deletes `[kablow]`, but keeps this. It is swapped back afterwards.
const STAND_IN: &str = "Kablow";
/// Shows where a sound will go while you're still talking.
const PLACEHOLDER: &str = "[\u{2026}]";
/// Ordinary words that are also noises, so hearing one isn't a wrong guess.
const NOISES: [&str; 24] = [
    "bam", "bang", "beep", "bing", "bong", "bonk", "boo", "boom", "buzz", "clang", "clap", "click",
    "crash", "crunch", "ding", "hiss", "honk", "ping", "pop", "pow", "splash", "thud", "whoosh",
    "zap",
];
const RATE: f32 = 16_000.0;
const TIMEOUT: Duration = Duration::from_secs(20);

pub struct Sounds {
    cfg: Mutex<SoundsConfig>,
    helper: tokio::sync::Mutex<Option<Helper>>,
}

struct Helper {
    _child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
}

/// What was said, with the sounds taken out of it.
#[derive(Default)]
pub struct Heard {
    /// Has a stand-in where each tag goes.
    text: String,
    sounds: Vec<Sound>,
    /// Apps that get the sounds themselves. Empty if you only want tags.
    clip_apps: Vec<String>,
    /// Part of it sounded like speech but came back empty.
    pub missed: bool,
}

pub struct Sound {
    /// Such as "kablow", or "sound" if it isn't clear how to spell it.
    pub name: String,
    pub samples: Vec<f32>,
    /// Where it was, from start to end.
    at: (usize, usize),
}

impl Sound {
    pub fn tag(&self) -> String {
        format!("[{}]", self.name)
    }

    #[cfg(test)]
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            samples: Vec::new(),
            at: (0, 0),
        }
    }
}

/// Finished text, cut where the sounds go.
pub enum Piece<'a> {
    Text(&'a str),
    Sound(&'a Sound),
}

impl Heard {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.sounds.is_empty()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Takes a better spelling, unless it lost a sound.
    pub fn respell(&mut self, text: String) {
        if text.matches(STAND_IN).count() == self.sounds.len() {
            self.text = text;
        }
    }

    /// Puts the tags into the cleaned text, or None if cleanup lost one.
    pub fn tag(&self, cleaned: &str) -> Option<String> {
        let pieces = self.pieces(cleaned)?;
        Some(
            pieces
                .iter()
                .map(|piece| match piece {
                    Piece::Text(text) => (*text).to_owned(),
                    Piece::Sound(sound) => sound.tag(),
                })
                .collect(),
        )
    }

    /// The same text with the sounds themselves, or None if cleanup lost one.
    pub fn pieces<'a>(&'a self, cleaned: &'a str) -> Option<Vec<Piece<'a>>> {
        if self.sounds.is_empty() {
            return Some(vec![Piece::Text(cleaned)]);
        }
        let parts: Vec<&str> = cleaned.split(STAND_IN).collect();
        if parts.len() != self.sounds.len() + 1 {
            return None;
        }
        let mut pieces = vec![Piece::Text(parts[0])];
        for (sound, part) in self.sounds.iter().zip(&parts[1..]) {
            pieces.push(Piece::Sound(sound));
            pieces.push(Piece::Text(part));
        }
        Some(pieces)
    }

    /// Whether an app with this window class gets the sounds themselves.
    pub fn attaches_in(&self, class: &str) -> bool {
        let class = class.to_ascii_lowercase();
        let mut apps = self.clip_apps.iter();
        !self.sounds.is_empty() && apps.any(|app| class.contains(&app.to_ascii_lowercase()))
    }

    /// The text before cleanup.
    pub fn raw(&self) -> String {
        self.tag(&self.text).unwrap_or_else(|| self.text.clone())
    }
}

impl Sounds {
    pub fn new(cfg: SoundsConfig) -> Self {
        Self {
            cfg: Mutex::new(cfg),
            helper: tokio::sync::Mutex::new(None),
        }
    }

    pub async fn set(&self, cfg: SoundsConfig) {
        *self.cfg.lock().unwrap() = cfg;
        *self.helper.lock().await = None;
        self.warm_up().await;
    }

    /// Loads the model now, so the first dictation doesn't wait for it.
    pub async fn warm_up(&self) {
        if let Err(error) = self.load().await {
            tracing::warn!("can't spot sounds: {error:#}");
            terminal::problem(&format!("Sounds like \"kablow\" won't be picked up, as their model isn't set up. Everything else works. `{COMMAND} settings` can turn them off."));
        }
    }

    /// Does nothing if you don't want sounds, or it's already loaded.
    pub async fn load(&self) -> Result<()> {
        let cfg = self.cfg.lock().unwrap().clone();
        if cfg.spot {
            self.ready(&cfg, &mut *self.helper.lock().await).await?;
        }
        Ok(())
    }

    /// Live spotting can carry on for a moment after you stop.
    pub fn in_use(&self) -> bool {
        self.helper.try_lock().is_err()
    }

    /// Frees the model's memory. The next dictation loads it again.
    pub async fn unload(&self) {
        *self.helper.lock().await = None;
    }

    pub async fn transcribe(&self, transcriber: &Transcriber, samples: &[f32]) -> Result<Heard> {
        let cfg = self.cfg.lock().unwrap().clone();
        let spans = self.spot(&cfg, samples).await;
        if spans.is_empty() {
            let Said { text, missed } = transcriber.transcribe(samples).await?;
            return Ok(Heard {
                text,
                missed,
                sounds: Vec::new(),
                clip_apps: Vec::new(),
            });
        }
        // The speech either side is read without the sound, so it can't come out
        // as a made-up word.
        let mut words = Vec::new();
        let mut missed = false;
        let mut sounds = Vec::new();
        let mut from = 0;
        for (start, end) in spans {
            words.extend(said(transcriber, &samples[from..start], &mut missed).await?);
            if cfg.write != SoundText::Nothing {
                let at = (start, end);
                let samples = samples[start..end].to_vec();
                words.push(STAND_IN.to_owned());
                sounds.push(Sound {
                    name: name(&transcriber.transcribe(&samples).await?.text),
                    samples,
                    at,
                });
            }
            from = end;
        }
        words.extend(said(transcriber, &samples[from..], &mut missed).await?);
        Ok(Heard {
            text: words.join(" "),
            sounds,
            missed,
            clip_apps: match cfg.write {
                SoundText::Clip => cfg.clip_apps,
                SoundText::Tag | SoundText::Nothing => Vec::new(),
            },
        })
    }

    /// Leaves the words you kept as they are, and transcribes what came after.
    pub async fn transcribe_after(
        &self,
        transcriber: &Transcriber,
        kept: &[Word],
        samples: &[f32],
    ) -> Result<Heard> {
        let Some(end) = kept.last().map(|word| word.end) else {
            return self.transcribe(transcriber, samples).await;
        };
        let (before, after) = samples.split_at(end.min(samples.len()));
        let mut heard = if audio::has_speech(after) {
            self.transcribe(transcriber, after).await?
        } else {
            Heard::default()
        };
        // The live words have what the speech model made of any sounds, so look for
        // those now.
        let cfg = self.cfg.lock().unwrap().clone();
        let first = if self.spot(&cfg, before).await.is_empty() {
            Heard::default()
        } else {
            self.transcribe(transcriber, before).await?
        };
        let spans: Vec<_> = first.sounds.iter().map(|sound| sound.at).collect();
        let mut words = swap_in(kept, &spans);
        words.push(&heard.text);
        heard.text = words.join(" ").trim().to_owned();
        heard.sounds.splice(..0, first.sounds);
        if heard.clip_apps.is_empty() {
            heard.clip_apps = first.clip_apps;
        }
        Ok(heard)
    }

    /// Where the sounds are in what you've said lately.
    pub async fn spot_live(self: &Arc<Self>, samples: Vec<f32>) -> Vec<(usize, usize)> {
        // Your words shouldn't wait for this model to load. The final transcript
        // does, so no sound is missed.
        if !matches!(self.helper.try_lock().as_deref(), Ok(Some(_))) {
            return Vec::new();
        }
        let cfg = self.cfg.lock().unwrap().clone();
        let sounds = Arc::clone(self);
        // Live words can stop at any moment. On its own, this still gets to finish
        // and hand the helper back for the final transcript.
        let spot = tokio::spawn(async move { sounds.spot(&cfg, &samples).await });
        spot.await.unwrap_or_default()
    }

    pub fn placeholder(&self) -> &'static str {
        match self.cfg.lock().unwrap().write {
            SoundText::Clip | SoundText::Tag => PLACEHOLDER,
            SoundText::Nothing => "",
        }
    }

    async fn spot(&self, cfg: &SoundsConfig, samples: &[f32]) -> Vec<(usize, usize)> {
        if !cfg.spot {
            return Vec::new();
        }
        // Dictation matters more than sounds.
        self.find(cfg, samples).await.unwrap_or_else(|error| {
            tracing::warn!("can't spot sounds: {error:#}");
            Vec::new()
        })
    }

    /// Where the sounds are, in samples.
    async fn find(&self, cfg: &SoundsConfig, samples: &[f32]) -> Result<Vec<(usize, usize)>> {
        let mut slot = self.helper.lock().await;
        self.ready(cfg, &mut slot).await?;
        // Taken out, so a helper that fails or hangs is replaced next time.
        let mut helper = slot.take().context("no helper")?;
        let mut message = (samples.len() as u32).to_le_bytes().to_vec();
        message.extend(samples.iter().flat_map(|v| v.to_le_bytes()));
        let line = tokio::time::timeout(TIMEOUT, async {
            helper.input.write_all(&message).await?;
            helper.output.next_line().await
        });
        let line = line.await??.context("stroopy-bonk stopped")?;
        *slot = Some(helper);
        let spans: Vec<(f32, f32)> = serde_json::from_str(&line)?;
        let at = |secs: f32| ((secs * RATE) as usize).min(samples.len());
        Ok(spans.into_iter().map(|(a, b)| (at(a), at(b))).collect())
    }

    async fn ready(&self, cfg: &SoundsConfig, slot: &mut Option<Helper>) -> Result<()> {
        if slot.is_some() {
            return Ok(());
        }
        let mut child = Command::new(&cfg.program)
            .args([&cfg.mmproj, &cfg.model, &cfg.head])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(terminal::child_errors())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("could not run {}", cfg.program.display()))?;
        let input = child.stdin.take().context("no way in")?;
        let output = child.stdout.take().context("no way out")?;
        let mut output = BufReader::new(output).lines();
        // It says something once the model has loaded.
        let loaded = tokio::time::timeout(TIMEOUT, output.next_line()).await??;
        loaded.context("stroopy-bonk could not start")?;
        *slot = Some(Helper {
            _child: child,
            input,
            output,
        });
        Ok(())
    }
}

/// The words in one stretch, without the full stop or question mark it only got
/// for being cut short there.
async fn said(
    transcriber: &Transcriber,
    samples: &[f32],
    missed: &mut bool,
) -> Result<Option<String>> {
    if !audio::has_speech(samples) {
        return Ok(None);
    }
    let said = transcriber.transcribe(samples).await?;
    *missed |= said.missed;
    let text = said.text.trim_end_matches(['.', '?', '!', '\u{2026}']);
    Ok((!text.is_empty()).then(|| text.to_owned()))
}

/// Puts stand-ins where the sounds were, in place of what the speech model made
/// of them.
fn swap_in<'a>(words: &'a [Word], sounds: &[(usize, usize)]) -> Vec<&'a str> {
    let mut swapped = Vec::new();
    let mut sounds = sounds.iter().peekable();
    let mut start = 0;
    for word in words {
        let middle = usize::midpoint(start, word.end);
        start = word.end;
        while sounds.next_if(|&&(_, to)| to <= middle).is_some() {
            swapped.push(STAND_IN);
        }
        let covered = sounds.peek().is_some_and(|&&(from, _)| from <= middle);
        if !covered && word.text != PLACEHOLDER {
            swapped.push(&word.text[..]);
        }
    }
    swapped.extend(sounds.map(|_| STAND_IN));
    swapped
}

/// Spelt the way the speech model heard it, unless that was an ordinary word or
/// a whole phrase, which means it was guessing.
fn name(heard: &str) -> String {
    let word = heard
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    let spelt = (3..=16).contains(&word.len())
        && word.chars().all(|c| c.is_ascii_lowercase())
        && (!is_common(&word) || NOISES.contains(&&word[..]));
    if spelt {
        word
    } else {
        "sound".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_go_back_where_they_were() {
        let heard = Heard {
            text: "it goes Kablow then Kablow".into(),
            sounds: ["bing", "sound"].map(Sound::new).into(),
            clip_apps: vec!["t3code".into()],
            missed: false,
        };
        assert!(heard.attaches_in("com.t3tools.T3Code"));
        assert!(!heard.attaches_in("foot"));
        let cleaned = heard.tag("It goes Kablow, then Kablow.");
        assert_eq!(cleaned.unwrap(), "It goes [bing], then [sound].");
        assert_eq!(heard.tag("It goes Kablow."), None);
        assert_eq!(heard.raw(), "it goes [bing] then [sound]");
    }

    #[test]
    fn sounds_replace_what_was_heard_of_them() {
        let words = [
            ("it", 10),
            ("goes", 30),
            ("cab", 40),
            ("low", 50),
            ("twice", 70),
        ];
        let words = words.map(|(text, end)| Word {
            text: text.into(),
            end,
        });
        let swapped = |sounds: &[_]| swap_in(&words, sounds).join(" ");
        assert_eq!(swapped(&[]), "it goes cab low twice");
        assert_eq!(swapped(&[(30, 50)]), "it goes Kablow twice");
        assert_eq!(swapped(&[(70, 90)]), "it goes cab low twice Kablow");

        // Shown live, but it turned out not to be one.
        let shown = [("it", 10), (PLACEHOLDER, 30), ("goes", 40)].map(|(text, end)| Word {
            text: text.into(),
            end,
        });
        assert_eq!(swap_in(&shown, &[]).join(" "), "it goes");
        assert_eq!(swap_in(&shown, &[(12, 30)]).join(" "), "it Kablow goes");
    }

    #[test]
    fn only_words_that_look_like_sounds_are_spelt_out() {
        assert_eq!(name("Kablow!"), "kablow");
        assert_eq!(name("Bing."), "bing");
        for guess in ["Thank you.", "Okay.", "", "Bug the boom, bop."] {
            assert_eq!(name(guess), "sound");
        }
    }
}
