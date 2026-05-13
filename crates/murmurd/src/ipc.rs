use anyhow::Result;
use murmur_core::ipc::{Command, Event};
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::{broadcast, mpsc, watch};

pub struct IpcServer {
    pub event_tx: broadcast::Sender<Event>,
    state_tx: watch::Sender<Event>,
    command_tx: mpsc::Sender<Command>,
}

impl IpcServer {
    pub fn new(command_tx: mpsc::Sender<Command>) -> Self {
        let (event_tx, _) = broadcast::channel(64);
        let (state_tx, _) = watch::channel(Event::Idle);
        Self {
            event_tx,
            state_tx,
            command_tx,
        }
    }

    pub fn clone_for_task(&self) -> Self {
        Self {
            event_tx: self.event_tx.clone(),
            state_tx: self.state_tx.clone(),
            command_tx: self.command_tx.clone(),
        }
    }

    pub async fn serve(&self, socket_path: &Path) -> Result<()> {
        if let Some(parent) = socket_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        // Remove stale socket file
        if socket_path.exists() {
            std::fs::remove_file(socket_path)?;
        }

        let listener = UnixListener::bind(socket_path)?;
        tracing::info!("IPC listening on {}", socket_path.display());

        let event_tx = self.event_tx.clone();
        let state_tx = self.state_tx.clone();
        let command_tx = self.command_tx.clone();
        loop {
            let (stream, _) = listener.accept().await?;
            let event_rx = event_tx.subscribe();
            let state_rx = state_tx.subscribe();
            let command_tx = command_tx.clone();

            tokio::spawn(async move {
                let (reader, writer) = stream.into_split();
                let (out_tx, mut out_rx) = mpsc::channel::<String>(64);
                let initial_state = state_rx.borrow().clone();

                let mut write_task = tokio::spawn(async move {
                    let mut writer = writer;
                    while let Some(line) = out_rx.recv().await {
                        if writer.write_all(line.as_bytes()).await.is_err() {
                            break;
                        }
                    }
                });

                // New overlay clients may connect after the Recording event was
                // already emitted. Send the current state immediately so they
                // can become visible before the next event arrives.
                let _ = send_json_line(&out_tx, &initial_state).await;

                let event_out_tx = out_tx.clone();
                let mut event_task = tokio::spawn(async move {
                    let mut event_rx = event_rx;
                    loop {
                        match event_rx.recv().await {
                            Ok(event) => {
                                if send_json_line(&event_out_tx, &event).await.is_err() {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(_) => break,
                        }
                    }
                });

                let read_out_tx = out_tx.clone();
                let mut read_task = tokio::spawn(async move {
                    let mut lines = BufReader::new(reader).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        match serde_json::from_str::<Command>(&line) {
                            Ok(Command::Status) => {
                                let current = state_rx.borrow().clone();
                                if send_json_line(&read_out_tx, &current).await.is_err() {
                                    break;
                                }
                            }
                            Ok(command @ (Command::Reload | Command::Stop)) => {
                                if command_tx.send(command).await.is_err() {
                                    tracing::warn!("IPC: command receiver dropped");
                                }
                            }
                            Err(e) => tracing::warn!("IPC: bad command: {}", e),
                        }
                    }
                });

                // When either side closes, drop the other.
                tokio::select! {
                    _ = &mut read_task => {}
                    _ = &mut event_task => {}
                    _ = &mut write_task => {}
                }
                read_task.abort();
                event_task.abort();
                write_task.abort();
            });
        }
    }

    pub fn emit(&self, event: Event) {
        if !matches!(event, Event::AudioLevels { .. } | Event::ConfigReloaded) {
            let _ = self.state_tx.send(event.clone());
        }
        let _ = self.event_tx.send(event);
    }
}

async fn send_json_line<T: serde::Serialize>(tx: &mpsc::Sender<String>, value: &T) -> Result<()> {
    let mut line = serde_json::to_string(value)?;
    line.push('\n');
    tx.send(line).await?;
    Ok(())
}
