//! Experimental: spells words the way the window you're talking into does.
//!
//! `stroopy-screen` does the looking in its own process. Each dictation starts a
//! new one, which looks once and leaves when the text is done, so nothing it
//! read outlives the dictation. While the setting is off it never runs.

use crate::focus::Window;
use anyhow::{Context, Result};
use std::{process::Stdio, time::Duration};
use stroopy_core::config::ScreenConfig;
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
};

/// It reads while you talk, so it's normally done by now. Your text doesn't
/// wait any longer than this for it.
const PATIENCE: Duration = Duration::from_millis(300);

pub struct Screen {
    _child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
}

impl Screen {
    /// None if it's off or this window is off limits.
    pub fn look(cfg: &ScreenConfig, window: Option<&Window>) -> Option<Box<Self>> {
        let window = window.filter(|window| cfg.enabled && !is_private(cfg, window))?;
        Self::start(cfg, window)
            .inspect_err(|error| tracing::warn!("can't look at the window: {error:#}"))
            .ok()
            .map(Box::new)
    }

    fn start(cfg: &ScreenConfig, window: &Window) -> Result<Self> {
        let mut child = Command::new(&cfg.program)
            .arg(&cfg.model)
            .args([&window.stable_id, &window.size.0.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| cfg.program.display().to_string())?;
        Ok(Self {
            input: child.stdin.take().context("no stdin")?,
            output: BufReader::new(child.stdout.take().context("no stdout")?).lines(),
            _child: child,
        })
    }

    /// The first call can use any word it picked. Later ones only put back what
    /// the first one used, in case cleanup undid it.
    pub async fn fix(&mut self, text: &str) -> Result<String> {
        let mut line = serde_json::to_vec(text)?;
        line.push(b'\n');
        let answer = async {
            self.input.write_all(&line).await?;
            self.output.next_line().await?.context("it stopped")
        };
        let answer = tokio::time::timeout(PATIENCE, answer)
            .await
            .context("not read in time")??;
        Ok(serde_json::from_str(&answer)?)
    }
}

fn is_private(cfg: &ScreenConfig, window: &Window) -> bool {
    let names = [&window.class, &window.title].map(|name| name.to_lowercase());
    let mut skip = cfg.skip.iter().map(|part| part.to_lowercase());
    skip.any(|part| names.iter().any(|name| name.contains(&part)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(class: &str, title: &str) -> Window {
        Window {
            address: String::new(),
            stable_id: "1".into(),
            class: class.into(),
            title: title.into(),
            size: (100, 100),
        }
    }

    #[test]
    fn some_windows_are_off_limits() {
        let cfg = ScreenConfig::default();
        for (class, title) in [
            ("org.keepassxc.KeePassXC", "Home"),
            ("firefox", "Notes \u{2014} Mozilla Firefox Private Browsing"),
            ("firefox", "Monzo Bank \u{2014} Mozilla Firefox"),
            // It never says when a window is private.
            ("helium", "Notes - Helium"),
        ] {
            assert!(is_private(&cfg, &window(class, title)), "{class} {title}");
        }
        assert!(!is_private(&cfg, &window("com.t3tools.T3Code", "T3 Code")));
    }

    #[test]
    fn nothing_runs_while_it_is_off() {
        let cfg = ScreenConfig {
            program: "/bin/cat".into(),
            ..ScreenConfig::default()
        };
        assert!(!cfg.enabled);
        assert!(Screen::look(&cfg, Some(&window("foot", ""))).is_none());
    }
}
