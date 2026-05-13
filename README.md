# murmur

Local, screen-aware voice typing for Linux. No cloud. No telemetry.

> Status: experimental but usable on Hyprland. The current default path is a
> local llama.cpp multimodal Gemma pipeline for higher-end NVIDIA desktops.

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

## Quick Start

Dependencies:

- Rust toolchain
- CUDA toolkit for GPU builds
- `wtype`
- `wl-clipboard`
- Hyprland
- `grim` for screenshot context

Fetch the default Gemma GGUF and matching multimodal projector:

```bash
./scripts/fetch-models.sh
```

Generate config and profiles:

```bash
cargo run -p murmurctl -- config init --force
```

Run the daemon in dev mode with CUDA:

```bash
source scripts/build-env.sh
cargo build -p murmur-overlay -p murmurctl
RUST_BACKTRACE=1 RUST_LOG=info,murmurd=debug,murmur_core=debug cargo run -p murmurd --features cuda
```

Useful debug commands from another terminal:

```bash
cargo run -p murmurctl -- status
cargo run -p murmurctl -- models list
cargo run -p murmurctl -- config profiles
```

## Model Fetching

The fetch script uses `curl`, not Ollama and not the Hugging Face CLI.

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

To fetch split fallback assets too:

```bash
MURMUR_FETCH_SPLIT=1 ./scripts/fetch-models.sh
```

That adds Whisper, Qwen, and OCR model files for lower-end/split profiles.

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

## Config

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
theme = "catppuccin-mocha"
style = "pulse"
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
    "exec": "murmurctl status --json",
    "interval": 1,
    "return-type": "json",
    "on-click": "murmurctl stop"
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
murmurctl       CLI for status, config, model helpers
```

Runtime modules in `murmurd`:

- `engine`: selects Whisper, llama.cpp text cleanup, or llama.cpp MTMD.
- `llm`: llama.cpp and MTMD runtime.
- `screen`: focused-window screenshot and optional OCR.
- `knowledge`: local learned vocabulary.
- `pipeline`: hotkey-to-injection orchestration.

## Roadmap

Current focus:

- Make Gemma MTMD reliable for real daily dictation.
- Improve prompt tuning for prose/code/terminal transitions.
- Add a better first-run `murmur init` hardware recommender.
- Add explicit vocabulary management commands.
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
