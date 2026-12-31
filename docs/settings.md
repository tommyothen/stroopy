# Settings, notes and daily use

## Setting up by hand

The first run of `stroopy settings` does all of this for you. It shows up while
a default model is missing, or while no key in Hyprland runs Stroopy.

Save the default models in `~/.local/share/stroopy/models`. Stroopy honours
`XDG_DATA_HOME` and `XDG_CONFIG_HOME` for all data and config paths.

- [Cohere Transcribe 2 Nano](https://huggingface.co/ggml-org/cohere-transcribe-2.0-nano-GGUF):
  `cohere-transcribe-2.0-nano-Q8_0.gguf` and
  `mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf`
- ["S1-mini" by "Superwhisper"](https://huggingface.co/superwhisper/s1-mini-GGUF):
  `s1-mini-q4_k_m.gguf`

Start `stroopyd` with your session, then bind a key to `stroopy start` on press
and `stroopy stop` on release, or `stroopy toggle` for a single tap. For blur on
the translucent recorder window, add a layer rule matching namespace `^stroopy$`
with blur on and `ignore_alpha` set to `0.18`. In Hyprland's Lua config:

```lua
hl.layer_rule({ name = "stroopy", match = { namespace = "^stroopy$" }, blur = true, ignore_alpha = 0.18 })
```

Setup writes its key to `~/.config/hypr/stroopy.lua` and adds one line to
`hyprland.lua` to load it. Delete both to undo it.

## How dictation works

While you hold the key, `stroopyd` records from your default PipeWire microphone
and runs the speech model about four times a second once you start talking. A
small silk ribbon trails behind your cursor and grows longer the faster you
talk. Earlier speech settles after 14 seconds during live preview so each pass
stays short, and recordings over 30 seconds are cut at quiet pauses before the
final pass.

When you let go, Stroopy runs the final transcription, fixes
[your words](words.md), cleans up filler and punctuation, and swaps the
underlined words for the finished text. You can start talking again while the
previous dictation is still being transcribed.

Sentences that already look tidy skip clean-up, which saves nearly half a
second. Short accidental presses and steady background noise are ignored.
Recording stops on its own after 10 minutes (`max_recording_secs = 600`). If
clean-up fails, times out or leaves everything out, Stroopy inserts the raw
transcript.

### Muted microphone

If your microphone is muted, or its volume is zero, "Your microphone is muted"
appears straight away. Unmute it while you still hold the key and it starts
listening. `stroopyd` never changes your sound settings.

### Taking words back

To take words back while you are still talking, press Backspace or Left. Each
press removes the last word on screen, and Right brings it back. A mouse wheel
does the same, though two-finger scrolling does not. Keep talking and the new
words go in their place. Escape throws the recording away.

These keys only do this while you are recording, and need Hyprland with its Lua
config.

### Switching windows

Each dictation belongs to the first text box you were in while talking. You can
move to another window or tab at any point. The text waits, and goes in when you
come back. To put it where you are now instead, run `stroopy paste`. If the
window has closed, Stroopy says so and leaves the text on your clipboard. This
needs Hyprland.

### Unfinished recordings and recovery

When you let go of the key, the recording is saved in
`~/.local/share/stroopy/unfinished` and deleted once its text has landed. If
anything goes wrong on the way, Stroopy tells you, and `stroopy recover` brings
the newest one back: it prints the text and puts it on your clipboard. Run it
again for the one before. Recordings you do not recover are deleted after a
week. Only your user can read them.

## Settings

`stroopy settings` opens the settings window. It works even while `stroopyd` is
stopped. Changes write to `~/.config/stroopy/config.toml` and apply straight
away when `stroopyd` is running, keeping your comments intact and following
symlinks. If you edit the file by hand, restart `stroopyd`.

Every setting has a default, so the file is optional. Unknown keys and invalid
values are rejected. Run `stroopy config` to check the file and print every
setting, including binary paths and the socket path. Stroopy honours
`XDG_CONFIG_HOME` and `XDG_DATA_HOME` for all config and data paths.

```toml
[recorder]
place = "cursor"    # or "window", to always use the recorder window
size = "small"      # "medium", "large"
position = "bottom" # "top", "top-left", "top-right", "bottom-left", "bottom-right"

[notes]
dust = true         # corrected words settle out of silk dust, only for show
```

Started from a terminal, `stroopyd` only prints what you need to know. Add
`--verbose` for the logs.

## Notes

`stroopy settings` opens the window with your notes, and the settings beside
them. Type, or click into a note and dictate as you would anywhere else. Notes
are plain text, and you can search, copy, rename and delete them. Deleting one
can be undone until you close the window.

Only what you write in Notes is kept. What you dictate into other apps never
goes there. Each note is a file in `~/.local/share/stroopy/notes` that only your
user can read, saved as you write. A crash or a full disk cannot leave half a
note behind, and the window says so if it cannot save.

Select a wrong word and you can fix it for good, see
[When a word gets heard wrong](words.md#when-a-word-gets-heard-wrong).

When Stroopy corrects a word you dictate here, it settles out of silk dust. It
is only for show. Typing or clicking clears it, it stays still if your desktop
has animations off, and you can switch it off on the Recorder page.

Titles are the first few words of the note, without a leading "um" or "okay".
Rename one and it stays as you left it.
