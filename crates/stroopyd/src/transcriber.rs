//! The speech model and your words, shared by live and finished transcripts.

use crate::{
    audio::{has_speech, SAMPLE_RATE},
    engine::Client,
    long, speech,
    words::Words,
};
use anyhow::Result;
use std::sync::Arc;
use stroopy_core::config::Config;

/// Room for half a minute of sound and its words.
const CONTEXT: u32 = 4096;

pub struct Transcriber {
    pub speech: Client,
    language: String,
    words: Arc<Words>,
}

pub struct Said {
    pub text: String,
    /// Part of it sounded like speech but came back empty.
    pub missed: bool,
}

impl Transcriber {
    pub fn new(cfg: &Config, words: Arc<Words>) -> Self {
        Self {
            speech: Client::new(cfg.speech.engine.clone(), cfg.llama_server.clone(), CONTEXT),
            language: cfg.speech.language.clone(),
            words,
        }
    }

    pub async fn transcribe(&self, samples: &[f32]) -> Result<Said> {
        let mut missed = false;
        let mut texts = Vec::new();
        for part in long::split(samples) {
            let wav = speech::to_wav(part)?;
            let text = speech::transcribe(&self.speech, wav, &self.language).await?;
            // A breath or a bump can be this short.
            missed |= text.is_empty() && part.len() > SAMPLE_RATE && has_speech(part);
            texts.push(text);
        }
        texts.retain(|text| !text.is_empty());
        Ok(Said {
            text: self.fix(&texts.join(" ")),
            missed,
        })
    }

    pub fn fix(&self, text: &str) -> String {
        self.words.fix(text)
    }
}
