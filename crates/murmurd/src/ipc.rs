use anyhow::Result;
use murmur_core::ipc::{Command, Event};
use std::path::Path;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixListener;
use tokio::sync::broadcast;

pub struct IpcServer {
    pub event_tx: broadcast::Sender<Event>,
}

impl IpcServer {
    pub fn new() -> Self {
        let (event_tx, _) = broadcast::channel(64);
        Self { event_tx }
    }

    pub async fn serve(&self, socket_path: &Path) -> Result<()> {
        // Remove stale socket file
        if socket_path.exists() {
            std::fs::remove_file(socket_path)?;
        }

        let listener = UnixListener::bind(socket_path)?;
        tracing::info!("IPC listening on {}", socket_path.display());

        let event_tx = self.event_tx.clone();
        loop {
            let (stream, _) = listener.accept().await?;
            let event_rx = event_tx.subscribe();
            let event_tx2 = event_tx.clone();

            tokio::spawn(async move {
                let (reader, writer) = stream.into_split();

                // Concurrent read (commands) and write (event stream).
                let read_task = tokio::spawn(async move {
                    let mut lines = BufReader::new(reader).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        match serde_json::from_str::<Command>(&line) {
                            Ok(Command::Status) => {}
                            Ok(Command::Reload) => {
                                let _ = event_tx2.send(Event::ConfigReloaded);
                            }
                            Ok(Command::Stop) => {}
                            Err(e) => tracing::warn!("IPC: bad command: {}", e),
                        }
                    }
                });

                let write_task = tokio::spawn(async move {
                    let mut writer = writer;
                    let mut event_rx = event_rx;
                    loop {
                        match event_rx.recv().await {
                            Ok(event) => {
                                let mut line =
                                    serde_json::to_string(&event).unwrap_or_default();
                                line.push('\n');
                                if writer.write_all(line.as_bytes()).await.is_err() {
                                    break;
                                }
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => continue,
                            Err(_) => break,
                        }
                    }
                });

                // When either side closes, drop the other.
                let _ = tokio::join!(read_task, write_task);
            });
        }
    }

    pub fn emit(&self, event: Event) {
        let _ = self.event_tx.send(event);
    }
}
