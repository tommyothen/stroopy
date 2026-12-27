# Murmur

Local voice typing for Hyprland. Hold a key, talk, let go, and clean text lands in the app you're using.

> Work in progress. The first version, built around Gemma, is on `main`.

## How it works

1. `murmur start` records your microphone while you hold the key.
2. `murmur stop` sends the audio to a speech model, fixes [your words](#your-words), then sends the transcript to a cleanup model. Recordings over 30 seconds are cut at pauses first.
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

The recorder is clear glass, which needs the compositor's blur. In Hyprland:

```lua
hl.layer_rule({ name = "murmur", match = { namespace = "^murmur$" }, blur = true, ignore_alpha = 0.18 })
```

## Your words

Once a day, Murmur picks names and jargon out of your Claude Code and Codex chats, then uses them to fix what the speech model mishears: "hyper land" becomes Hyprland. It counts words you've typed in at least three chats and spells them the way the agent does. This all happens on your machine. The words are kept in `~/.local/share/murmur/vocabulary.toml`, which only you can read.

`murmur words` lists them, `murmur words "some text"` shows what it would fix, and `murmur words --learn` reads your chats again now. Add your own in `config.toml`:

```toml
[vocabulary]
learn = true
words = ["Qwen"]
ignore = ["MAC"]

[vocabulary.replace]
Mirma = "Murmur"
```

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

MIT. The models have their own licences. The English word lists come from SCOWL, under the terms in `crates/murmur-core/words/COPYRIGHT`.
