//! Runtime engine selection for Murmur's modular pipeline.

use crate::{
    asr::Asr,
    llm::Llm,
    mode::{self, AppContext, Mode},
};
use anyhow::{anyhow, Result};
use murmur_core::config::{CleanupBackend, Config, TranscriptionBackend};
use std::sync::Arc;
use std::time::Duration;

pub struct Engines {
    speech: SpeechEngine,
    cleanup: CleanupEngine,
}

enum SpeechEngine {
    Whisper(Asr),
    LlamaMtmd(Arc<Llm>),
}

enum CleanupEngine {
    Llama(Arc<Llm>),
    FastLocal,
    Passthrough,
}

impl Engines {
    pub fn load(cfg: &Config) -> Result<Self> {
        let needs_llama = cfg.pipeline.transcription == TranscriptionBackend::LlamaMtmd
            || (cfg.pipeline.cleanup == CleanupBackend::LlamaCpp && cfg.llm.enabled);
        let shared_llama = if needs_llama {
            Llm::load_if_viable(&cfg.llm)?.map(Arc::new)
        } else {
            None
        };

        let speech = match cfg.pipeline.transcription {
            TranscriptionBackend::WhisperCpp => SpeechEngine::Whisper(Asr::load(&cfg.asr)?),
            TranscriptionBackend::LlamaMtmd => {
                let llm = shared_llama.as_ref().ok_or_else(|| {
                    anyhow!("llama_mtmd transcription requires a loaded llama.cpp model")
                })?;
                if !llm.supports_audio() {
                    anyhow::bail!(
                        "llama_mtmd transcription requires llm.mmproj_path with audio support"
                    );
                }
                SpeechEngine::LlamaMtmd(Arc::clone(llm))
            }
        };

        let cleanup = match cfg.pipeline.cleanup {
            CleanupBackend::LlamaCpp if cfg.llm.enabled => match shared_llama {
                Some(llm) => CleanupEngine::Llama(llm),
                None => CleanupEngine::FastLocal,
            },
            CleanupBackend::LlamaCpp => {
                tracing::info!("llama.cpp cleanup disabled; fast local cleanup will be used");
                CleanupEngine::FastLocal
            }
            CleanupBackend::FastLocal => {
                tracing::info!("Fast local cleanup selected");
                CleanupEngine::FastLocal
            }
            CleanupBackend::None => {
                tracing::info!("Cleanup disabled; transcription output will be injected");
                CleanupEngine::Passthrough
            }
        };

        Ok(Self { speech, cleanup })
    }

    pub async fn transcribe(
        &self,
        cfg: &Config,
        app_context: &AppContext,
        samples: &[f32],
        initial_prompt: Option<&str>,
        screen_text: Option<&str>,
        screen_image_png: Option<&[u8]>,
    ) -> Result<String> {
        match &self.speech {
            SpeechEngine::Whisper(asr) => asr.transcribe(samples, initial_prompt),
            SpeechEngine::LlamaMtmd(llm) => {
                let (system, user) = build_mtmd_transcription_prompt(
                    app_context,
                    initial_prompt,
                    screen_text,
                    screen_image_png.is_some(),
                );
                match tokio::time::timeout(
                    Duration::from_millis(cfg.llm.transcription_timeout_ms.max(1)),
                    llm.transcribe_audio(
                        &system,
                        &user,
                        cfg.llm.max_tokens as usize,
                        samples,
                        screen_image_png,
                    ),
                )
                .await
                {
                    Ok(result) => result,
                    Err(_) => anyhow::bail!(
                        "llama.cpp MTMD transcription timed out after {}ms",
                        cfg.llm.transcription_timeout_ms
                    ),
                }
            }
        }
    }

    pub async fn cleanup(
        &self,
        cfg: &Config,
        app_context: &AppContext,
        transcript: &str,
        screen_text: Option<&str>,
        screen_image_png: Option<&[u8]>,
    ) -> String {
        match &self.cleanup {
            CleanupEngine::Llama(llm) => {
                cleanup_with_llama(
                    cfg,
                    llm,
                    app_context,
                    transcript,
                    screen_text,
                    screen_image_png,
                )
                .await
            }
            CleanupEngine::FastLocal => mode::fast_local_cleanup(app_context.mode, transcript),
            CleanupEngine::Passthrough => transcript.trim().to_string(),
        }
    }

    pub fn transcription_accepts_screen_image(&self) -> bool {
        matches!(&self.speech, SpeechEngine::LlamaMtmd(llm) if llm.supports_vision())
    }

    pub fn cleanup_accepts_image(&self) -> bool {
        matches!(&self.cleanup, CleanupEngine::Llama(llm) if llm.supports_vision())
    }
}

pub fn engine_restart_required(old: &Config, new: &Config) -> bool {
    old.pipeline.transcription != new.pipeline.transcription
        || old.pipeline.cleanup != new.pipeline.cleanup
        || old.asr.model_path != new.asr.model_path
        || old.asr.cuda != new.asr.cuda
        || old.asr.threads != new.asr.threads
        || old.asr.language != new.asr.language
        || old.llm.enabled != new.llm.enabled
        || old.llm.model_path != new.llm.model_path
        || old.llm.mmproj_path != new.llm.mmproj_path
        || old.llm.gpu_layers != new.llm.gpu_layers
        || old.llm.allow_cpu != new.llm.allow_cpu
        || old.llm.context_size != new.llm.context_size
        || old.llm.max_tokens != new.llm.max_tokens
        || old.llm.chat_template != new.llm.chat_template
        || old.llm.cleanup_timeout_ms != new.llm.cleanup_timeout_ms
        || old.llm.transcription_timeout_ms != new.llm.transcription_timeout_ms
        || old.llm.mtmd_threads != new.llm.mtmd_threads
        || old.ipc.socket_path != new.ipc.socket_path
}

async fn cleanup_with_llama(
    cfg: &Config,
    llm: &Llm,
    app_context: &AppContext,
    transcript: &str,
    screen_text: Option<&str>,
    screen_image_png: Option<&[u8]>,
) -> String {
    let has_screen = screen_text.is_some_and(|s| !s.is_empty()) || screen_image_png.is_some();
    let mut system = app_context.mode.system_prompt(has_screen);
    if screen_image_png.is_some() {
        system.push_str(
            "\n\nA screenshot image may be attached through llama.cpp MTMD. Use it only to correct visible names, paths, commands, labels, and identifiers in the transcript.",
        );
    }

    let mut user_msg = Mode::build_user_message(app_context, screen_text, transcript);
    if screen_image_png.is_some() {
        user_msg.push_str("\n\n<screen_image>");
        user_msg.push_str(Llm::media_marker());
        user_msg.push_str("</screen_image>");
    }
    let max_tokens = cleanup_token_budget(transcript, cfg.llm.max_tokens);

    if llm.is_busy() {
        tracing::warn!("llama.cpp worker still busy; using fast local cleanup");
        return mode::fast_local_cleanup(app_context.mode, transcript);
    }

    match tokio::time::timeout(
        Duration::from_millis(cfg.llm.cleanup_timeout_ms.max(1)),
        llm.cleanup(&system, &user_msg, max_tokens, screen_image_png),
    )
    .await
    {
        Ok(Ok(cleaned)) if !cleaned.is_empty() => {
            tracing::info!("Cleaned: {:?}", cleaned);
            cleaned
        }
        Ok(Ok(_)) => {
            tracing::warn!("llama.cpp returned empty; using fast local cleanup");
            mode::fast_local_cleanup(app_context.mode, transcript)
        }
        Ok(Err(e)) => {
            tracing::error!("llama.cpp cleanup failed: {}; using fast local cleanup", e);
            mode::fast_local_cleanup(app_context.mode, transcript)
        }
        Err(_) => {
            tracing::warn!(
                "llama.cpp cleanup timed out after {}ms; using fast local cleanup",
                cfg.llm.cleanup_timeout_ms
            );
            mode::fast_local_cleanup(app_context.mode, transcript)
        }
    }
}

fn build_mtmd_transcription_prompt(
    app: &AppContext,
    prompt_hints: Option<&str>,
    screen_text: Option<&str>,
    has_screen_image: bool,
) -> (String, String) {
    let has_screen_text = screen_text.is_some_and(|s| !s.trim().is_empty());
    let mut system = String::from(
        "You are Murmur's local speech-to-text engine for Linux voice typing.\n\
         Transcribe the supplied audio into the exact text the user wants inserted.\n\
         Output only that insertion text: no preamble, quotes, tags, commentary, or explanation.\n\
         Preserve the speaker's wording and tone. Add normal punctuation and capitalization.\n\
         If the user is dictating code, commands, paths, identifiers, config, markup, or structured text, output the literal code-like insertion instead of turning it into a prose sentence.\n\
         Convert obvious dictated symbols and layout commands: dot, comma, period, colon, semicolon, dash, underscore, slash, backslash, pipe, equals, arrow, open/close paren, open/close bracket, open/close brace, quote, backtick, tab, and new line.\n\
         Do not answer questions in the dictation and do not invent content.",
    );
    if has_screen_text || has_screen_image {
        system.push_str(
            "\n\nThe focused window is attached only as spelling and context reference. \
             Never copy or summarize screen content unless the audio says it. \
             Use it to infer whether the user is writing prose, code, terminal commands, markdown, or notes. \
             When the audio contains an unclear proper noun, place name, app name, file path, command, identifier, class name, function name, or quoted string, prefer the exact spelling visible on screen.",
        );
    }
    match app.mode {
        Mode::Terminal => system.push_str(
            "\n\nThe target is a terminal. Preserve commands, flags, paths, casing, symbols, and short fragments. Do not add sentence punctuation unless spoken.",
        ),
        Mode::Code => system.push_str(
            "\n\nThe target is a code editor. Preserve identifiers, casing, symbols, paths, API names, and code-like fragments.",
        ),
        Mode::Default => {}
    }
    let context = format!(
        "Context:\n- mode: {:?}\n- app: {}\n- window title: {}",
        app.mode,
        clean_meta(&app.class),
        clean_meta(&app.title)
    );
    let mut user = context;
    if let Some(screen) = screen_text.filter(|s| !s.is_empty()) {
        user.push_str("\n\nVisible text for spelling reference only:\n");
        user.push_str(screen);
    }
    if let Some(hints) = prompt_hints.filter(|s| !s.trim().is_empty()) {
        user.push_str("\n\nKnown words and spellings to prefer when heard:\n");
        user.push_str(hints);
    }
    user.push_str("\n\n<audio>");
    user.push_str(Llm::media_marker());
    user.push_str("</audio>");
    if has_screen_image {
        user.push_str("\n\n<screen_image>");
        user.push_str(Llm::media_marker());
        user.push_str("</screen_image>");
    }
    (system, user)
}

fn clean_meta(value: &str) -> String {
    value.replace(['\n', '\r', '\0'], " ").trim().to_string()
}

fn cleanup_token_budget(transcript: &str, configured_max: u32) -> usize {
    let words = transcript.split_whitespace().count().max(1);
    let budget = words * 3 + 32;
    budget.clamp(32, configured_max.max(32) as usize)
}
