//! `murmur settings`: opens the settings window and keeps the config file in step.
//!
//! The window only draws. It gets a `State` as a JSON line whenever something
//! changes, and sends back one `Change` per click.

use crate::connect;
use anyhow::{Context, Result};
use murmur_core::{
    config::{
        self, models_dir, Config, Engine, Place, Position, Size, SoundText, VocabularyConfig,
    },
    ipc::{Command, Event},
    vocabulary::{key, Learned},
    NAME,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::Stdio,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process,
};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table};

#[derive(Serialize)]
struct State {
    /// For the title bar.
    name: &'static str,
    place: Place,
    size: Size,
    position: Position,
    learn: bool,
    words: Vec<Word>,
    /// The model for words on screen is there to be used.
    can_look: bool,
    look: bool,
    speech: Vec<Model>,
    cleanup: Model,
    /// The model for sounds is there to be used.
    can_spot: bool,
    spot: bool,
    write: SoundText,
    speech_ms: u64,
    cleanup_ms: u64,
}

#[derive(Debug, PartialEq, Serialize)]
struct Word {
    text: String,
    /// You added it, rather than Murmur learning it.
    mine: bool,
    on: bool,
}

#[derive(Serialize)]
struct Model {
    name: String,
    /// Empty if it can't be picked.
    file: String,
    on: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "change", rename_all = "snake_case")]
enum Change {
    Place { to: Place },
    Size { to: Size },
    Position { to: Position },
    Learn { on: bool },
    Word { to: String, on: bool },
    Speech { to: String },
    Cleanup { on: bool },
    Look { on: bool },
    Spot { on: bool },
    Write { to: SoundText },
}

pub async fn run() -> Result<()> {
    let program = config::load()?.settings;
    let mut window = process::Command::new(&program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| format!("could not open {}", program.display()))?;
    let mut to_window = window.stdin.take().context("no way to reach the window")?;
    let from_window = window.stdout.take().context("no way to hear the window")?;
    let mut changes = BufReader::new(from_window).lines();

    // The settings still work while the daemon is stopped.
    let mut daemon = connect().await.ok().map(BufReader::new);
    let mut speed = (0, 0);
    // Your words, newest first. Ones switched off stay on show, so you can undo it.
    let mut mine = config::load()?.vocabulary.words;
    mine.reverse();
    let mut line = String::new();
    loop {
        let state = state(&config::load()?, &Learned::load()?, &mine, speed);
        let mut json = serde_json::to_vec(&state)?;
        json.push(b'\n');
        if to_window.write_all(&json).await.is_err() {
            return Ok(());
        }
        // Wait for something that changes what the window shows.
        loop {
            line.clear();
            let heard = async {
                match &mut daemon {
                    Some(daemon) => daemon.read_line(&mut line).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                change = changes.next_line() => {
                    let Some(change) = change? else { return Ok(()) };
                    let change = serde_json::from_str(&change)?;
                    if let Change::Word { to, on: true } = &change {
                        if !mine.contains(to) {
                            mine.insert(0, to.clone());
                        }
                    }
                    edit_file(&change)?;
                    if let Some(daemon) = &mut daemon {
                        let mut reload = serde_json::to_vec(&Command::Reload)?;
                        reload.push(b'\n');
                        let _ = daemon.get_mut().write_all(&reload).await;
                    }
                    if matches!(change, Change::Speech { .. } | Change::Cleanup { .. }) {
                        speed = (0, 0);
                    }
                    break;
                }
                read = heard => {
                    if !matches!(read, Ok(n) if n > 0) {
                        daemon = None;
                    } else if let Ok(Event::Speed { speech_ms, cleanup_ms }) = serde_json::from_str(&line) {
                        speed = (speech_ms, cleanup_ms);
                        break;
                    }
                }
            }
        }
    }
}

fn state(cfg: &Config, learned: &Learned, mine: &[String], speed: (u64, u64)) -> State {
    State {
        name: NAME,
        place: cfg.recorder.place,
        size: cfg.recorder.size,
        position: cfg.recorder.position,
        learn: cfg.vocabulary.learn,
        words: words(&cfg.vocabulary, learned, mine),
        can_look: cfg.screen.model.join("model.onnx").exists(),
        look: cfg.screen.enabled,
        speech: speech_models(&cfg.speech.engine),
        cleanup: Model {
            name: name(&cfg.cleanup.engine),
            file: String::new(),
            on: cfg.cleanup.enabled,
        },
        can_spot: cfg.sounds.head.exists() && cfg.sounds.mmproj.exists(),
        spot: cfg.sounds.spot,
        write: cfg.sounds.write,
        speech_ms: speed.0,
        cleanup_ms: speed.1,
    }
}

/// Yours first, then learned ones with the most used at the top.
fn words(cfg: &VocabularyConfig, learned: &Learned, mine: &[String]) -> Vec<Word> {
    let ignored: HashSet<String> = cfg.ignore.iter().map(|word| key(word)).collect();
    let yours = mine.iter().map(|text| (text, true));
    let learned_words = learned.words.iter().map(|text| (text, false));
    let mut seen = HashSet::new();
    yours
        .chain(learned_words)
        .filter(|(text, _)| seen.insert(key(text)))
        .map(|(text, mine)| Word {
            text: text.clone(),
            mine,
            on: !ignored.contains(&key(text))
                && (cfg.words.contains(text) || learned.words.contains(text)),
        })
        .collect()
}

/// The model in use and any others in the models folder.
fn speech_models(engine: &Engine) -> Vec<Model> {
    let Engine::Local { model: current, .. } = engine else {
        return vec![Model {
            name: name(engine),
            file: String::new(),
            on: true,
        }];
    };
    let mut files: Vec<PathBuf> = std::fs::read_dir(models_dir())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| encoder(path).exists())
        .collect();
    if !files.contains(current) {
        files.push(current.clone());
    }
    files.sort();
    files
        .iter()
        .map(|path| Model {
            name: file_name(path),
            file: path.display().to_string(),
            on: path == current,
        })
        .collect()
}

/// The audio half of a speech model sits next to it.
fn encoder(model: &Path) -> PathBuf {
    let name = model.file_name().unwrap_or_default().to_string_lossy();
    model.with_file_name(format!("mmproj-{name}"))
}

fn name(engine: &Engine) -> String {
    match engine {
        Engine::Local { model, .. } => file_name(model),
        Engine::Api { url, model, .. } if model.is_empty() => url.clone(),
        Engine::Api { model, .. } => model.clone(),
    }
}

/// `cohere-transcribe-2.0-nano-Q8_0.gguf` is "Cohere Transcribe 2.0 Nano".
fn file_name(path: &Path) -> String {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    if stem.starts_with("s1-mini") {
        return "S1-mini by Superwhisper".into();
    }
    let quant = |part: &str| {
        let mut letters = part.chars();
        matches!(letters.next(), Some('q' | 'Q'))
            && letters.next().is_some_and(|c| c.is_ascii_digit())
    };
    let words = stem.split('-').filter(|part| !quant(part)).map(|part| {
        let mut letters = part.chars();
        letters.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(letters).collect()
        })
    });
    words.collect::<Vec<_>>().join(" ")
}

fn edit_file(change: &Change) -> Result<()> {
    // Follows a link, so a config kept in a dotfiles repo stays there.
    let path = config::config_path();
    let path = path.canonicalize().unwrap_or(path);
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let edited = edit(&raw, change)?;
    config::parse(&edited)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, edited)?;
    if let Ok(old) = path.metadata() {
        std::fs::set_permissions(&temporary, old.permissions())?;
    }
    std::fs::rename(temporary, path)?;
    Ok(())
}

/// Changes one setting and leaves the rest of the file as it was, comments included.
fn edit(raw: &str, change: &Change) -> Result<String> {
    let mut file: DocumentMut = raw.parse()?;
    match change {
        Change::Place { to } => set(&mut file, "recorder", "place", text(to)?)?,
        Change::Size { to } => set(&mut file, "recorder", "size", text(to)?)?,
        Change::Position { to } => set(&mut file, "recorder", "position", text(to)?)?,
        Change::Learn { on } => set(&mut file, "vocabulary", "learn", *on)?,
        Change::Cleanup { on } => set(&mut file, "cleanup", "enabled", *on)?,
        Change::Look { on } => set(&mut file, "screen", "enabled", *on)?,
        Change::Spot { on } => set(&mut file, "sounds", "spot", *on)?,
        Change::Write { to } => set(&mut file, "sounds", "write", text(to)?)?,
        Change::Speech { to } => {
            let mut engine = InlineTable::new();
            engine.insert("kind", "local".into());
            engine.insert("model", to.as_str().into());
            engine.insert(
                "mmproj",
                encoder(Path::new(to)).display().to_string().into(),
            );
            set(&mut file, "speech", "engine", engine)?;
        }
        Change::Word { to, on } => {
            let learned = Learned::load()?.words;
            edit_word(&mut file, to, *on, &learned)?;
        }
    }
    Ok(file.to_string())
}

/// Learned words can only be ignored. Yours come and go.
fn edit_word(file: &mut DocumentMut, word: &str, on: bool, learned: &[String]) -> Result<()> {
    let wanted = key(word);
    let same = |item: &toml_edit::Value| item.as_str().is_some_and(|text| key(text) == wanted);
    let known = learned.iter().any(|text| key(text) == wanted);
    list(file, "ignore")?.retain(|item| !same(item));
    let words = list(file, "words")?;
    if !on {
        words.retain(|item| !same(item));
        if known {
            list(file, "ignore")?.push(word);
        }
    } else if !learned.iter().any(|text| text == word) && !words.iter().any(same) {
        words.push(word);
    }
    Ok(())
}

fn text(value: &impl Serialize) -> Result<String> {
    let value = serde_json::to_value(value)?;
    Ok(value.as_str().context("not a word")?.to_owned())
}

fn table<'a>(file: &'a mut DocumentMut, name: &str) -> Result<&'a mut Table> {
    file.entry(name)
        .or_insert(Item::Table(Table::new()))
        .as_table_mut()
        .with_context(|| format!("[{name}] is not a table"))
}

fn set(
    file: &mut DocumentMut,
    section: &str,
    name: &str,
    value: impl Into<toml_edit::Value>,
) -> Result<()> {
    table(file, section)?.insert(name, toml_edit::value(value));
    Ok(())
}

fn list<'a>(file: &'a mut DocumentMut, name: &str) -> Result<&'a mut Array> {
    table(file, "vocabulary")?
        .entry(name)
        .or_insert(toml_edit::value(Array::new()))
        .as_array_mut()
        .with_context(|| format!("vocabulary.{name} is not a list"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "# mine\nwindow = \"w\"\n\n[vocabulary]\n# names\nwords = [\"Qwen\"]\n";

    #[test]
    fn a_change_keeps_the_rest_of_the_file() {
        let change = serde_json::from_str(r#"{"change":"place","to":"window","on":false}"#);
        let edited = edit(FILE, &change.unwrap()).unwrap();
        assert!(edited.starts_with(FILE));
        assert_eq!(
            config::parse(&edited).unwrap().recorder.place,
            Place::Window
        );
    }

    #[test]
    fn picking_a_speech_model_brings_its_encoder() {
        let to = "/m/big.gguf".to_owned();
        let edited = edit(
            "[speech.engine]\nkind = \"api\"\nurl = \"u\"\n",
            &Change::Speech { to },
        );
        let Engine::Local { model, mmproj } =
            config::parse(&edited.unwrap()).unwrap().speech.engine
        else {
            panic!("not local")
        };
        assert_eq!(model, Path::new("/m/big.gguf"));
        assert_eq!(mmproj.as_deref(), Some(Path::new("/m/mmproj-big.gguf")));
    }

    #[test]
    fn words_go_off_and_back_on() {
        let learned = ["OpenWrt".to_owned()];
        let mut file: DocumentMut = FILE.parse().unwrap();
        let mut now = |word: &str, on: bool| {
            edit_word(&mut file, word, on, &learned).unwrap();
            let vocabulary = config::parse(&file.to_string()).unwrap().vocabulary;
            (vocabulary.words, vocabulary.ignore)
        };
        assert_eq!(
            now("OpenWrt", false),
            (vec!["Qwen".into()], vec!["OpenWrt".into()])
        );
        assert_eq!(now("OpenWrt", true), (vec!["Qwen".into()], vec![]));
        assert_eq!(now("Qwen", false), (vec![], vec![]));
        assert_eq!(now("Qwen", true), (vec!["Qwen".into()], vec![]));
        assert!(file.to_string().contains("# names"));
    }

    #[test]
    fn model_files_get_readable_names() {
        let name = |file: &str| file_name(Path::new(file));
        assert_eq!(
            name("cohere-transcribe-2.0-nano-Q8_0.gguf"),
            "Cohere Transcribe 2.0 Nano"
        );
        assert_eq!(name("s1-mini-q4_k_m.gguf"), "S1-mini by Superwhisper");
    }
}
