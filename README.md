# murmur

Local, screen-aware voice typing for Linux. No cloud. No telemetry. Riceable.

> **Status:** early development — scaffolded, not yet functional. See [Roadmap](#roadmap).

---

## What it is

Murmur is a voice typing daemon for Wayland/Hyprland that turns speech into text in any focused window. Unlike Wispr Flow or Vibe Typer, everything runs locally on your hardware — the speech recognition, the cleanup model, the context capture. Nothing leaves your machine.

It's built to fit into a riced desktop. The recording overlay is a native `wlr-layer-shell` surface (not a webview popup), composites with Hyprland blur, and hot-reloads from a TOML theme file without restarting.

---

## Goals

- **100% local** — Whisper for ASR, a local LLM for cleanup. Works offline.
- **Context-aware** — reads what's on your screen (accessibility tree + OCR fallback) and uses it to ground the output. Knows you're in a code editor vs. an email vs. a terminal.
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
  → screen context captured in parallel (AT-SPI / OCR)
hotkey released
  → whisper.cpp transcribes (CUDA)
  → local LLM cleans up (filler words, punctuation, context-aware tone)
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
| Speech recognition | Whisper Large v3 Turbo | ~1.6 GB | always (eager) |
| Cleanup / rewrite | Qwen 2.5 7B Instruct Q4\_K\_M | ~5.5 GB | lazy — loads on first hotkey press, unloads after `idle_unload_secs` |

Both run locally via `whisper.cpp` and `llama.cpp` with CUDA acceleration. Qwen's lazy load runs *while you're speaking*, so by the time Whisper finishes the model is usually ready — no perceived latency on subsequent dictations.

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
style = "pulse"   # pulse | waveform | spectrum | bar | none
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

Full config lives at `$XDG_CONFIG_HOME/murmur/config.toml` (defaults to `~/.config/murmur/config.toml`). All fields are optional — the defaults work out of the box.

```toml
[hotkey]
bind = "SUPER, Space"

[audio]
sample_rate = 16000
max_duration_secs = 120

[asr]
# defaults to ~/.local/share/murmur/models/ggml-large-v3-turbo.bin
cuda = true
language = ""   # empty = auto-detect

[llm]
enabled = true
# defaults to ~/.local/share/murmur/models/qwen2.5-7b-instruct-q4_k_m.gguf
gpu_layers = -1          # -1 = offload all layers
context_size = 4096
max_tokens = 512
idle_unload_secs = 600   # drop model from VRAM after 10 min idle (0 = never)

[overlay]
theme = "catppuccin-mocha"
style = "pulse"
anchor = "bottom_center"
sounds = true

[inject]
method = "wtype"   # wtype | clipboard
```

---

## Roadmap

### v0.1 — walking skeleton ✓
- [x] Hyprland hotkey listener (submap events)
- [x] Audio capture via cpal
- [x] Whisper transcription (CUDA)
- [x] Text injection via wtype
- [x] `wlr-layer-shell` overlay with cava-style spectrum bars + mic icon
- [x] Custom themes (Tommy / Catppuccin / Tokyo Night / Gruvbox / Nord / Rosé Pine)
- [x] Start/stop sound chimes
- [x] `murmurctl status --json` (Waybar)

### v0.2 — cleanup pass (in progress)
- [x] Local LLM integration (Qwen 2.5 7B via llama.cpp + CUDA)
- [x] Filler word removal, punctuation, capitalization
- [x] **Lazy load** — Qwen loads on first hotkey press (in parallel with your speech) and unloads from VRAM after configurable idle. Gaming-friendly.
- [ ] App-aware mode detection (code / email / terminal / chat)
- [ ] `murmurctl tui` dashboard

### v0.3 — sees your screen
- [ ] AT-SPI accessibility tree capture
- [ ] OCR fallback (Tesseract)
- [ ] Context-grounded LLM prompt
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
# Dependencies: Rust 1.75+, CUDA toolkit, wtype, wl-clipboard
cargo build --release
```

CUDA is enabled automatically if `WHISPER_CUDA=1` and `LLAMA_CUDA=1` are set in the build environment.

---

## License

MIT
