//! Whether the desktop is light or dark or asks for less motion, and when that
//! changes.

use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
};

const DESKTOP: [&str; 5] = [
    "--session",
    "--dest",
    "org.freedesktop.portal.Desktop",
    "--object-path",
    "/org/freedesktop/portal/desktop",
];

pub struct Theme {
    /// Dark if the desktop doesn't say.
    pub dark: bool,
    /// Animations are switched off.
    pub still: bool,
    changes: Option<(Child, Lines<BufReader<ChildStdout>>)>,
}

impl Theme {
    pub async fn watch() -> Self {
        // Listens first, so a change in between isn't missed.
        let mut monitor = Command::new("gdbus");
        monitor
            .arg("monitor")
            .args(DESKTOP)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        // kill_on_drop doesn't run if we're killed ourselves.
        unsafe {
            monitor.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        let changes = monitor.spawn().ok().and_then(|mut child| {
            let lines = BufReader::new(child.stdout.take()?).lines();
            Some((child, lines))
        });
        let (dark, animations) = tokio::join!(
            read("org.freedesktop.appearance", "color-scheme"),
            read("org.gnome.desktop.interface", "enable-animations")
        );
        Self {
            dark: is_dark(&dark).unwrap_or(true),
            still: animations.contains("<false>"),
            changes,
        }
    }

    /// None once there is nothing left to listen to.
    pub async fn changed(&mut self) -> Option<()> {
        let (_, lines) = self.changes.as_mut()?;
        loop {
            let line = lines.next_line().await.ok()??;
            if line.contains("'org.freedesktop.appearance', 'color-scheme'") {
                self.dark = is_dark(&line)?;
                return Some(());
            }
            if line.contains("'org.gnome.desktop.interface', 'enable-animations'") {
                self.still = line.contains("<false>");
                return Some(());
            }
        }
    }
}

/// Empty if the desktop doesn't have that setting.
async fn read(group: &str, name: &str) -> String {
    let answer = Command::new("gdbus")
        .arg("call")
        .args(DESKTOP)
        .args(["--method", "org.freedesktop.portal.Settings.ReadOne"])
        .args([group, name])
        .stderr(Stdio::null())
        .output()
        .await;
    answer.map_or_else(
        |_| String::new(),
        |output| String::from_utf8_lossy(&output.stdout).into_owned(),
    )
}

/// 1 is dark and 2 is light. 0 is no preference, which desktops show as light.
fn is_dark(reply: &str) -> Option<bool> {
    let (_, value) = reply.split_once("uint32 ")?;
    Some(value.starts_with('1'))
}
