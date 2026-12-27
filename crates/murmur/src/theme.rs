//! Whether the desktop is light or dark, and when that changes.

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
    /// As it was at the start. Dark if the desktop doesn't say.
    pub dark: bool,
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
        let now = Command::new("gdbus")
            .arg("call")
            .args(DESKTOP)
            .args(["--method", "org.freedesktop.portal.Settings.ReadOne"])
            .args(["org.freedesktop.appearance", "color-scheme"])
            .stderr(Stdio::null())
            .output()
            .await;
        let now = now.map(|output| String::from_utf8_lossy(&output.stdout).into_owned());
        Self {
            dark: now.ok().and_then(|now| is_dark(&now)).unwrap_or(true),
            changes,
        }
    }

    /// None once there is nothing left to listen to.
    pub async fn changed(&mut self) -> Option<bool> {
        let (_, lines) = self.changes.as_mut()?;
        loop {
            let line = lines.next_line().await.ok()??;
            if line.contains("'org.freedesktop.appearance', 'color-scheme'") {
                return is_dark(&line);
            }
        }
    }
}

/// 1 is dark and 2 is light. 0 is no preference, which desktops show as light.
fn is_dark(reply: &str) -> Option<bool> {
    let (_, value) = reply.split_once("uint32 ")?;
    Some(value.starts_with('1'))
}
