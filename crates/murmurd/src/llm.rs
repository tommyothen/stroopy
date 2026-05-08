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
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::watch;

const SYSTEM_PROMPT: &str = "You are a transcription cleanup assistant. The user dictated a message that was transcribed by Whisper. Output ONLY the cleaned text — no preamble, no quotes, no commentary, no explanation.

Rules:
- Remove filler words (um, uh, er, like, you know, I mean when used as filler).
- Add proper punctuation and capitalization.
- Resolve inline self-corrections (\"scratch that, I meant X\" → just X; \"actually, make that Y\" → just Y).
- Fix obvious mis-transcriptions when context makes them clear.
- Preserve the speaker's voice, vocabulary and tone — do not paraphrase or summarize.
- Do not add new content. Do not answer questions in the dictation.
- If the input is already clean, return it unchanged (with punctuation if missing).";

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

    pub fn cleanup(&self, raw: &str) -> Result<String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Ok(String::new());
        }

        let started = std::time::Instant::now();
        let prompt = build_qwen_prompt(SYSTEM_PROMPT, raw);

        let n_ctx = NonZeroU32::new(self.cfg.context_size)
            .ok_or_else(|| anyhow!("context_size must be > 0"))?;
        let ctx_params = LlamaContextParams::default()
            .with_n_ctx(Some(n_ctx))
            .with_n_batch(self.cfg.context_size);

        let mut ctx = self
            .model
            .new_context(&self.backend, ctx_params)
            .context("new llama context")?;

        let tokens = self
            .model
            .str_to_token(&prompt, AddBos::Always)
            .context("tokenize prompt")?;
        let n_prompt = tokens.len();
        if n_prompt as u32 >= self.cfg.context_size {
            anyhow::bail!("Prompt too long ({} tokens) for context ({})", n_prompt, self.cfg.context_size);
        }

        let mut batch = LlamaBatch::new(self.cfg.context_size as usize, 1);
        for (i, token) in tokens.iter().enumerate() {
            let is_last = i == n_prompt - 1;
            batch
                .add(*token, i as i32, &[0], is_last)
                .map_err(|e| anyhow!("batch add: {e:?}"))?;
        }
        ctx.decode(&mut batch).context("initial decode")?;

        // Greedy sampling — fastest, deterministic. Cleanup is not creative writing.
        let mut sampler = LlamaSampler::greedy();

        let mut output = String::new();
        let mut detok_buf: Vec<u8> = Vec::new();
        let mut n_cur = n_prompt as i32;
        let max_new = self.cfg.max_tokens as usize;

        for _ in 0..max_new {
            let token = sampler.sample(&ctx, batch.n_tokens() - 1);
            sampler.accept(token);

            if self.model.is_eog_token(token) {
                break;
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

// ─────────────────────────────────────────────────────────────────────────────
// Lazy-loading manager
// ─────────────────────────────────────────────────────────────────────────────

/// Wraps `Llm` with lazy loading + idle unload so the model only sits in VRAM
/// when needed. Whisper stays loaded eagerly; Qwen loads on first hotkey press
/// (in parallel with the user's speech) and unloads after configurable idle.
pub struct LlmManager {
    cfg: LlmConfig,
    state: watch::Sender<LlmState>,
    last_used: std::sync::Mutex<Instant>,
}

#[derive(Clone)]
enum LlmState {
    Empty,
    Loading,
    Ready(Arc<Llm>),
    Failed,
}

impl LlmManager {
    pub fn new(cfg: LlmConfig) -> Arc<Self> {
        let (tx, _) = watch::channel(LlmState::Empty);
        Arc::new(Self {
            cfg,
            state: tx,
            last_used: std::sync::Mutex::new(Instant::now()),
        })
    }

    pub fn enabled(&self) -> bool {
        self.cfg.enabled
    }

    /// Trigger a background load if not already loaded/loading. Returns immediately.
    /// Called on hotkey press so the model is ready by the time recording ends.
    pub fn prewarm(self: &Arc<Self>) {
        if !self.cfg.enabled {
            return;
        }
        let triggered = self.state.send_if_modified(|s| {
            if matches!(s, LlmState::Empty | LlmState::Failed) {
                *s = LlmState::Loading;
                true
            } else {
                false
            }
        });
        if !triggered {
            return; // already loaded or loading
        }

        let this = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            let started = Instant::now();
            tracing::info!("LLM lazy-load: starting (background)");
            match Llm::load(&this.cfg) {
                Ok(llm) => {
                    tracing::info!(
                        "LLM ready ({}ms)",
                        started.elapsed().as_millis()
                    );
                    let _ = this.state.send(LlmState::Ready(Arc::new(llm)));
                }
                Err(e) => {
                    tracing::error!("LLM load failed: {}", e);
                    let _ = this.state.send(LlmState::Failed);
                }
            }
        });
    }

    /// Run the cleanup pass. Will trigger a load and await if not ready.
    pub async fn cleanup(self: &Arc<Self>, text: &str) -> Result<String> {
        if !self.cfg.enabled {
            return Ok(text.to_string());
        }

        let llm = self.get().await?;
        *self.last_used.lock().unwrap() = Instant::now();

        let text = text.to_string();
        tokio::task::spawn_blocking(move || llm.cleanup(&text)).await?
    }

    async fn get(self: &Arc<Self>) -> Result<Arc<Llm>> {
        // Fast path
        if let LlmState::Ready(llm) = &*self.state.borrow() {
            return Ok(Arc::clone(llm));
        }

        // Trigger load if needed
        self.prewarm();

        // Wait for state transition to Ready or Failed
        let mut rx = self.state.subscribe();
        loop {
            {
                let s = rx.borrow_and_update();
                match &*s {
                    LlmState::Ready(llm) => return Ok(Arc::clone(llm)),
                    LlmState::Failed => return Err(anyhow!("LLM load failed")),
                    _ => {}
                }
            }
            rx.changed()
                .await
                .map_err(|e| anyhow!("LLM state channel closed: {e}"))?;
        }
    }

    /// If the model has been idle longer than `threshold`, drop it from VRAM.
    /// Called by the watchdog task. A `threshold` of 0 disables idle unload.
    pub fn unload_if_idle(self: &Arc<Self>, threshold: Duration) {
        if threshold.is_zero() {
            return;
        }
        let elapsed = self.last_used.lock().unwrap().elapsed();
        if elapsed < threshold {
            return;
        }

        let unloaded = self.state.send_if_modified(|s| {
            if matches!(s, LlmState::Ready(_)) {
                *s = LlmState::Empty;
                true
            } else {
                false
            }
        });
        if unloaded {
            tracing::info!(
                "LLM unloaded from VRAM ({}s idle)",
                elapsed.as_secs()
            );
        }
    }

    /// Spawn the watchdog task that polls idle and unloads when appropriate.
    pub fn spawn_idle_watchdog(self: &Arc<Self>) {
        let threshold = Duration::from_secs(self.cfg.idle_unload_secs);
        if threshold.is_zero() {
            tracing::info!("LLM idle-unload disabled (idle_unload_secs = 0)");
            return;
        }
        let this = Arc::clone(self);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(30));
            loop {
                tick.tick().await;
                this.unload_if_idle(threshold);
            }
        });
    }
}

// llama.cpp sources are thread-safe for shared read access.
// LlamaModel is internally a NonNull<*mut> (not Send by default). The crate
// handles thread safety internally for inference, but we only ever use it from
// spawn_blocking workers anyway.
unsafe impl Send for Llm {}
unsafe impl Sync for Llm {}
