use anyhow::Result;
use clap::{Parser, Subcommand};
use murmur_core::config::IpcConfig;
use owo_colors::OwoColorize;

#[derive(Parser)]
#[command(
    name = "murmurctl",
    about = "Control and monitor the Murmur voice typing daemon",
    version
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Show daemon status (JSON output for Waybar with --json)
    Status {
        #[arg(long, help = "Output JSON for Waybar custom module")]
        json: bool,
    },
    /// Reload daemon config
    Reload,
    /// Stop an in-progress recording
    Stop,
    /// Launch the interactive TUI dashboard
    Tui,
    /// Model management
    Models {
        #[command(subcommand)]
        cmd: ModelsCmd,
    },
}

#[derive(Subcommand)]
enum ModelsCmd {
    /// Fetch default models (Whisper Large v3 Turbo + Qwen 2.5 7B Q4_K_M)
    Fetch,
    /// List downloaded models
    List,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Status { json } => cmd_status(json).await,
        Commands::Reload => cmd_send_command("reload").await,
        Commands::Stop => cmd_send_command("stop").await,
        Commands::Tui => cmd_tui().await,
        Commands::Models { cmd: ModelsCmd::Fetch } => cmd_models_fetch(),
        Commands::Models { cmd: ModelsCmd::List } => cmd_models_list(),
    }
}

async fn cmd_status(json: bool) -> Result<()> {
    let cfg = IpcConfig::default();
    match connect_and_read_event(&cfg).await {
        Ok(event) => {
            if json {
                let status = murmur_core::ipc::StatusJson::idle();
                println!("{}", serde_json::to_string(&status)?);
            } else {
                println!("{} {}", "●".green(), "murmurd is running");
                println!("  Last event: {}", serde_json::to_string_pretty(&event)?);
            }
        }
        Err(_) => {
            if json {
                let status = murmur_core::ipc::StatusJson {
                    state: "offline".into(),
                    text: Some("".into()),
                    tooltip: Some("Murmur — not running".into()),
                    class: Some("offline".into()),
                };
                println!("{}", serde_json::to_string(&status)?);
            } else {
                println!("{} {}", "●".red(), "murmurd is not running");
            }
        }
    }
    Ok(())
}

async fn connect_and_read_event(
    cfg: &IpcConfig,
) -> Result<murmur_core::ipc::Event> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    let mut stream = UnixStream::connect(&cfg.socket_path).await?;
    let cmd = serde_json::to_string(&murmur_core::ipc::Command::Status)?;
    stream.write_all(format!("{}\n", cmd).as_bytes()).await?;

    let mut lines = BufReader::new(stream).lines();
    if let Some(line) = lines.next_line().await? {
        return Ok(serde_json::from_str(&line)?);
    }
    anyhow::bail!("No response from daemon")
}

async fn cmd_send_command(cmd: &str) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    use tokio::net::UnixStream;

    let cfg = IpcConfig::default();
    let mut stream = UnixStream::connect(&cfg.socket_path).await?;
    let msg = format!("{{\"cmd\":\"{}\"}}\n", cmd);
    stream.write_all(msg.as_bytes()).await?;
    println!("{} Sent '{}' to murmurd", "→".cyan(), cmd);
    Ok(())
}

async fn cmd_tui() -> Result<()> {
    println!("{}", "TUI dashboard — coming in v0.2".dimmed());
    Ok(())
}

fn cmd_models_fetch() -> Result<()> {
    println!("{}", "Model fetcher — coming in v0.1 setup script".dimmed());
    println!("For now, run: {}", "./scripts/fetch-models.sh".bold());
    Ok(())
}

fn cmd_models_list() -> Result<()> {
    let data_dir = std::env::var("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_default();
            std::path::PathBuf::from(home).join(".local/share")
        })
        .join("murmur/models");

    println!("{}", format!("Models in {}:", data_dir.display()).bold());

    if !data_dir.exists() {
        println!("  (directory does not exist — run 'murmurctl models fetch')");
        return Ok(());
    }

    for entry in std::fs::read_dir(&data_dir)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        let size_mb = meta.len() / (1024 * 1024);
        println!("  {} {} ({} MB)", "●".green(), entry.file_name().to_string_lossy(), size_mb);
    }

    Ok(())
}
