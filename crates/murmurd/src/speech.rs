//! Audio in, raw transcript out.

use crate::{
    audio::SAMPLE_RATE,
    engine::{self, Client, CONTEXT},
};
use anyhow::{ensure, Result};
use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use std::{io::Cursor, path::Path};

#[derive(Deserialize)]
struct Transcription {
    text: String,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    total_tokens: u32,
}

pub async fn transcribe(client: &Client, wav: Vec<u8>, language: &str) -> Result<String> {
    let mut form = Form::new()
        .part(
            "file",
            Part::bytes(wav)
                .file_name("audio.wav")
                .mime_str("audio/wav")?,
        )
        .text("model", client.model().to_owned())
        .text("response_format", "json")
        .text("temperature", "0");
    if !language.is_empty() {
        form = form.text("language", language.to_owned());
    }
    let response = client
        .post("audio/transcriptions")
        .await?
        .multipart(form)
        .send()
        .await?;
    let reply: Transcription = engine::json(response).await?;
    // The server doesn't say when a reply was cut off for running out of room.
    let used = reply.usage.map_or(0, |usage| usage.total_tokens);
    ensure!(
        !client.is_local() || used < CONTEXT,
        "the speech model ran out of room"
    );
    Ok(reply.text.trim().to_owned())
}

/// 16-bit mono WAV, which every transcription server accepts.
pub fn to_wav(samples: &[f32]) -> Result<Vec<u8>> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE as u32,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut bytes = Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut bytes, spec)?;
    for sample in samples {
        writer.write_sample((sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16)?;
    }
    writer.finalize()?;
    Ok(bytes.into_inner())
}

pub fn from_wav(path: &Path) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    ensure!(
        spec.sample_rate == SAMPLE_RATE as u32 && spec.channels == 1 && spec.bits_per_sample == 16,
        "needs a 16 kHz, 16-bit mono WAV file"
    );
    let samples = reader.samples::<i16>();
    Ok(samples
        .map(|sample| sample.map(|s| f32::from(s) / f32::from(i16::MAX)))
        .collect::<Result<_, _>>()?)
}
