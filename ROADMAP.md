# Murmur Roadmap

## v0.5: Context-Aware Dictation Alpha

v0.4 made Murmur installable, diagnosable, and easier to daily-drive. v0.5
should focus on dictation quality: making Murmur feel context-aware in prose,
code, terminal, markdown, and chat surfaces.

### Goals

- Murmur should reliably adapt output to the focused surface.
- The same spoken phrase should become prose in Obsidian, literal code in an
  editor, and shell-shaped text in a terminal.
- Improvements should be backed by deterministic tests and prompt fixtures, not
  only manual trial and error.

### 1. Better Insertion Intelligence

Add a conservative deterministic postprocessor for insertion boundaries.

Target behavior:

- Decide whether to prepend a space, newline, comma, period, or nothing.
- Avoid reintroducing the earlier overactive "smart continue sentence" behavior.
- Prefer small local rules over a broad LLM rewrite.
- Use surrounding text when available, but do not require it.

Possible inputs:

- Last inserted text.
- Current focused app/mode.
- Tiny amount of surrounding text when available.
- Whether the output starts like a sentence, command, code block, list item, or
  continuation.

### 2. Mode-Specific Dictation

Make existing app/context detection materially affect output.

Modes to support:

- Prose mode.
- Code mode.
- Terminal mode.
- Markdown mode.
- Chat mode.

Each mode should have different punctuation, symbol, newline, casing, and cleanup
behavior. The goal is not a full assistant, but a better voice typing engine.

### 3. Voice Coding Polish

Improve literal code dictation.

Symbols and layout to handle better:

- "open brace", "close brace".
- "open bracket", "close bracket".
- "open paren", "close paren".
- "fat arrow", "thin arrow".
- "double equals", "triple equals".
- "bang equals".
- "dot", "slash", "backslash", "pipe".
- "backtick", "template string".
- "new line indent", "tab", "dedent".

Identifier handling:

- Convert dictated names into identifiers based on context.
- Examples:
  - "worker event listener" -> `workerEventListener`.
  - "worker event" in a class name context -> `WorkerEvent`.
  - "murmur config path" in a constant context -> `MURMUR_CONFIG_PATH`.

Code mode should preserve literal structure instead of turning everything into a
prose sentence.

### 4. Context Provider Abstraction

Move beyond `screen.rs` as the one place context lives.

Add a layered context provider API that can combine:

- Focused window metadata.
- Screenshot.
- OCR when enabled.
- Local vocabulary memory.
- Terminal/editor-specific text sources later.
- Future AT-SPI, tree-sitter, or editor-plugin context.

This should make new context sources pluggable instead of forcing each one into
the screen capture path.

### 5. Prompt Evaluation Harness

Add test fixtures so prompt and mode work can be evaluated repeatably.

Fixture categories:

- Prose.
- Code.
- Terminal commands.
- Markdown.
- Chat.
- Silence.
- Prompt leaks.
- Weird or misleading screen context.

Desired command:

```bash
cargo test -p murmurd prompt_eval
```

Each fixture should include:

- Mode/app/window metadata.
- Transcript or simulated model output.
- Optional screen/context text.
- Expected final insertion.

This is the main guardrail against prompt changes becoming vibes.

### 6. Privacy Controls

Give users more control over local learned vocabulary.

Possible commands:

```bash
murmur vocab export
murmur vocab import
murmur vocab disable
murmur privacy status
```

The product should clearly show:

- What is stored locally.
- Where it is stored.
- Whether learning is enabled.
- How to clear, export, import, or disable it.

### 7. Overlay UX Feedback

Improve visible feedback without making the overlay noisy.

States to distinguish:

- Listening.
- Processing.
- Inserted.
- Rejected silence.
- Model error.
- Injection error.

Normal recording should stay minimal. Error states can show short labels long
enough to notice.

### Non-Goals For v0.5

- macOS or Windows support.
- AppImage, Flatpak, or AUR packaging.
- A broad agentic coding assistant.
- Large memory/vector database work.

Those are better after the core Linux dictation behavior is stronger.

### Success Criteria

Murmur can reliably switch between Obsidian prose, a terminal, and a code editor,
and the same spoken phrase becomes the right kind of insertion for that surface.
