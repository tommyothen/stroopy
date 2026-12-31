# Building on Stroopy

Stroopy has a Unix socket that other programs can use to start and stop dictation,
or to show what it's doing. It speaks JSON, one object per line, both ways.

## Where it is

`$XDG_RUNTIME_DIR/stroopy.sock`, unless `socket_path` under `[ipc]` in the config
says otherwise. Only your user can open it.

## Try it

In a shell, let `stroopy watch` do the connecting:

```sh
stroopy watch | while read -r event; do
  case $event in
    *'"event":"recording"'*) echo "listening" ;;
    *'"event":"processing"'*) echo "tidying up" ;;
    *'"event":"idle"'*) echo "idle" ;;
  esac
done
```

In Python, straight to the socket:

```python
import json, os, socket
stroopy = socket.socket(socket.AF_UNIX)
stroopy.connect(os.environ["XDG_RUNTIME_DIR"] + "/stroopy.sock")
stroopy.sendall(b'{"cmd":"subscribe","to":["state","levels"]}\n')
for line in stroopy.makefile():
    print(json.loads(line))
```

`stroopy watch` prints the events as they come. Add `--levels` for the loudness.

## Events

The first line is always `hello`. The second is what Stroopy is doing now, so you
never need to ask.

| Event | Topic | Meaning |
| --- | --- | --- |
| `{"event":"hello","protocol":1,"app":"Stroopy","version":"0.5.0"}` | always | Who you're talking to |
| `{"event":"recording","ms":0}` | `state` | Listening, and for how long so far |
| `{"event":"recording","ms":0,"practice":true}` | `state` | Listening, but only for whoever sent `practice` |
| `{"event":"muted","on":true}` | `state` | The microphone is muted, or no longer is. It's still listening, in case that changes |
| `{"event":"processing"}` | `state` | Transcribing and tidying up |
| `{"event":"idle"}` | `state` | Nothing going on |
| `{"event":"finished","result":"typed"}` | `state` | How a dictation ended, see below |
| `{"event":"error","message":"..."}` | `state` | Something to show the user |
| `{"event":"speed","speech_ms":180,"cleanup_ms":240}` | `speed` | How long the last one took. You also get the latest when you connect |
| `{"event":"levels","bands":[0.1,0.4]}` | `levels` | Loudness from low to high pitch, 0 to 1, about 30 times a second while listening |

You get `state` and `speed` until you send `subscribe`, which replaces that list.

`recording`, `processing` and `idle` can repeat. You can start talking again while
the last dictation is still being tidied, and then `recording` wins.

`finished` has one of these results:

- `typed`: the text is where it belongs.
- `waiting`: you moved away, so the text goes in when you come back. A second
  `finished` follows, perhaps much later.
- `cancelled`: it was thrown away.
- `nothing`: there was no speech in it.
- `failed`: the `error` just before it says why.
- `practised`: it went to whoever sent `practice`, and nothing was typed.

## Commands

| Command | What it does |
| --- | --- |
| `{"cmd":"start"}` | Start listening |
| `{"cmd":"stop"}` | Stop, then type the text |
| `{"cmd":"toggle"}` | Whichever of those makes sense |
| `{"cmd":"cancel"}` | Stop and throw it away |
| `{"cmd":"rewind"}` | Take back the last word, while listening |
| `{"cmd":"forward"}` | Bring back a word you took back |
| `{"cmd":"paste"}` | Put waiting text where you are now |
| `{"cmd":"reload"}` | Read the config file again |
| `{"cmd":"subscribe","to":["state"]}` | Choose your topics |
| `{"cmd":"transcribe","path":"/a.wav"}` | Answers you with `done`: `text`, `raw`, `speech_ms` and `cleanup_ms` |
| `{"cmd":"practice"}` | Sends you what gets said, instead of typing it. See below |
| `{"cmd":"recover"}` | Answers you with `recovered`: `text` and how many are `left` |

A line that isn't a command gets you an `error`. Commands have no other reply.

### Practice

`practice` answers `{"event":"practising","on":true}`. Until then, what gets said
is typed as usual. `false` means you're dictating or another program is
practising, so ask again later.

Each recording then answers `{"event":"heard","text":"Kashi Barrow."}`, unless it
was cancelled or failed. That's what the speech model wrote, before any fixing,
and empty if there was no speech. It isn't typed or saved.

It lasts until you disconnect, so give it a connection of its own.

## What's private

What you say never goes to other programs that are listening in. Only Stroopy's
own recorder window gets it, and whoever sent the `transcribe`, `practice` or
`recover`.

Any program running as you can use this socket, so any of them can start
dictation, transcribe a file, ask to practise or recover a recording. That's no
more than they can already do, since they can also open your microphone. Every
use of the microphone shows up on your desktop as Stroopy.

## What may change

- New events, topics, results and fields can turn up at any time. Ignore the ones
  you don't know.
- `protocol` goes up if anything here is removed or changes meaning.
- The wording of `error` messages can change, so don't match on it.
