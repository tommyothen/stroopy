//! `stroopy settings`: opens the window with your notes and settings, and keeps
//! your notes and the config file in step with it.
//!
//! The window only draws. It gets a `News` as a JSON line whenever something
//! changes, and sends back one `Change` per click or edit.

use crate::{
    connect,
    notes::{Notes, Shown},
    setup::{self, Setup},
    theme::Theme,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    process::Stdio,
};
use stroopy_core::{
    config::{
        self, models_dir, Config, Engine, Place, Position, Size, SoundText, VocabularyConfig,
    },
    ipc::{Command, Event, Topic},
    shared::Shared,
    vocabulary::{can_swap, is_ordinary, key, Learned, Vocabulary},
    NAME,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::UnixStream,
    process::{self, ChildStdin},
    signal::unix::{signal, SignalKind},
    sync::mpsc,
    time::{sleep, timeout, Duration},
};
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table};

/// One line to the window.
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum News {
    Settings(Box<State>),
    /// Only while something is missing.
    Setup(setup::Shown),
    Theme {
        dark: bool,
        still: bool,
    },
    /// All of them, once.
    Notes {
        notes: Vec<Shown>,
    },
    Note(Shown),
    /// Whether the disk is taking them.
    Saved {
        ok: bool,
    },
    State {
        now: &'static str,
        /// What's being recorded won't be typed.
        practice: bool,
    },
    /// Whether what you say now is practice.
    Practising {
        id: u64,
        on: bool,
    },
    /// What one recording sounded like while you practised `word`.
    Heard {
        word: String,
        tries: Vec<Try>,
    },
    /// What came of a `Swap`.
    Swapped {
        id: u64,
        verdict: Verdict,
        /// For the note it sent, in order.
        fixes: Vec<Fix>,
    },
    Levels {
        bands: Vec<f32>,
    },
}

/// One place in a note, in bytes, and what goes there.
#[derive(Serialize)]
struct Fix {
    from: usize,
    to: usize,
    word: String,
}

#[derive(Serialize)]
struct State {
    /// For the title bar.
    name: &'static str,
    /// What you hold to talk. Empty if it isn't known.
    key: String,
    place: Place,
    size: Size,
    position: Position,
    dust: bool,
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
    /// You added it, rather than Stroopy learning it.
    mine: bool,
    on: bool,
    /// What gets swapped for it.
    heard: Vec<String>,
}

#[derive(Debug, PartialEq, Serialize)]
struct Try {
    text: String,
    verdict: Verdict,
}

/// What a swap from something would do.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Good,
    /// It comes out as the word already.
    Right,
    /// You'd lose words you really meant to say.
    Ordinary,
    /// It would never match.
    Never,
    /// Another swap would change what it comes out as, or it would change theirs.
    Clash,
    /// The file couldn't be changed.
    Failed,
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
    Place {
        to: Place,
    },
    Size {
        to: Size,
    },
    Position {
        to: Position,
    },
    Dust {
        on: bool,
    },
    Learn {
        on: bool,
    },
    Word {
        to: String,
        on: bool,
    },
    Swap(Swap),
    Unswap {
        to: String,
    },
    /// The word you're practising. Empty when you're done.
    Practice {
        id: u64,
        to: String,
    },
    Speech {
        to: String,
    },
    Cleanup {
        on: bool,
    },
    Look {
        on: bool,
    },
    Spot {
        on: bool,
    },
    Write {
        to: SoundText,
    },
    Note {
        id: u64,
        to: String,
    },
    Title {
        id: u64,
        to: String,
    },
    Delete {
        id: u64,
    },
    Restore {
        id: u64,
    },
    Copy {
        to: String,
    },
    Talk {
        on: bool,
    },
    /// Fetch the models.
    Fetch,
    /// Give Stroopy a key.
    Bind {
        to: String,
    },
    /// Setup got as far as trying it out.
    Ready,
}

/// Always write `to` where any of these are heard.
#[derive(Debug, Deserialize)]
struct Swap {
    /// Comes back with the answer.
    id: u64,
    to: String,
    heard: Vec<String>,
    /// Even if they're ordinary words.
    on: bool,
    /// The note to fix as well, if it came from one.
    text: String,
}

pub async fn run() -> Result<()> {
    let (saved, mut saves) = mpsc::unbounded_channel();
    let Some(mut notes) = Notes::open(saved)? else {
        ensure!(show_open_window().await, "it's already open");
        return Ok(());
    };
    let outcome = show(&mut notes, &mut saves).await;
    // The window has gone, but this stays until every note is on disk.
    notes.close();
    outcome
}

/// Brings the window that's already open to you. False if it can't be found, or
/// this isn't Hyprland.
async fn show_open_window() -> bool {
    #[derive(Deserialize)]
    struct Client {
        address: String,
        pid: i32,
    }
    async fn hyprctl(args: [&str; 2]) -> Option<Vec<u8>> {
        let output = process::Command::new("hyprctl").args(args).output().await;
        output.ok().map(|output| output.stdout)
    }
    // Only ours is started by another copy of this program.
    let me = std::fs::read_to_string("/proc/self/comm").unwrap_or_default();
    let ours = |client: &Client| {
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", client.pid)).ok()?;
        let parent = stat.rsplit_once(") ")?.1.split(' ').nth(1)?.to_owned();
        let name = std::fs::read_to_string(format!("/proc/{parent}/comm")).ok()?;
        Some(name == me)
    };
    let clients = hyprctl(["clients", "-j"]).await.unwrap_or_default();
    let clients: Vec<Client> = serde_json::from_slice(&clients).unwrap_or_default();
    let Some(window) = clients.iter().find(|client| ours(client) == Some(true)) else {
        return false;
    };
    let focus = format!("hl.dsp.focus({{ window = 'address:{}' }})", window.address);
    let said = hyprctl(["dispatch", &focus]).await.unwrap_or_default();
    said.starts_with(b"ok")
}

async fn show(notes: &mut Notes, saves: &mut mpsc::UnboundedReceiver<bool>) -> Result<()> {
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
    let mut terminate = signal(SignalKind::terminate())?;
    let mut theme = Theme::watch().await;
    // Everything still works while the daemon is stopped.
    let mut daemon = daemon().await;
    // Its own connection, as practice lasts until that closes. However this
    // window goes, your next dictation gets typed.
    let mut practice: Daemon = None;
    let mut practising = (0, String::new());
    let mut speed = (0, 0);
    // Your words, newest first. Ones switched off stay on show, so you can undo it.
    let mut mine = config::load()?.vocabulary.words;
    mine.reverse();
    let (fetching, mut fetched) = mpsc::unbounded_channel();
    let mut setup = Setup::check(&config::load()?).await;

    // Your notes stay open even if the config file has a mistake in it.
    let settings = |mine: &[String], speed, setup: &Setup| {
        let state = || anyhow::Ok(state(&config::load()?, &Learned::load()?, mine, speed));
        let mut state = state().inspect_err(complain).ok()?;
        state.key.clone_from(&setup.shown.key);
        Some(News::Settings(Box::new(state)))
    };
    tell(&mut to_window, look(&theme)).await;
    if let Some(news) = settings(&mine, speed, &setup) {
        tell(&mut to_window, news).await;
    }
    if setup.needed() {
        tell(&mut to_window, News::Setup(setup.shown.clone())).await;
    }
    tell(&mut to_window, News::Notes { notes: notes.all() }).await;
    loop {
        let news = tokio::select! {
            change = changes.next_line() => {
                let Some(change) = change? else { return Ok(()) };
                let change = match serde_json::from_str(&change) {
                    Ok(change) => change,
                    Err(error) => {
                        complain(&error.into());
                        continue;
                    }
                };
                if let Some(id) = change_note(notes, &change) {
                    notes.shown(id).map(News::Note)
                } else {
                    match change {
                        Change::Copy { to } => {
                            copy(&to).await;
                            None
                        }
                        Change::Talk { on } => {
                            let command = if on { Command::Start } else { Command::Stop };
                            ask(&mut daemon, &command).await;
                            None
                        }
                        Change::Practice { id, to } => {
                            practice = match to.is_empty() {
                                true => None,
                                false => practise().await,
                            };
                            practising = (id, to);
                            None
                        }
                        Change::Swap(asked) => {
                            let id = asked.id;
                            let (verdict, fixes) = swap(&mut mine, asked).unwrap_or_else(|error| {
                                complain(&error);
                                (Verdict::Failed, Vec::new())
                            });
                            tell(&mut to_window, News::Swapped { id, verdict, fixes }).await;
                            ask(&mut daemon, &Command::Reload).await;
                            settings(&mine, speed, &setup)
                        }
                        Change::Fetch => {
                            setup.fetch(fetching.clone());
                            Some(News::Setup(setup.shown.clone()))
                        }
                        Change::Bind { to } => {
                            setup.bind(&to).await;
                            if let Some(news) = settings(&mine, speed, &setup) {
                                tell(&mut to_window, news).await;
                            }
                            Some(News::Setup(setup.shown.clone()))
                        }
                        Change::Ready => {
                            if daemon.is_none() {
                                setup.start().await;
                            }
                            Some(News::Setup(setup.shown.clone()))
                        }
                        change => {
                            if let Err(error) = edit_file(&change, &mut mine) {
                                complain(&error);
                            }
                            ask(&mut daemon, &Command::Reload).await;
                            if matches!(change, Change::Speech { .. } | Change::Cleanup { .. }) {
                                speed = (0, 0);
                            }
                            settings(&mine, speed, &setup)
                        }
                    }
                }
            }
            Some(ok) = saves.recv() => Some(News::Saved { ok }),
            Some(now) = fetched.recv() => {
                setup.progress(now);
                Some(News::Setup(setup.shown.clone()))
            }
            Some(()) = theme.changed() => Some(look(&theme)),
            event = hear(&mut daemon) => match event {
                Some(Event::Speed { speech_ms, cleanup_ms }) => {
                    speed = (speech_ms, cleanup_ms);
                    settings(&mine, speed, &setup)
                }
                Some(Event::Levels { bands }) => Some(News::Levels { bands }),
                Some(Event::Recording { practice, .. }) => Some(News::State { now: "recording", practice }),
                Some(Event::Processing) => Some(now("processing")),
                Some(Event::Idle) => Some(now("idle")),
                Some(_) => None,
                None => {
                    daemon = None;
                    Some(now("idle"))
                }
            },
            event = hear(&mut practice) => match event {
                Some(Event::Practising { on: true }) => {
                    Some(News::Practising { id: practising.0, on: true })
                }
                Some(Event::Heard { text }) => Some(heard(&practising.1, &text)),
                // An older daemon says this straight away, as it can't do it.
                Some(Event::Error { .. }) => Some(heard(&practising.1, "")),
                // It has gone, or isn't free yet.
                Some(Event::Practising { on: false }) | None => {
                    practice = None;
                    Some(News::Practising { id: practising.0, on: false })
                }
                Some(_) => None,
            },
            () = sleep(Duration::from_millis(250)), if practice.is_none() && !practising.1.is_empty() => {
                practice = practise().await;
                None
            }
            // Only while it's stopped, such as during a restart.
            () = sleep(Duration::from_secs(2)), if daemon.is_none() => {
                daemon = self::daemon().await;
                None
            }
            _ = terminate.recv() => break,
        };
        if let Some(news) = news {
            tell(&mut to_window, news).await;
        }
    }
    // The window leaves once it can't hear anything, after its last edits.
    drop(to_window);
    let last = async {
        while let Ok(Some(change)) = changes.next_line().await {
            if let Ok(change) = serde_json::from_str(&change) {
                change_note(notes, &change);
            }
        }
    };
    let _ = timeout(Duration::from_secs(2), last).await;
    Ok(())
}

fn look(theme: &Theme) -> News {
    News::Theme {
        dark: theme.dark,
        still: theme.still,
    }
}

fn now(now: &'static str) -> News {
    let practice = false;
    News::State { now, practice }
}

fn complain(error: &anyhow::Error) {
    eprintln!("{error:#}");
}

/// The note it changed, or None if it was about something else.
fn change_note(notes: &mut Notes, change: &Change) -> Option<u64> {
    let id = match change {
        Change::Note { id, .. }
        | Change::Title { id, .. }
        | Change::Delete { id }
        | Change::Restore { id } => *id,
        _ => return None,
    };
    match change {
        Change::Note { to, .. } => notes.write(id, to.clone()),
        Change::Title { to, .. } => notes.name(id, to.clone()),
        Change::Delete { .. } => notes.delete(id),
        _ => notes.restore(id),
    }
    Some(id)
}

type Daemon = Option<Lines<BufReader<UnixStream>>>;

async fn daemon() -> Daemon {
    subscribe(vec![Topic::State, Topic::Speed, Topic::Levels]).await
}

/// Gets what you say next, from when it answers until you drop it.
async fn practise() -> Daemon {
    let mut daemon = subscribe(Vec::new()).await;
    ask(&mut daemon, &Command::Practice).await;
    daemon
}

async fn subscribe(to: Vec<Topic>) -> Daemon {
    let mut daemon = connect()
        .await
        .ok()
        .map(|daemon| BufReader::new(daemon).lines());
    ask(&mut daemon, &Command::Subscribe { to }).await;
    daemon
}

async fn ask(daemon: &mut Daemon, command: &Command) {
    if let Some(daemon) = daemon {
        let mut line = serde_json::to_vec(command).expect("commands are plain data");
        line.push(b'\n');
        // If it has gone, `hear` finds out.
        let _ = daemon.get_mut().get_mut().write_all(&line).await;
    }
}

/// None if it has gone.
async fn hear(daemon: &mut Daemon) -> Option<Event> {
    match daemon {
        Some(daemon) => {
            let line = daemon.next_line().await.ok()??;
            Some(serde_json::from_str(&line).unwrap_or(Event::Unknown))
        }
        None => std::future::pending().await,
    }
}

/// If the window has gone, its closed end shows up when reading from it.
async fn tell(window: &mut ChildStdin, news: News) {
    let mut line = serde_json::to_vec(&news).expect("news is plain data");
    line.push(b'\n');
    let _ = window.write_all(&line).await;
}

async fn copy(text: &str) {
    let copy = process::Command::new("wl-copy")
        .stdin(Stdio::piped())
        .spawn();
    if let Some(mut input) = copy.ok().and_then(|mut copy| copy.stdin.take()) {
        let _ = input.write_all(text.as_bytes()).await;
    }
}

fn state(cfg: &Config, learned: &Learned, mine: &[String], speed: (u64, u64)) -> State {
    State {
        name: NAME,
        key: String::new(),
        place: cfg.recorder.place,
        size: cfg.recorder.size,
        position: cfg.recorder.position,
        dust: cfg.notes.dust,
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

/// What the speech model heard, against the word you were saying.
fn heard(word: &str, text: &str) -> News {
    let vocabulary = config::load().and_then(|cfg| vocabulary(&cfg.vocabulary));
    let vocabulary = vocabulary.inspect_err(complain).unwrap_or_default();
    let tries = tries(text).into_iter().map(|text| Try {
        verdict: if vocabulary.fix(&text) == word {
            Verdict::Right
        } else {
            judge(&text, word)
        },
        text,
    });
    News::Heard {
        word: word.to_owned(),
        tries: tries.collect(),
    }
}

fn vocabulary(cfg: &VocabularyConfig) -> Result<Vocabulary> {
    Ok(Vocabulary::new(cfg, Learned::load()?, &Shared::load()?))
}

/// Saying a word three times in one go comes back as "Mirma, mirma. Murmur".
fn tries(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    text.split_inclusive(char::is_whitespace)
        .collect::<Vec<_>>()
        .split_inclusive(|word| {
            word.trim_end()
                .ends_with(['.', ',', '!', '?', ';', ':', '…'])
        })
        .map(|words| once(words).concat())
        .map(|said| trim(&said).to_owned())
        .filter(|said| !said.is_empty() && seen.insert(key(said)))
        .collect()
}

/// Without the repeats, if it's the same few words again and again.
fn once<'a, 'b>(words: &'a [&'b str]) -> &'a [&'b str] {
    let repeats = |n: &usize| {
        let same = |(a, b): (&&str, &&str)| key(a) == key(b);
        words.len().is_multiple_of(*n) && words.iter().zip(&words[*n..]).all(same)
    };
    let n = (1..words.len()).find(repeats).unwrap_or(words.len());
    &words[..n]
}

fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| !c.is_alphanumeric())
}

fn judge(heard: &str, meant: &str) -> Verdict {
    if !can_swap(heard) {
        Verdict::Never
    } else if key(heard) == key(meant) {
        Verdict::Right
    } else if is_ordinary(heard) {
        Verdict::Ordinary
    } else {
        Verdict::Good
    }
}

/// Saves all of them or none, and finds what to fix in the note they came from.
fn swap(mine: &mut Vec<String>, mut swap: Swap) -> Result<(Verdict, Vec<Fix>)> {
    // Spelt the way it already is, so there's only ever one of it.
    let known = words(&config::load()?.vocabulary, &Learned::load()?, mine);
    let known = known.iter().find(|word| key(&word.text) == key(&swap.to));
    let meant = known.map_or(swap.to.trim(), |word| &word.text).to_owned();
    ensure!(!key(&meant).is_empty(), "there's no word to swap it for");
    let mut fixes = Vec::new();
    for heard in &mut swap.heard {
        fixes.extend(find(&swap.text, heard, &meant));
        // Nowhere it could go, not even where you picked it.
        if fixes.is_empty() && !swap.text.is_empty() {
            return Ok((Verdict::Never, fixes));
        }
        *heard = trim(heard).to_owned();
        match judge(heard, &meant) {
            Verdict::Good => {}
            Verdict::Ordinary if swap.on => {}
            // Only its capitals are wrong, and knowing the word is enough for that.
            Verdict::Right if !swap.text.is_empty() && *heard != meant => {}
            verdict => return Ok((verdict, Vec::new())),
        }
    }
    swap.to = meant;
    match edit_file(&Change::Swap(swap), mine)? {
        true => Ok((Verdict::Good, fixes)),
        false => Ok((Verdict::Clash, Vec::new())),
    }
}

/// Leaves out a word cut short before an accent of its own, as that would end up
/// on the new one. If it's what you picked, there's nothing to fix.
fn find(note: &str, heard: &str, meant: &str) -> Vec<Fix> {
    let accent = |c: char| matches!(c, '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{20d0}'..='\u{20ff}' | '\u{fe20}'..='\u{fe2f}');
    if heard.contains(accent) {
        return Vec::new();
    }
    let found = Vocabulary::swap(heard, meant);
    let found = found.fixes(note).into_iter();
    found
        .filter(|(at, _)| !note[at.end..].starts_with(accent))
        .map(|(at, word)| Fix {
            from: at.start,
            to: at.end,
            word: word.to_owned(),
        })
        .collect()
}

/// Yours first, then learned ones with the most used at the top, then anything
/// else that has swaps.
fn words(cfg: &VocabularyConfig, learned: &Learned, mine: &[String]) -> Vec<Word> {
    let ignored: HashSet<String> = cfg.ignore.iter().map(|word| key(word)).collect();
    let yours = mine.iter().map(|text| (text, true));
    let learned_words = learned.words.iter().map(|text| (text, false));
    let mut swaps: Vec<_> = cfg.replace.iter().collect();
    swaps.sort_unstable();
    let meant = swaps.iter().map(|&(_, meant)| (meant, true));
    let heard = |text: &str| -> Vec<String> {
        let its = swaps.iter().filter(|(_, meant)| key(meant) == key(text));
        its.map(|&(heard, _)| heard.clone()).collect()
    };
    let mut seen = HashSet::new();
    yours
        .chain(learned_words)
        .chain(meant)
        .filter(|(text, _)| seen.insert(key(text)))
        .map(|(text, mine)| {
            let heard = heard(text);
            let known = cfg.words.contains(text) || learned.words.contains(text);
            Word {
                text: text.clone(),
                mine,
                on: !ignored.contains(&key(text)) && (known || !heard.is_empty()),
                heard,
            }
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

/// Also adds any new words to `mine`. False if it's a swap that leads into
/// another one, which isn't saved.
fn edit_file(change: &Change, mine: &mut Vec<String>) -> Result<bool> {
    // Follows a link, so a config kept in a dotfiles repo stays there.
    let path = config::config_path();
    let path = path.canonicalize().unwrap_or(path);
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error.into()),
    };
    let edited = edit(&raw, change)?;
    let after = config::parse(&edited)?.vocabulary;
    if matches!(change, Change::Swap(_)) {
        let before = config::parse(&raw)?.vocabulary;
        if vocabulary(&after)?.adds_chains(&vocabulary(&before)?) {
            return Ok(false);
        }
    }
    replace(&path, &edited)?;
    for word in after.words {
        if !mine.contains(&word) {
            mine.insert(0, word);
        }
    }
    Ok(true)
}

/// Swaps the whole file at once, so a crash can't leave half of it.
pub fn replace(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temporary = path.with_extension("tmp");
    std::fs::write(&temporary, text)?;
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
        Change::Dust { on } => set(&mut file, "notes", "dust", *on)?,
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
        Change::Note { .. }
        | Change::Title { .. }
        | Change::Delete { .. }
        | Change::Restore { .. }
        | Change::Copy { .. }
        | Change::Talk { .. }
        | Change::Practice { .. }
        | Change::Fetch
        | Change::Bind { .. }
        | Change::Ready => {}
        Change::Word { to, on } => {
            let learned = Learned::load()?.words;
            edit_word(&mut file, to, *on, &learned)?;
        }
        Change::Swap(Swap { to, heard, .. }) => {
            let learned = Learned::load()?.words;
            edit_word(&mut file, to, true, &learned)?;
            for heard in heard.iter().filter(|heard| key(heard) != key(to)) {
                edit_swap(&mut file, heard, Some(to))?;
            }
        }
        Change::Unswap { to } => edit_swap(&mut file, to, None)?,
    }
    Ok(file.to_string())
}

/// Whatever `heard` was swapped for before, it's now `meant`, or nothing.
fn edit_swap(file: &mut DocumentMut, heard: &str, meant: Option<&str>) -> Result<()> {
    let swaps = table(file, "vocabulary")?
        .entry("replace")
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .context("vocabulary.replace is not a table")?;
    let same = |old: &str| key(old) == key(heard);
    let old = swaps.iter().map(|(old, _)| old.to_owned());
    let old: Vec<String> = old.filter(|old| same(old)).collect();
    // Written over if it can be, which keeps its place and its comment.
    let stays = meant.and(old.first());
    old.iter()
        .filter(|old| Some(*old) != stays)
        .for_each(|old| {
            swaps.remove(old);
        });
    match (stays.and_then(|old| swaps.get_mut(old)), meant) {
        (Some(Item::Value(old)), Some(meant)) => {
            let around = old.decor().clone();
            *old = meant.into();
            *old.decor_mut() = around;
        }
        (_, Some(meant)) => {
            swaps.insert(heard, toml_edit::value(meant));
        }
        (_, None) => {}
    }
    Ok(())
}

/// Learned words, and ones with swaps, can only be ignored. Yours come and go.
fn edit_word(file: &mut DocumentMut, word: &str, on: bool, learned: &[String]) -> Result<()> {
    let wanted = key(word);
    let same = |item: &toml_edit::Value| item.as_str().is_some_and(|text| key(text) == wanted);
    let swaps = table(file, "vocabulary")?.get("replace");
    let mut swaps = swaps.and_then(Item::as_table_like).into_iter();
    let swapped = swaps.any(|swaps| {
        swaps
            .iter()
            .any(|(_, meant)| meant.as_value().is_some_and(same))
    });
    let known = swapped || learned.iter().any(|text| key(text) == wanted);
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
    fn swaps_are_grouped_by_what_they_turn_into() {
        let cfg = "[vocabulary]\nwords = [\"Murmur\"]\nignore = [\"Tibo\"]\n[vocabulary.replace]\n\
                   Mirma = \"Murmur\"\nMumur = \"murmur\"\nTebow = \"Tibo\"\n\"open wart\" = \"OpenWrt\"\n";
        let learned = Learned {
            words: vec!["OpenWrt".into()],
            ..Learned::default()
        };
        let cfg = config::parse(cfg).unwrap().vocabulary;
        let words = words(&cfg, &learned, &cfg.words);
        let word = |text: &str, mine, on, heard: &[&str]| Word {
            text: text.into(),
            mine,
            on,
            heard: heard.iter().map(|text| text.to_string()).collect(),
        };
        assert_eq!(
            words,
            [
                word("Murmur", true, true, &["Mirma", "Mumur"]),
                word("OpenWrt", false, true, &["open wart"]),
                word("Tibo", true, false, &["Tebow"]),
            ]
        );
    }

    #[test]
    fn swaps_come_and_go_without_touching_the_rest() {
        let raw = "# mine\n[vocabulary]\nwords = [\"Qwen\"] # names\n\n[vocabulary.replace]\n\
                   # said fast\n\"Cashy Tommy\" = \"CachyTommy\" # hm\nMirma = \"Murmur\" # me\n\n[sounds]\nspot = true\n";
        let mut file: DocumentMut = raw.parse().unwrap();
        edit_swap(&mut file, "Kashi Barrow", Some("Cachybara")).unwrap();
        edit_swap(&mut file, "mirma", Some("Mirna")).unwrap();
        let added = "Mirma = \"Mirna\" # me\n\"Kashi Barrow\" = \"Cachybara\"\n";
        assert_eq!(
            file.to_string(),
            raw.replace("Mirma = \"Murmur\" # me\n", added)
        );
        edit_swap(&mut file, "kashi barrow", None).unwrap();
        edit_swap(&mut file, "Mirma", Some("Murmur")).unwrap();
        assert_eq!(file.to_string(), raw);

        // Switching the word off mustn't lose what it gets heard as.
        edit_word(&mut file, "CachyTommy", false, &[]).unwrap();
        let vocabulary = config::parse(&file.to_string()).unwrap().vocabulary;
        assert_eq!(vocabulary.ignore, ["CachyTommy"]);
        assert_eq!(vocabulary.replace.len(), 2);
    }

    #[test]
    fn a_swap_replaces_every_way_it_is_written() {
        let raw =
            "[vocabulary.replace]\n\"Kashi Barrow\" = \"Cash\" # hm\n\"kashi-barrow\" = \"Cash\"\n";
        for (meant, left) in [
            (Some("Cachybara"), "\"Kashi Barrow\" = \"Cachybara\" # hm\n"),
            (None, ""),
        ] {
            let mut file: DocumentMut = raw.parse().unwrap();
            edit_swap(&mut file, "kashi barrow", meant).unwrap();
            assert_eq!(file.to_string(), format!("[vocabulary.replace]\n{left}"));
        }
    }

    #[test]
    fn swaps_fit_whatever_the_file_has() {
        for raw in ["", "[vocabulary]\nreplace = { a = \"b\" }\n"] {
            let mut file: DocumentMut = raw.parse().unwrap();
            edit_swap(&mut file, "Kashi Barrow", Some("Cachybara")).unwrap();
            let swaps = config::parse(&file.to_string()).unwrap().vocabulary.replace;
            assert_eq!(swaps["Kashi Barrow"], "Cachybara", "{raw}");
        }
    }

    #[test]
    fn says_when_a_swap_would_be_a_mistake() {
        for (heard, verdict) in [
            ("Kashi Barrow", Verdict::Good),
            ("cachybara", Verdict::Right),
            ("cash", Verdict::Ordinary),
            // It's the right letters, but in too many words.
            ("c a c hybara", Verdict::Never),
        ] {
            assert_eq!(judge(heard, "Cachybara"), verdict, "{heard}");
        }
    }

    #[test]
    fn a_fix_never_leaves_an_accent_behind() {
        let found = find("Jose\u{301} met Jose.", "Jose", "Joseph");
        let at: Vec<_> = found.iter().map(|fix| (fix.from, fix.to)).collect();
        assert_eq!(at, [(11, 15)]);
    }

    #[test]
    fn picking_a_word_with_a_loose_accent_fixes_nothing() {
        assert!(find("Jose\u{301} met Jose", "Jose\u{301}", "Joseph").is_empty());
    }

    #[test]
    fn saying_it_a_few_times_gives_each_way_it_was_heard_once() {
        for (text, heard) in [
            (
                "Kashi Barrow. Cashy Bara, kashi barrow!",
                vec!["Kashi Barrow", "Cashy Bara"],
            ),
            (
                "Kashi Barrow kashi barrow Kashi Barrow.",
                vec!["Kashi Barrow"],
            ),
            ("uwu.land.", vec!["uwu.land"]),
        ] {
            assert_eq!(tries(text), heard);
        }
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
