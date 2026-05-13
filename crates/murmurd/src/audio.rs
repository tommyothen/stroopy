use anyhow::Result;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use tokio::sync::oneshot;

pub struct Recording {
    /// 16kHz mono f32 PCM samples
    pub samples: Vec<f32>,
    pub duration_ms: u64,
}

/// Ring buffer of the most-recent input samples, shared with the FFT/levels task.
pub type LiveBuffer = Arc<Mutex<VecDeque<f32>>>;

pub fn new_live_buffer(capacity: usize) -> LiveBuffer {
    Arc::new(Mutex::new(VecDeque::with_capacity(capacity)))
}

/// Captures audio from the default input device until `stop_rx` fires.
/// Returns 16kHz mono f32 PCM. If `live` is provided, recent samples are
/// also pushed into it (capped at the VecDeque's capacity) for visualization.
pub async fn record(
    stop_rx: oneshot::Receiver<()>,
    sample_rate: u32,
    max_secs: u32,
    live: Option<LiveBuffer>,
) -> Result<Recording> {
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<Recording>>();
    let rt = tokio::runtime::Handle::current();

    std::thread::spawn(move || {
        let result = record_blocking(stop_rx, sample_rate, max_secs, rt, live);
        let _ = tx.send(result);
    });

    rx.await?
}

fn record_blocking(
    stop_rx: oneshot::Receiver<()>,
    sample_rate: u32,
    max_secs: u32,
    rt: tokio::runtime::Handle,
    live: Option<LiveBuffer>,
) -> Result<Recording> {
    let host = cpal::default_host();
    let device = host
        .default_input_device()
        .ok_or_else(|| anyhow::anyhow!("No input device found"))?;

    let supported = device
        .supported_input_configs()?
        .find(|c| c.channels() == 1 || c.channels() == 2)
        .ok_or_else(|| anyhow::anyhow!("No supported input config"))?;

    let target_rate: cpal::SampleRate = sample_rate.max(1);
    let config = if supported.min_sample_rate() <= target_rate
        && target_rate <= supported.max_sample_rate()
    {
        supported.with_sample_rate(target_rate)
    } else {
        supported.with_max_sample_rate()
    };

    let channels = config.channels() as usize;
    let native_rate: u32 = config.sample_rate();
    let sample_format = config.sample_format();
    let stream_config = config.into();
    let samples: Arc<Mutex<Vec<f32>>> = Arc::new(Mutex::new(Vec::new()));

    let stream = match sample_format {
        SampleFormat::I8 => {
            build_input_stream::<i8>(&device, &stream_config, channels, &samples, live.clone())?
        }
        SampleFormat::I16 => {
            build_input_stream::<i16>(&device, &stream_config, channels, &samples, live.clone())?
        }
        SampleFormat::I24 => build_input_stream::<cpal::I24>(
            &device,
            &stream_config,
            channels,
            &samples,
            live.clone(),
        )?,
        SampleFormat::I32 => {
            build_input_stream::<i32>(&device, &stream_config, channels, &samples, live.clone())?
        }
        SampleFormat::I64 => {
            build_input_stream::<i64>(&device, &stream_config, channels, &samples, live.clone())?
        }
        SampleFormat::U8 => {
            build_input_stream::<u8>(&device, &stream_config, channels, &samples, live.clone())?
        }
        SampleFormat::U16 => {
            build_input_stream::<u16>(&device, &stream_config, channels, &samples, live.clone())?
        }
        SampleFormat::U24 => build_input_stream::<cpal::U24>(
            &device,
            &stream_config,
            channels,
            &samples,
            live.clone(),
        )?,
        SampleFormat::U32 => {
            build_input_stream::<u32>(&device, &stream_config, channels, &samples, live.clone())?
        }
        SampleFormat::U64 => {
            build_input_stream::<u64>(&device, &stream_config, channels, &samples, live.clone())?
        }
        SampleFormat::F32 => {
            build_input_stream::<f32>(&device, &stream_config, channels, &samples, live.clone())?
        }
        SampleFormat::F64 => {
            build_input_stream::<f64>(&device, &stream_config, channels, &samples, live.clone())?
        }
        other => anyhow::bail!("Unsupported input sample format: {other:?}"),
    };

    stream.play()?;

    let start = std::time::Instant::now();
    let max_dur = std::time::Duration::from_secs(max_secs as u64);

    // Block until stop signal or max duration
    rt.block_on(async {
        tokio::select! {
            _ = stop_rx => {},
            _ = tokio::time::sleep(max_dur) => {
                tracing::warn!("Max recording duration reached");
            }
        }
    });

    drop(stream);

    let duration_ms = start.elapsed().as_millis() as u64;
    let raw = {
        let mut guard = samples
            .lock()
            .map_err(|_| anyhow::anyhow!("Audio sample buffer lock poisoned"))?;
        std::mem::take(&mut *guard)
    };

    let resampled = if native_rate != target_rate {
        resample_linear(&raw, native_rate, target_rate)
    } else {
        raw
    };

    Ok(Recording {
        samples: resampled,
        duration_ms,
    })
}

fn build_input_stream<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    channels: usize,
    samples: &Arc<Mutex<Vec<f32>>>,
    live: Option<LiveBuffer>,
) -> Result<cpal::Stream>
where
    T: Sample + SizedSample,
    f32: FromSample<T>,
{
    let samples = Arc::clone(samples);
    let stream = device.build_input_stream(
        config,
        move |data: &[T], _| {
            let mono: Vec<f32> = data
                .chunks(channels)
                .map(|ch| ch.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channels as f32)
                .collect();

            if let Ok(mut recorded) = samples.lock() {
                recorded.extend(mono.iter().copied());
            }
            if let Some(live) = &live {
                if let Ok(mut buf) = live.lock() {
                    let cap = buf.capacity();
                    for s in mono {
                        if buf.len() == cap {
                            buf.pop_front();
                        }
                        buf.push_back(s);
                    }
                }
            }
        },
        |e| tracing::error!("Audio stream error: {}", e),
        None,
    )?;
    Ok(stream)
}

fn resample_linear(input: &[f32], from_rate: u32, to_rate: u32) -> Vec<f32> {
    if from_rate == to_rate {
        return input.to_vec();
    }
    let ratio = from_rate as f64 / to_rate as f64;
    let output_len = (input.len() as f64 / ratio).ceil() as usize;
    let mut output = Vec::with_capacity(output_len);
    for i in 0..output_len {
        let src_pos = i as f64 * ratio;
        let src_idx = src_pos as usize;
        let frac = src_pos - src_idx as f64;
        let a = input.get(src_idx).copied().unwrap_or(0.0);
        let b = input.get(src_idx + 1).copied().unwrap_or(a);
        output.push(a + (b - a) * frac as f32);
    }
    output
}
