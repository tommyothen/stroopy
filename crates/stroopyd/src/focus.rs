//! Which window you're in, as Hyprland sees it.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::PathBuf;
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    net::UnixStream,
    process::Command,
};

#[derive(Clone, Debug, Deserialize)]
pub struct Window {
    pub address: String,
    pub class: String,
    pub title: String,
    /// What screen capture knows it by.
    #[serde(rename = "stableId", default)]
    pub stable_id: String,
    pub size: (u32, u32),
}

/// Without it there is no way to tell which window you're in.
pub fn is_known() -> bool {
    std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some()
}

/// None on an empty workspace, or without Hyprland.
pub async fn focused() -> Option<Window> {
    let output = Command::new("hyprctl")
        .args(["activewindow", "-j"])
        .output()
        .await
        .ok()?;
    serde_json::from_slice(&output.stdout).ok()
}

/// Hyprland's events as they happen, one `name>>details` a line.
pub struct Events(Lines<BufReader<UnixStream>>);

impl Events {
    pub async fn listen() -> Result<Self> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").context("no XDG_RUNTIME_DIR")?;
        let instance = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").context("not Hyprland")?;
        let socket = PathBuf::from(runtime)
            .join("hypr")
            .join(instance)
            .join(".socket2.sock");
        let stream = UnixStream::connect(socket).await?;
        Ok(Self(BufReader::new(stream).lines()))
    }

    pub async fn next(&mut self) -> Result<String> {
        self.0.next_line().await?.context("Hyprland went away")
    }

    /// Waits for you to move to another window, and returns its address.
    pub async fn next_window(&mut self) -> Result<String> {
        loop {
            let line = self.next().await?;
            if let Some(address) = line.strip_prefix("activewindowv2>>") {
                return Ok(address.to_owned());
            }
        }
    }

    /// Waits for you to move between windows or tabs. False if `window` closed.
    pub async fn moved(&mut self, window: &Window) -> Result<bool> {
        loop {
            let line = self.next().await?;
            let Some((name, details)) = line.split_once(">>") else {
                continue;
            };
            match name {
                "activewindowv2" | "windowtitle" => return Ok(true),
                "closewindow" if window.address.ends_with(details) => return Ok(false),
                _ => {}
            }
        }
    }
}
