# murmur

Local, screen-aware voice typing for Linux. No cloud. No telemetry.

> Status: experimental but usable on Hyprland. The current default path is a
> local llama.cpp multimodal Gemma pipeline for higher-end NVIDIA desktops.
> v0.4 focuses on install, diagnostics, and daily-driver controls.

## What It Is

Murmur is a local voice typing daemon for Wayland/Hyprland. Hold a hotkey,
speak, release, and Murmur inserts text into the focused app.

The goal is not just raw transcription. Murmur is meant to understand the
surface you are typing into: prose, notes, terminals, code editors, config
files, markdown, and app-specific words. Everything runs locally.

## Current Default Pipeline

The desktop default is `desktop-gemma4`:

```text
hotkey press
  -> detect focused Hyprland window
  -> capture audio
  -> capture focused-window screenshot
hotkey release
  -> llama.cpp MTMD Gemma 4 E4B transcribes audio + screenshot
  -> sanitize leaked model markers / prompt metadata
  -> learn useful words from successful insertions
  -> inject text with wtype, or clipboard fallback
```

The default profile does not use OCR. OCR is still available for split fallback
profiles, but it is not on the hot path because Wayland screenshot/OCR behavior
varies by compositor and target app.

## Install

Murmur is still source-installed for now, but the install path is no longer a
pile of one-off commands.

Host packages you need:

- Rust toolchain
- `wtype`
- `wl-clipboard`
- `grim`
- Hyprland
- CUDA toolkit if you want GPU builds

```bash
./scripts/install.sh
```

The installer:

- detects NVIDIA/CUDA and builds the right release binaries
- installs `murmur`, `murmurctl`, `murmurd`, and `murmur-overlay` to `~/.local/bin`
- installs helper scripts under `~/.local/share/murmur`
- writes `~/.config/systemd/user/murmurd.service`
- runs `murmur init`, which probes your hardware and chooses a profile

Common install variants:

```bash
./scripts/install.sh --fetch-models
./scripts/install.sh --profile desktop-gemma4 --fetch-models
./scripts/install.sh --profile chromebook --split-models
./scripts/install.sh --no-cuda --no-service
```

After install:

```bash
murmur doctor
murmur start
```

If `~/.local/bin` is not in your shell PATH, either add it or run the installed
binary directly as `~/.local/bin/murmur`.

## First-Run Guide

`murmur init` is the guided setup entrypoint. It checks CPU threads, system
memory, NVIDIA GPU/VRAM, and whether you are inside Hyprland. Then it writes
`~/.config/murmur/config.toml` plus bundled profiles under
`~/.config/murmur/profiles`.

Profile recommendations:

- `desktop-gemma4`: NVIDIA GPU with at least 8 GiB VRAM. Gemma 4 MTMD handles audio plus screenshot context.
- `local-split`: smaller NVIDIA GPUs. Whisper transcribes, Qwen cleans up, OCR provides text context.
- `chromebook`: no large NVIDIA GPU. Smaller CPU-oriented split profile.

Useful commands:

```bash
murmur init --force
murmur init --profile chromebook --force
murmur init --fetch-models
murmur doctor
```

## Daily Driver Commands

```bash
murmur status
murmur start
murmur restart
murmur stop-daemon
murmur logs
murmur doctor
murmur debug-bundle
```

`murmur stop` still means "stop the current recording". Use `murmur stop-daemon`
when you want to stop the background service.

`murmur debug-bundle` writes a local diagnostics directory under
`~/.local/share/murmur/debug`. It omits journald logs by default because logs may
contain dictated text. Add `--include-logs` only when you need that detail.

## Model Fetching

Model fetching uses `curl`, not Ollama and not the Hugging Face CLI.

From an installed build:

```bash
murmur models fetch
murmur models fetch --split
```

From the source tree:

```bash
./scripts/fetch-models.sh
./scripts/fetch-models.sh --split
```

Default downloads:

- `gemma-4-E4B-it.Q4_K_M.gguf`
- `gemma-4-E4B-it.mmproj-Q8_0.gguf`

The default repo can be overridden:

```bash
MURMUR_GEMMA4_REPO=some/repo \
MURMUR_GEMMA4_MODEL=model.gguf \
MURMUR_GEMMA4_MMPROJ=mmproj.gguf \
./scripts/fetch-models.sh
```

The split bundle adds Whisper, Qwen, and OCR model files for lower-end fallback
profiles.

## Profiles

Murmur loads `~/.config/murmur/config.toml`, then overlays
`~/.config/murmur/profiles/<profile>.toml`.

Bundled profiles:

- `desktop-gemma4`: llama.cpp MTMD Gemma 4 for audio + focused-window screenshot.
- `local-split`: Whisper ASR + llama.cpp Qwen cleanup + OCR.
- `chromebook`: smaller CPU-oriented Whisper + tiny Qwen cleanup + OCR.

Temporary override:

```bash
MURMUR_PROFILE=chromebook cargo run -p murmurd
```

Profile commands:

```bash
murmur profiles list
murmur profiles current
murmur profiles use desktop-gemma4
```

## Config

Config helpers:

```bash
murmur config path
murmur config edit
```

Starter config:

```toml
[pipeline]
profile = "desktop-gemma4"
transcription = "llama_mtmd"  # whisper_cpp | llama_mtmd
cleanup = "none"              # llama_cpp | fast_local | none
screen_context = "screenshot" # none | ocr | screenshot | ocr_and_screenshot

[hotkey]
bind = "SUPER, Space"

[audio]
sample_rate = 16000
max_duration_secs = 120

[llm]
enabled = true
model_path = "~/.local/share/murmur/models/gemma-4-E4B-it.Q4_K_M.gguf"
mmproj_path = "~/.local/share/murmur/models/gemma-4-E4B-it.mmproj-Q8_0.gguf"
gpu_layers = -1
allow_cpu = false
context_size = 8192
max_tokens = 192
chat_template = ""
cleanup_timeout_ms = 2500
transcription_timeout_ms = 7000
mtmd_threads = 4

[screen]
enabled = true
focused_window_only = true
capture_timeout_ms = 900
completion_wait_ms = 250
screenshot_max_width = 1280

[knowledge]
enabled = true
max_prompt_terms = 64
max_entries = 2000
min_count = 1

[overlay]
theme = "murmur"
style = "spectrum"
anchor = "bottom_center"
sounds = true

[inject]
method = "wtype" # wtype | clipboard
```

## Local Vocabulary Memory

Murmur keeps a local learned vocabulary at:

```text
~/.local/share/murmur/knowledge/vocabulary.json
```

After successful insertions, it stores useful words, names, places, paths, and
code identifiers. On later recordings, the highest-signal terms are included in
the transcription prompt so Gemma has more context than just the current screen.

This is intentionally simple for now: a local weighted vocabulary, not an
embedding database. It is private local state and is not committed by the repo.

Vocabulary controls:

```bash
murmur vocab list
murmur vocab forget SomeTerm
murmur vocab clear --yes
```

## Hyprland Setup

Example hold-to-record binding:

```ini
bind  = SUPER, Space, submap, murmur_record

submap = murmur_record
bind  = , catchall, submap, reset
bindr = SUPER, Space, submap, reset
submap = reset
```

The daemon listens for the Hyprland submap transitions and treats entering the
recording submap as press, and leaving it as release.

## Overlay

`murmur-overlay` is a separate `wlr-layer-shell` process. It subscribes to daemon
IPC events and renders the recording state, audio levels, and completion state.

Built-in theme keys:

- `murmur`
- `catppuccin-mocha`
- `tokyo-night`
- `gruvbox`
- `nord`
- `rose-pine`

Custom themes can be passed as direct TOML paths or placed under:

```text
~/.config/murmur/themes/<name>.toml
```

## Waybar

```json
"custom/murmur": {
    "exec": "murmur status --json",
    "interval": 1,
    "return-type": "json",
    "on-click": "murmur stop"
}
```

Use CSS classes:

- `#custom-murmur.idle`
- `#custom-murmur.recording`
- `#custom-murmur.processing`
- `#custom-murmur.offline`

## Architecture

Workspace crates:

```text
murmur-core     shared config, IPC types, themes
murmurd         daemon: hotkey, audio, models, screen capture, injection
murmur-overlay  Wayland layer-shell overlay
murmurctl       CLI package; installs both murmur and murmurctl aliases
```

Runtime modules in `murmurd`:

- `engine`: selects Whisper, llama.cpp text cleanup, or llama.cpp MTMD.
- `llm`: llama.cpp and MTMD runtime.
- `screen`: focused-window screenshot and optional OCR.
- `knowledge`: local learned vocabulary.
- `pipeline`: hotkey-to-injection orchestration.

## Roadmap

Current focus:

- Make v0.4 reliable as a daily Linux alpha.
- Improve prompt tuning for prose/code/terminal transitions.
- Improve screen context beyond screenshot-only on Wayland.

Later:

- AT-SPI/accessibility context where available.
- Streaming partials in the overlay.
- Cross-compositor support.
- AppImage/Flatpak packaging.
- Richer local knowledge store if the simple vocabulary is not enough.

## Building

```bash
cargo build --workspace
```

CUDA daemon build:

```bash
source scripts/build-env.sh
cargo build -p murmurd --features cuda
cargo build -p murmur-overlay -p murmurctl
```

Verification:

```bash
cargo fmt --check
cargo test --workspace
cargo check --workspace
cargo clippy --workspace --all-targets
```

## License

MIT
