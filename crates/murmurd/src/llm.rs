//! Local LLM cleanup pass via llama.cpp.
//!
//! Takes raw Whisper transcription, returns cleaned text:
//!  - filler words removed
//!  - punctuation + capitalization
//!  - inline corrections handled ("scratch that" / "I mean")
//!  - voice/style preserved (no paraphrasing)

use anyhow::{anyhow, Context, Result};
use llama_cpp_2::{
    context::params::LlamaContextParams,
    llama_backend::LlamaBackend,
    llama_batch::LlamaBatch,
    model::{params::LlamaModelParams, AddBos, LlamaModel},
    sampling::LlamaSampler,
};
use murmur_core::config::LlmConfig;
use std::num::NonZeroU32;

pub struct Llm {
    backend: LlamaBackend,
    model: LlamaModel,
    cfg: LlmConfig,
}

impl Llm {
    pub fn load(cfg: &LlmConfig) -> Result<Self> {
        if !cfg.model_path.exists() {
            anyhow::bail!(
                "LLM model not found at {}. Run scripts/fetch-models.sh.",
                cfg.model_path.display()
            );
        }

        tracing::info!("Initializing llama.cpp backend");
        let backend = LlamaBackend::init().context("init llama backend")?;

        let model_params = if cfg.gpu_layers < 0 {
            LlamaModelParams::default().with_n_gpu_layers(u32::MAX)
        } else {
            LlamaModelParams::default().with_n_gpu_layers(cfg.gpu_layers as u32)
        };

        tracing::info!("Loading LLM from {}", cfg.model_path.display());
        let model = LlamaModel::load_from_file(&backend, &cfg.model_path, &model_params)
            .context("load llama model")?;
        tracing::info!("LLM model loaded");

        Ok(Self { backend, model, cfg: cfg.clone() })
    }

    pub fn cleanup(&self, system_prompt: &str, raw: &str) -> Result<String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Ok(String::new());
        }

        let started = std::time::Instant::now();
        tracing::debug!("LLM cleanup: enter ({} chars)", raw.len());
        let prompt = build_qwen_prompt(system_prompt, raw);

        let n_ctx = NonZeroU32::new(self.cfg.context_size)
            .ok_or_else(|| anyhow!("context_size must be > 0"))?;
        let ctx_params = LlamaContextParams::default()
            .with_n_ctx(Some(n_ctx))
            .with_n_batch(self.cfg.context_size);

        tracing::debug!("LLM cleanup: creating context");
        let mut ctx = self
            .model
            .new_context(&self.backend, ctx_params)
            .context("new llama context")?;
        tracing::debug!("LLM cleanup: context created ({}ms)", started.elapsed().as_millis());

        let tokens = self
            .model
            .str_to_token(&prompt, AddBos::Always)
            .context("tokenize prompt")?;
        let n_prompt = tokens.len();
        if n_prompt as u32 >= self.cfg.context_size {
            anyhow::bail!("Prompt too long ({} tokens) for context ({})", n_prompt, self.cfg.context_size);
        }
        tracing::debug!("LLM cleanup: {} prompt tokens", n_prompt);

        let mut batch = LlamaBatch::new(self.cfg.context_size as usize, 1);
        for (i, token) in tokens.iter().enumerate() {
            let is_last = i == n_prompt - 1;
            batch
                .add(*token, i as i32, &[0], is_last)
                .map_err(|e| anyhow!("batch add: {e:?}"))?;
        }
        ctx.decode(&mut batch).context("initial decode")?;
        tracing::debug!("LLM cleanup: initial decode done ({}ms)", started.elapsed().as_millis());

        // Greedy sampling — fastest, deterministic. Cleanup is not creative writing.
        let mut sampler = LlamaSampler::greedy();

        let mut output = String::new();
        let mut detok_buf: Vec<u8> = Vec::new();
        let mut n_cur = n_prompt as i32;
        let max_new = self.cfg.max_tokens as usize;
        let mut n_generated = 0usize;

        for _ in 0..max_new {
            let token = sampler.sample(&ctx, batch.n_tokens() - 1);
            sampler.accept(token);

            if self.model.is_eog_token(token) {
                break;
            }
            n_generated += 1;
            if n_generated.is_multiple_of(32) {
                tracing::debug!(
                    "LLM cleanup: {} tokens generated ({}ms)",
                    n_generated,
                    started.elapsed().as_millis()
                );
            }

            let bytes = self
                .model
                .token_to_piece_bytes(token, 32, false, None)
                .map_err(|e| anyhow!("token_to_piece_bytes: {e:?}"))?;
            detok_buf.extend_from_slice(&bytes);

            // Flush whatever decodes to valid UTF-8; keep tail bytes for next iter.
            if let Ok(s) = std::str::from_utf8(&detok_buf) {
                output.push_str(s);
                detok_buf.clear();
            }

            // Stop if we see a model end-of-turn marker that escaped the EOG check.
            if output.contains("<|im_end|>") {
                output = output.replace("<|im_end|>", "");
                break;
            }

            batch.clear();
            batch
                .add(token, n_cur, &[0], true)
                .map_err(|e| anyhow!("batch add gen: {e:?}"))?;
            ctx.decode(&mut batch).context("gen decode")?;
            n_cur += 1;
        }

        let cleaned = output.trim().trim_matches('"').trim().to_string();
        tracing::info!(
            "LLM cleanup: {}ms, {} → {} chars",
            started.elapsed().as_millis(),
            raw.len(),
            cleaned.len()
        );

        Ok(cleaned)
    }
}

fn build_qwen_prompt(system: &str, user: &str) -> String {
    // Qwen 2.5 chat template (ChatML)
    format!(
        "<|im_start|>system\n{system}<|im_end|>\n<|im_start|>user\n{user}<|im_end|>\n<|im_start|>assistant\n"
    )
}

// llama.cpp sources are thread-safe for shared read access.
// LlamaModel is internally a NonNull<*mut> (not Send by default). The crate
// handles thread safety internally for inference, but we only ever use it from
// spawn_blocking workers anyway.
unsafe impl Send for Llm {}
unsafe impl Sync for Llm {}
