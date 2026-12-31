//! `stroopy start` and `stroopy stop` are what the push-to-talk key runs.

mod notes;
mod settings;
mod setup;
mod theme;
mod title;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use stroopy_core::{
    config,
    ipc::{Command, Event, Topic},
    learn,
    shared::Shared,
    vocabulary::{Learned, Vocabulary},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    net::UnixStream,
};

#[derive(Parser)]
#[command(version, about = "Local voice typing")]
struct Cli {
    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand)]
enum Action {
    /// Start recording
    Start,
    /// Stop recording and paste the text
    Stop,
    /// Start or stop recording
    Toggle,
    /// Throw the current recording away
    Cancel,
    /// Put text that is waiting for you elsewhere here instead
    Paste,
    /// Print the text in a WAV file
    Transcribe { path: PathBuf },
    /// Get back the last thing you said that never landed, on your clipboard too
    Recover,
    /// Print the words it knows, or fix some text with them
    Words {
        text: Option<String>,
        /// Read your chats again first
        #[arg(long)]
        learn: bool,
    },
    /// Open the window with your notes and settings
    Settings,
    /// Print daemon events as JSON lines, without what you say
    Watch {
        /// Loudness too, about 30 times a second
        #[arg(long)]
        levels: bool,
    },
    /// Check the config file and print every setting
    Config,
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Action::Start => send(Command::Start).await.map(drop),
        Action::Stop => send(Command::Stop).await.map(drop),
        Action::Toggle => send(Command::Toggle).await.map(drop),
        Action::Cancel => send(Command::Cancel).await.map(drop),
        Action::Paste => send(Command::Paste).await.map(drop),
        Action::Transcribe { path } => transcribe(path).await,
        Action::Recover => recover().await,
        Action::Words { text, learn } => words(text, learn),
        Action::Settings => settings::run().await,
        Action::Watch { levels } => watch(levels).await,
        Action::Config => {
            println!("{:#?}", config::load()?);
            Ok(())
        }
    }
}

async fn connect() -> Result<UnixStream> {
    let path = config::load()?.ipc.socket_path;
    UnixStream::connect(&path)
        .await
        .with_context(|| format!("stroopyd is not running ({})", path.display()))
}

/// Returns the events that follow the command.
async fn send(command: Command) -> Result<Lines<BufReader<UnixStream>>> {
    let mut stream = connect().await?;
    let mut line = serde_json::to_string(&command)?;
    line.push('\n');
    stream.write_all(line.as_bytes()).await?;
    Ok(BufReader::new(stream).lines())
}

async fn transcribe(path: PathBuf) -> Result<()> {
    let path = path
        .canonicalize()
        .with_context(|| path.display().to_string())?;
    let mut events = send(Command::Transcribe { path }).await?;
    while let Some(line) = events.next_line().await? {
        match serde_json::from_str(&line)? {
            Event::Done {
                text,
                raw,
                speech_ms,
                cleanup_ms,
            } => {
                println!("{text}");
                eprintln!("\nheard: {raw}\nspeech {speech_ms} ms, cleanup {cleanup_ms} ms");
                return Ok(());
            }
            Event::Error { message } => bail!(message),
            _ => {}
        }
    }
    bail!("stroopyd stopped")
}

async fn recover() -> Result<()> {
    let mut events = send(Command::Recover).await?;
    while let Some(line) = events.next_line().await? {
        match serde_json::from_str(&line)? {
            Event::Recovered { text, left } => {
                println!("{text}");
                eprintln!("\nOn your clipboard too. {left} more to recover.");
                return Ok(());
            }
            Event::Error { message } => bail!(message),
            _ => {}
        }
    }
    bail!("stroopyd stopped")
}

fn words(text: Option<String>, learn_first: bool) -> Result<()> {
    if learn_first {
        learn::save(&learn::learn(&learn::chat_dirs()))?;
    }
    let vocabulary = Vocabulary::new(
        &config::load()?.vocabulary,
        Learned::load()?,
        &Shared::load()?,
    );
    match text {
        Some(text) => println!("{}", vocabulary.fix(&text)),
        None => vocabulary.words().for_each(|word| println!("{word}")),
    }
    Ok(())
}

async fn watch(levels: bool) -> Result<()> {
    let mut to = vec![Topic::State, Topic::Speed];
    to.extend(levels.then_some(Topic::Levels));
    let mut events = send(Command::Subscribe { to }).await?;
    while let Some(line) = events.next_line().await? {
        println!("{line}");
    }
    Ok(())
}
