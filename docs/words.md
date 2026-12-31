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

This all happens on your machine, and the words stay there unless you
[share them](#sharing-words-between-your-computers). Learned words live in
`~/.local/share/stroopy/vocabulary.toml` with `0600` permissions, so only you
can read them. You can add words and switch them on or off in `stroopy settings`,
list them with `stroopy words`, check a phrase with `stroopy words "some text"`,
or rescan now with `stroopy words --learn`.

Add your own overrides in `config.toml`:

```toml
[vocabulary]
learn = true
words = ["Qwen"]
ignore = ["MAC"]

[vocabulary.replace]
Stroopie = "Stroopy"
```

## When a word gets heard wrong

In `stroopy settings`, teach Stroopy what the word gets heard as:

- **Type it.** Click a word on the Words page to see and change the list.
- **Say it.** With the word open, hold your dictation key and say it a few
  times. Cross off anything that's wrong and press Save. Nothing you say there is
  typed or kept, and it ends when you close the word or leave the window.
- **Fix it in a note.** Select up to three wrong words, type what they should be
  and press Always fix. That fixes the whole note.

These are the swaps in `[vocabulary.replace]`. They ignore capitals and
punctuation, can be up to three words long and can't lead into each other. They
apply everywhere, so Stroopy asks before saving one made only of ordinary words:
swap "cash" for "Cachybara" and you could never say "cash" again.

**Switching a word off stops its swaps too.** They stay in the file, and work
again once you switch it back on. A word that's off is in `ignore`.

## Sharing words between your computers

List your other computers and Stroopy copies their words over SSH once an hour:

```toml
[vocabulary]
sync_with = ["laptop"]
```

Write each one the way you would after `ssh`. It has to let you in without
asking for a password. Do the same on the other computer to share both ways.

You get the words it learned and everything under its `[vocabulary]`: `words`,
`ignore` and `replace`. Anything you added by
hand on the computer you are using wins.
Nothing changes in your own `config.toml`, and removing a word where you added
it removes it everywhere. If a computer is off, Stroopy keeps the last words it
sent, in `~/.local/share/stroopy/shared-vocabulary.toml`.

Words go straight from one computer to the other. The other one needs its files
in the usual places, `~/.config/stroopy` and `~/.local/share/stroopy`.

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
