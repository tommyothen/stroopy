# Models and memory

Speech and clean-up are separate slots in `config.toml`. Each accepts a local
GGUF file, run through `llama-server`, or any OpenAI-compatible HTTP endpoint
(`/audio/transcriptions` for speech, `/chat/completions` for clean-up).

## Local models

By default, Stroopy loads Cohere Transcribe 2 Nano for speech and "S1-mini" by
"Superwhisper" for clean-up from `~/.local/share/stroopy/models`. See
[Download the models](../README.md#download-the-models) for the filenames.

Drop extra local speech models and their matching `mmproj-<filename>` encoders
into `~/.local/share/stroopy/models` to switch between them in
`stroopy settings`. Run `stroopy config` to see the default `kind = "local"`
engine layout.

## Remote or custom endpoints

Point either slot at a local server or a hosted API:

```toml
[speech]
language = "en" # empty lets the model detect it

[speech.engine]
kind = "api"
url = "http://desktop:8080/v1"

[cleanup]
enabled = true
prompt = "chat"         # "s1-mini" (default) uses S1-mini's format; other models need "chat"
styling = "semi-formal" # for s1-mini: "casual", "semi-casual", "semi-formal", "formal"
timeout_ms = 5000

[cleanup.engine]
kind = "api"
url = "https://api.example.com/v1"
model = "some-model"
api_key_env = "EXAMPLE_API_KEY"
```

Stroopy never follows redirects, and never uses a proxy for a model on this
machine, so what you say only goes to the address you set.

API keys never go in `config.toml`. Set `api_key_env` to the name of the
environment variable holding the key.

## Memory

The local models take about 2 GB while you dictate, most of it graphics memory.
Laptops often share that with everything else, so the models leave after five
minutes without a dictation. They load again when you press the key, speech
first, while Stroopy is already recording.

To keep them loaded, or free them sooner:

```toml
unload_after_secs = 300 # 0 keeps them loaded
```
