//! Runs the recorder window as a child process and feeds it events.
//!
//! It only draws. If it crashes, dictation carries on and the next recording
//! starts a new one.

use anyhow::Result;
use murmur_core::ipc::Event;
use std::{path::PathBuf, process::Stdio};
use tokio::{
    io::AsyncWriteExt,
    process::{Child, Command},
    sync::broadcast::{error::RecvError, Receiver},
};

pub async fn run(program: PathBuf, mut events: Receiver<Event>) {
    let mut window = open(&program);
    loop {
        let event = match events.recv().await {
            Ok(event) => event,
            // The window only cares about the latest state.
            Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => return,
        };
        let gone = window
            .as_mut()
            .is_none_or(|child| !matches!(child.try_wait(), Ok(None)));
        if gone && event == Event::Recording {
            window = open(&program);
        }
        if let Some(child) = &mut window {
            if let Err(error) = send(child, &event).await {
                tracing::warn!("recorder window stopped: {error}");
                window = None;
            }
        }
    }
}

fn open(program: &PathBuf) -> Option<Child> {
    Command::new(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .inspect_err(|error| tracing::warn!("no recorder window ({}): {error}", program.display()))
        .ok()
}

async fn send(child: &mut Child, event: &Event) -> Result<()> {
    // What was said goes to the focused app and nowhere else.
    if matches!(event, Event::Done { .. }) {
        return Ok(());
    }
    let mut line = serde_json::to_vec(event)?;
    line.push(b'\n');
    if let Some(stdin) = &mut child.stdin {
        stdin.write_all(&line).await?;
    }
    Ok(())
}
