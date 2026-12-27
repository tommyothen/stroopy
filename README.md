<img src="assets/logo.svg" alt="" width="96">

# Stroopy

Local voice typing for Linux. Hold a key and talk. Words appear underlined at
your cursor as you speak, then tidy text replaces them when you let go.
Everything runs on your own machine, and you can swap in your own speech or
clean-up models.

Early days. Built and tested on Hyprland on x86_64 Linux; other Wayland
compositors have not been tried. The first version, built around Gemma, is on
`main`.

<!-- SCREENSHOT: Live dictation in a Linux app on Hyprland showing underlined words at the cursor with the trailing silk ribbon, ideally alongside the translucent recorder window. -->

- **Types at your cursor.** If an app doesn't offer its text box, a small window
  opens and pastes for you. It never shows words in password or PIN boxes.
- **Tidies as you go.** Out go the ums, in go the full stops. Tap Backspace while
  you're talking to take the last word back.
- **Knows your words.** About 2,500 tech and brand names to start with, then it
  learns yours from your Claude Code and Codex chats. Borrowing names from the
  screen is experimental, and its model isn't published yet.
- **Does noises.** Turn it on and it writes `[kablow]`, or attaches the sound
  itself in T3 Code and Obsidian.
- **Stays on your machine.** Nothing leaves it unless you point a model at another
  host. Recordings are kept until their text has landed, so a crash loses nothing.

## Quick start

At runtime, Stroopy needs `llama-server` from
[llama.cpp](https://github.com/ggml-org/llama.cpp) for local models, PipeWire's
`pw-record`, `wtype` and `wl-clipboard`, plus `hyprctl` on Hyprland.

### Install with Nix

The flake builds everything, including the recorder and settings windows and a
Vulkan `llama.cpp`, for x86_64 Linux:

```nix
inputs.stroopy.url = "git+https://github.com/tommyothen/stroopy?ref=v2-core";

# In a Home Manager configuration:
imports = [ inputs.stroopy.homeManagerModules.default ];
services.stroopy.enable = true;
```

This runs `stroopyd` with your session and leaves `config.toml` for you and the
settings window to edit. `nix run .` runs the CLI from a checkout. To build from
source with Cargo and Blood instead, see
[Building and development](docs/building.md).

### Download the models

Save the default models in `~/.local/share/stroopy/models`. Stroopy honours
`XDG_DATA_HOME` and `XDG_CONFIG_HOME` for all data and config paths.

- [Cohere Transcribe 2 Nano](https://huggingface.co/ggml-org/cohere-transcribe-2.0-nano-GGUF):
  `cohere-transcribe-2.0-nano-Q8_0.gguf` and
  `mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf`
- ["S1-mini" by "Superwhisper"](https://huggingface.co/superwhisper/s1-mini-GGUF):
  `s1-mini-q4_k_m.gguf`

### Set up Hyprland

Start `stroopyd` with your session, then bind a key to `stroopy start` on press
and `stroopy stop` on release, or `stroopy toggle` for a single tap. For blur on
the translucent recorder window, add a layer rule matching namespace `^stroopy$`
with blur on and `ignore_alpha` set to `0.18`. In Hyprland's Lua config:

```lua
hl.layer_rule({ name = "stroopy", match = { namespace = "^stroopy$" }, blur = true, ignore_alpha = 0.18 })
```

## Using Stroopy

Hold your key and talk. Press Backspace or Left while recording to drop the last
word, Right to bring it back, or Escape to throw the recording away. Run
`stroopy settings` to change options or open your notes.

| Command | What it does |
| --- | --- |
| `stroopy start` | Start recording |
| `stroopy stop` | Stop recording, transcribe, clean up and insert the text |
| `stroopy toggle` | Start or stop recording |
| `stroopy cancel` | Throw the current recording away |
| `stroopy paste` | Put waiting text where you are now |
| `stroopy recover` | Get back the newest recording whose text never landed |
| `stroopy transcribe <path>` | Transcribe a 16 kHz, 16-bit mono WAV file and print the text without pasting |
| `stroopy words [--learn] [text]` | Print known words, or show how Stroopy would fix `text`; `--learn` scans chats first |
| `stroopy settings` | Open the settings and notes window |
| `stroopy watch [--levels]` | Print daemon events as JSON lines until interrupted, without what you say |
| `stroopy config` | Check `config.toml` and print every setting |

## Docs

- [Settings, notes and daily use](docs/settings.md): live preview, rewinding, window focus, recovery, `config.toml` and built-in notes
- [Models and memory](docs/models.md): swapping local GGUF or OpenAI-compatible HTTP endpoints, clean-up prompts and memory unloading
- [Your words](docs/words.md): built-in tech and brand names, chat learning, overrides and experimental words on screen
- [Sounds you make](docs/noises.md): spotting mouth noises with S2-Bonk, attaching WAV clips and supported apps
- [Building and development](docs/building.md): requirements, building with Cargo and Blood, Nix notes, architecture and tests
- [Building on Stroopy](docs/socket.md): the Unix socket, JSON line events and commands

## Credits and licence

- [Cohere Transcribe 2 Nano](https://huggingface.co/ggml-org/cohere-transcribe-2.0-nano-GGUF)
  (Cohere Transcribe) for speech recognition.
- ["S1-mini" by "Superwhisper"](https://huggingface.co/superwhisper/s1-mini-GGUF)
  for transcript clean-up.
- ["S2-Bonk" (Nano Head) by "Superwhisper"](https://huggingface.co/superwhisper/s2-bonk)
  for sound spotting.
- [llama.cpp](https://github.com/ggml-org/llama.cpp) for local model serving
  and audio encoding.
- [Blood](https://github.com/anomalyco/blood) for the recorder and settings
  windows.
- [Tesseract](https://github.com/tesseract-ocr/tesseract) for reading the screen,
  [all-MiniLM-L6-v2](https://huggingface.co/sentence-transformers/all-MiniLM-L6-v2)
  (Apache 2.0) as the starting point for the model that picks words from it, and
  the CMU Pronouncing Dictionary for matching them by sound, under the terms in
  [crates/stroopy-screen/words/LICENSE](crates/stroopy-screen/words/LICENSE).
- SCOWL for the English word lists in `crates/stroopy-core/words/`, under the
  terms in [crates/stroopy-core/words/COPYRIGHT](crates/stroopy-core/words/COPYRIGHT).
- [Simple Icons](https://github.com/simple-icons/simple-icons) and
  [GitHub Linguist](https://github.com/github-linguist/linguist) for brand and
  language names, under the terms in
  [crates/stroopy-core/words/COPYRIGHT-brands](crates/stroopy-core/words/COPYRIGHT-brands).

[MIT](LICENSE). The libraries, fonts and word lists that ship with it keep their
own licences, all in [THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES). Run
`python3 scripts/notices.py` after changing a dependency.
