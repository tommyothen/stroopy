use anyhow::Result;
use murmur_core::config::AsrConfig;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

pub struct Asr {
    ctx: WhisperContext,
    cfg: AsrConfig,
}

impl Asr {
    pub fn load(cfg: &AsrConfig) -> Result<Self> {
        let model_path = cfg.model_path.to_str().ok_or_else(|| {
            anyhow::anyhow!("Model path is not valid UTF-8: {}", cfg.model_path.display())
        })?;

        if !cfg.model_path.exists() {
            anyhow::bail!(
                "Whisper model not found at {}.\nRun `murmurctl models fetch` to download it.",
                cfg.model_path.display()
            );
        }

        tracing::info!("Loading Whisper model from {}", model_path);
        let mut params = WhisperContextParameters::default();
        params.use_gpu(cfg.cuda);

        let ctx = WhisperContext::new_with_params(model_path, params)?;
        tracing::info!("Whisper model loaded");

        Ok(Self { ctx, cfg: cfg.clone() })
    }

    pub fn transcribe(&self, samples: &[f32]) -> Result<String> {
        let mut state = self.ctx.create_state()?;

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(self.cfg.threads as i32);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_translate(false);
        params.set_no_context(true);
        // Filter the canonical Whisper hallucinations on silence ("Thank you.",
        // "Thanks for watching!", etc.) — these come from YouTube training data.
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);

        if !self.cfg.language.is_empty() {
            params.set_language(Some(&self.cfg.language));
        }

        // whisper.cpp requires at least 1 second of audio; pad with silence if needed
        let min_samples = 16000usize;
        let padded;
        let samples = if samples.len() < min_samples {
            padded = {
                let mut v = samples.to_vec();
                v.resize(min_samples, 0.0);
                v
            };
            &padded
        } else {
            samples
        };

        state.full(params, samples)?;

        let text = state
            .as_iter()
            .map(|seg| seg.to_string())
            .collect::<Vec<_>>()
            .join(" ");

        Ok(text.trim().to_string())
    }
}
