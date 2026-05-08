use anyhow::Result;
use murmur_core::config::InjectConfig;
use std::process::Command;

pub struct Injector {
    method: String,
}

impl Injector {
    pub fn new(cfg: &InjectConfig) -> Self {
        Self { method: cfg.method.clone() }
    }

    pub fn inject(&self, text: &str) -> Result<()> {
        match self.method.as_str() {
            "wtype" => self.inject_wtype(text),
            "clipboard" => self.inject_clipboard(text),
            _ => self.inject_wtype(text),
        }
    }

    fn inject_wtype(&self, text: &str) -> Result<()> {
        let status = Command::new("wtype").arg(text).status();

        match status {
            Ok(s) if s.success() => Ok(()),
            Ok(_) | Err(_) => {
                tracing::warn!("wtype failed, falling back to clipboard");
                self.inject_clipboard(text)
            }
        }
    }

    fn inject_clipboard(&self, text: &str) -> Result<()> {
        // Copy to clipboard via wl-copy
        let mut child = Command::new("wl-copy")
            .stdin(std::process::Stdio::piped())
            .spawn()?;

        if let Some(stdin) = child.stdin.take() {
            use std::io::Write;
            let mut stdin = stdin;
            stdin.write_all(text.as_bytes())?;
        }
        child.wait()?;

        // Paste via wtype
        Command::new("wtype").args(["-M", "ctrl", "-k", "v", "-m", "ctrl"]).status()?;

        Ok(())
    }
}
