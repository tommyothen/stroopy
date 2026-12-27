//! Pastes text into the focused app, then puts the old clipboard back.
//!
//! Pasting is used over simulated typing because typed newlines would press
//! Enter, which sends the message in chat apps.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::{process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command};

/// Apps read the clipboard some time after the key press arrives.
const RESTORE_DELAY: Duration = Duration::from_millis(400);

struct Clip {
    mime: String,
    bytes: Vec<u8>,
}

/// If the key press fails, the text stays on the clipboard.
pub async fn paste(text: &str) -> Result<()> {
    let saved = read_clipboard().await;
    write_clipboard("text/plain;charset=utf-8", text.as_bytes()).await?;

    // -M holds a key and -m lets go. Without -m it stays held for whatever you type next.
    let keys: &[&str] = if terminal_is_focused().await {
        &[
            "-M", "ctrl", "-M", "shift", "-k", "v", "-m", "shift", "-m", "ctrl",
        ]
    } else {
        &["-M", "ctrl", "-k", "v", "-m", "ctrl"]
    };
    let status = Command::new("wtype")
        .args(keys)
        .status()
        .await
        .context("could not run wtype")?;
    if !status.success() {
        bail!("could not press paste ({status}). The text is on your clipboard");
    }

    if let Some(clip) = saved {
        tokio::time::sleep(RESTORE_DELAY).await;
        write_clipboard(&clip.mime, &clip.bytes).await?;
    }
    Ok(())
}

async fn read_clipboard() -> Option<Clip> {
    let types = wl_paste(&["--list-types"]).await?;
    let types = String::from_utf8(types).ok()?;
    let mime = [
        "text/uri-list",
        "text/plain;charset=utf-8",
        "text/plain",
        "image/png",
    ]
    .into_iter()
    .find(|wanted| types.lines().any(|line| line == *wanted))
    .or_else(|| types.lines().next())?
    .to_owned();
    let bytes = wl_paste(&["--no-newline", "--type", &mime]).await?;
    Some(Clip { mime, bytes })
}

async fn wl_paste(args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("wl-paste").args(args).output().await.ok()?;
    output.status.success().then_some(output.stdout)
}

async fn write_clipboard(mime: &str, bytes: &[u8]) -> Result<()> {
    let mut child = Command::new("wl-copy")
        .args(["--type", mime])
        .stdin(Stdio::piped())
        .spawn()
        .context("could not run wl-copy")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(bytes).await?;
    }
    let status = child.wait().await?;
    if !status.success() {
        bail!("wl-copy failed ({status})");
    }
    Ok(())
}

/// Terminals paste with Ctrl+Shift+V instead of Ctrl+V.
async fn terminal_is_focused() -> bool {
    #[derive(Deserialize)]
    struct Window {
        class: String,
    }
    let output = Command::new("hyprctl")
        .args(["activewindow", "-j"])
        .output()
        .await;
    output
        .ok()
        .and_then(|output| serde_json::from_slice::<Window>(&output.stdout).ok())
        .is_some_and(|window| is_terminal(&window.class))
}

fn is_terminal(class: &str) -> bool {
    const TERMINALS: &[&str] = &[
        "kitty",
        "alacritty",
        "ghostty",
        "wezterm",
        "foot",
        "konsole",
        "xterm",
        "terminal",
    ];
    let class = class.to_ascii_lowercase();
    TERMINALS.iter().any(|name| class.contains(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_terminals_by_window_class() {
        assert!(is_terminal("com.mitchellh.ghostty"));
        assert!(is_terminal("Alacritty"));
        assert!(!is_terminal("com.t3tools.T3Code"));
    }
}
