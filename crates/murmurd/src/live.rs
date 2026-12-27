//! Transcribes while you are still talking.

use crate::{
    audio::{self, Samples, SAMPLE_RATE},
    long,
    rewind::Update,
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

/// Listens from one point in the recording on. Rewinding starts a new one, so
/// nothing the old one was still working out can appear afterwards.
pub struct Live {
    pub updates: mpsc::UnboundedReceiver<Update>,
    task: JoinHandle<()>,
}

impl Live {
    pub fn start(transcriber: Arc<Transcriber>, samples: Samples, from: usize) -> Self {
        let (show, updates) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            if let Err(error) = run(&transcriber, samples, from, show).await {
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
    samples: Samples,
    mut from: usize,
    show: mpsc::UnboundedSender<Update>,
) -> Result<()> {
    let mut heard = from;
    let mut last = None;
    let mut started = false;
    loop {
        tokio::time::sleep(Duration::from_millis(60)).await;
        let sound = {
            let samples = samples.lock().unwrap();
            if samples.len() < heard + STEP {
                continue;
            }
            heard = samples.len();
            samples[from..].to_vec()
        };
        if !audio::has_speech(&sound) {
            continue;
        }
        let mut update = Update::new(from);
        let mut rest = &sound[..];
        if sound.len() > WINDOW {
            let cut = long::pause(&sound, WINDOW / 3, WINDOW - 2 * SAMPLE_RATE);
            let text = transcriber.transcribe(&sound[..cut]).await?.text;
            update.append(&text, &sound[..cut], from);
            from += cut;
            rest = &sound[cut..];
        }
        let text = transcriber.transcribe(rest).await?.text;
        // From half a second of sound the model guesses things like "Thank you".
        // Wait until two passes start with the same word.
        let first = first_word(&text);
        started |= rest.len() < sound.len() || (first.is_some() && first == last);
        last = first;
        if started {
            update.append(unfinished(&text), rest, from);
            if show.send(update).is_err() {
                return Ok(());
            }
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
