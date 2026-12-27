//! "S2-Bonk" (Nano Head) by "Superwhisper": how likely each 40 ms is to be a
//! sound someone is making. It takes the encoder's states, 80 ms apart.
//!
//! The names match the reference code in the model's repository.

use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use std::{collections::HashMap, path::Path};

/// Size of one encoder state.
pub const WIDTH: usize = 768;
const HIDDEN: usize = 192;
const GROUPS: usize = 8;
const DILATIONS: [usize; 5] = [1, 2, 4, 8, 16];
const TEMPERATURE: f32 = 1.3841;

#[derive(Deserialize)]
struct Entry {
    dtype: String,
    data_offsets: (usize, usize),
}

pub struct Head(HashMap<String, Vec<f32>>);

/// One row per moment, `width` values each.
struct Rows {
    data: Vec<f32>,
    width: usize,
}

impl Rows {
    fn map(mut self, f: impl Fn(f32) -> f32) -> Self {
        self.data.iter_mut().for_each(|v| *v = f(*v));
        self
    }

    fn add(&mut self, other: &Rows, scale: impl Fn(usize) -> f32) {
        for (i, (a, b)) in self.data.iter_mut().zip(&other.data).enumerate() {
            *a += b * scale(i % self.width);
        }
    }
}

impl Head {
    /// Reads a 32-bit safetensors file.
    pub fn load(path: &Path) -> Result<Self> {
        let file = std::fs::read(path).with_context(|| path.display().to_string())?;
        let size = file.first_chunk::<8>().context("empty model file")?;
        let start = 8 + u64::from_le_bytes(*size) as usize;
        let header = file.get(8..start).context("model file is cut short")?;
        let header: HashMap<String, serde_json::Value> = serde_json::from_slice(header)?;
        let mut weights = HashMap::new();
        for (name, entry) in header {
            if name == "__metadata__" {
                continue;
            }
            let entry: Entry = serde_json::from_value(entry)?;
            ensure!(entry.dtype == "F32", "{name} is {}, not F32", entry.dtype);
            let (from, to) = entry.data_offsets;
            let bytes = file
                .get(start + from..start + to)
                .context("model file is cut short")?;
            let values = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| f32::from_le_bytes(*b));
            weights.insert(name, values.collect());
        }
        let head = Self(weights);
        ensure!(
            head.0.get("sfx_head.weight").map(Vec::len) == Some(HIDDEN),
            "not an S2-Bonk Nano head"
        );
        const { assert!(WIDTH.is_multiple_of(8) && HIDDEN.is_multiple_of(8)) };
        Ok(head)
    }

    pub fn run(&self, states: &[f32]) -> Vec<f32> {
        let x = Rows {
            data: states.to_vec(),
            width: WIDTH,
        };
        let x = self
            .linear("proj.0", self.layer_norm("norm_in", x))
            .map(silu);
        let mut x = twice_as_many(&x);
        let y = self.linear(
            "light_adapter.pw",
            self.depthwise("light_adapter.dw", &x, 1),
        );
        x.add(&self.group_norm("light_adapter.norm", y).map(silu), |_| 1.0);
        for (i, dilation) in DILATIONS.into_iter().enumerate() {
            let name = |part: &str| format!("head_blocks.{i}.{part}");
            let y = self.group_norm(&name("norm"), self.depthwise(&name("dw"), &x, dilation));
            let y = self.linear(&name("pw2"), self.linear(&name("pw1"), y).map(gelu));
            let scale = &self.0[&name("layer_scale")];
            x.add(&y, |c| scale[c]);
        }
        self.linear("sfx_head", self.layer_norm("head_norm", x))
            .map(|v| 1.0 / (1.0 + (-v / TEMPERATURE).exp()))
            .data
    }

    fn weights(&self, name: &str) -> (&[f32], &[f32]) {
        let get = |part| &self.0[&format!("{name}.{part}")][..];
        (get("weight"), get("bias"))
    }

    fn linear(&self, name: &str, x: Rows) -> Rows {
        let (weight, bias) = self.weights(name);
        let mut data = Vec::with_capacity(x.data.len() / x.width * bias.len());
        for row in x.data.chunks_exact(x.width) {
            data.extend(
                weight
                    .chunks_exact(x.width)
                    .zip(bias)
                    .map(|(w, b)| dot(w, row) + b),
            );
        }
        Rows {
            data,
            width: bias.len(),
        }
    }

    /// Mixes each channel with its own neighbours in time.
    fn depthwise(&self, name: &str, x: &Rows, dilation: usize) -> Rows {
        let (weight, bias) = self.weights(name);
        let size = weight.len() / x.width;
        let rows: Vec<&[f32]> = x.data.chunks_exact(x.width).collect();
        let mut data = Vec::with_capacity(x.data.len());
        for t in 0..rows.len() {
            let mut row = bias.to_vec();
            for k in 0..size {
                let near = (t + k * dilation).checked_sub(size / 2 * dilation);
                let Some(near) = near.and_then(|at| rows.get(at)) else {
                    continue;
                };
                for ((sum, v), w) in row.iter_mut().zip(*near).zip(weight.chunks_exact(size)) {
                    *sum += v * w[k];
                }
            }
            data.extend(row);
        }
        Rows {
            data,
            width: x.width,
        }
    }

    fn layer_norm(&self, name: &str, mut x: Rows) -> Rows {
        for row in x.data.chunks_exact_mut(x.width) {
            let (mean, spread) = spread(row.iter());
            row.iter_mut().for_each(|v| *v = (*v - mean) / spread);
        }
        self.scale(name, x)
    }

    fn group_norm(&self, name: &str, mut x: Rows) -> Rows {
        let size = x.width / GROUPS;
        for group in 0..GROUPS {
            let of = group * size..(group + 1) * size;
            let rows = x.data.chunks_exact(x.width);
            let (mean, spread) = spread(rows.flat_map(|row| &row[of.clone()]));
            for row in x.data.chunks_exact_mut(x.width) {
                row[of.clone()]
                    .iter_mut()
                    .for_each(|v| *v = (*v - mean) / spread);
            }
        }
        self.scale(name, x)
    }

    fn scale(&self, name: &str, mut x: Rows) -> Rows {
        let (weight, bias) = self.weights(name);
        for (i, v) in x.data.iter_mut().enumerate() {
            *v = *v * weight[i % x.width] + bias[i % x.width];
        }
        x
    }
}

/// Eight sums side by side, which the compiler can do at once.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let (a, b) = (a.as_chunks::<8>().0, b.as_chunks::<8>().0);
    let mut sums = [0.0; 8];
    for (a, b) in a.iter().zip(b) {
        for i in 0..8 {
            sums[i] += a[i] * b[i];
        }
    }
    sums.iter().sum()
}

/// The mean, and the standard deviation with a little added so it is never 0.
fn spread<'a>(values: impl Iterator<Item = &'a f32> + Clone) -> (f32, f32) {
    let count = values.clone().count() as f32;
    let mean = values.clone().sum::<f32>() / count;
    let variance = values.map(|v| (v - mean).powi(2)).sum::<f32>() / count;
    (mean, (variance + 1e-5).sqrt())
}

/// Fills in the moments between, from 80 ms to 40 ms apart.
fn twice_as_many(x: &Rows) -> Rows {
    let rows: Vec<&[f32]> = x.data.chunks_exact(x.width).collect();
    let mut data = Vec::with_capacity(x.data.len() * 2);
    for i in 0..rows.len() {
        let (before, after) = (rows[i.saturating_sub(1)], rows[(i + 1).min(rows.len() - 1)]);
        for beside in [before, after] {
            data.extend(rows[i].iter().zip(beside).map(|(a, b)| a * 0.75 + b * 0.25));
        }
    }
    Rows {
        data,
        width: x.width,
    }
}

fn silu(v: f32) -> f32 {
    v / (1.0 + (-v).exp())
}

fn gelu(v: f32) -> f32 {
    v * 0.5 * (1.0 + erf(v / std::f32::consts::SQRT_2))
}

/// Abramowitz and Stegun 7.1.26, within 0.0000002.
fn erf(v: f32) -> f32 {
    let t = 1.0 / (1.0 + 0.327_591_1 * v.abs());
    let sum = [
        1.061_405_4,
        -1.453_152,
        1.421_413_7,
        -0.284_496_74,
        0.254_829_6,
    ]
    .into_iter()
    .fold(0.0, |sum, c| sum * t + c);
    (1.0 - sum * t * (-v * v).exp()).copysign(v)
}
