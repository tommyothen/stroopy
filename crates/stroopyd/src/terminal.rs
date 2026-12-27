//! What you see if you start it yourself in a terminal. As a service it logs
//! instead, and none of this prints.

use crate::focus;
use anyhow::Error;
use serde::Deserialize;
use std::{io::IsTerminal, process::Stdio, sync::OnceLock};
use stroopy_core::{COMMAND, NAME};
use tokio::process::Command;

static FRIENDLY: OnceLock<bool> = OnceLock::new();

/// True if someone is there to read it. They can ask for the logs instead, with
/// `--verbose` or `RUST_LOG`.
pub fn start() -> bool {
    let verbose = std::env::args().any(|arg| arg == "--verbose" || arg == "-v")
        || std::env::var_os("RUST_LOG").is_some();
    *FRIENDLY.get_or_init(|| !verbose && std::io::stderr().is_terminal())
}

fn friendly() -> bool {
    FRIENDLY.get().copied().unwrap_or(false)
}

fn print(style: &str, text: &str) {
    if !friendly() {
        return;
    }
    let set = |name| std::env::var_os(name).is_some_and(|value| !value.is_empty());
    if set("NO_COLOR") || std::env::var_os("TERM").is_some_and(|term| term == "dumb") {
        eprintln!("{text}");
    } else {
        eprintln!("\x1b[{style}m{text}\x1b[0m");
    }
}

pub fn say(text: &str) {
    print("0", text);
}

/// For things you don't need to read.
pub fn quietly(text: &str) {
    print("2", text);
}

/// Say what it means for them and what to do about it.
pub fn problem(text: &str) {
    print("33", text);
}

pub fn error(error: &Error) {
    let text = format!("{error:#}").replace(" (os error 2)", "");
    let mut letters = text.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    problem(&first.chain(letters).collect::<String>());
}

/// Other programs' messages belong in the logs.
pub fn child_errors() -> Stdio {
    if friendly() {
        Stdio::null()
    } else {
        Stdio::inherit()
    }
}

pub fn typed(text: &str, millis: u64) {
    let words = text.split_whitespace().count();
    let s = if words == 1 { "" } else { "s" };
    let secs = millis as f32 / 1000.0;
    quietly(&format!("Typed {words} word{s} in {secs:.1} s"));
}

pub async fn ready() {
    if !friendly() {
        return;
    }
    print("1", &format!("Ready. {}", how_to_talk().await));
    // Those keys are bound through Hyprland.
    if focus::is_known() {
        say("Backspace takes a word back. Escape cancels. Ctrl+C quits.");
    } else {
        say("Ctrl+C quits.");
    }
}

/// None if nobody is there to read it.
pub async fn already_running() -> Option<String> {
    if !friendly() {
        return None;
    }
    let how = how_to_talk().await;
    Some(format!("{NAME} is already running. {how}"))
}

async fn how_to_talk() -> String {
    let binds = Command::new("hyprctl").args(["binds", "-j"]).output().await;
    let binds: Vec<Bind> = binds
        .ok()
        .and_then(|output| serde_json::from_slice(&output.stdout).ok())
        .unwrap_or_default();
    binds.iter().find_map(Bind::how_to_talk).unwrap_or_else(|| {
        format!("Bind a key to `{COMMAND} start`, and letting go of it to `{COMMAND} stop`.")
    })
}

#[derive(Deserialize)]
struct Bind {
    key: String,
    modmask: u32,
    description: String,
    arg: String,
}

impl Bind {
    /// None if it isn't the talk key. A bind made in Lua only shows its description.
    fn how_to_talk(&self) -> Option<String> {
        let runs = |action| self.arg.contains(&format!("{COMMAND} {action}"));
        let hold = runs("start") || self.description.to_lowercase().contains("hold to talk");
        match (hold, runs("toggle")) {
            (true, _) => Some(format!("Hold {} and talk.", self.name())),
            (_, true) => Some(format!("Press {} to start and stop.", self.name())),
            _ => None,
        }
    }

    fn name(&self) -> String {
        let side = [("_L", "Left"), ("_R", "Right")]
            .into_iter()
            .find_map(|(end, side)| Some((self.key.strip_suffix(end)?, side)));
        if let Some((key, side)) = side {
            return format!("{side} {}", key.replace("Control", "Ctrl"));
        }
        if self.key.is_empty() {
            return "your talk key".to_owned();
        }
        let held = [(64, "Super"), (4, "Ctrl"), (8, "Alt"), (1, "Shift")];
        let held = held.iter().filter(|(bit, _)| self.modmask & bit != 0);
        held.map(|(_, name)| *name)
            .chain([&self.key[..]])
            .collect::<Vec<_>>()
            .join("+")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_talk_key() {
        let bind = |key: &str, modmask, description: &str, arg: &str| {
            let (key, description, arg) = (key.into(), description.into(), arg.into());
            let bind = Bind {
                key,
                modmask,
                description,
                arg,
            };
            bind.how_to_talk()
        };
        let lua = bind("Alt_R", 8, "Anything: hold to talk", "285");
        assert_eq!(lua.unwrap(), "Hold Right Alt and talk.");
        let start = format!("{COMMAND} start");
        assert_eq!(bind("F9", 0, "", &start).unwrap(), "Hold F9 and talk.");
        let toggle = format!("/usr/bin/{COMMAND} toggle");
        let toggle = bind("D", 64, "", &toggle).unwrap();
        assert_eq!(toggle, "Press Super+D to start and stop.");
        assert_eq!(bind("Q", 64, "Open Terminal: foot", "28"), None);
    }
}
