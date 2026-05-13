//! Synthesized start/stop tones for record events.

use rodio::{source::SineWave, OutputStream, OutputStreamHandle, Source};
use std::time::Duration;

pub struct ChimePlayer {
    /// Hold the stream alive — dropping it stops the audio device.
    _stream: OutputStream,
    handle: OutputStreamHandle,
}

impl ChimePlayer {
    pub fn new() -> Option<Self> {
        match OutputStream::try_default() {
            Ok((stream, handle)) => Some(Self {
                _stream: stream,
                handle,
            }),
            Err(e) => {
                tracing::warn!("Audio output unavailable for chimes: {}", e);
                None
            }
        }
    }

    pub fn start(&self) {
        self.play(880.0, 80, 0.18);
    }

    pub fn stop(&self) {
        self.play(660.0, 60, 0.12);
    }

    fn play(&self, freq: f32, ms: u64, gain: f32) {
        let dur = Duration::from_millis(ms);
        let source = SineWave::new(freq)
            .take_duration(dur)
            .amplify(gain)
            .fade_in(Duration::from_millis(8));
        if let Err(e) = self.handle.play_raw(source.convert_samples()) {
            tracing::debug!("chime playback failed: {}", e);
        }
    }
}
