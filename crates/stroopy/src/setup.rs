//! First-run setup: fetches the models and gives Stroopy a key to listen for.
//!
//! The window asks for each step. Nothing is downloaded or written before that.

use crate::settings::replace;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    process::Stdio,
};
use stroopy_core::config::{Config, Engine};
use tokio::{
    process::Command,
    sync::mpsc,
    task::JoinHandle,
    time::{interval, sleep, Duration},
};

struct Download {
    /// The repository and the commit it was checked at.
    from: &'static str,
    name: &'static str,
    size: u64,
    sha256: &'static str,
}

const COHERE: &str =
    "ggml-org/cohere-transcribe-2.0-nano-GGUF/resolve/b136349f147af4160b079e667e00601eda37a4a8";
const S1_MINI: &str = "superwhisper/s1-mini-GGUF/resolve/34add00a48a2e5d24e5a4ee5405a99620a3a240c";

/// The default models.
const DOWNLOADS: [Download; 3] = [
    Download {
        from: COHERE,
        name: "cohere-transcribe-2.0-nano-Q8_0.gguf",
        size: 89_564_544,
        sha256: "f74c2d3aad7fd4d21a35d4f073c52f773174f23f08e45714310defbc5ca711b7",
    },
    Download {
        from: COHERE,
        name: "mmproj-cohere-transcribe-2.0-nano-Q8_0.gguf",
        size: 383_457_888,
        sha256: "8d63b09ac86cea21f190e35a3e7dabd0a1357499590fa9c7984c6e72c51ef90c",
    },
    Download {
        from: S1_MINI,
        name: "s1-mini-q4_k_m.gguf",
        size: 484_219_808,
        sha256: "3b41ebe2502cbd03e811d5d16b022f5ab551eda58d62597d152f89535003c634",
    },
];

struct Key {
    name: &'static str,
    /// What Hyprland calls it.
    sym: &'static str,
    /// The kernel's key code plus 8.
    code: u32,
    modifier: bool,
}

const KEYS: [Key; 3] = [
    Key {
        name: "Right Alt",
        sym: "Alt_R",
        code: 108,
        modifier: true,
    },
    Key {
        name: "Right Ctrl",
        sym: "Control_R",
        code: 105,
        modifier: true,
    },
    Key {
        name: "F9",
        sym: "F9",
        code: 75,
        modifier: false,
    },
];

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Models {
    Missing,
    Fetching,
    Failed,
    Ready,
}

/// What the window shows.
#[derive(Clone, Serialize)]
pub struct Shown {
    models: Models,
    percent: u64,
    /// Why fetching them failed.
    why: String,
    /// Keys to pick from. Empty if one is set up, or this isn't Hyprland.
    keys: Vec<Choice>,
    /// The key in use, if it has a name.
    pub key: String,
    /// Set when the config can't be edited, so you have to do it.
    script: String,
    /// Why the key didn't work out.
    problem: String,
    /// It now starts when you log in.
    starts: bool,
}

#[derive(Clone, Serialize)]
struct Choice {
    name: &'static str,
    note: &'static str,
    free: bool,
}

pub enum Progress {
    At(u64),
    Done,
    Failed(String),
}

pub struct Setup {
    pub shown: Shown,
    missing: Vec<(&'static Download, PathBuf)>,
    task: Option<JoinHandle<()>>,
}

impl Setup {
    pub async fn check(cfg: &Config) -> Self {
        let missing = missing(cfg);
        let mut shown = Shown {
            models: if missing.is_empty() {
                Models::Ready
            } else {
                Models::Missing
            },
            percent: 0,
            why: String::new(),
            keys: Vec::new(),
            key: String::new(),
            script: String::new(),
            problem: String::new(),
            starts: false,
        };
        if let Some(binds) = binds().await {
            if let Some(bind) = binds.iter().find(|bind| bind.ours()) {
                shown.key = bind.name();
            } else if !mentioned() {
                let accents = types_accents().await;
                shown.keys = KEYS.iter().map(|key| key.choice(&binds, accents)).collect();
                if !editable(&hypr_dir().join("hyprland.lua")) {
                    shown.script = script(&KEYS[0]);
                }
            }
        }
        Self {
            shown,
            missing,
            task: None,
        }
    }

    pub fn needed(&self) -> bool {
        !self.missing.is_empty() || !self.shown.keys.is_empty()
    }

    /// Carries on from wherever the last try got to.
    pub fn fetch(&mut self, progress: mpsc::UnboundedSender<Progress>) {
        if self.shown.models == Models::Fetching || self.missing.is_empty() {
            return;
        }
        self.shown.models = Models::Fetching;
        self.shown.why.clear();
        let files = self.missing.clone();
        self.task = Some(tokio::spawn(async move {
            let end = match fetch(&files, &progress).await {
                Ok(()) => Progress::Done,
                Err(error) => Progress::Failed(format!("{error:#}")),
            };
            let _ = progress.send(end);
        }));
    }

    pub fn progress(&mut self, now: Progress) {
        match now {
            Progress::At(percent) => self.shown.percent = percent,
            Progress::Done => {
                self.shown.models = Models::Ready;
                self.missing.clear();
            }
            Progress::Failed(why) => {
                self.shown.models = Models::Failed;
                self.shown.why = why;
            }
        }
    }

    /// Gives Stroopy the key called `name`.
    pub async fn bind(&mut self, name: &str) {
        let Some(key) = KEYS.iter().find(|key| key.name == name) else {
            return;
        };
        match bind(key).await {
            Ok(()) => {
                self.shown.key = key.name.into();
                self.shown.keys.clear();
                self.shown.problem.clear();
            }
            Err(error) => self.shown.problem = format!("{error:#}"),
        }
    }

    /// Starts the daemon, now and whenever you log in.
    pub async fn start(&mut self) {
        let systemctl = |args: &'static [&'static str]| {
            let mut command = Command::new("systemctl");
            command.arg("--user").args(args).output()
        };
        let _ = systemctl(&["daemon-reload"]).await;
        let started = systemctl(&["enable", "--now", "stroopyd"]).await;
        self.shown.starts = started.is_ok_and(|output| output.status.success());
        if !self.shown.starts {
            self.shown.problem = "I couldn’t start. Run stroopyd to see why".into();
        }
    }
}

impl Drop for Setup {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

/// Default models the config asks for that aren't there. Any others are up to you.
fn missing(cfg: &Config) -> Vec<(&'static Download, PathBuf)> {
    let cleanup = cfg.cleanup.enabled.then_some(&cfg.cleanup.engine);
    [Some(&cfg.speech.engine), cleanup]
        .into_iter()
        .flatten()
        .flat_map(|engine| match engine {
            Engine::Local { model, mmproj } => [Some(model), mmproj.as_ref()],
            Engine::Api { .. } => [None, None],
        })
        .flatten()
        .filter(|path| !path.exists())
        .filter_map(|path| {
            let known = |file: &&Download| path.file_name() == Some(OsStr::new(file.name));
            Some((DOWNLOADS.iter().find(known)?, path.clone()))
        })
        .collect()
}

async fn fetch(
    files: &[(&Download, PathBuf)],
    progress: &mpsc::UnboundedSender<Progress>,
) -> Result<()> {
    let total: u64 = files.iter().map(|(file, _)| file.size).sum();
    let mut done = 0;
    for (file, path) in files {
        if !path.exists() {
            fetch_one(file, path, |size| {
                let _ = progress.send(Progress::At((done + size) * 100 / total));
            })
            .await?;
        }
        done += file.size;
    }
    Ok(())
}

async fn fetch_one(file: &Download, path: &Path, at: impl Fn(u64)) -> Result<()> {
    std::fs::create_dir_all(path.parent().context("no folder to put it in")?)?;
    let part = path.with_extension("gguf.part");
    let size = || part.metadata().map_or(0, |part| part.len());
    if size() < file.size {
        let mut curl = Command::new("curl")
            .args(["--fail", "--location", "--silent", "--show-error"])
            .args(["--proto", "=https", "--proto-redir", "=https"])
            .args(["--retry", "3", "--continue-at", "-", "--output"])
            .arg(&part)
            .arg(format!(
                "https://huggingface.co/{}/{}",
                file.from, file.name
            ))
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("curl isn’t installed")?;
        let mut tick = interval(Duration::from_millis(500));
        let status = loop {
            tokio::select! {
                status = curl.wait() => break status?,
                _ = tick.tick() => at(size()),
            }
        };
        if !status.success() {
            let said = curl.wait_with_output().await?.stderr;
            let said = String::from_utf8_lossy(&said);
            let last = said.lines().last().unwrap_or("The download stopped");
            // `curl: (6) Could not resolve host`
            bail!("{}", last.rsplit_once(") ").map_or(last, |(_, why)| why));
        }
    }
    let sum = Command::new("sha256sum").arg(&part).output().await?.stdout;
    if !sum.starts_with(file.sha256.as_bytes()) {
        std::fs::remove_file(&part)?;
        bail!("A model arrived damaged");
    }
    std::fs::rename(&part, path)?;
    Ok(())
}

#[derive(Deserialize)]
struct Bind {
    key: String,
    keycode: u32,
    modmask: u32,
    description: String,
    arg: String,
}

impl Bind {
    fn ours(&self) -> bool {
        [&self.description, &self.arg]
            .iter()
            .any(|text| text.to_lowercase().contains("stroopy"))
    }

    fn name(&self) -> String {
        KEYS.iter()
            .find(|key| key.is(self))
            .map_or_else(|| self.key.clone(), |key| key.name.into())
    }
}

impl Key {
    fn is(&self, bind: &Bind) -> bool {
        self.code == bind.keycode || self.sym.eq_ignore_ascii_case(&bind.key)
    }

    fn choice(&self, binds: &[Bind], accents: bool) -> Choice {
        let taken = binds
            .iter()
            .any(|bind| self.is(bind) && (self.modifier || bind.modmask == 0));
        let accents = accents && self.sym == "Alt_R";
        Choice {
            name: self.name,
            note: if taken {
                "Hyprland already uses it"
            } else if accents {
                "You’d lose it for typing accents"
            } else {
                "No other shortcut uses it"
            },
            free: !taken && !accents,
        }
    }
}

async fn hyprctl(args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("hyprctl").args(args).output().await.ok()?;
    output.status.success().then_some(output.stdout)
}

/// None if this isn't Hyprland.
async fn binds() -> Option<Vec<Bind>> {
    serde_json::from_slice(&hyprctl(&["binds", "-j"]).await?).ok()
}

/// Whether Right Alt is AltGr. Only a plain US layout does without.
async fn types_accents() -> bool {
    #[derive(Deserialize)]
    struct Devices {
        keyboards: Vec<Keyboard>,
    }
    #[derive(Deserialize)]
    struct Keyboard {
        layout: String,
        variant: String,
    }
    let devices = hyprctl(&["devices", "-j"]).await.unwrap_or_default();
    serde_json::from_slice::<Devices>(&devices).is_ok_and(|devices| {
        devices.keyboards.iter().any(|keyboard| {
            keyboard.variant.contains("intl") || keyboard.layout.split(',').any(|name| name != "us")
        })
    })
}

fn hypr_dir() -> PathBuf {
    let config = stroopy_core::config::config_path();
    let base = config.ancestors().nth(2).unwrap_or(Path::new("/"));
    base.join("hypr")
}

/// Whether a config file runs it in a way that Hyprland's own list doesn't show.
fn mentioned() -> bool {
    fn search(dir: &Path, depth: u8) -> bool {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                let path = entry.path();
                if path.is_dir() {
                    return depth > 0 && search(&path, depth - 1);
                }
                std::fs::read_to_string(path).is_ok_and(|text| {
                    text.contains("stroopy start") || text.contains("stroopy toggle")
                })
            })
    }
    search(&hypr_dir(), 3)
}

fn editable(config: &Path) -> bool {
    let Ok(config) = config.canonicalize() else {
        return false;
    };
    // Saving swaps the file, so its folder has to take a new one.
    let Some(dir) = config.parent().and_then(|dir| dir.to_str()) else {
        return false;
    };
    let Ok(dir) = std::ffi::CString::new(dir) else {
        return false;
    };
    unsafe { libc::access(dir.as_ptr(), libc::W_OK) == 0 }
}

const HEADER: &str = "-- Written by Stroopy when you picked a key.";
/// Hyprland stops reading a config at a file it can't find, hence the pcall.
const LINE: &str = r#"pcall(require, "stroopy")"#;

fn script(key: &Key) -> String {
    let Key {
        name,
        code,
        modifier,
        ..
    } = key;
    format!(
        r#"{HEADER} Yours to change.
-- Hold {name} to talk, Escape cancels.
local installed = os.getenv("HOME") .. "/.local/bin/stroopy"
local file = io.open(installed)
if file then file:close() end
local program = file and installed or "stroopy"
-- Key events carry the kernel's key code plus 8.
local KEY, ESCAPE = {code}, 9
local held = false

local function send(command) hl.dispatch(hl.dsp.exec_cmd(program .. " " .. command)) end

hl.bind("code:" .. KEY, function()
    if held then return end
    held = true
    send("start")
end, {{ description = "Stroopy: hold to talk", ignore_mods = {modifier} }})

-- A release bind can miss a modifier key, so watch the key itself.
hl.on("input.keyboard.key", function(code, _, state)
    if not held then return end
    if code == KEY and state == 0 then
        held = false
        send("stop")
    elseif code == ESCAPE and state == 1 then
        held = false
        send("cancel")
    end
end)

-- Blurs what's behind the recorder window, but not behind its shadow.
hl.layer_rule({{
    name         = "stroopy",
    match        = {{ namespace = "^stroopy$" }},
    blur         = true,
    ignore_alpha = 0.18,
}})
"#
    )
}

/// Adds the key to Hyprland's config, and takes it out again if that didn't work.
async fn bind(key: &Key) -> Result<()> {
    let dir = hypr_dir();
    let ours = dir.join("stroopy.lua");
    let old = std::fs::read_to_string(&ours).ok();
    ensure!(
        old.as_ref().is_none_or(|text| text.starts_with(HEADER)),
        "There’s already a stroopy.lua in your Hyprland config"
    );
    // Follows a link, so a config kept in a dotfiles repo stays there.
    let config = dir.join("hyprland.lua").canonicalize()?;
    let before = std::fs::read_to_string(&config)?;
    replace(&ours, &script(key))?;
    if !before.lines().any(|line| line.trim() == LINE) {
        let gap = if before.ends_with('\n') { "" } else { "\n" };
        replace(&config, &format!("{before}{gap}{LINE}\n"))?;
    }
    for _ in 0..10 {
        let _ = hyprctl(&["reload"]).await;
        sleep(Duration::from_millis(200)).await;
        let binds = binds().await.unwrap_or_default();
        if binds.iter().any(|bind| bind.ours() && key.is(bind)) {
            return Ok(());
        }
    }
    replace(&config, &before)?;
    match old {
        Some(old) => replace(&ours, &old)?,
        None => std::fs::remove_file(&ours)?,
    }
    let _ = hyprctl(&["reload"]).await;
    bail!("Hyprland didn’t take it, so I’ve put your config back")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bound(key: &str, keycode: u32, modmask: u32) -> Bind {
        Bind {
            key: key.into(),
            keycode,
            modmask,
            description: String::new(),
            arg: String::new(),
        }
    }

    #[test]
    fn a_key_in_use_is_not_free() {
        let [right_alt, _, f9] = &KEYS;
        assert!(!right_alt.choice(&[bound("Alt_R", 0, 8)], false).free);
        assert!(!right_alt.choice(&[bound("", 108, 0)], false).free);
        assert!(!right_alt.choice(&[], true).free);
        // Super with F9 leaves F9 on its own alone.
        assert!(f9.choice(&[bound("F9", 0, 64)], true).free);
        assert!(!f9.choice(&[bound("F9", 0, 0)], true).free);
    }

    #[test]
    fn only_fetches_default_models_the_config_uses() {
        let names =
            |cfg: &Config| -> Vec<_> { missing(cfg).iter().map(|(file, _)| file.name).collect() };
        let mut cfg = Config::default();
        let Engine::Local { model, mmproj } = &mut cfg.speech.engine else {
            panic!("not local")
        };
        *model = "/nowhere/my-own.gguf".into();
        *mmproj = Some(format!("/nowhere/{}", DOWNLOADS[1].name).into());
        cfg.cleanup.enabled = false;
        assert_eq!(names(&cfg), [DOWNLOADS[1].name]);
        cfg.speech.engine = Engine::Api {
            url: "u".into(),
            model: String::new(),
            api_key_env: None,
        };
        assert!(names(&cfg).is_empty());
    }
}
