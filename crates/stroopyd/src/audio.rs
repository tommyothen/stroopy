//! Records the default microphone through PipeWire.
//!
//! `pw-record` picks the device and converts it to what speech models expect.

use crate::mute;
use anyhow::{bail, Context, Result};
use std::{
    process::Stdio,
    sync::{
        atomic::{AtomicU32, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use stroopy_core::{COMMAND, NAME};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    task::JoinHandle,
};

/// The rate speech models expect.
pub const SAMPLE_RATE: usize = 16_000;

/// Everything recorded so far, as 16 kHz mono.
pub type Samples = Arc<Mutex<Vec<f32>>>;

pub struct Microphone {
    process: Child,
    reader: JoinHandle<Result<()>>,
    pub samples: Samples,
    /// Tells its node in PipeWire apart from any other.
    pub tag: String,
}

impl Microphone {
    pub fn open(max: Duration) -> Result<Self> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let count = COUNT.fetch_add(1, Ordering::Relaxed);
        let tag = format!("{}-{count}", std::process::id());
        let mut process = Command::new("pw-record")
            .args(["--rate", "16000", "--channels", "1", "--format", "f32"])
            .args(["--latency", "20ms", "--raw"])
            .args(["--properties", &properties(&tag), "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("could not run pw-record (install PipeWire, which it comes with)")?;
        let mut stdout = process.stdout.take().context("pw-record has no output")?;
        let samples = Samples::default();
        let sink = Arc::clone(&samples);
        let max_samples = max.as_secs() as usize * SAMPLE_RATE;
        let reader = tokio::spawn(async move {
            let mut bytes = Vec::with_capacity(8192);
            while stdout.read_buf(&mut bytes).await? > 0 {
                let whole = bytes.len() / 4 * 4;
                let mut samples = sink.lock().unwrap();
                samples.extend(
                    bytes[..whole]
                        .chunks_exact(4)
                        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])),
                );
                bytes.drain(..whole);
                if samples.len() >= max_samples {
                    return Ok(());
                }
            }
            bail!("the microphone stopped")
        });
        Ok(Self {
            process,
            reader,
            samples,
            tag,
        })
    }

    /// True once the time limit is reached or the microphone has failed.
    pub fn ended(&self) -> bool {
        self.reader.is_finished()
    }

    pub async fn close(mut self) -> Result<Vec<f32>> {
        // Interrupting pw-record makes it flush what it has already heard.
        if let Some(pid) = self.process.id() {
            unsafe { libc::kill(pid as i32, libc::SIGINT) };
        }
        let _ = tokio::time::timeout(Duration::from_millis(500), &mut self.reader).await;
        let samples = std::mem::take(&mut *self.samples.lock().unwrap());
        if samples.is_empty() {
            bail!("the microphone sent no audio");
        }
        Ok(samples)
    }
}

/// What desktops show while the microphone is on.
fn properties(tag: &str) -> String {
    serde_json::json!({
        "application.name": NAME,
        "application.id": COMMAND,
        "application.icon-name": COMMAND,
        "node.name": COMMAND,
        "node.description": NAME,
        "media.name": "Dictation",
        mute::TAG: tag,
    })
    .to_string()
}

/// False for silence, steady background noise and accidental key presses, which
/// speech models tend to turn into made-up words.
pub fn has_speech(samples: &[f32]) -> bool {
    const FRAME: usize = SAMPLE_RATE * 30 / 1000;
    if samples.len() < SAMPLE_RATE / 5 {
        return false;
    }
    let mut loudness: Vec<f32> = samples
        .chunks(FRAME)
        .map(|frame| (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt())
        .collect();
    loudness.sort_by(f32::total_cmp);
    let background = loudness[loudness.len() / 5];
    let threshold = (background * 3.0).clamp(0.006, 0.025);
    // At least 90 ms of sound that stands out.
    loudness.iter().filter(|&&level| level > threshold).count() >= 3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steady_noise_is_not_speech() {
        assert!(!has_speech(&[0.004; SAMPLE_RATE * 3]));
    }

    #[test]
    fn a_short_burst_is_speech() {
        let mut samples = vec![0.001; SAMPLE_RATE * 3];
        samples[SAMPLE_RATE..SAMPLE_RATE * 3 / 2].fill(0.03);
        assert!(has_speech(&samples));
    }
}
