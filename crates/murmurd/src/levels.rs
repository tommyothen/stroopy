//! FFT-based spectrum analyzer for the overlay's cava-style bars.

use crate::audio::LiveBuffer;
use rustfft::{num_complex::Complex, FftPlanner};

const SAMPLE_RATE: f32 = 16000.0;
pub const FFT_SIZE: usize = 1024;

/// Computes a normalized 0..1 band vector from the most recent samples.
/// Uses Hann-windowed FFT, log-spaced bands, dB-scaled, with temporal decay.
pub struct Analyzer {
    fft: std::sync::Arc<dyn rustfft::Fft<f32>>,
    window: Vec<f32>,
    bands: Vec<f32>,        // current displayed values (with decay)
    band_edges: Vec<usize>, // FFT bin edges per band
    scratch: Vec<Complex<f32>>,
}

impl Analyzer {
    pub fn new(band_count: usize) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);

        let window: Vec<f32> = (0..FFT_SIZE)
            .map(|i| {
                let theta = 2.0 * std::f32::consts::PI * i as f32 / (FFT_SIZE - 1) as f32;
                0.5 - 0.5 * theta.cos()
            })
            .collect();

        // Log-spaced bands from ~80Hz to ~7000Hz (speech range)
        let n_bins = FFT_SIZE / 2;
        let bin_hz = SAMPLE_RATE / FFT_SIZE as f32;
        let f_min = 80.0_f32;
        let f_max = 7000.0_f32;
        let log_min = f_min.ln();
        let log_max = f_max.ln();

        let mut band_edges = Vec::with_capacity(band_count + 1);
        for i in 0..=band_count {
            let t = i as f32 / band_count as f32;
            let f = (log_min + t * (log_max - log_min)).exp();
            let bin = (f / bin_hz).round() as usize;
            band_edges.push(bin.min(n_bins - 1));
        }
        // Make sure each band covers at least one bin
        for i in 1..band_edges.len() {
            if band_edges[i] <= band_edges[i - 1] {
                band_edges[i] = band_edges[i - 1] + 1;
            }
        }

        Self {
            fft,
            window,
            bands: vec![0.0; band_count],
            band_edges,
            scratch: vec![Complex { re: 0.0, im: 0.0 }; FFT_SIZE],
        }
    }

    /// Read the most recent samples from `live`, compute bands, return current display values.
    pub fn step(&mut self, live: &LiveBuffer) -> Vec<f32> {
        // Copy the most recent FFT_SIZE samples
        let buf = live.lock().unwrap();
        let n = buf.len();
        if n < FFT_SIZE {
            // Decay only — no new data
            for b in self.bands.iter_mut() {
                *b *= 0.85;
            }
            return self.bands.clone();
        }
        for (i, sample) in buf.iter().skip(n - FFT_SIZE).take(FFT_SIZE).enumerate() {
            self.scratch[i] = Complex {
                re: sample * self.window[i],
                im: 0.0,
            };
        }
        drop(buf);

        self.fft.process(&mut self.scratch);

        // Power spectrum, then aggregate into bands
        let n_bins = FFT_SIZE / 2;
        let band_count = self.bands.len();
        for b in 0..band_count {
            let lo = self.band_edges[b];
            let hi = self.band_edges[b + 1].min(n_bins);
            let mut sum = 0.0_f32;
            let mut count = 0;
            for k in lo..hi {
                let c = self.scratch[k];
                sum += c.re * c.re + c.im * c.im;
                count += 1;
            }
            let mean = if count > 0 { sum / count as f32 } else { 0.0 };
            // dB-ish, normalized roughly to 0..1. Tunable.
            let db = (mean + 1e-10).log10();
            let normalized = ((db + 6.0) / 6.0).clamp(0.0, 1.0);
            // Peak-meter style: instant rise, smooth fall.
            let prev = self.bands[b];
            self.bands[b] = (prev * 0.85).max(normalized);
        }

        self.bands.clone()
    }
}
