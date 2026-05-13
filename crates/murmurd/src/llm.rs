//! Local llama.cpp runtime for text cleanup and MTMD multimodal transcription.

use anyhow::{anyhow, Context, Result};
use llama_cpp_2::{
    context::params::LlamaContextParams,
    llama_backend::LlamaBackend,
    llama_batch::LlamaBatch,
    model::{params::LlamaModelParams, AddBos, LlamaChatMessage, LlamaChatTemplate, LlamaModel},
    mtmd::{mtmd_default_marker, MtmdBitmap, MtmdContext, MtmdContextParams, MtmdInputText},
    sampling::LlamaSampler,
};
use murmur_core::config::LlmConfig;
use std::ffi::CString;
use std::num::NonZeroU32;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tokio::sync::oneshot;

pub struct Llm {
    request_tx: std::sync::mpsc::Sender<Request>,
    busy: Arc<AtomicBool>,
    capabilities: LlmCapabilities,
}

#[derive(Debug, Clone, Copy, Default)]
struct LlmCapabilities {
    vision: bool,
    audio: bool,
}

struct Request {
    system_prompt: String,
    user_message: String,
    max_tokens: usize,
    media: Vec<MediaInput>,
    response_tx: oneshot::Sender<Result<String, String>>,
}

enum MediaInput {
    ImagePng(Vec<u8>),
    AudioPcm(Vec<f32>),
}

struct LlmEngine {
    backend: LlamaBackend,
    model: LlamaModel,
    chat_template: Option<LlamaChatTemplate>,
    mtmd: Option<MtmdContext>,
    cfg: LlmConfig,
}

impl Llm {
    pub fn load_if_viable(cfg: &LlmConfig) -> Result<Option<Self>> {
        let cuda_enabled = crate::gpu::cuda_enabled("LLM", cfg.gpu_layers != 0);
        let allow_cpu = cfg.allow_cpu || std::env::var_os("MURMUR_ALLOW_CPU_LLM").is_some();

        if !cuda_enabled && !allow_cpu {
            tracing::warn!(
                "llama.cpp disabled for this run: no usable CUDA GPU. Fast local cleanup will be used. Set llm.allow_cpu=true or MURMUR_ALLOW_CPU_LLM=1 to force CPU llama.cpp."
            );
            return Ok(None);
        }

        if !cuda_enabled && allow_cpu {
            tracing::warn!("llama.cpp will run on CPU and may be slow");
        }

        tracing::info!("Loading llama.cpp model...");
        Self::load_with_accel(cfg, cuda_enabled).map(Some)
    }

    fn load_with_accel(cfg: &LlmConfig, cuda_enabled: bool) -> Result<Self> {
        let cfg = cfg.clone();
        let (request_tx, request_rx) = std::sync::mpsc::channel::<Request>();
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel(1);
        let busy = Arc::new(AtomicBool::new(false));
        let worker_busy = Arc::clone(&busy);

        std::thread::Builder::new()
            .name("murmur-llm".into())
            .spawn(move || {
                let engine = match LlmEngine::load(&cfg, cuda_enabled) {
                    Ok(engine) => {
                        let capabilities = engine.capabilities();
                        let _ = ready_tx.send(Ok(capabilities));
                        engine
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e.to_string()));
                        return;
                    }
                };

                while let Ok(request) = request_rx.recv() {
                    let result = engine
                        .complete(
                            &request.system_prompt,
                            &request.user_message,
                            request.max_tokens,
                            request.media,
                        )
                        .map_err(|e| e.to_string());
                    worker_busy.store(false, Ordering::Release);
                    let _ = request.response_tx.send(result);
                }
            })
            .context("spawn llama.cpp worker")?;

        match ready_rx
            .recv()
            .context("wait for llama.cpp worker startup")?
        {
            Ok(capabilities) => Ok(Self {
                request_tx,
                busy,
                capabilities,
            }),
            Err(e) => Err(anyhow!(e)),
        }
    }

    pub fn media_marker() -> &'static str {
        mtmd_default_marker()
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::Acquire)
    }

    pub fn supports_vision(&self) -> bool {
        self.capabilities.vision
    }

    pub fn supports_audio(&self) -> bool {
        self.capabilities.audio
    }

    pub async fn cleanup(
        &self,
        system_prompt: &str,
        user_message: &str,
        max_tokens: usize,
        image_png: Option<&[u8]>,
    ) -> Result<String> {
        let media = image_png
            .map(|png| vec![MediaInput::ImagePng(png.to_vec())])
            .unwrap_or_default();
        self.request(system_prompt, user_message, max_tokens, media)
            .await
    }

    pub async fn transcribe_audio(
        &self,
        system_prompt: &str,
        user_message: &str,
        max_tokens: usize,
        samples: &[f32],
        screen_image_png: Option<&[u8]>,
    ) -> Result<String> {
        let mut media = vec![MediaInput::AudioPcm(samples.to_vec())];
        if let Some(png) = screen_image_png {
            media.push(MediaInput::ImagePng(png.to_vec()));
        }
        self.request(system_prompt, user_message, max_tokens, media)
            .await
    }

    async fn request(
        &self,
        system_prompt: &str,
        user_message: &str,
        max_tokens: usize,
        media: Vec<MediaInput>,
    ) -> Result<String> {
        self.busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| anyhow!("llama.cpp worker is still processing the previous request"))?;

        let (response_tx, response_rx) = oneshot::channel();
        if self
            .request_tx
            .send(Request {
                system_prompt: system_prompt.to_string(),
                user_message: user_message.to_string(),
                max_tokens,
                media,
                response_tx,
            })
            .is_err()
        {
            self.busy.store(false, Ordering::Release);
            anyhow::bail!("llama.cpp worker stopped");
        }

        let response = response_rx.await.context("wait for llama.cpp response");
        if response.is_err() {
            self.busy.store(false, Ordering::Release);
        }

        match response? {
            Ok(text) => Ok(text),
            Err(e) => Err(anyhow!(e)),
        }
    }
}

impl LlmEngine {
    fn load(cfg: &LlmConfig, cuda_enabled: bool) -> Result<Self> {
        if !cfg.model_path.exists() {
            anyhow::bail!(
                "llama.cpp model not found at {}. Run scripts/fetch-models.sh or update llm.model_path.",
                cfg.model_path.display()
            );
        }

        if let Some(mmproj) = &cfg.mmproj_path {
            if !mmproj.exists() {
                anyhow::bail!("llama.cpp mmproj not found at {}", mmproj.display());
            }
        }

        tracing::info!("Initializing llama.cpp backend");
        let backend = LlamaBackend::init().context("init llama backend")?;

        let model_params = if !cuda_enabled {
            LlamaModelParams::default().with_n_gpu_layers(0)
        } else if cfg.gpu_layers < 0 {
            LlamaModelParams::default().with_n_gpu_layers(u32::MAX)
        } else {
            LlamaModelParams::default().with_n_gpu_layers(cfg.gpu_layers as u32)
        };

        tracing::info!("Loading llama.cpp model from {}", cfg.model_path.display());
        let model = LlamaModel::load_from_file(&backend, &cfg.model_path, &model_params)
            .context("load llama model")?;

        let chat_template = if cfg.chat_template.trim().is_empty() {
            match model.chat_template(None) {
                Ok(template) => Some(template),
                Err(e) => {
                    tracing::warn!("Model has no baked chat template ({e}); using ChatML fallback");
                    None
                }
            }
        } else {
            Some(
                LlamaChatTemplate::new(&cfg.chat_template)
                    .context("parse configured chat_template")?,
            )
        };

        let mtmd = cfg
            .mmproj_path
            .as_ref()
            .map(|mmproj| {
                let mmproj = mmproj
                    .to_str()
                    .ok_or_else(|| anyhow!("mmproj_path is not valid UTF-8"))?;
                let params = MtmdContextParams {
                    use_gpu: cuda_enabled,
                    n_threads: cfg.mtmd_threads.max(1),
                    media_marker: CString::new(mtmd_default_marker())
                        .context("create MTMD media marker")?,
                    ..Default::default()
                };
                MtmdContext::init_from_file(mmproj, &model, &params)
                    .map_err(|e| anyhow!("init MTMD context: {e}"))
            })
            .transpose()?;

        if let Some(mtmd) = &mtmd {
            tracing::info!(
                "llama.cpp MTMD ready (vision={}, audio={}, sample_rate={:?})",
                mtmd.support_vision(),
                mtmd.support_audio(),
                mtmd.get_audio_sample_rate()
            );
        }
        tracing::info!("llama.cpp model loaded");

        Ok(Self {
            backend,
            model,
            chat_template,
            mtmd,
            cfg: cfg.clone(),
        })
    }

    fn capabilities(&self) -> LlmCapabilities {
        self.mtmd
            .as_ref()
            .map(|mtmd| LlmCapabilities {
                vision: mtmd.support_vision(),
                audio: mtmd.support_audio(),
            })
            .unwrap_or_default()
    }

    fn complete(
        &self,
        system_prompt: &str,
        user_message: &str,
        max_tokens: usize,
        media: Vec<MediaInput>,
    ) -> Result<String> {
        let user_message = user_message.trim();
        if user_message.is_empty() {
            return Ok(String::new());
        }

        let prompt = self.build_prompt(system_prompt, user_message)?;
        if media.is_empty() {
            self.complete_text(&prompt, user_message.len(), max_tokens)
        } else {
            self.complete_mtmd(&prompt, user_message.len(), max_tokens, media)
        }
    }

    fn build_prompt(&self, system_prompt: &str, user_message: &str) -> Result<String> {
        if let Some(template) = &self.chat_template {
            match self.apply_chat_template_with_system(template, system_prompt, user_message) {
                Ok(prompt) => return Ok(prompt),
                Err(e) => {
                    tracing::debug!("llama.cpp chat template rejected system+user messages: {e:#}");
                }
            }

            match self.apply_chat_template_user_only(template, system_prompt, user_message) {
                Ok(prompt) => return Ok(prompt),
                Err(e) => {
                    tracing::warn!(
                        "llama.cpp chat template failed; using manual prompt fallback: {e:#}"
                    );
                }
            }
        }

        Ok(self.build_manual_prompt(system_prompt, user_message))
    }

    fn apply_chat_template_with_system(
        &self,
        template: &LlamaChatTemplate,
        system_prompt: &str,
        user_message: &str,
    ) -> Result<String> {
        let messages = vec![
            LlamaChatMessage::new("system".into(), system_prompt.to_string())
                .context("build system chat message")?,
            LlamaChatMessage::new("user".into(), user_message.to_string())
                .context("build user chat message")?,
        ];
        self.model
            .apply_chat_template(template, &messages, true)
            .context("apply llama.cpp chat template with system message")
    }

    fn apply_chat_template_user_only(
        &self,
        template: &LlamaChatTemplate,
        system_prompt: &str,
        user_message: &str,
    ) -> Result<String> {
        let merged = format!("Instructions:\n{system_prompt}\n\nUser input:\n{user_message}");
        let messages = vec![LlamaChatMessage::new("user".into(), merged)
            .context("build merged user chat message")?];
        self.model
            .apply_chat_template(template, &messages, true)
            .context("apply llama.cpp chat template with merged user message")
    }

    fn build_manual_prompt(&self, system_prompt: &str, user_message: &str) -> String {
        let model_name = self
            .cfg
            .model_path
            .file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();

        if model_name.contains("gemma") {
            build_gemma_prompt(system_prompt, user_message)
        } else {
            build_chatml_prompt(system_prompt, user_message)
        }
    }

    fn complete_text(&self, prompt: &str, input_chars: usize, max_tokens: usize) -> Result<String> {
        let started = std::time::Instant::now();
        tracing::debug!("llama.cpp text completion: enter ({} chars)", input_chars);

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
            .str_to_token(prompt, AddBos::Always)
            .context("tokenize prompt")?;
        let n_prompt = tokens.len();
        if n_prompt as u32 >= self.cfg.context_size {
            anyhow::bail!(
                "Prompt too long ({} tokens) for context ({})",
                n_prompt,
                self.cfg.context_size
            );
        }

        let mut batch = LlamaBatch::new(self.cfg.context_size as usize, 1);
        for (i, token) in tokens.iter().enumerate() {
            let is_last = i == n_prompt - 1;
            batch
                .add(*token, i as i32, &[0], is_last)
                .map_err(|e| anyhow!("batch add: {e:?}"))?;
        }
        ctx.decode(&mut batch).context("initial decode")?;

        let cleaned = self.generate(&mut ctx, n_prompt as i32, max_tokens)?;
        tracing::info!(
            "llama.cpp completion: {}ms, {} -> {} chars",
            started.elapsed().as_millis(),
            input_chars,
            cleaned.len()
        );
        Ok(cleaned)
    }

    fn complete_mtmd(
        &self,
        prompt: &str,
        input_chars: usize,
        max_tokens: usize,
        media: Vec<MediaInput>,
    ) -> Result<String> {
        let mtmd = self
            .mtmd
            .as_ref()
            .ok_or_else(|| anyhow!("llama.cpp MTMD requested without llm.mmproj_path"))?;
        let started = std::time::Instant::now();

        let mut bitmaps = Vec::with_capacity(media.len());
        for item in media {
            match item {
                MediaInput::ImagePng(png) => {
                    if !mtmd.support_vision() {
                        anyhow::bail!("configured mmproj does not support vision input");
                    }
                    bitmaps.push(
                        MtmdBitmap::from_buffer(mtmd, &png)
                            .map_err(|e| anyhow!("load screenshot bitmap for MTMD: {e}"))?,
                    );
                }
                MediaInput::AudioPcm(samples) => {
                    if !mtmd.support_audio() {
                        anyhow::bail!("configured mmproj does not support audio input");
                    }
                    bitmaps.push(
                        MtmdBitmap::from_audio_data(&samples)
                            .map_err(|e| anyhow!("load audio bitmap for MTMD: {e}"))?,
                    );
                }
            }
        }

        let n_ctx = NonZeroU32::new(self.cfg.context_size)
            .ok_or_else(|| anyhow!("context_size must be > 0"))?;
        let ctx_params = LlamaContextParams::default()
            .with_n_ctx(Some(n_ctx))
            .with_n_batch(self.cfg.context_size)
            .with_n_threads(self.cfg.mtmd_threads.max(1))
            .with_n_threads_batch(self.cfg.mtmd_threads.max(1));
        let mut ctx = self
            .model
            .new_context(&self.backend, ctx_params)
            .context("new llama MTMD context")?;

        let bitmap_refs = bitmaps.iter().collect::<Vec<_>>();
        let chunks = mtmd
            .tokenize(
                MtmdInputText {
                    text: prompt.to_string(),
                    add_special: true,
                    parse_special: true,
                },
                &bitmap_refs,
            )
            .map_err(|e| anyhow!("tokenize MTMD prompt: {e}"))?;

        let n_prompt = chunks.total_positions().max(chunks.total_tokens() as i32);
        if n_prompt as u32 >= self.cfg.context_size {
            anyhow::bail!(
                "MTMD prompt too long ({} positions) for context ({})",
                n_prompt,
                self.cfg.context_size
            );
        }

        let n_past = chunks
            .eval_chunks(
                mtmd,
                &ctx,
                0,
                0,
                self.cfg.context_size.min(i32::MAX as u32) as i32,
                true,
            )
            .map_err(|e| anyhow!("eval MTMD chunks: {e}"))?;

        let cleaned = self.generate(&mut ctx, n_past, max_tokens)?;
        tracing::info!(
            "llama.cpp MTMD completion: {}ms, {} -> {} chars",
            started.elapsed().as_millis(),
            input_chars,
            cleaned.len()
        );
        Ok(cleaned)
    }

    fn generate(
        &self,
        ctx: &mut llama_cpp_2::context::LlamaContext<'_>,
        mut n_past: i32,
        max_tokens: usize,
    ) -> Result<String> {
        let mut sampler = LlamaSampler::greedy();
        let mut batch = LlamaBatch::new(1, 1);
        let mut output = String::new();
        let mut detok_buf: Vec<u8> = Vec::new();
        let max_new = max_tokens.clamp(16, self.cfg.max_tokens as usize);

        for _ in 0..max_new {
            let token = sampler.sample(ctx, -1);
            sampler.accept(token);

            if self.model.is_eog_token(token) {
                break;
            }

            let bytes = self
                .model
                .token_to_piece_bytes(token, 32, false, None)
                .map_err(|e| anyhow!("token_to_piece_bytes: {e:?}"))?;
            detok_buf.extend_from_slice(&bytes);

            if let Ok(s) = std::str::from_utf8(&detok_buf) {
                output.push_str(s);
                detok_buf.clear();
            }

            if contains_stop_marker(&output) {
                break;
            }

            batch.clear();
            batch
                .add(token, n_past, &[0], true)
                .map_err(|e| anyhow!("batch add gen: {e:?}"))?;
            n_past += 1;
            ctx.decode(&mut batch).context("gen decode")?;
        }

        Ok(strip_model_wrappers(&output))
    }
}

fn build_chatml_prompt(system: &str, user: &str) -> String {
    format!(
        "<|im_start|>system\n{system}<|im_end|>\n<|im_start|>user\n{user}<|im_end|>\n<|im_start|>assistant\n"
    )
}

fn build_gemma_prompt(system: &str, user: &str) -> String {
    format!(
        "<bos><start_of_turn>user\nInstructions:\n{system}\n\nUser input:\n{user}<end_of_turn>\n<start_of_turn>model\n"
    )
}

fn contains_stop_marker(output: &str) -> bool {
    STOP_MARKERS.iter().any(|marker| output.contains(marker))
}

fn strip_model_wrappers(output: &str) -> String {
    let mut cleaned = output.trim().trim_matches('"').trim().to_string();
    if let Some(idx) = STOP_MARKERS
        .iter()
        .filter_map(|marker| cleaned.find(marker))
        .min()
    {
        cleaned.truncate(idx);
    }
    for marker in STOP_MARKERS {
        cleaned = cleaned.replace(marker, "");
    }
    cleaned.trim().to_string()
}

const STOP_MARKERS: &[&str] = &[
    "<|im_end|>",
    "<end_of_turn>",
    "</end_of_turn>",
    "<start_of_turn>",
    "</start_of_turn>",
    "</staroturn>",
    "<|end_of_text|>",
    "</s>",
];
