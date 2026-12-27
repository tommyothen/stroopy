//! Pastes text into the focused app, then puts the old clipboard back.
//!
//! Pasting is used over simulated typing because typed newlines would press
//! Enter, which sends the message in chat apps.

use crate::focus::{focused, Window};
use anyhow::{bail, Context, Result};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command};

/// Apps read the clipboard some time after the key press arrives.
const READ_DELAY: Duration = Duration::from_millis(400);

struct Clip {
    mime: String,
    bytes: Vec<u8>,
}

/// Leaves text on the clipboard.
pub async fn copy(text: &str) -> Result<()> {
    write_clipboard("text/plain;charset=utf-8", text.as_bytes()).await
}

/// Selects `text` if it's just before the cursor, or at the end of the box.
pub async fn select_back(text: &str) -> bool {
    let letters = text.chars().count();
    for start in [&[][..], &["-M", "ctrl", "-k", "End", "-m", "ctrl"]] {
        let mut keys = start.to_vec();
        keys.extend(["-M", "shift"]);
        keys.extend(["-k", "Left"].repeat(letters));
        keys.extend(["-m", "shift"]);
        if !press(&keys).await {
            return false;
        }
        tokio::time::sleep(READ_DELAY).await;
        // Selecting text puts it here, apart from what you copied.
        let selected = wl_paste(&["--primary", "--no-newline"]).await;
        if selected.is_some_and(|selected| selected == text.as_bytes()) {
            return true;
        }
        press(&["-k", "Right"]).await;
    }
    false
}

async fn press(keys: &[&str]) -> bool {
    let status = Command::new("wtype").args(keys).status().await;
    status.is_ok_and(|status| status.success())
}

/// Pastes things one after another, then puts back what you had copied.
pub struct Paster {
    /// The window to paste into, unless Hyprland couldn't say.
    window: Option<String>,
    saved: Option<Clip>,
}

impl Paster {
    pub async fn new(window: Option<&Window>) -> Self {
        Self {
            window: window.map(|window| window.address.clone()),
            saved: read_clipboard().await,
        }
    }

    /// If the key press fails, the text stays on the clipboard.
    pub async fn text(&self, text: &str) -> Result<()> {
        copy(text).await?;
        self.press_paste().await
    }

    /// Pastes a file the way a file manager does. The path can't have spaces.
    pub async fn file(&self, path: &Path) -> Result<()> {
        let list = format!("file://{}\r\n", path.display());
        write_clipboard("text/uri-list", list.as_bytes()).await?;
        self.press_paste().await
    }

    /// The text has landed by now, so failing here isn't worth reporting it as lost.
    pub async fn restore(self) {
        if let Some(clip) = self.saved {
            if let Err(error) = write_clipboard(&clip.mime, &clip.bytes).await {
                tracing::warn!("could not put your old clipboard back: {error:#}");
            }
        }
    }

    /// Presses the paste keys, then gives the app time to read the clipboard.
    async fn press_paste(&self) -> Result<()> {
        let now = focused().await;
        if let Some(window) = &self.window {
            if now.as_ref().is_none_or(|now| now.address != *window) {
                bail!("you moved to another window. The text is on your clipboard");
            }
        }
        // -M holds a key and -m lets go. Without -m it stays held for whatever you type next.
        let keys: &[&str] = if now.is_some_and(|now| is_terminal(&now.class)) {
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
        tokio::time::sleep(READ_DELAY).await;
        Ok(())
    }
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
pub fn is_terminal(class: &str) -> bool {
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
