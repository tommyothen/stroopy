//! Runs the recorder window as a child process and feeds it events.
//!
//! It only draws. If it crashes, dictation carries on and the next recording
//! starts a new one.

use crate::{terminal, textbox::TextBox};
use anyhow::Result;
use serde_json::json;
use std::{path::PathBuf, process::Stdio};
use stroopy_core::{
    config::{Place, RecorderConfig},
    ipc::Event,
};
use tokio::{
    io::AsyncWriteExt,
    process::{Child, Command},
    sync::{
        broadcast::{error::RecvError, Receiver},
        watch,
    },
};

pub async fn run(
    program: PathBuf,
    mut look: watch::Receiver<RecorderConfig>,
    mut events: Receiver<Event>,
    textbox: Option<TextBox>,
) {
    let mut window = open(&program, &look.borrow_and_update());
    // True while the words are going somewhere else.
    let mut hidden = false;
    loop {
        let event = tokio::select! {
            event = events.recv() => event,
            Ok(()) = look.changed() => {
                window = open(&program, &look.borrow_and_update());
                continue;
            }
        };
        let event = match event {
            Ok(event) => event,
            // The window only cares about the latest state.
            Err(RecvError::Lagged(_)) => continue,
            Err(RecvError::Closed) => return,
        };
        let recording = matches!(event, Event::Recording { .. });
        if let Event::Recording { practice, .. } = event {
            let place = look.borrow().place;
            hidden = match &textbox {
                // Whoever asked for it shows it.
                _ if practice => true,
                Some(textbox) if place == Place::Cursor => textbox.offered().await,
                _ => false,
            };
        }
        if hidden
            && !matches!(
                event,
                Event::Error { .. } | Event::Muted { .. } | Event::Idle
            )
        {
            continue;
        }
        let gone = window
            .as_mut()
            .is_none_or(|child| !matches!(child.try_wait(), Ok(None)));
        if gone && recording {
            window = open(&program, &look.borrow());
        }
        if let Some(child) = &mut window {
            if let Err(error) = send(child, &event).await {
                tracing::warn!("recorder window stopped: {error}");
                window = None;
            }
        }
    }
}

fn open(program: &PathBuf, look: &RecorderConfig) -> Option<Child> {
    let [size, position] = [json!(look.size), json!(look.position)];
    Command::new(program)
        .args([size.as_str(), position.as_str()].into_iter().flatten())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(terminal::child_errors())
        .kill_on_drop(true)
        .spawn()
        .inspect_err(|error| {
            tracing::warn!("no recorder window ({}): {error}", program.display());
            terminal::problem("The recorder window isn't installed, so you'll only see words in text boxes that support it.");
        })
        .ok()
}

async fn send(child: &mut Child, event: &Event) -> Result<()> {
    let mut line = serde_json::to_vec(event)?;
    line.push(b'\n');
    if let Some(stdin) = &mut child.stdin {
        stdin.write_all(&line).await?;
    }
    Ok(())
}
