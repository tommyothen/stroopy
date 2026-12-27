# Sounds you make

Stroopy can spot mouth sounds such as "kablow" and "whoosh". In apps that take
pasted files, it attaches the sound itself as a WAV, right where you made it,
followed by `[kablow]` for models that cannot listen. Elsewhere it only writes
`[kablow]`, or `[sound]` if it cannot tell how to spell it. You can also have it
always write the tag, or leave sounds out.

Sound spotting is off by default; turn it on in `stroopy settings`. While it is
off, its model never loads and does not need to be there. When it is on, it
takes about 575 MB of memory while you dictate.

## Supported apps and config

T3 Code and Obsidian get sounds attached to start with. Try other apps by part
of their window class. VS Code and Thunderbird do not take them, so leave those
out:

```toml
[sounds]
spot = true
write = "clip" # or "tag", "nothing"
clip_apps = ["t3code", "obsidian", "discord"]
```

Clips are kept in `~/.local/share/stroopy/clips` for a week. Only your user can
read them. Obsidian copies each one into your vault as well. That copy is yours
to delete, and undoing the text leaves it there.

## Model setup

Sound spotting uses
["S2-Bonk" (Nano Head) by "Superwhisper"](https://huggingface.co/superwhisper/s2-bonk).
Download `s2-bonk-nano-head/s2-bonk-nano-head-fp32.safetensors` from the model
repository and save it directly as
`~/.local/share/stroopy/models/s2-bonk-nano-head-fp32.safetensors`.

It runs on top of Cohere Transcribe 2 Nano, so
`cohere-transcribe-2.0-nano-Q8_0.gguf` and
`mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf` must also be in the models folder,
even if another model handles your speech.
