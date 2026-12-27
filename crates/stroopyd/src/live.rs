//! Transcribes while you are still talking.

use crate::{
    audio::{self, Samples, SAMPLE_RATE},
    long,
    rewind::Update,
    sounds::Sounds,
    transcriber::Transcriber,
};
use anyhow::Result;
use std::{sync::Arc, time::Duration};
use tokio::{sync::mpsc, task::JoinHandle};

/// New sound worth transcribing again for.
const STEP: usize = SAMPLE_RATE / 4;
/// Past this much sound, the oldest part is settled and left alone, so every
/// pass stays quick however long you talk.
const WINDOW: usize = 14 * SAMPLE_RATE;
/// How far back to look for noises. They're easier to tell from speech with some
/// of it around them.
const LATELY: usize = 6 * SAMPLE_RATE;
/// A noise is over after this long without it.
const OVER: usize = SAMPLE_RATE / 2;
/// Where a noise starts moves about by less than this between passes.
const SLACK: usize = SAMPLE_RATE / 10;

/// Listens from one point in the recording on. Rewinding starts a new one, so
/// nothing the old one was still working out can appear afterwards.
pub struct Live {
    pub updates: mpsc::UnboundedReceiver<Update>,
    task: JoinHandle<()>,
}

impl Live {
    pub fn start(
        transcriber: Arc<Transcriber>,
        sounds: Arc<Sounds>,
        samples: Samples,
        from: usize,
    ) -> Self {
        let (show, updates) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            if let Err(error) = run(&transcriber, &sounds, samples, from, show).await {
                tracing::warn!("no live words: {error:#}");
            }
        });
        Self { updates, task }
    }
}

/// The live words stop with the recording, however it ends.
impl Drop for Live {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn run(
    transcriber: &Transcriber,
    sounds: &Arc<Sounds>,
    samples: Samples,
    mut from: usize,
    show: mpsc::UnboundedSender<Update>,
) -> Result<()> {
    let mut heard = from;
    let mut last = None;
    let mut started = false;
    loop {
        tokio::time::sleep(Duration::from_millis(60)).await;
        let (sound, lately) = {
            let samples = samples.lock().unwrap();
            if samples.len() < heard + STEP {
                continue;
            }
            heard = samples.len();
            let lately = samples[heard.saturating_sub(LATELY)..].to_vec();
            (samples[from..].to_vec(), lately)
        };
        if !audio::has_speech(&sound) {
            continue;
        }
        let began = from;
        let mut update = Update::new(from);
        if sound.len() > WINDOW {
            let cut = long::pause(&sound, WINDOW / 3, WINDOW - 2 * SAMPLE_RATE);
            let text = transcriber.transcribe(&sound[..cut]).await?.text;
            update.append(&text, &sound[..cut], from);
            from += cut;
            started = true;
        }

        // Side by side, so looking for noises doesn't hold your words up.
        let lately_from = heard - lately.len();
        let (said, noises) = tokio::join!(
            transcriber.transcribe(&sound[from - began..]),
            sounds.spot_live(lately)
        );
        let mut text = said?.text;
        // The speech model hears a different word in a noise every time, so it
        // never gets to. What you said before one is settled there.
        let mut noisy = false;
        let mut going = false;
        for (start, end) in noises {
            let (start, end) = (lately_from + start, lately_from + end);
            if start + SLACK < from {
                continue; // Already on screen.
            }
            let start = start.max(from);
            noisy = true;
            let before = &sound[from - began..start - began];
            if audio::has_speech(before) {
                let text = transcriber.transcribe(before).await?.text;
                update.append(unfinished(&text), before, from);
            }
            update.append(
                sounds.placeholder(),
                &sound[start - began..end - began],
                start,
            );
            (started, last) = (false, None);
            going = heard - end < OVER;
            from = if going { start } else { end };
        }
        let rest = &sound[from - began..];
        if noisy {
            text = if !going && audio::has_speech(rest) {
                transcriber.transcribe(rest).await?.text
            } else {
                String::new()
            };
        }

        // From half a second of sound the model guesses things like "Thank you".
        // Wait until two passes start with the same word.
        let first = first_word(&text);
        started |= first.is_some() && first == last;
        last = first;
        if started {
            update.append(unfinished(&text), rest, from);
        }
        if (started || noisy) && show.send(update).is_err() {
            return Ok(());
        }
    }
}

fn first_word(text: &str) -> Option<String> {
    let word = text.split_whitespace().next()?;
    Some(
        word.trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase(),
    )
}

/// Every pass ends its text with a full stop, which would flicker as you speak.
fn unfinished(text: &str) -> &str {
    text.trim_end_matches(['.', ',', '…'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_first_words_without_punctuation() {
        assert_eq!(first_word("Honestly, we"), first_word("honestly"));
        assert_ne!(first_word("Thank you."), first_word("Honestly"));
        assert_eq!(first_word(""), None);
        assert_eq!(unfinished("Is it? Yes..."), "Is it? Yes");
    }
}
