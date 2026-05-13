//! Screen OCR for cleanup-time grounding.
//!
//! Uses the `ocrs` crate (pure-Rust OCR engine by Robert Knight, ex-Mozilla).
//! Two `.rten` ONNX-style models — text detection + text recognition — are
//! loaded once at daemon startup and shared via `Arc` to per-press tasks.
//!
//! AT-SPI is the "right" way to read screen content but is effectively dead
//! under Hyprland — even Firefox doesn't register. OCR works for everything
//! (terminals, Electron, native Wayland) at the cost of some latency, hidden
//! by running in parallel with audio capture.
//!
//! The first capture per Wayland session may trigger an xdg-desktop-portal
//! permission prompt; clicking "Always allow" or setting
//! `screencopy { allow_token_by_default = true }` in xdph.conf bypasses it.

use anyhow::{anyhow, Context, Result};
use hyprland::data::{Client, Monitor};
use hyprland::shared::{HyprDataActive, HyprDataActiveOptional};
use murmur_core::config::{ScreenConfig, ScreenContextMode};
use ocrs::{ImageSource, OcrEngine, OcrEngineParams};
use rten::Model;
use std::io::Cursor;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;

#[derive(Debug, Clone, Default)]
pub struct ScreenCapture {
    pub text: Option<String>,
    pub image_png: Option<Vec<u8>>,
}

/// Eagerly-loaded OCR engine. Built at daemon startup, shared via `Arc` to
/// every per-press capture task. `OcrEngine` is `Send + Sync`.
pub struct ScreenOcr {
    engine: OcrEngine,
}

impl ScreenOcr {
    pub fn load(cfg: &ScreenConfig) -> Result<Self> {
        for p in [&cfg.detection_model_path, &cfg.recognition_model_path] {
            if !p.exists() {
                anyhow::bail!(
                    "OCR model missing: {}. Run scripts/fetch-models.sh.",
                    p.display()
                );
            }
        }

        tracing::info!(
            "Loading OCR models from {} + {}",
            cfg.detection_model_path.display(),
            cfg.recognition_model_path.display()
        );
        let detection_model =
            Model::load_file(&cfg.detection_model_path).context("load text-detection.rten")?;
        let recognition_model =
            Model::load_file(&cfg.recognition_model_path).context("load text-recognition.rten")?;

        let engine = OcrEngine::new(OcrEngineParams {
            detection_model: Some(detection_model),
            recognition_model: Some(recognition_model),
            ..Default::default()
        })
        .map_err(|e| anyhow!("ocrs::OcrEngine::new failed: {e}"))?;

        Ok(Self { engine })
    }

    fn recognise(&self, png: &[u8]) -> Result<String> {
        let img = image::load_from_memory(png)
            .context("decode grim PNG")?
            .into_rgb8();
        let dims = img.dimensions();
        let source = ImageSource::from_bytes(img.as_raw(), dims)
            .map_err(|e| anyhow!("ImageSource::from_bytes: {e}"))?;
        let input = self
            .engine
            .prepare_input(source)
            .map_err(|e| anyhow!("engine.prepare_input: {e}"))?;
        let text = self
            .engine
            .get_text(&input)
            .map_err(|e| anyhow!("engine.get_text: {e}"))?;
        Ok(text)
    }
}

pub async fn capture_context(
    ocr: Option<Arc<ScreenOcr>>,
    cfg: ScreenConfig,
    mode: ScreenContextMode,
) -> ScreenCapture {
    if !cfg.enabled || mode == ScreenContextMode::None || std::env::var("MURMUR_NO_SCREEN").is_ok()
    {
        return ScreenCapture::default();
    }

    let wants_ocr = mode.includes_ocr();
    let wants_screenshot = mode.includes_screenshot();
    if wants_ocr && ocr.is_none() {
        tracing::debug!("Screen OCR requested but OCR engine is unavailable");
    }
    if !wants_ocr && !wants_screenshot {
        return ScreenCapture::default();
    }

    let started = std::time::Instant::now();
    let capture_timeout = Duration::from_millis(cfg.capture_timeout_ms.max(1));
    let capture =
        tokio::time::timeout(capture_timeout, grim_capture(cfg.focused_window_only)).await;
    let png = match capture {
        Ok(Ok(b)) if !b.is_empty() => b,
        Ok(Ok(_)) => {
            tracing::warn!("screen capture: grim returned empty PNG");
            return ScreenCapture::default();
        }
        Ok(Err(e)) => {
            tracing::warn!("screen capture: grim failed: {}", e);
            return ScreenCapture::default();
        }
        Err(_) => {
            tracing::warn!(
                "screen capture: grim timed out after {}ms",
                capture_timeout.as_millis()
            );
            return ScreenCapture::default();
        }
    };

    let text = if wants_ocr {
        match ocr {
            Some(ocr) => recognise_with_timeout(ocr, png.clone(), &cfg).await,
            None => None,
        }
    } else {
        None
    };

    let image_png = if wants_screenshot {
        match downscale_png(&png, cfg.screenshot_max_width) {
            Ok(png) => Some(png),
            Err(e) => {
                tracing::warn!("screen capture: screenshot downscale failed: {}", e);
                Some(png)
            }
        }
    } else {
        None
    };

    tracing::info!(
        "Screen context: {} OCR chars, screenshot={}, {}ms",
        text.as_deref().map(str::len).unwrap_or(0),
        image_png.as_ref().map(|png| png.len()).unwrap_or(0),
        started.elapsed().as_millis()
    );

    ScreenCapture { text, image_png }
}

async fn recognise_with_timeout(
    ocr: Arc<ScreenOcr>,
    png: Vec<u8>,
    cfg: &ScreenConfig,
) -> Option<String> {
    let ocr_timeout = Duration::from_millis(cfg.ocr_timeout_ms.max(1));
    let max_chars = cfg.max_chars.max(256);
    let recognised = match tokio::time::timeout(
        ocr_timeout,
        tokio::task::spawn_blocking(move || ocr.recognise(&png)),
    )
    .await
    {
        Ok(Ok(Ok(s))) => s,
        Ok(Ok(Err(e))) => {
            tracing::warn!("screen capture: OCR failed: {}", e);
            return None;
        }
        Ok(Err(e)) => {
            tracing::warn!("screen capture: OCR task panicked: {}", e);
            return None;
        }
        Err(_) => {
            tracing::warn!(
                "screen capture: OCR timed out after {}ms",
                ocr_timeout.as_millis()
            );
            return None;
        }
    };

    let cleaned = squash_whitespace(&recognised);
    if cleaned.is_empty() {
        None
    } else {
        Some(truncate_chars(&cleaned, max_chars))
    }
}

fn downscale_png(png: &[u8], max_width: u32) -> Result<Vec<u8>> {
    let max_width = max_width.max(320);
    let img = image::load_from_memory(png).context("decode screenshot PNG")?;
    if img.width() <= max_width {
        return Ok(png.to_vec());
    }

    let ratio = max_width as f32 / img.width() as f32;
    let height = ((img.height() as f32 * ratio).round() as u32).max(1);
    let resized = img.resize(max_width, height, image::imageops::FilterType::Triangle);
    let mut out = Cursor::new(Vec::new());
    resized.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

async fn grim_capture(focused_window_only: bool) -> Result<Vec<u8>> {
    if focused_window_only {
        if let Some(geometry) = focused_window_geometry() {
            match run_grim(&["-g", &geometry]).await {
                Ok(bytes) if !bytes.is_empty() => return Ok(bytes),
                Ok(_) => tracing::warn!("focused-window grim capture returned empty PNG"),
                Err(e) => tracing::warn!(
                    "focused-window grim capture failed ({}), falling back to monitor",
                    e
                ),
            }
        }
    }

    let mut args = Vec::new();
    if let Some(name) = focused_monitor_name() {
        args.push("-o".to_string());
        args.push(name);
    }
    let arg_refs = args.iter().map(String::as_str).collect::<Vec<_>>();
    run_grim(&arg_refs).await
}

async fn run_grim(args: &[&str]) -> Result<Vec<u8>> {
    let mut cmd = Command::new("grim");
    cmd.args(args);
    let out = cmd
        .arg("-")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await?;
    if !out.status.success() {
        return Err(anyhow!("grim exited {:?}", out.status));
    }
    Ok(out.stdout)
}

fn focused_monitor_name() -> Option<String> {
    Monitor::get_active().ok().map(|m| m.name)
}

fn focused_window_geometry() -> Option<String> {
    let client = Client::get_active().ok().flatten()?;
    let (x, y) = client.at;
    let (w, h) = client.size;
    if w < 32 || h < 32 {
        return None;
    }
    Some(format!("{x},{y} {w}x{h}"))
}

pub fn condense_screen_text(screen_text: &str, transcript: &str, max_chars: usize) -> String {
    let max_chars = max_chars.max(256);
    let keywords = keywords(transcript);
    let mut scored = screen_text
        .lines()
        .map(str::trim)
        .filter(|line| line.chars().count() >= 3)
        .enumerate()
        .map(|(idx, line)| (score_line(line, &keywords), idx, line))
        .collect::<Vec<_>>();

    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));

    let mut selected = scored
        .iter()
        .filter(|(score, idx, _)| *score > 0 || *idx < 8)
        .take(32)
        .map(|(_, idx, line)| (*idx, *line))
        .collect::<Vec<_>>();
    selected.sort_by_key(|(idx, _)| *idx);

    let mut out = String::new();
    for (_, line) in selected {
        if out.contains(line) {
            continue;
        }
        let next_len = out.chars().count() + line.chars().count() + 1;
        if next_len > max_chars {
            break;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(line);
    }

    if out.is_empty() {
        truncate_chars(screen_text, max_chars)
    } else {
        out
    }
}

pub fn whisper_bias_terms(screen_text: &str, max_chars: usize) -> String {
    let mut terms = Vec::new();
    for word in screen_text
        .split(|ch: char| !ch.is_alphanumeric() && !matches!(ch, '_' | '-' | '/' | '.' | ':'))
        .map(str::trim)
        .filter(|w| w.chars().count() >= 4)
    {
        if !terms.iter().any(|t: &String| t.eq_ignore_ascii_case(word)) {
            terms.push(word.to_string());
        }
        if terms.len() >= 48 {
            break;
        }
    }

    truncate_chars(&terms.join(", "), max_chars)
}

fn keywords(text: &str) -> Vec<String> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .map(str::trim)
        .filter(|word| word.chars().count() >= 4)
        .map(str::to_ascii_lowercase)
        .collect()
}

fn score_line(line: &str, keywords: &[String]) -> usize {
    let lower = line.to_ascii_lowercase();
    let mut score = keywords
        .iter()
        .filter(|keyword| lower.contains(keyword.as_str()))
        .count()
        * 4;

    if line.contains('/') || line.contains('.') || line.contains('_') || line.contains('-') {
        score += 2;
    }
    if line.contains("error") || line.contains("warning") || line.contains("TODO") {
        score += 3;
    }
    if line
        .chars()
        .any(|ch| matches!(ch, '{' | '}' | '(' | ')' | '[' | ']' | ';' | '='))
    {
        score += 1;
    }
    score
}

fn squash_whitespace(s: &str) -> String {
    // ocrs returns one chunk separated by newlines for each detected line.
    // Collapse stray inner whitespace runs but keep the line breaks since
    // they're paragraph hints for the LLM.
    let mut out = String::with_capacity(s.len());
    let mut prev_space = true;
    let mut prev_newline = false;
    for ch in s.chars() {
        if ch == '\n' {
            if !prev_newline && !out.is_empty() {
                out.push('\n');
                prev_newline = true;
                prev_space = true;
            }
        } else if ch.is_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
            prev_newline = false;
        }
    }
    out.trim().to_string()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let mut out: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        out.push_str(" [...truncated]");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{condense_screen_text, squash_whitespace, truncate_chars, whisper_bias_terms};

    #[test]
    fn squash_collapses_whitespace_runs() {
        assert_eq!(squash_whitespace("hello   world"), "hello world");
        assert_eq!(squash_whitespace("hello\n\n\nworld"), "hello\nworld");
        assert_eq!(squash_whitespace("  hello\t\tworld  "), "hello world");
    }

    #[test]
    fn squash_preserves_paragraph_hints() {
        assert_eq!(
            squash_whitespace("para one\n\npara two"),
            "para one\npara two"
        );
    }

    #[test]
    fn truncate_chars_does_not_split_utf8() {
        assert_eq!(truncate_chars("åßçdé", 4), "åßçd [...truncated]");
    }

    #[test]
    fn condense_screen_prefers_transcript_terms() {
        let screen = "README\nunrelated line\nsrc/pipeline.rs\nfn cleanup_context()\nother";
        let condensed = condense_screen_text(screen, "fix cleanup context", 120);
        assert!(condensed.contains("cleanup_context"));
    }

    #[test]
    fn whisper_bias_extracts_visible_terms() {
        let terms = whisper_bias_terms("Murmur pipeline.rs cleanup_context", 200);
        assert!(terms.contains("Murmur"));
        assert!(terms.contains("cleanup_context"));
    }
}
