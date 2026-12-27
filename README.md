# Murmur

Local voice typing for Hyprland. Hold a key, talk, let go, and clean text lands in the app you're using.

> Work in progress. The first version, built around Gemma, is on `main`.

## How it works

1. `murmur start` records your microphone while you hold the key.
2. `murmur stop` sends the audio to a speech model, then the transcript to a cleanup model.
3. Murmur pastes the result and puts your old clipboard back.

`murmurd` does the work and runs the models with [llama.cpp](https://github.com/ggml-org/llama.cpp). The recorder window is a separate program written in [Blood](https://github.com/anomalyco/blood), so dictation carries on if it crashes. Nothing leaves your machine unless you point a model at another one.

If transcription fails, the recording is kept in `~/.local/share/murmur/failed`.

## Build

You need Rust, `llama-server`, PipeWire, `wtype` and `wl-clipboard`. The window also needs Blood 0.0.24 and clang.

```sh
cargo build --release
./window/build.sh
```

Put these in `~/.local/share/murmur/models`:

- [Cohere Transcribe 2 Nano](https://huggingface.co/ggml-org/cohere-transcribe-2.0-nano-GGUF): `cohere-transcribe-2.0-nano-Q8_0.gguf` and `mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf`
- ["S1-mini" by "Superwhisper"](https://huggingface.co/superwhisper/s1-mini-GGUF): `s1-mini-q4_k_m.gguf`

Start `murmurd` with `murmur-window` on your `PATH`, then bind a key to `murmur start` when pressed and `murmur stop` when released. `murmur --help` lists the rest.

## Use your own models

Speech and cleanup are separate slots in `~/.config/murmur/config.toml`. Each takes a local GGUF file or any OpenAI-style address:

```toml
[speech.engine]
kind = "api"
url = "http://desktop:8080/v1"

[cleanup]
prompt = "chat" # S1-mini has its own format. Other models need this one.

[cleanup.engine]
kind = "api"
url = "https://api.example.com/v1"
model = "some-model"
api_key_env = "EXAMPLE_API_KEY"
```

`murmur config` checks the file and prints every setting.

## Licence

MIT. The models have their own licences.
