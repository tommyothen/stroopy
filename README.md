# murmur

Local, screen-aware voice typing for Linux. No cloud. No telemetry. Riceable.

> **Status:** early development — scaffolded, not yet functional. See [Roadmap](#roadmap).

---

## What it is

Murmur is a voice typing daemon for Wayland/Hyprland that turns speech into text in any focused window. Unlike Wispr Flow or Vibe Typer, everything runs locally on your hardware — the speech recognition, the cleanup model, the context capture. Nothing leaves your machine.

It's built to fit into a riced desktop. The recording overlay is a native `wlr-layer-shell` surface (not a webview popup), composites with Hyprland blur, and hot-reloads from a TOML theme file without restarting.

---

## Goals

- **100% local** — llama.cpp models for transcription, multimodal context, and cleanup. Works offline.
- **Gemma-first on desktop** — the default profile uses Gemma 4 E4B MTMD so one model can hear audio, use a screenshot from the focused window, and write the final text.
- **Context-aware** — captures the focused window and uses it to ground the output. Split fallback profiles can still use OCR on weaker machines.
- **Riceable** — layer-shell overlay, 5 built-in themes, hot-reload config, Waybar/eww integration.
- **Smart over time** — a local knowledge bank learns your vocabulary, jargon, and style. Corrections feed back in.
- **Keyboard-first** — `murmurctl` covers everything. The Tauri GUI is optional.

---

## How it works

Hold your hotkey → speak → release. That's it.

Under the hood:

```
hotkey pressed
  → audio capture starts (cpal, 16kHz mono)
  → focused-window screenshot captured in parallel
hotkey released
  → llama.cpp MTMD Gemma 4 transcribes from audio + screen context
  → optional cleanup/split pipeline applies profile-specific cleanup
  → text injected at cursor via wtype
```

Target latency: **< 800ms** from key-up to text on screen for a 5-second utterance on an 8GB+ NVIDIA GPU.

---

## Architecture

Three binaries, one daemon:

```
murmurd          — the engine (hotkey, audio, ASR, LLM, injection, IPC)
murmur-overlay   — recording overlay (wlr-layer-shell, iced, GPU-rendered)
murmurctl        — CLI + TUI (status, config, knowledge bank, Waybar module)
```

The overlay is a separate process — kill and replace it with your own if you want, as long as it speaks the IPC event stream.

---

## Models

| Role | Model | VRAM held | When |
|---|---|---|---|
| Multimodal transcription | Gemma 4 E4B Instruct GGUF + mmproj | quant-dependent | default desktop profile |
| Split fallback ASR | Whisper Large v3 Turbo | ~1.6 GB | opt-in fallback |
| Split fallback cleanup | Qwen 2.5 7B Instruct Q4\_K\_M (sharded) | ~4.4 GB | opt-in fallback |
| Low-end fallback | Whisper Base English + Qwen 2.5 0.5B Q4\_K\_M | small | Chromebook profile |

The default desktop path runs locally through `llama.cpp` with CUDA acceleration and does not require Ollama or the Hugging Face CLI. The fetch script uses `curl` to download a llama.cpp-ready Gemma GGUF and matching `mmproj`; set `MURMUR_FETCH_SPLIT=1` only if you also want the older Whisper/Qwen/OCR fallback assets.

```bash
./scripts/fetch-models.sh
```

---

## Themes

Ships five built-in presets:

| Key | Theme |
|---|---|
| `catppuccin-mocha` | Catppuccin Mocha (default) |
| `tokyo-night` | Tokyo Night |
| `gruvbox` | Gruvbox Dark |
| `nord` | Nord |
| `rose-pine` | Rosé Pine |

Set in `~/.config/murmur/config.toml`:

```toml
[overlay]
theme = "tokyo-night"
style = "pulse"   # pulse/compact spectrum | waveform | spectrum | bar | none
anchor = "bottom_center"
opacity = 0.92
```

Changes hot-reload — no restart needed.

To use a custom theme, point `theme` at a TOML file path or drop a file in `~/.config/murmur/themes/mytheme.toml`.

---

## Hyprland setup

```ini
# ~/.config/hypr/hyprland.conf
bind  = SUPER, grave, submap, murmur_record

submap = murmur_record
bind  = , catchall, submap, reset
bindr = SUPER, grave, submap, reset
submap = reset
```

Hold `Super+Space` to record, release to transcribe. The key combo is configurable.

---

## Waybar module

```json
"custom/murmur": {
    "exec": "murmurctl status --json",
    "interval": 1,
    "return-type": "json",
    "on-click": "murmurctl stop"
}
```

Add CSS classes `#custom-murmur.idle`, `.recording`, `.processing`, `.offline` to your Waybar stylesheet.

---

## Config

Full config lives at `$XDG_CONFIG_HOME/murmur/config.toml` (defaults to `~/.config/murmur/config.toml`). Murmur loads that file first, then overlays an optional profile from `~/.config/murmur/profiles/<name>.toml`. Generate a starter config and profiles with:

```bash
murmurctl config init
```

Use `MURMUR_PROFILE=chromebook murmurd` to temporarily override the active profile.

```toml
[pipeline]
profile = "desktop-gemma4"
transcription = "llama_mtmd"        # whisper_cpp | llama_mtmd
cleanup = "none"                    # llama_cpp | fast_local | none
screen_context = "screenshot"       # none | ocr | screenshot | ocr_and_screenshot

[hotkey]
bind = "SUPER, Space"

[audio]
sample_rate = 16000
max_duration_secs = 120

[asr]
# Used by whisper_cpp / split profiles only.
cuda = true
language = ""   # empty = auto-detect

[llm]
enabled = true
# For Gemma 4 MTMD, point these at a llama.cpp-ready GGUF and matching mmproj.
model_path = "~/.local/share/murmur/models/gemma-4-E4B-it.Q4_K_M.gguf"
mmproj_path = "~/.local/share/murmur/models/gemma-4-E4B-it.mmproj-Q8_0.gguf"
gpu_layers = -1          # -1 = offload all layers
allow_cpu = false
context_size = 8192
max_tokens = 192
chat_template = ""       # empty = use GGUF-baked template
cleanup_timeout_ms = 2500
transcription_timeout_ms = 7000
mtmd_threads = 4

[screen]
enabled = true
focused_window_only = true
max_chars = 1600
capture_timeout_ms = 900
ocr_timeout_ms = 5000
completion_wait_ms = 250
screenshot_max_width = 1280

[knowledge]
enabled = true
# defaults to ~/.local/share/murmur/knowledge/vocabulary.json
max_prompt_terms = 64
max_entries = 2000
min_count = 1

[overlay]
theme = "catppuccin-mocha"
style = "pulse"
anchor = "bottom_center"
sounds = true

[inject]
method = "wtype"   # wtype | clipboard
```

Bundled profiles:

- `desktop-gemma4`: one llama.cpp MTMD Gemma 4 model for audio + focused-window screenshot context.
- `local-split`: Whisper + llama.cpp Qwen + OCR, all in-process.
- `chromebook`: CPU Whisper Base English + Qwen 2.5 0.5B cleanup + OCR-only context.

The official Google Gemma 4 Hugging Face collection provides the source weights. llama.cpp needs GGUF, so Murmur's fetch script currently points at a llama.cpp-ready Gemma 4 E4B GGUF repo by default. You can override `MURMUR_GEMMA4_REPO`, `MURMUR_GEMMA4_MODEL`, and `MURMUR_GEMMA4_MMPROJ` if you want another quantization or your own conversion.

Murmur also keeps a local learned vocabulary at `~/.local/share/murmur/knowledge/vocabulary.json`.
Successful insertions teach it names, places, code identifiers, paths, and other repeated terms; the highest-signal terms are fed back into future transcription prompts.

---

## Roadmap

### v0.1 — walking skeleton ✓
- [x] Hyprland hotkey listener (submap events)
- [x] Audio capture via cpal
- [x] Whisper transcription (CUDA)
- [x] Text injection via wtype
- [x] `wlr-layer-shell` overlay with rounded spectrum styles and mic icon
- [x] Custom themes (Murmur / Catppuccin / Tokyo Night / Gruvbox / Nord / Rosé Pine)
- [x] Start/stop sound chimes
- [x] `murmurctl status --json` (Waybar)

### v0.2 — cleanup pass (in progress)
- [x] Local LLM integration via llama.cpp + CUDA
- [x] Filler word removal, punctuation, capitalization
- [x] App-aware mode detection — Hyprland WM-class drives a per-mode system prompt (default / code / terminal)
- [x] Modular engine selection for Whisper/Qwen split and Gemma MTMD profiles
- [x] Local learned vocabulary for repeated words and identifiers
- [ ] `murmurctl tui` dashboard

### v0.3 — sees your screen
- [ ] AT-SPI accessibility tree capture
- [x] Focused-window screenshot capture for MTMD profiles
- [x] OCR fallback with ocrs for split profiles
- [ ] Context-grounded multimodal prompt tuning
- [ ] Voice commands ("new line", "scratch that", "rewrite formally")

### v0.4 — knows your stuff
- [ ] Local knowledge bank (LanceDB + fastembed)
- [ ] Custom vocabulary (biases Whisper + LLM)
- [ ] Auto-learn from corrections
- [ ] Style mirroring from past output
- [ ] Tauri UI for knowledge bank management

### v1.0 — polish
- [ ] Streaming transcript partials in overlay
- [ ] Cross-compositor support (Sway, KDE, GNOME, X11)
- [ ] AppImage / Flatpak / `cargo install`
- [ ] Pre/post-transcribe plugin hooks

---

## Building

```bash
# Dependencies: Rust 1.75+, wtype, wl-clipboard
cargo build --release

# With CUDA acceleration
cargo build --release -p murmurd --features cuda
cargo build --release -p murmur-overlay -p murmurctl
```

`scripts/build-env.sh` prepares a CUDA-compatible compiler environment; CUDA itself is enabled through the `murmurd/cuda` Cargo feature. If `nvidia-smi -L` fails in the same shell that starts `murmurd`, Murmur will use CPU fallback and log that CUDA is not visible.

---

## License

MIT
