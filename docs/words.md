# Your words

## Built-in vocabulary

Stroopy knows about 2,500 tech and brand names from the start, so "11 labs"
becomes `ElevenLabs` and "data dog" becomes `Datadog`. It cannot fix names that
are also ordinary words, such as Go, Rust or Cursor. To add one, or another way
it gets heard, edit `crates/stroopy-core/words/tech.txt`. Your own words always
win, and `ignore` turns off any name you do not want.

## Learning from your chats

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

## Words on screen (experimental)

Stroopy can also borrow spellings from the window you are dictating into, so
"capture view dot swift" becomes `CaptureView.swift` when that name is on
screen. This is off by default. While it is off, nothing looks at your screen
and the model never loads.

It is an experiment. It can get words wrong, and it tries to skip passwords,
keys and other private values, though it might not catch every one. It has to
finish reading while you talk, which takes a second or two, so very short
dictations go without.

Everything happens on your machine. When you start talking, `stroopy-screen`
takes one picture of that window, reads it, and exits when your text is done. It
never saves or logs the picture or what it read.

Your desktop may say your screen is being shared for a moment. It is right: that
is the picture.

It needs Hyprland, `grim`, and `tesseract` with its English data. Its model is
not published yet. If you have it, put `model.onnx` and `tokenizer.json` in
`~/.local/share/stroopy/models/screen-words`, then turn it on in
`stroopy settings`.

It never looks at windows whose class or title contains anything in `skip`, or
that have Hyprland's `no_screen_share` rule. The default list covers password
managers, banks and private browsing. Chromium browsers do not say which windows
are private, so all of theirs are skipped. Setting `skip` replaces the whole
list, and `stroopy config` prints it:

```toml
[screen]
enabled = true
skip = ["keepass", "bank", "private browsing", "chromium"]
```
