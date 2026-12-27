//! Loudness per frequency band, for the recorder window.

use crate::audio::SAMPLE_RATE;
use rustfft::{num_complex::Complex, Fft, FftPlanner};
use std::{f32::consts::TAU, sync::Arc};

pub const BANDS: usize = 32;
const WINDOW: usize = 1024;
/// The range that carries speech, in Hz.
const LOW: f32 = 80.0;
const HIGH: f32 = 7000.0;
/// How much of a band's height is left one frame after it goes quiet.
const FALL: f32 = 0.85;

pub struct Analyzer {
    fft: Arc<dyn Fft<f32>>,
    bands: Vec<f32>,
    /// First FFT bin of each band, plus the end of the last one.
    edges: Vec<usize>,
}

impl Analyzer {
    pub fn new() -> Self {
        let bin_hz = SAMPLE_RATE as f32 / WINDOW as f32;
        let mut edges: Vec<usize> = (0..=BANDS)
            .map(|i| (LOW * (HIGH / LOW).powf(i as f32 / BANDS as f32) / bin_hz) as usize)
            .collect();
        // Low bands are narrower than a bin, so widen them to one each.
        for i in 1..edges.len() {
            edges[i] = edges[i].max(edges[i - 1] + 1);
        }
        Self {
            fft: FftPlanner::new().plan_fft_forward(WINDOW),
            bands: vec![0.0; BANDS],
            edges,
        }
    }

    /// Bands for the end of `samples`, 0 to 1. They jump up and fall smoothly.
    pub fn step(&mut self, samples: &[f32]) -> Vec<f32> {
        let tail = &samples[samples.len().saturating_sub(WINDOW)..];
        let mut bins = vec![Complex::default(); WINDOW];
        for (i, (bin, sample)) in bins.iter_mut().zip(tail).enumerate() {
            let hann = 0.5 - 0.5 * (TAU * i as f32 / WINDOW as f32).cos();
            bin.re = sample * hann;
        }
        self.fft.process(&mut bins);
        for (band, edge) in self.bands.iter_mut().zip(self.edges.windows(2)) {
            let range = &bins[edge[0]..edge[1]];
            let power = range.iter().map(Complex::norm_sqr).sum::<f32>() / range.len() as f32;
            // 60 dB of range, from a quiet room to close speech.
            let level = (power.max(1e-9).log10() + 3.0) / 6.0;
            *band = (*band * FALL).max(level.clamp(0.0, 1.0));
        }
        self.bands.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_lights_up_its_own_band() {
        let tone = |hz: f32| -> Vec<f32> {
            (0..WINDOW)
                .map(|i| 0.3 * (TAU * hz * i as f32 / SAMPLE_RATE as f32).sin())
                .collect()
        };
        let loudest = |hz: f32| {
            let bands = Analyzer::new().step(&tone(hz));
            (0..BANDS)
                .max_by(|&a, &b| bands[a].total_cmp(&bands[b]))
                .unwrap()
        };
        assert!(loudest(200.0) < loudest(1000.0));
        assert!(loudest(1000.0) < loudest(4000.0));
    }
}
