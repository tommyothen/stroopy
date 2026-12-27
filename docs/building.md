# Building and development

## Requirements

- To build: Rust, a C compiler, and
  [llama.cpp](https://github.com/ggml-org/llama.cpp) with its headers and
  libraries (`llama`, `mtmd`, `ggml`, `ggml-base`) for `stroopy-bonk`.
- For the recorder and settings windows:
  [Blood](https://github.com/anomalyco/blood) 0.0.24, `clang` and `git`. The
  first build also compiles `wgpu-native` with a small patch, which cuts the
  recorder's GPU memory from about 225 MB to 50 MB. Dictation still works
  without the windows.
- At runtime: `llama-server` from `llama.cpp` for local models, PipeWire's
  `pw-record`, `wtype` and `wl-clipboard`. On Hyprland, `hyprctl` detects
  focused terminals so Stroopy pastes with `Ctrl+Shift+V` instead of `Ctrl+V`.

## Build from source

```sh
cargo build --release
./window/build.sh
```

This builds `stroopy`, `stroopyd`, `stroopy-bonk`, `stroopy-screen`,
`stroopy-window` and `stroopy-settings` into `target/release/`. Put them on your
`PATH`, or set their paths in `config.toml`. If you do not need sound spotting
or `llama.cpp` headers at build time,
`cargo build --release -p stroopy -p stroopyd` builds just the client and daemon.

If `blood` is not on your `PATH`, pass `BLOOD=/path/to/blood ./window/build.sh`.
The Blood binaries link against `target/window/wgpu/lib`, so symlink them from
`target/release/` or keep that library directory in place.

## Nix notes

For Home Manager setup, see [Install with Nix](../README.md#install-with-nix).
Outside NixOS, NVIDIA cards use the driver your distribution installed. The
first dictation takes a while as the card prepares its shaders; later ones do
not.

## How it is put together

Each part runs in its own process so a crash in a model server, a window or
sound spotting cannot stop dictation. Local models run in separate
`llama-server` child processes on local ephemeral ports and restart on the next
request if they exit.

- `crates/stroopyd`: the daemon. Records PipeWire audio, drives live and final
  transcription, speaks Wayland `zwp_input_method_v2` with a cursor ribbon,
  falls back to clipboard paste, learns words daily and serves JSON lines on
  `$XDG_RUNTIME_DIR/stroopy.sock`.
- `crates/stroopy`: CLI client, and the side of `stroopy settings` that keeps
  your notes and edits the config.
- `crates/stroopy-core`: shared config, IPC, vocabulary and chat learning code.
- `crates/stroopy-bonk`: helper process linking `llama.cpp`'s `mtmd` C API to
  pull encoder states for the S2-Bonk Nano Head.
- `crates/stroopy-screen`: helper process that reads one window for one
  dictation.
- `window/`: `stroopy-window` and `stroopy-settings`, standalone Blood programs
  driven over stdin and stdout JSON lines. They never touch files themselves.

## Tests and debugging

```sh
cargo test
```

The test suite covers config parsing, IPC, notes and their titles, kept
recordings, the silk's movement, vocabulary matching, chat learning, audio
splitting, loudness bands, sound tagging and Wayland text chunking. No running
daemon or model files are needed.

For debugging, `stroopy watch` prints daemon events as JSON lines,
`stroopy config` checks and dumps the parsed config, `stroopyd --verbose` prints
daemon logs and `stroopy transcribe clip.wav` runs a 16 kHz, 16-bit mono WAV
through the pipeline without pasting. Daemon logs record timings only, never
what was said.
