use anyhow::Result;
use clap::{Parser, Subcommand};
use cpal::traits::{DeviceTrait, HostTrait};
use murmur_core::config::{
    self, CleanupBackend, Config as CoreConfig, IpcConfig, OverlayStyle, ScreenContextMode,
    TranscriptionBackend,
};
use murmur_core::ipc::{Command, StatusJson};
use owo_colors::OwoColorize;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Parser)]
#[command(
    name = env!("CARGO_BIN_NAME"),
    about = "Set up and control Murmur local voice typing",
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
    /// Start and enable the user service
    Start,
    /// Stop the daemon user service
    StopDaemon,
    /// Restart the daemon user service
    Restart,
    /// Show recent daemon logs from journald
    Logs {
        #[arg(short = 'n', long, default_value_t = 120)]
        lines: usize,
    },
    /// Launch the interactive TUI dashboard
    Tui,
    /// First-run setup: recommend hardware profile and write config/profile templates
    Init {
        #[arg(long, help = "Overwrite existing config/profile files")]
        force: bool,
        #[arg(
            long,
            help = "Use a specific profile instead of the hardware recommendation"
        )]
        profile: Option<String>,
        #[arg(long, help = "Download the model bundle after writing config")]
        fetch_models: bool,
        #[arg(long, help = "Fetch Whisper/Qwen/OCR fallback models too")]
        split_models: bool,
    },
    /// Check host dependencies, selected profile, and downloaded models
    Doctor,
    /// Build a local diagnostics bundle for bug reports
    DebugBundle {
        #[arg(short = 'n', long, default_value_t = 200)]
        lines: usize,
        #[arg(
            long,
            help = "Include recent daemon logs, which may contain dictated text"
        )]
        include_logs: bool,
    },
    /// Model management
    Models {
        #[command(subcommand)]
        cmd: ModelsCmd,
    },
    /// Profile helpers
    Profiles {
        #[command(subcommand)]
        cmd: ProfilesCmd,
    },
    /// Local vocabulary memory helpers
    Vocab {
        #[command(subcommand)]
        cmd: VocabCmd,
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
    Fetch {
        #[arg(long, help = "Also fetch Whisper/Qwen/OCR fallback models")]
        split: bool,
    },
    /// List downloaded models
    List,
}

#[derive(Subcommand)]
enum ConfigCmd {
    /// Create ~/.config/murmur/config.toml and example profiles
    Init {
        #[arg(long, help = "Overwrite existing config/profile files")]
        force: bool,
        #[arg(
            long,
            help = "Use a specific profile instead of the hardware recommendation"
        )]
        profile: Option<String>,
        #[arg(long, help = "Download the model bundle after writing config")]
        fetch_models: bool,
        #[arg(long, help = "Fetch Whisper/Qwen/OCR fallback models too")]
        split_models: bool,
    },
    /// Print the active config path
    Path,
    /// List profile TOML files
    Profiles,
    /// Open the config file in $VISUAL or $EDITOR
    Edit,
}

#[derive(Subcommand)]
enum ProfilesCmd {
    /// List available profiles and mark the active one
    List,
    /// Print the active profile name
    Current,
    /// Switch the active profile
    Use { profile: String },
}

#[derive(Subcommand)]
enum VocabCmd {
    /// List learned vocabulary terms
    List {
        #[arg(short = 'n', long, default_value_t = 50)]
        limit: usize,
    },
    /// Forget one learned term
    Forget { term: String },
    /// Clear the learned vocabulary file
    Clear {
        #[arg(long, help = "Required confirmation flag")]
        yes: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Status { json } => cmd_status(json).await,
        Commands::Reload => cmd_send_command(Command::Reload).await,
        Commands::Stop => cmd_send_command(Command::Stop).await,
        Commands::Start => cmd_service_start(),
        Commands::StopDaemon => cmd_service_simple("stop", "stopped"),
        Commands::Restart => cmd_service_restart(),
        Commands::Logs { lines } => cmd_logs(lines),
        Commands::Tui => cmd_tui().await,
        Commands::Init {
            force,
            profile,
            fetch_models,
            split_models,
        } => cmd_init(force, profile, fetch_models, split_models),
        Commands::Doctor => cmd_doctor(),
        Commands::DebugBundle {
            lines,
            include_logs,
        } => cmd_debug_bundle(lines, include_logs),
        Commands::Models {
            cmd: ModelsCmd::Fetch { split },
        } => cmd_models_fetch(split),
        Commands::Models {
            cmd: ModelsCmd::List,
        } => cmd_models_list(),
        Commands::Profiles {
            cmd: ProfilesCmd::List,
        } => cmd_profiles_list(),
        Commands::Profiles {
            cmd: ProfilesCmd::Current,
        } => cmd_profiles_current(),
        Commands::Profiles {
            cmd: ProfilesCmd::Use { profile },
        } => cmd_profiles_use(&profile),
        Commands::Vocab {
            cmd: VocabCmd::List { limit },
        } => cmd_vocab_list(limit),
        Commands::Vocab {
            cmd: VocabCmd::Forget { term },
        } => cmd_vocab_forget(&term),
        Commands::Vocab {
            cmd: VocabCmd::Clear { yes },
        } => cmd_vocab_clear(yes),
        Commands::Config {
            cmd:
                ConfigCmd::Init {
                    force,
                    profile,
                    fetch_models,
                    split_models,
                },
        } => cmd_init(force, profile, fetch_models, split_models),
        Commands::Config {
            cmd: ConfigCmd::Path,
        } => cmd_config_path(),
        Commands::Config {
            cmd: ConfigCmd::Profiles,
        } => cmd_config_profiles(),
        Commands::Config {
            cmd: ConfigCmd::Edit,
        } => cmd_config_edit(),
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
    println!("{}", "TUI dashboard is not shipped yet.".dimmed());
    Ok(())
}

fn cmd_service_start() -> Result<()> {
    ensure_systemctl()?;
    run_systemctl(&["daemon-reload"])?;
    run_systemctl(&["enable", "--now", "murmurd"])?;
    println!("{} murmurd service started and enabled", "✓".green());
    Ok(())
}

fn cmd_service_restart() -> Result<()> {
    ensure_systemctl()?;
    run_systemctl(&["daemon-reload"])?;
    run_systemctl(&["restart", "murmurd"])?;
    println!("{} murmurd service restarted", "✓".green());
    Ok(())
}

fn cmd_service_simple(action: &str, label: &str) -> Result<()> {
    ensure_systemctl()?;
    run_systemctl(&[action, "murmurd"])?;
    println!("{} murmurd service {}", "✓".green(), label);
    Ok(())
}

fn cmd_logs(lines: usize) -> Result<()> {
    ensure_command(
        "journalctl",
        "journalctl is required to read systemd user logs",
    )?;
    let lines = lines.max(1).to_string();
    let status = ProcessCommand::new("journalctl")
        .args(["--user", "-u", "murmurd", "-n", &lines, "--no-pager"])
        .status()?;
    if !status.success() {
        anyhow::bail!("journalctl failed with {status}");
    }
    Ok(())
}

fn ensure_systemctl() -> Result<()> {
    ensure_command(
        "systemctl",
        "systemctl is required for service control; run murmurd manually if your system does not use systemd",
    )
}

fn ensure_command(command: &str, detail: &str) -> Result<()> {
    if command_exists(command) {
        Ok(())
    } else {
        anyhow::bail!("{detail}")
    }
}

fn run_systemctl(args: &[&str]) -> Result<()> {
    let status = ProcessCommand::new("systemctl")
        .arg("--user")
        .args(args)
        .status()?;
    if !status.success() {
        anyhow::bail!("systemctl --user {} failed with {status}", args.join(" "));
    }
    Ok(())
}

fn cmd_models_fetch(split: bool) -> Result<()> {
    let script = find_fetch_script()?;
    let mut cmd = ProcessCommand::new(&script);
    if split {
        cmd.arg("--split");
        cmd.env("MURMUR_FETCH_SPLIT", "1");
    }

    let status = cmd.status()?;
    if !status.success() {
        anyhow::bail!("{} failed with {}", script.display(), status);
    }
    Ok(())
}

fn cmd_models_list() -> Result<()> {
    let data_dir = config::models_dir();

    println!("{}", format!("Models in {}:", data_dir.display()).bold());

    if !data_dir.exists() {
        println!("  (directory does not exist — run 'murmur models fetch')");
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
    if let Ok(path) = std::env::var("MURMUR_FETCH_SCRIPT") {
        let path = PathBuf::from(path);
        if path.exists() {
            return Ok(path);
        }
    }

    let mut candidates = Vec::new();
    candidates.push(std::env::current_dir()?.join("scripts/fetch-models.sh"));
    candidates.push(config::data_dir().join("scripts/fetch-models.sh"));

    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors() {
            candidates.push(ancestor.join("scripts/fetch-models.sh"));
            candidates.push(ancestor.join("share/murmur/scripts/fetch-models.sh"));
        }

        if let Some(prefix) = exe.parent().and_then(Path::parent) {
            candidates.push(prefix.join("share/murmur/scripts/fetch-models.sh"));
        }
    }

    for candidate in candidates {
        if candidate.exists() {
            return Ok(candidate);
        }
    }

    anyhow::bail!(
        "Could not locate fetch-models.sh. Run from the source tree, set MURMUR_FETCH_SCRIPT, or reinstall with scripts/install.sh."
    )
}

#[derive(Debug, Clone)]
struct NvidiaGpu {
    name: String,
    memory_mb: u64,
}

#[derive(Debug, Clone)]
struct HardwareReport {
    cpu_threads: usize,
    memory_mb: Option<u64>,
    nvidia: Option<NvidiaGpu>,
    hyprland_session: bool,
}

#[derive(Debug, Clone)]
struct ProfileRecommendation {
    profile: &'static str,
    reason: String,
}

impl HardwareReport {
    fn detect() -> Self {
        Self {
            cpu_threads: std::thread::available_parallelism()
                .map(usize::from)
                .unwrap_or(1),
            memory_mb: total_memory_mb(),
            nvidia: detect_nvidia_gpu(),
            hyprland_session: std::env::var("HYPRLAND_INSTANCE_SIGNATURE").is_ok(),
        }
    }
}

fn recommend_profile(hw: &HardwareReport) -> ProfileRecommendation {
    if let Some(gpu) = &hw.nvidia {
        if gpu.memory_mb >= 8192 {
            return ProfileRecommendation {
                profile: "desktop-gemma4",
                reason: format!(
                    "{} has {} MiB VRAM, enough for the Gemma 4 MTMD default.",
                    gpu.name, gpu.memory_mb
                ),
            };
        }

        if gpu.memory_mb >= 4096 {
            return ProfileRecommendation {
                profile: "local-split",
                reason: format!(
                    "{} has {} MiB VRAM; use the split Whisper/Qwen path instead of Gemma MTMD.",
                    gpu.name, gpu.memory_mb
                ),
            };
        }
    }

    ProfileRecommendation {
        profile: "chromebook",
        reason: "No large NVIDIA GPU was detected, so start with the smaller CPU-friendly split profile."
            .into(),
    }
}

fn total_memory_mb() -> Option<u64> {
    let raw = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = raw.lines().find(|line| line.starts_with("MemTotal:"))?;
    let kb = line
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse::<u64>().ok())?;
    Some(kb / 1024)
}

fn detect_nvidia_gpu() -> Option<NvidiaGpu> {
    if !command_exists("nvidia-smi") {
        return None;
    }

    let output = ProcessCommand::new("nvidia-smi")
        .args([
            "--query-gpu=name,memory.total",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout.lines().find(|line| !line.trim().is_empty())?;
    let mut parts = line.splitn(2, ',');
    let name = parts.next()?.trim().to_string();
    let memory_mb = parts.next()?.trim().parse::<u64>().ok()?;
    Some(NvidiaGpu { name, memory_mb })
}

fn known_profile(profile: &str) -> bool {
    matches!(profile, "desktop-gemma4" | "local-split" | "chromebook")
}

fn profile_fetches_split(profile: &str) -> bool {
    matches!(profile, "local-split" | "chromebook")
}

fn print_hardware_summary(hw: &HardwareReport, recommendation: &ProfileRecommendation) {
    println!("{}", "Hardware probe".bold());
    println!("  CPU threads: {}", hw.cpu_threads);
    match hw.memory_mb {
        Some(memory) => println!("  Memory: {} MiB", memory),
        None => println!("  Memory: unknown"),
    }
    match &hw.nvidia {
        Some(gpu) => println!("  NVIDIA: {} ({} MiB VRAM)", gpu.name, gpu.memory_mb),
        None => println!("  NVIDIA: not detected"),
    }
    if !hw.hyprland_session {
        println!(
            "  {} HYPRLAND_INSTANCE_SIGNATURE is not set; run Murmur inside Hyprland.",
            "!".yellow()
        );
    }
    println!(
        "  Recommended profile: {}",
        recommendation.profile.bright_green()
    );
    println!("  Reason: {}", recommendation.reason);
}

fn cmd_init(
    force: bool,
    profile: Option<String>,
    fetch_models: bool,
    split_models: bool,
) -> Result<()> {
    let hw = HardwareReport::detect();
    let recommendation = recommend_profile(&hw);
    print_hardware_summary(&hw, &recommendation);

    let selected_profile = profile.unwrap_or_else(|| recommendation.profile.to_string());
    if !known_profile(&selected_profile) {
        anyhow::bail!(
            "Unknown profile '{}'. Expected one of: desktop-gemma4, local-split, chromebook.",
            selected_profile
        );
    }
    if selected_profile != recommendation.profile {
        println!(
            "  {} using requested profile {} instead of recommendation {}",
            "•".yellow(),
            selected_profile.as_str().bold(),
            recommendation.profile
        );
    }
    println!();

    let default_config = default_config(&selected_profile);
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
    println!(
        "  Selected profile: {}",
        selected_profile.as_str().bright_green()
    );
    println!("  Profiles:");
    println!("    desktop-gemma4  high-end llama.cpp MTMD Gemma 4");
    println!("    local-split     Whisper + llama.cpp Qwen + OCR");
    println!("    chromebook      CPU Whisper Base + tiny llama.cpp cleanup");
    println!();

    let fetch_split = split_models || profile_fetches_split(&selected_profile);
    if fetch_models {
        println!("{}", "Fetching model bundle...".bold());
        cmd_models_fetch(fetch_split)?;
    } else {
        let fetch_cmd = if fetch_split {
            "murmur models fetch --split"
        } else {
            "murmur models fetch"
        };
        println!("Next steps:");
        println!("  1. Download models: {fetch_cmd}");
        println!("  2. Check setup:     murmur doctor");
        println!("  3. Start daemon:    murmur start (installed service)");
        if selected_profile == "chromebook" {
            println!("     Dev run:         cargo run -p murmurd");
        } else {
            println!("     Dev run:         cargo run -p murmurd --features cuda");
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CheckLevel {
    Ok,
    Warn,
    Fail,
}

struct Check {
    level: CheckLevel,
    label: String,
    detail: String,
}

fn cmd_doctor() -> Result<()> {
    let hw = HardwareReport::detect();
    let recommendation = recommend_profile(&hw);
    print_hardware_summary(&hw, &recommendation);
    println!();

    let cfg = load_config();
    let mut checks = Vec::new();

    push_path_check(
        &mut checks,
        "config file",
        &config::config_path(),
        false,
        "run `murmur init` to create it",
    );

    if cfg.pipeline.profile != "default" {
        push_path_check(
            &mut checks,
            "active profile",
            &config::profile_path(&cfg.pipeline.profile),
            true,
            "run `murmur init --force` or choose another [pipeline].profile",
        );
    }

    push_command_check(
        &mut checks,
        "hyprctl",
        true,
        "required for Hyprland hotkey and focused-window metadata",
    );
    if cfg.screen.enabled && cfg.pipeline.screen_context != ScreenContextMode::None {
        push_command_check(
            &mut checks,
            "grim",
            true,
            "required for screenshot/OCR screen context",
        );
    }
    push_command_check(
        &mut checks,
        "wtype",
        true,
        "required for direct text injection and clipboard paste fallback",
    );
    push_command_check(
        &mut checks,
        "wl-copy",
        cfg.inject.method == "clipboard",
        "needed for clipboard injection fallback",
    );
    push_audio_check(&mut checks);
    push_systemd_checks(&mut checks);

    if cfg.overlay.style != OverlayStyle::None {
        match find_runtime_binary("murmur-overlay") {
            Some(path) => checks.push(Check {
                level: CheckLevel::Ok,
                label: "murmur-overlay".into(),
                detail: path.display().to_string(),
            }),
            None => checks.push(Check {
                level: CheckLevel::Fail,
                label: "murmur-overlay".into(),
                detail: "build/install it next to murmurd or set MURMUR_OVERLAY_BIN".into(),
            }),
        }
    }

    match cfg.pipeline.transcription {
        TranscriptionBackend::LlamaMtmd => {
            push_path_check(
                &mut checks,
                "Gemma model",
                &cfg.llm.model_path,
                true,
                "run `murmur models fetch`",
            );
            match &cfg.llm.mmproj_path {
                Some(path) => push_path_check(
                    &mut checks,
                    "Gemma mmproj",
                    path,
                    true,
                    "run `murmur models fetch`",
                ),
                None => checks.push(Check {
                    level: CheckLevel::Fail,
                    label: "Gemma mmproj".into(),
                    detail: "llama_mtmd needs [llm].mmproj_path".into(),
                }),
            }
        }
        TranscriptionBackend::WhisperCpp => {
            push_path_check(
                &mut checks,
                "Whisper model",
                &cfg.asr.model_path,
                true,
                "run `murmur models fetch --split`",
            );
        }
    }

    if cfg.pipeline.cleanup == CleanupBackend::LlamaCpp
        && cfg.pipeline.transcription != TranscriptionBackend::LlamaMtmd
    {
        push_path_check(
            &mut checks,
            "cleanup LLM",
            &cfg.llm.model_path,
            true,
            "run `murmur models fetch --split`",
        );
    }

    if cfg.screen.enabled && cfg.pipeline.screen_context.includes_ocr() {
        push_path_check(
            &mut checks,
            "OCR detection model",
            &cfg.screen.detection_model_path,
            true,
            "run `murmur models fetch --split`",
        );
        push_path_check(
            &mut checks,
            "OCR recognition model",
            &cfg.screen.recognition_model_path,
            true,
            "run `murmur models fetch --split`",
        );
    }

    let profile_wants_gpu = cfg.llm.gpu_layers != 0 && !cfg.llm.allow_cpu;
    if profile_wants_gpu && hw.nvidia.is_none() {
        checks.push(Check {
            level: CheckLevel::Fail,
            label: "NVIDIA GPU".into(),
            detail: format!(
                "profile '{}' expects CUDA; run `murmur init --profile chromebook --force` for CPU",
                cfg.pipeline.profile
            ),
        });
    } else if profile_wants_gpu {
        checks.push(Check {
            level: CheckLevel::Ok,
            label: "NVIDIA GPU".into(),
            detail: "CUDA-capable GPU detected by nvidia-smi".into(),
        });
    }

    println!("{}", "Doctor checks".bold());
    for check in &checks {
        print_check(check);
    }

    let failed = checks
        .iter()
        .filter(|check| check.level == CheckLevel::Fail)
        .count();
    let warned = checks
        .iter()
        .filter(|check| check.level == CheckLevel::Warn)
        .count();
    println!();
    if failed == 0 {
        println!(
            "{} setup looks usable ({} warning{}).",
            "✓".green(),
            warned,
            if warned == 1 { "" } else { "s" }
        );
    } else {
        println!(
            "{} {} required check{} failed. Fix those, then rerun `murmur doctor`.",
            "✗".red(),
            failed,
            if failed == 1 { "" } else { "s" }
        );
    }

    Ok(())
}

fn push_audio_check(checks: &mut Vec<Check>) {
    let host = cpal::default_host();
    match host.default_input_device() {
        Some(device) => {
            #[allow(deprecated)]
            let name = device.name().unwrap_or_else(|_| "unknown device".into());
            match device.supported_input_configs() {
                Ok(configs) => {
                    if configs.into_iter().next().is_some() {
                        checks.push(Check {
                            level: CheckLevel::Ok,
                            label: "audio input".into(),
                            detail: name,
                        });
                    } else {
                        checks.push(Check {
                            level: CheckLevel::Fail,
                            label: "audio input".into(),
                            detail: format!("{name} has no supported input configs"),
                        });
                    }
                }
                Err(e) => checks.push(Check {
                    level: CheckLevel::Fail,
                    label: "audio input".into(),
                    detail: format!("{name}: {e}"),
                }),
            }
        }
        None => checks.push(Check {
            level: CheckLevel::Fail,
            label: "audio input".into(),
            detail: "no default input device found".into(),
        }),
    }
}

fn push_systemd_checks(checks: &mut Vec<Check>) {
    if !command_exists("systemctl") {
        checks.push(Check {
            level: CheckLevel::Warn,
            label: "systemd user service".into(),
            detail: "systemctl not found; start murmurd manually".into(),
        });
        return;
    }

    let service_file = systemd_user_service_path();
    if service_file.exists() {
        checks.push(Check {
            level: CheckLevel::Ok,
            label: "service file".into(),
            detail: service_file.display().to_string(),
        });
    } else {
        checks.push(Check {
            level: CheckLevel::Warn,
            label: "service file".into(),
            detail: format!(
                "not installed at {}; run scripts/install.sh",
                service_file.display()
            ),
        });
    }

    let active = friendly_systemctl_text(&["is-active", "murmurd"]);
    let enabled = friendly_systemctl_text(&["is-enabled", "murmurd"]);
    let service_ok = active == "active";
    checks.push(Check {
        level: if service_ok {
            CheckLevel::Ok
        } else {
            CheckLevel::Warn
        },
        label: "service state".into(),
        detail: format!("active={active}, enabled={enabled}"),
    });
}

fn systemctl_text(args: &[&str]) -> Result<String> {
    let output = ProcessCommand::new("systemctl")
        .arg("--user")
        .args(args)
        .output()?;
    let text = String::from_utf8_lossy(if output.stdout.is_empty() {
        &output.stderr
    } else {
        &output.stdout
    })
    .trim()
    .to_string();
    if output.status.success() {
        Ok(text)
    } else {
        Ok(if text.is_empty() {
            "unknown".into()
        } else {
            text
        })
    }
}

fn friendly_systemctl_text(args: &[&str]) -> String {
    match systemctl_text(args) {
        Ok(text) if text.contains("Failed to connect to user scope bus") => {
            "user bus unavailable in this shell".into()
        }
        Ok(text) if text.is_empty() => "unknown".into(),
        Ok(text) => text,
        Err(_) => "unknown".into(),
    }
}

fn systemd_user_service_path() -> PathBuf {
    let config_home = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_default();
            PathBuf::from(home).join(".config")
        });
    config_home.join("systemd/user/murmurd.service")
}

fn push_command_check(checks: &mut Vec<Check>, command: &str, required: bool, detail: &str) {
    if let Some(path) = find_in_path(command) {
        checks.push(Check {
            level: CheckLevel::Ok,
            label: command.into(),
            detail: path.display().to_string(),
        });
    } else {
        checks.push(Check {
            level: if required {
                CheckLevel::Fail
            } else {
                CheckLevel::Warn
            },
            label: command.into(),
            detail: detail.into(),
        });
    }
}

fn push_path_check(
    checks: &mut Vec<Check>,
    label: &str,
    path: &Path,
    required: bool,
    missing_detail: &str,
) {
    if path.exists() {
        checks.push(Check {
            level: CheckLevel::Ok,
            label: label.into(),
            detail: path.display().to_string(),
        });
    } else {
        checks.push(Check {
            level: if required {
                CheckLevel::Fail
            } else {
                CheckLevel::Warn
            },
            label: label.into(),
            detail: format!("{} ({})", missing_detail, path.display()),
        });
    }
}

fn print_check(check: &Check) {
    let marker = match check.level {
        CheckLevel::Ok => "✓".green().to_string(),
        CheckLevel::Warn => "!".yellow().to_string(),
        CheckLevel::Fail => "✗".red().to_string(),
    };
    println!(
        "  {} {:<22} {}",
        marker,
        check.label.as_str(),
        check.detail.as_str()
    );
}

fn command_exists(command: &str) -> bool {
    find_in_path(command).is_some()
}

fn find_in_path(command: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(command);
        if candidate.exists() {
            return Some(candidate);
        }
    }
    None
}

fn find_runtime_binary(name: &str) -> Option<PathBuf> {
    if name == "murmur-overlay" {
        if let Ok(path) = std::env::var("MURMUR_OVERLAY_BIN") {
            let path = PathBuf::from(path);
            if path.exists() {
                return Some(path);
            }
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(name);
            if sibling.exists() {
                return Some(sibling);
            }

            if dir
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| matches!(name, "debug" | "release"))
            {
                if let Some(target_dir) = dir.parent() {
                    for profile in ["release", "debug"] {
                        let candidate = target_dir.join(profile).join(name);
                        if candidate.exists() {
                            return Some(candidate);
                        }
                    }
                }
            }
        }
    }

    find_in_path(name)
}

fn cmd_config_path() -> Result<()> {
    println!("{}", config::config_path().display());
    Ok(())
}

fn cmd_config_profiles() -> Result<()> {
    let dir = config::profiles_dir();
    println!("{}", format!("Profiles in {}:", dir.display()).bold());
    if !dir.exists() {
        println!("  (directory does not exist — run 'murmur config init')");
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

fn cmd_config_edit() -> Result<()> {
    if !config::config_path().exists() {
        cmd_init(false, None, false, false)?;
    }

    let editor = std::env::var("VISUAL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .unwrap_or_else(|| "nano".into());

    let status = ProcessCommand::new(&editor)
        .arg(config::config_path())
        .status()?;
    if !status.success() {
        anyhow::bail!("{editor} failed with {status}");
    }
    Ok(())
}

fn cmd_profiles_list() -> Result<()> {
    let cfg = load_config();
    let profiles = profile_names()?;
    println!(
        "{}",
        format!("Profiles in {}:", config::profiles_dir().display()).bold()
    );
    if profiles.is_empty() {
        println!("  (no profiles found; run `murmur init`)");
        return Ok(());
    }

    for profile in profiles {
        let marker = if profile == cfg.pipeline.profile {
            "*".green().to_string()
        } else {
            " ".into()
        };
        println!("  {} {}", marker, profile);
    }
    Ok(())
}

fn cmd_profiles_current() -> Result<()> {
    println!("{}", load_config().pipeline.profile);
    Ok(())
}

fn cmd_profiles_use(profile: &str) -> Result<()> {
    if !known_profile(profile) && !config::profile_path(profile).exists() {
        anyhow::bail!(
            "Unknown profile '{}'. Run `murmur profiles list` or create {}.",
            profile,
            config::profile_path(profile).display()
        );
    }

    if !config::config_path().exists() {
        cmd_init(false, Some(profile.to_string()), false, false)?;
        return Ok(());
    }

    let raw = std::fs::read_to_string(config::config_path())?;
    let mut value = raw
        .parse::<toml::Value>()
        .unwrap_or_else(|_| toml::Value::Table(Default::default()));

    let table = value
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("config root is not a TOML table"))?;
    let pipeline = table
        .entry("pipeline")
        .or_insert_with(|| toml::Value::Table(Default::default()));
    let pipeline = pipeline
        .as_table_mut()
        .ok_or_else(|| anyhow::anyhow!("[pipeline] is not a TOML table"))?;
    pipeline.insert("profile".into(), toml::Value::String(profile.into()));

    std::fs::write(config::config_path(), toml::to_string_pretty(&value)?)?;
    println!("{} active profile set to {}", "✓".green(), profile);
    println!("  Reload running daemon with: murmur reload");
    Ok(())
}

fn profile_names() -> Result<Vec<String>> {
    let dir = config::profiles_dir();
    if !dir.exists() {
        return Ok(Vec::new());
    }

    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "toml") {
            if let Some(name) = path.file_stem().and_then(|name| name.to_str()) {
                names.push(name.to_string());
            }
        }
    }
    names.sort();
    Ok(names)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CliVocabularyFile {
    version: u32,
    entries: Vec<CliTermEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CliTermEntry {
    term: String,
    count: u32,
    app_counts: BTreeMap<String, u32>,
    last_seen_secs: u64,
}

fn cmd_vocab_list(limit: usize) -> Result<()> {
    let path = load_config().knowledge.vocabulary_path;
    let mut vocab = load_vocabulary_file(&path)?;
    vocab.entries.sort_by(|a, b| {
        b.count
            .cmp(&a.count)
            .then_with(|| b.last_seen_secs.cmp(&a.last_seen_secs))
            .then_with(|| a.term.cmp(&b.term))
    });

    if vocab.entries.is_empty() {
        println!("No learned vocabulary at {}", path.display());
        return Ok(());
    }

    println!("{}", format!("Vocabulary in {}:", path.display()).bold());
    for entry in vocab.entries.iter().take(limit.max(1)) {
        let apps = entry
            .app_counts
            .iter()
            .max_by(|a, b| a.1.cmp(b.1))
            .map(|(app, count)| format!("; top app {app} ({count})"))
            .unwrap_or_default();
        println!("  {:<5} {}{}", entry.count, entry.term, apps);
    }
    Ok(())
}

fn cmd_vocab_forget(term: &str) -> Result<()> {
    let path = load_config().knowledge.vocabulary_path;
    let mut vocab = load_vocabulary_file(&path)?;
    let key = normalize_vocab_key(term);
    let before = vocab.entries.len();
    vocab
        .entries
        .retain(|entry| normalize_vocab_key(&entry.term) != key);
    let removed = before.saturating_sub(vocab.entries.len());
    save_vocabulary_file(&path, &vocab)?;
    if removed == 0 {
        println!("{} no matching vocabulary term found", "•".yellow());
    } else {
        println!("{} forgot {} term{}", "✓".green(), removed, plural(removed));
    }
    Ok(())
}

fn cmd_vocab_clear(yes: bool) -> Result<()> {
    if !yes {
        anyhow::bail!("Refusing to clear vocabulary without --yes");
    }
    let path = load_config().knowledge.vocabulary_path;
    save_vocabulary_file(
        &path,
        &CliVocabularyFile {
            version: 1,
            entries: Vec::new(),
        },
    )?;
    println!("{} cleared {}", "✓".green(), path.display());
    Ok(())
}

fn load_vocabulary_file(path: &Path) -> Result<CliVocabularyFile> {
    match std::fs::read_to_string(path) {
        Ok(raw) => Ok(serde_json::from_str(&raw)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(CliVocabularyFile {
            version: 1,
            entries: Vec::new(),
        }),
        Err(e) => Err(e.into()),
    }
}

fn save_vocabulary_file(path: &Path, vocab: &CliVocabularyFile) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_vec_pretty(vocab)?)?;
    Ok(())
}

fn normalize_vocab_key(term: &str) -> String {
    term.trim().to_ascii_lowercase()
}

fn plural(count: usize) -> &'static str {
    if count == 1 {
        ""
    } else {
        "s"
    }
}

fn cmd_debug_bundle(lines: usize, include_logs: bool) -> Result<()> {
    let stamp = unix_secs();
    let dir = config::data_dir()
        .join("debug")
        .join(format!("murmur-debug-{stamp}"));
    std::fs::create_dir_all(&dir)?;

    let hw = HardwareReport::detect();
    write_text(
        &dir.join("README.txt"),
        &format!(
            "Murmur debug bundle\nCreated: {stamp}\nVersion: {}\n\nPrivacy note:\nThis bundle may include local paths and hardware details. Logs are only included when --include-logs is used because daemon logs may contain dictated text.\n",
            env!("CARGO_PKG_VERSION")
        ),
    )?;
    write_text(
        &dir.join("hardware.txt"),
        &format!(
            "cpu_threads={}\nmemory_mb={}\nhyprland_session={}\nnvidia={}\n",
            hw.cpu_threads,
            hw.memory_mb
                .map(|value| value.to_string())
                .unwrap_or_else(|| "unknown".into()),
            hw.hyprland_session,
            hw.nvidia
                .as_ref()
                .map(|gpu| format!("{} ({} MiB)", gpu.name, gpu.memory_mb))
                .unwrap_or_else(|| "not detected".into())
        ),
    )?;

    copy_if_exists(&config::config_path(), &dir.join("config.toml"))?;
    let profiles_dir = dir.join("profiles");
    std::fs::create_dir_all(&profiles_dir)?;
    for profile in profile_names()? {
        let path = config::profile_path(&profile);
        copy_if_exists(&path, &profiles_dir.join(format!("{profile}.toml")))?;
    }

    write_text(&dir.join("models.txt"), &models_report()?)?;
    write_text(&dir.join("service.txt"), &service_report())?;
    write_text(&dir.join("doctor.txt"), &self_command_output(&["doctor"])?)?;
    write_text(&dir.join("vocabulary.txt"), &vocabulary_report()?)?;

    if include_logs {
        write_text(
            &dir.join("logs.txt"),
            &command_output(
                "journalctl",
                &[
                    "--user",
                    "-u",
                    "murmurd",
                    "-n",
                    &lines.max(1).to_string(),
                    "--no-pager",
                ],
            )
            .unwrap_or_else(|e| format!("journalctl unavailable: {e}\n")),
        )?;
    } else {
        write_text(
            &dir.join("logs.txt"),
            "Logs omitted. Rerun `murmur debug-bundle --include-logs` if needed.\n",
        )?;
    }

    println!("{} wrote debug bundle {}", "✓".green(), dir.display());
    println!("  Inspect it before sharing; logs may include dictated text if enabled.");
    Ok(())
}

fn write_text(path: &Path, text: &str) -> Result<()> {
    let mut file = std::fs::File::create(path)?;
    file.write_all(text.as_bytes())?;
    Ok(())
}

fn copy_if_exists(from: &Path, to: &Path) -> Result<()> {
    if from.exists() {
        std::fs::copy(from, to)?;
    }
    Ok(())
}

fn models_report() -> Result<String> {
    let dir = config::models_dir();
    let mut out = format!("models_dir={}\n", dir.display());
    if !dir.exists() {
        out.push_str("missing\n");
        return Ok(out);
    }

    let mut entries = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        entries.push(format!(
            "{}\t{} MiB\n",
            entry.file_name().to_string_lossy(),
            meta.len() / (1024 * 1024)
        ));
    }
    entries.sort();
    for entry in entries {
        out.push_str(&entry);
    }
    Ok(out)
}

fn service_report() -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "service_file={}\n",
        systemd_user_service_path().display()
    ));
    for args in [
        ["is-active", "murmurd"].as_slice(),
        ["is-enabled", "murmurd"].as_slice(),
        ["status", "murmurd", "--no-pager"].as_slice(),
    ] {
        out.push_str(&format!(
            "\n$ systemctl --user {}\n{}",
            args.join(" "),
            command_output_with_status("systemctl", &prepend_user_arg(args))
                .unwrap_or_else(|e| format!("{e}\n"))
        ));
    }
    out
}

fn prepend_user_arg(args: &[&str]) -> Vec<String> {
    let mut out = vec!["--user".to_string()];
    out.extend(args.iter().map(|arg| (*arg).to_string()));
    out
}

fn vocabulary_report() -> Result<String> {
    let path = load_config().knowledge.vocabulary_path;
    let vocab = load_vocabulary_file(&path)?;
    Ok(format!(
        "vocabulary_path={}\nentries={}\n",
        path.display(),
        vocab.entries.len()
    ))
}

fn self_command_output(args: &[&str]) -> Result<String> {
    let exe = std::env::current_exe()?;
    let output = ProcessCommand::new(exe).args(args).output()?;
    Ok(output_to_string(&output))
}

fn command_output(command: &str, args: &[&str]) -> Result<String> {
    let output = ProcessCommand::new(command).args(args).output()?;
    Ok(output_to_string(&output))
}

fn command_output_with_status(command: &str, args: &[String]) -> Result<String> {
    let output = ProcessCommand::new(command).args(args).output()?;
    Ok(output_to_string(&output))
}

fn output_to_string(output: &std::process::Output) -> String {
    let mut text = String::new();
    text.push_str(&String::from_utf8_lossy(&output.stdout));
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    if !output.status.success() {
        text.push_str(&format!("exit_status={}\n", output.status));
    }
    text
}

fn unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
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

fn default_config(profile: &str) -> String {
    format!(
        r#"# Murmur loads this file first, then overlays the active profile from
# ~/.config/murmur/profiles/<profile>.toml. Use MURMUR_PROFILE=name to override.

[pipeline]
profile = "{profile}"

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
theme = "murmur"
style = "spectrum"
anchor = "bottom_center"
sounds = true

[inject]
method = "wtype"
"#,
        profile = profile
    )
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
