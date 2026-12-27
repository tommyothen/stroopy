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

## Releases

`packaging/build.sh` builds `stroopy-x86_64-linux.tar.gz` and its `.sha256` file
into `packaging/out`. It only needs Docker, never touches `target/`, and is
exactly what CI runs. The first build is slow because it compiles `llama.cpp` and
`wgpu-native`.

To cut a release:

1. Set `version` under `[workspace.package]` in `Cargo.toml`, run `cargo check`
   to update `Cargo.lock`, and commit both.
2. Push the commit, then tag it: `git tag v0.5.0 && git push origin v0.5.0`.
3. `.github/workflows/release.yml` builds the tarball and publishes it. It stops
   if the tag and `Cargo.toml` disagree.

The tarball unpacks straight into `~/.local`:

```sh
mkdir -p ~/.local
tar -xzf stroopy-x86_64-linux.tar.gz -C ~/.local
~/.local/bin/stroopy settings
```

The first run fetches the models, sets up a key and starts the systemd unit.

`bin/stroopy` and `bin/stroopyd` are small launchers. The programs, their
helpers, `llama-server` and the libraries live in `lib/stroopy`, which the
launchers put first on `PATH`. To use a `llama-server` of your own, set
`llama_server` in `config.toml` to its full path. The desktop entry and the
systemd unit expect `~/.local`. The licences are in `share/licenses/stroopy`.

It is built on Debian 12, so it needs glibc 2.36 or newer: Debian 12, Ubuntu
24.04, Fedora 37 or anything later. It does not run on musl, and NixOS should
use the flake. These come from the distribution:

- A Wayland desktop with a Vulkan driver and the Vulkan loader. The windows also
  use the desktop's own fontconfig, FreeType, HarfBuzz, libwayland, libxcb and
  libxkbcommon, and won't draw without at least one sans-serif font installed.
- `pw-record` and `pw-dump` from PipeWire, `wtype` and `wl-clipboard`.
- `curl` and `sha256sum`, only to fetch the models the first time.
- `gdbus` from GLib, to follow the desktop's light or dark theme.
- `grim` and `tesseract` with its English data, only for reading words off the
  screen.

The versions at the top of `packaging/build.sh` match the ones Nix builds with,
so change them together. If a build fails because a library is neither bundled
nor expected on a desktop, bundle it or add it to the list above.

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
