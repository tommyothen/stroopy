use anyhow::Result;
use clap::{Parser, Subcommand};
use murmur_core::config::{self, Config as CoreConfig, IpcConfig};
use murmur_core::ipc::{Command, StatusJson};
use owo_colors::OwoColorize;
use std::path::PathBuf;
use std::time::Duration;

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
    /// First-run setup: write config/profile templates
    Init {
        #[arg(long, help = "Overwrite existing config/profile files")]
        force: bool,
    },
    /// Model management
    Models {
        #[command(subcommand)]
        cmd: ModelsCmd,
    },
    /// Config directory and profile helpers
    Config {
        #[command(subcommand)]
        cmd: ConfigCmd,
    },
}

#[derive(Subcommand)]
enum ModelsCmd {
    /// Fetch default models (Gemma 4 E4B GGUF + mmproj)
    Fetch,
    /// List downloaded models
    List,
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// Create ~/.config/murmur/config.toml and example profiles
    Init {
        #[arg(long, help = "Overwrite existing config/profile files")]
        force: bool,
    },
    /// Print the active config path
    Path,
    /// List profile TOML files
    Profiles,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Status { json } => cmd_status(json).await,
        Commands::Reload => cmd_send_command(Command::Reload).await,
        Commands::Stop => cmd_send_command(Command::Stop).await,
        Commands::Tui => cmd_tui().await,
        Commands::Init { force } => cmd_init(force),
        Commands::Models {
            cmd: ModelsCmd::Fetch,
        } => cmd_models_fetch(),
        Commands::Models {
            cmd: ModelsCmd::List,
        } => cmd_models_list(),
        Commands::Config {
            cmd: ConfigCmd::Init { force },
        } => cmd_init(force),
        Commands::Config {
            cmd: ConfigCmd::Path,
        } => cmd_config_path(),
        Commands::Config {
            cmd: ConfigCmd::Profiles,
        } => cmd_config_profiles(),
    }
}

async fn cmd_status(json: bool) -> Result<()> {
    let cfg = load_config().ipc;
    match connect_and_read_event(&cfg).await {
        Ok(event) => {
            if json {
                let status = StatusJson::from_event(&event);
                println!("{}", serde_json::to_string(&status)?);
            } else {
                println!("{} murmurd is running", "●".green());
                println!("  Last event: {}", serde_json::to_string_pretty(&event)?);
            }
        }
        Err(_) => {
            if json {
                let status = StatusJson::offline();
                println!("{}", serde_json::to_string(&status)?);
            } else {
                println!("{} murmurd is not running", "●".red());
            }
        }
    }
    Ok(())
}

async fn connect_and_read_event(cfg: &IpcConfig) -> Result<murmur_core::ipc::Event> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::net::UnixStream;

    let mut stream = UnixStream::connect(&cfg.socket_path).await?;
    let cmd = serde_json::to_string(&Command::Status)?;
    stream.write_all(format!("{}\n", cmd).as_bytes()).await?;

    let mut lines = BufReader::new(stream).lines();
    let line = tokio::time::timeout(Duration::from_secs(2), lines.next_line()).await??;
    if let Some(line) = line {
        return Ok(serde_json::from_str(&line)?);
    }
    anyhow::bail!("No response from daemon")
}

async fn cmd_send_command(cmd: Command) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    use tokio::net::UnixStream;

    let cfg = load_config().ipc;
    let mut stream = UnixStream::connect(&cfg.socket_path).await?;
    let msg = serde_json::to_string(&cmd)?;
    stream.write_all(format!("{msg}\n").as_bytes()).await?;
    println!("{} Sent {:?} to murmurd", "→".cyan(), cmd);
    Ok(())
}

async fn cmd_tui() -> Result<()> {
    println!("{}", "TUI dashboard — coming in v0.2".dimmed());
    Ok(())
}

fn cmd_models_fetch() -> Result<()> {
    let script = find_fetch_script()?;
    let status = std::process::Command::new(&script).status()?;
    if !status.success() {
        anyhow::bail!("{} failed with {}", script.display(), status);
    }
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
        println!(
            "  {} {} ({} MB)",
            "●".green(),
            entry.file_name().to_string_lossy(),
            size_mb
        );
    }

    Ok(())
}

fn load_config() -> CoreConfig {
    murmur_core::config::load_or_default().unwrap_or_default()
}

fn find_fetch_script() -> Result<PathBuf> {
    let cwd_script = std::env::current_dir()?.join("scripts/fetch-models.sh");
    if cwd_script.exists() {
        return Ok(cwd_script);
    }

    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors() {
            let candidate = ancestor.join("scripts/fetch-models.sh");
            if candidate.exists() {
                return Ok(candidate);
            }
        }
    }

    anyhow::bail!("Could not locate scripts/fetch-models.sh")
}

fn cmd_init(force: bool) -> Result<()> {
    let default_config = default_config();
    let desktop_gemma4 = desktop_gemma4_profile();
    let local_split = local_split_profile();
    let chromebook = chromebook_profile();

    write_config_file(&config::config_path(), &default_config, force)?;
    write_config_file(
        &config::profile_path("desktop-gemma4"),
        &desktop_gemma4,
        force,
    )?;
    write_config_file(&config::profile_path("local-split"), &local_split, force)?;
    write_config_file(&config::profile_path("chromebook"), &chromebook, force)?;

    println!(
        "{} Config ready in {}",
        "✓".green(),
        config::config_dir().display()
    );
    println!(
        "  Active profile is set in {} under [pipeline].",
        config::config_path().display()
    );
    println!("  Profiles:");
    println!("    desktop-gemma4  high-end llama.cpp MTMD Gemma 4");
    println!("    local-split     Whisper + llama.cpp Qwen + OCR");
    println!("    chromebook      CPU Whisper Base + tiny llama.cpp cleanup");
    println!("  Future init will probe hardware and download the recommended model automatically.");
    Ok(())
}

fn cmd_config_path() -> Result<()> {
    println!("{}", config::config_path().display());
    Ok(())
}

fn cmd_config_profiles() -> Result<()> {
    let dir = config::profiles_dir();
    println!("{}", format!("Profiles in {}:", dir.display()).bold());
    if !dir.exists() {
        println!("  (directory does not exist — run 'murmurctl config init')");
        return Ok(());
    }

    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        if entry.path().extension().is_some_and(|ext| ext == "toml") {
            println!("  {}", entry.file_name().to_string_lossy());
        }
    }
    Ok(())
}

fn write_config_file(path: &std::path::Path, contents: &str, force: bool) -> Result<()> {
    if path.exists() && !force {
        println!("{} {} already exists", "•".yellow(), path.display());
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, contents)?;
    println!("{} wrote {}", "✓".green(), path.display());
    Ok(())
}

fn default_config() -> String {
    r#"# Murmur loads this file first, then overlays the active profile from
# ~/.config/murmur/profiles/<profile>.toml. Use MURMUR_PROFILE=name to override.

[pipeline]
profile = "desktop-gemma4"

[hotkey]
bind = "SUPER, Space"

[audio]
sample_rate = 16000
max_duration_secs = 120

[knowledge]
enabled = true
max_prompt_terms = 64
max_entries = 2000
min_count = 1

[overlay]
theme = "catppuccin-mocha"
style = "pulse"
anchor = "bottom_center"
sounds = true

[inject]
method = "wtype"
"#
    .into()
}

fn desktop_gemma4_profile() -> String {
    let models = config::models_dir();
    format!(
        r#"# High-end local setup: one llama.cpp MTMD Gemma 4 model handles audio + window screenshot.
# The official Google Gemma 4 HF collection ships SafeTensors; llama.cpp needs GGUF.
# Put a converted/quantized Gemma 4 E4B GGUF and matching mmproj in this models dir:
# {models}

[pipeline]
transcription = "llama_mtmd"
cleanup = "none"
screen_context = "screenshot"

[llm]
enabled = true
model_path = "{models}/gemma-4-E4B-it.Q4_K_M.gguf"
mmproj_path = "{models}/gemma-4-E4B-it.mmproj-Q8_0.gguf"
gpu_layers = -1
allow_cpu = false
context_size = 8192
max_tokens = 192
chat_template = ""
cleanup_timeout_ms = 2500
transcription_timeout_ms = 7000
mtmd_threads = 4

[screen]
enabled = true
focused_window_only = true
max_chars = 1600
capture_timeout_ms = 900
ocr_timeout_ms = 5000
completion_wait_ms = 350
screenshot_max_width = 1280
"#,
        models = models.display()
    )
}

fn local_split_profile() -> String {
    let models = config::models_dir();
    format!(
        r#"# Fully in-process split pipeline: Whisper + llama.cpp Qwen + OCR.

[pipeline]
transcription = "whisper_cpp"
cleanup = "llama_cpp"
screen_context = "ocr"

[asr]
model_path = "{models}/ggml-large-v3-turbo.bin"
cuda = true
threads = 4
language = ""

[llm]
enabled = true
model_path = "{models}/qwen2.5-7b-instruct-q4_k_m-00001-of-00002.gguf"
mmproj_path = ""
gpu_layers = -1
allow_cpu = false
context_size = 4096
max_tokens = 128
chat_template = ""
cleanup_timeout_ms = 2500
transcription_timeout_ms = 6000
mtmd_threads = 4

[screen]
enabled = true
focused_window_only = true
max_chars = 1600
capture_timeout_ms = 900
ocr_timeout_ms = 5000
completion_wait_ms = 250
"#,
        models = models.display()
    )
}

fn chromebook_profile() -> String {
    let models = config::models_dir();
    format!(
        r#"# Low-end split profile: small Whisper on CPU plus a tiny llama.cpp cleanup model.

[pipeline]
transcription = "whisper_cpp"
cleanup = "llama_cpp"
screen_context = "ocr"

[asr]
model_path = "{models}/ggml-base.en.bin"
cuda = false
threads = 2
language = ""

[llm]
enabled = true
model_path = "{models}/qwen2.5-0.5b-instruct-q4_k_m.gguf"
mmproj_path = ""
gpu_layers = 0
allow_cpu = true
context_size = 2048
max_tokens = 96
chat_template = ""
cleanup_timeout_ms = 2500
transcription_timeout_ms = 6000
mtmd_threads = 2

[screen]
enabled = true
focused_window_only = true
max_chars = 900
capture_timeout_ms = 1200
ocr_timeout_ms = 6000
completion_wait_ms = 150
"#,
        models = models.display()
    )
}
