<img src="assets/logo.svg" alt="" width="96">

# Stroopy

Local voice typing for Linux. Hold a key and talk. Words appear underlined in
your text box as you speak, then clean text replaces them when you let go.
Everything runs on your own machine, and you can swap in your own speech or
cleanup models.

Early days. Built and tested on Hyprland on x86_64 Linux; other Wayland
compositors have not been tried. The first version, built around Gemma, is on
`main`.

- Types at your cursor: Stroopy acts as a Wayland input method, the way Japanese
  and Chinese typing works. Words show underlined as you speak, with a small
  silk ribbon trailing behind the cursor, longer the faster you talk, and never
  appear in password or PIN boxes.
- Recorder window fallback: if an app does not offer its text box, a small
  translucent window opens instead. Stroopy pastes the finished text and puts
  your old clipboard back.
- Keeps what you said: each recording stays on disk until its text has landed,
  so a crash or a failed paste loses nothing.
- Notes: a plain window for quick thoughts, typed or spoken, saved as you go.
- Runs locally: speech recognition, cleanup, vocabulary learning and sound
  spotting all happen on your machine. Nothing leaves it unless you point a
  model at another host.
- Swappable models: speech and cleanup are separate slots. Point either one at
  a local GGUF file or any OpenAI-compatible HTTP endpoint.

## Install and setup

### Requirements

- To build: Rust, a C compiler, and
  [llama.cpp](https://github.com/ggml-org/llama.cpp) with its headers and
  libraries (`llama`, `mtmd`, `ggml`, `ggml-base`) for `stroopy-bonk`.
- For the recorder and settings windows:
  [Blood](https://github.com/anomalyco/blood) 0.0.24, `clang` and `git`. The
  first build also compiles `wgpu-native` with a small patch, which cuts the
  recorder's GPU memory from about 225 MB to 50 MB.
  Dictation still works without the windows.
- At runtime: `llama-server` from llama.cpp for local models, PipeWire's
  `pw-record`, `wtype` and `wl-clipboard`. On Hyprland, `hyprctl` detects
  focused terminals so Stroopy pastes with `Ctrl+Shift+V` instead of `Ctrl+V`.

### Build

```sh
cargo build --release
./window/build.sh
```

This builds `stroopy`, `stroopyd`, `stroopy-bonk`, `stroopy-screen`, `stroopy-window`
and `stroopy-settings` into `target/release/`. Put them on your `PATH`, or set their
paths in `config.toml`. If you do not need sound spotting or llama.cpp headers
at build time, `cargo build --release -p stroopy -p stroopyd` builds just the
client and daemon.

If `blood` is not on your `PATH`, pass `BLOOD=/path/to/blood ./window/build.sh`.
The Blood binaries link against `target/window/wgpu/lib`, so symlink them from
`target/release/` or keep that library directory in place.

### Nix

The flake builds everything, including the windows and a Vulkan llama.cpp, for
x86_64 Linux:

```nix
inputs.stroopy.url = "git+https://github.com/tommyothen/stroopy?ref=v2-core";

# In a Home Manager configuration:
imports = [ inputs.stroopy.homeManagerModules.default ];
services.stroopy.enable = true;
```

This runs `stroopyd` with your session and leaves `config.toml` for you and the
settings window to edit. You still need the models below. `nix run .` runs the
CLI from a checkout.

Outside NixOS, NVIDIA cards use the driver your distribution installed. The first
dictation takes a while as the card prepares its shaders; later ones don't.

### Models

Save the default models in `~/.local/share/stroopy/models`:

- [Cohere Transcribe 2 Nano](https://huggingface.co/ggml-org/cohere-transcribe-2.0-nano-GGUF):
  `cohere-transcribe-2.0-nano-Q8_0.gguf` and
  `mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf`
- ["S1-mini" by "Superwhisper"](https://huggingface.co/superwhisper/s1-mini-GGUF):
  `s1-mini-q4_k_m.gguf`

Stroopy honours `XDG_DATA_HOME` and `XDG_CONFIG_HOME` for all data and config
paths.

### Hyprland

Start `stroopyd` with your session, then bind a key to `stroopy start` on press
and `stroopy stop` on release. If you prefer a single tap to start and stop,
bind `stroopy toggle` instead.

Started from a terminal, `stroopyd` only tells you what you need to know. Add
`--verbose` for the logs.

The recorder window is translucent and looks best with blur. Add a layer rule
matching namespace `^stroopy$` with blur on and `ignore_alpha` set to `0.18`. In
Hyprland's Lua config:

```lua
hl.layer_rule({ name = "stroopy", match = { namespace = "^stroopy$" }, blur = true, ignore_alpha = 0.18 })
```

## Daily use

While you hold the key, `stroopyd` records from your default PipeWire microphone
and runs the speech model about four times a second once you start talking.
Earlier speech settles after 14 seconds during live preview so each pass stays
short, and recordings over 30 seconds are cut at quiet pauses before the final
pass. When you let go, Stroopy runs the final transcription, fixes
[your words](#your-words), cleans up filler and punctuation, and swaps the
underlined words for the finished text. You can start talking again while the
previous dictation is still being transcribed.

If that microphone is muted, or its volume is zero, "Your microphone is muted"
appears straight away. Unmute it while you still hold the key and it starts
listening. `stroopyd` never changes your sound settings.

To take words back while you're still talking, press Backspace or Left. Each press
removes the last word on screen, and Right brings it back. A mouse wheel does the
same, but two-finger scrolling doesn't. Keep talking and the new words go in their
place. Escape throws the recording away. The keys only do this while you're
recording, and need Hyprland with its Lua config.

Each dictation belongs to the first text box you were in while talking. You can
move to another window or tab at any point. The text waits, and goes in when you
come back. To put it where you are now instead, run `stroopy paste`. If the window
has closed, Stroopy says so and leaves the text on your clipboard. This needs
Hyprland.

When you let go of the key, the recording is saved in
`~/.local/share/stroopy/unfinished`, and deleted once its text has landed. If
anything goes wrong on the way, Stroopy tells you, and `stroopy recover` brings the
newest one back: it prints the text and puts it on your clipboard. Run it again
for the one before. Recordings you don't recover are deleted after a week. Only
your user can read them.

Sentences that already look tidy skip cleanup, which saves nearly half a
second. Short accidental presses and steady background noise are ignored. Recording
stops on its own after 10 minutes (`max_recording_secs = 600`). If cleanup
fails, times out or leaves everything out, Stroopy inserts the raw transcript.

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
| `stroopy settings` | Open the settings window |
| `stroopy watch` | Print daemon events as JSON lines until interrupted, without what you say |
| `stroopy config` | Check `config.toml` and print every setting |

Other programs can show what Stroopy is doing, or start and stop it. See
[Building on Stroopy](docs/socket.md).

## Settings

`stroopy settings` opens the settings window. It works even while `stroopyd` is
stopped. Changes write to `~/.config/stroopy/config.toml` and apply straight
away when `stroopyd` is running, keeping your comments intact and following
symlinks. If you edit the file by hand, restart `stroopyd`.

Every setting has a default, so the file is optional. Unknown keys and invalid
values are rejected. Run `stroopy config` to check the file and print every
setting, including binary paths and the socket path.

```toml
[recorder]
place = "cursor"    # or "window", to always use the recorder window
size = "small"      # "medium", "large"
position = "bottom" # "top", "top-left", "top-right", "bottom-left", "bottom-right"

[notes]
dust = true         # corrected words settle out of silk dust, only for show
```

## Your words

Stroopy knows about 2,500 tech and brand names from the start, so "11 labs"
becomes `ElevenLabs` and "data dog" becomes `Datadog`. It can't fix names that
are also ordinary words, such as Go, Rust or Cursor. To add one, or another way
it gets heard, edit `crates/stroopy-core/words/tech.txt`. Your own words always
win, and `ignore` turns off any name you don't want.

Once a day, in the background, Stroopy scans your local Claude Code
(`~/.claude/projects`) and Codex (`~/.codex/sessions`) chats for names and
jargon so "hyper land" becomes `Hyprland`. It keeps words you have typed in at
least three chats, or six for two-word names, and spells them the way the agent
writes them. It skips code blocks, inline code, tool output and repeated
templates. Words you type that the agent never uses go on a leave-alone list so
Stroopy does not rewrite slang.

This all happens on your machine. Learned words live in
`~/.local/share/stroopy/vocabulary.toml` with `0600` permissions, so only you
can read them. You can add or toggle words in `stroopy settings`, list them with
`stroopy words`, check a phrase with `stroopy words "some text"`, or rescan now
with `stroopy words --learn`.

Add your own overrides in `config.toml`:

```toml
[vocabulary]
learn = true
words = ["Qwen"]
ignore = ["MAC"]

[vocabulary.replace]
Stroopie = "Stroopy"
```

### Words on screen (experimental)

Stroopy can also borrow spellings from the window you're dictating into, so
"capture view dot swift" becomes `CaptureView.swift` when that name is on screen.
This is off by default. While it's off, nothing looks at your screen and the
model never loads.

It's an experiment. It can get words wrong, and it tries to skip passwords, keys
and other private values but might not catch every one. It has to finish reading
while you talk, which takes a second or two, so very short dictations go without.

Everything happens on your machine. When you start talking, `stroopy-screen` takes
one picture of that window, reads it, and exits when your text is done. It never
saves or logs the picture or what it read.

Your desktop may say your screen is being shared for a moment. It's right: that's
the picture.

It needs Hyprland, `grim`, and `tesseract` with its English data. Its model is
not published yet. If you have it, put `model.onnx` and `tokenizer.json` in
`~/.local/share/stroopy/models/screen-words`, then turn it on in `stroopy settings`.

It never looks at windows whose class or title contains anything in `skip`, or
that have Hyprland's `no_screen_share` rule. The default list covers password
managers, banks, and private browsing. Chromium browsers don't say which windows
are private, so all of theirs are skipped. Setting `skip` replaces the whole
list, and `stroopy config` prints it:

```toml
[screen]
enabled = true
skip = ["keepass", "bank", "private browsing", "chromium"]
```

## Notes

`stroopy settings` opens the window with your notes, and the settings beside
them. Type, or click into a note and dictate as you would anywhere else. Notes
are plain text, and you can search, copy, rename and delete them. Deleting one
can be undone until you close the window.

Only what you write in Notes is kept. What you dictate into other apps never
goes there. Each note is a file in `~/.local/share/stroopy/notes` that only your
user can read, saved as you write. A crash or a full disk can't leave half a note
behind, and the window says so if it can't save.

When Stroopy corrects a word you dictate here, it settles out of silk dust. It's
only for show. Typing or clicking clears it, it stays still if your desktop has
animations off, and you can switch it off on the Recorder page.

Titles are the first few words of the note, without a leading "um" or "okay".
Rename one and it stays as you left it.

## Sounds you make

Stroopy can spot mouth sounds such as "kablow" and "whoosh". In apps that take
pasted files, it attaches the sound itself as a WAV, right where you made it,
followed by `[kablow]` for models that can't listen. Elsewhere it only writes
`[kablow]`, or `[sound]` if it cannot tell how to spell it.
You can also have it always write the tag, or leave sounds out.

Sound spotting is off by default; turn it on in `stroopy settings`. While it's off,
its model never loads and doesn't need to be there. On, it takes about 575 MB of
memory while you dictate. T3 Code and
Obsidian get sounds attached to start with. Try other apps by part of their
window class. VS Code and Thunderbird don't take them, so leave those out:

```toml
[sounds]
spot = true
write = "clip" # or "tag", "nothing"
clip_apps = ["t3code", "obsidian", "discord"]
```

Clips are kept in `~/.local/share/stroopy/clips` for a week. Only your user can read
them. Obsidian copies each one into your vault as well. That copy is yours to
delete, and undoing the text leaves it there.

It uses ["S2-Bonk" (Nano Head) by "Superwhisper"](https://huggingface.co/superwhisper/s2-bonk).
Download `s2-bonk-nano-head/s2-bonk-nano-head-fp32.safetensors` from the model
repository and save it directly as
`~/.local/share/stroopy/models/s2-bonk-nano-head-fp32.safetensors`. It runs on
top of Cohere Transcribe 2 Nano, so `cohere-transcribe-2.0-nano-Q8_0.gguf` and
`mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf` must also be in the models
folder, even if another model handles your speech.

## Bring your own models

Speech and cleanup are separate slots in `config.toml`. Each accepts a local
GGUF file, run through `llama-server`, or any OpenAI-compatible HTTP endpoint
(`/audio/transcriptions` for speech, `/chat/completions` for cleanup). Drop
extra local speech models and their matching `mmproj-<filename>` encoders into
`~/.local/share/stroopy/models` to switch between them in `stroopy settings`.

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
environment variable holding the key. Run `stroopy config` to see the default
`kind = "local"` engine layout.

## Memory

The local models take about 2 GB while you dictate, most of it graphics memory.
Laptops often share that with everything else, so the models leave after five
minutes without a dictation. They load again when you press the key, speech first,
while Stroopy is already recording. To keep them loaded, or free them sooner:

```toml
unload_after_secs = 300 # 0 keeps them loaded
```

## How it is put together

Each part runs in its own process so a crash in a model server, a window or
sound spotting cannot stop dictation. Local models run in separate
`llama-server` child processes on local ephemeral ports and restart on the next
request if they exit.

- `crates/stroopyd`: the daemon. Records PipeWire audio, drives live and final
  transcription, speaks Wayland `zwp_input_method_v2` with a cursor ribbon,
  falls back to clipboard paste, learns words daily and serves JSON lines on
  `$XDG_RUNTIME_DIR/stroopy.sock`.
- `crates/stroopy`: CLI client, and the side of `stroopy settings` that keeps your
  notes and edits the config.
- `crates/stroopy-core`: shared config, IPC, vocabulary and chat learning code.
- `crates/stroopy-bonk`: helper process linking llama.cpp's `mtmd` C API to pull
  encoder states for the S2-Bonk Nano Head.
- `crates/stroopy-screen`: helper process that reads one window for one dictation.
- `window/`: `stroopy-window` and `stroopy-settings`, standalone Blood programs
  driven over stdin and stdout JSON lines. They never touch files themselves.

## Development

```sh
cargo test
```

The test suite covers config parsing, IPC, notes and their titles, kept recordings, the silk's movement, vocabulary matching, chat learning,
audio splitting, loudness bands, sound tagging and Wayland text chunking. No
running daemon or model files are needed.

For debugging, `stroopy watch` prints daemon events as JSON lines,
`stroopy config` checks and dumps the parsed config, and
`stroopy transcribe clip.wav` runs a 16 kHz, 16-bit mono WAV through the
pipeline without pasting. Daemon logs record timings only, never what was said.

## Credits

- [Cohere Transcribe 2 Nano](https://huggingface.co/ggml-org/cohere-transcribe-2.0-nano-GGUF)
  (Cohere Transcribe) for speech recognition.
- ["S1-mini" by "Superwhisper"](https://huggingface.co/superwhisper/s1-mini-GGUF)
  for transcript cleanup.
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

## Licence

[MIT](LICENSE). The libraries, fonts and word lists that ship with it keep their own
licences, all in [THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES). Run `python3 scripts/notices.py`
after changing a dependency.
