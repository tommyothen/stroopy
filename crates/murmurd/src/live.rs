//! Transcribes while you are still talking.

use crate::{
    audio::{self, Samples, SAMPLE_RATE},
    long,
    transcriber::Transcriber,
};
use anyhow::Result;
use std::time::Duration;

/// New sound worth transcribing again for.
const STEP: usize = SAMPLE_RATE / 4;
/// Past this much sound, the oldest part is settled and left alone, so every
/// pass stays quick however long you talk.
const WINDOW: usize = 14 * SAMPLE_RATE;

/// Calls `show` with everything said so far, until the task is stopped.
pub async fn run(transcriber: &Transcriber, samples: Samples, show: impl Fn(String)) -> Result<()> {
    let mut settled = String::new();
    let mut from = 0;
    let mut heard = 0;
    let mut last = String::new();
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
        let mut rest = &sound[..];
        if sound.len() > WINDOW {
            let cut = long::pause(&sound, WINDOW / 3, WINDOW - 2 * SAMPLE_RATE);
            let text = transcriber.transcribe(&sound[..cut]).await?.text;
            settled = join(&settled, &text);
            from += cut;
            rest = &sound[cut..];
        }
        let text = transcriber.transcribe(rest).await?.text;
        let text = join(&settled, &text);
        // From half a second of sound the model guesses things like "Thank you".
        // Wait until two passes start with the same word.
        started |= first_word(&text).is_some_and(|word| Some(word) == first_word(&last));
        if started {
            show(unfinished(&text).to_owned());
        }
        last = text;
    }
}

fn join(a: &str, b: &str) -> String {
    [a, b].join(" ").trim().to_owned()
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
