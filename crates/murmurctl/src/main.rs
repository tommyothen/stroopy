use anyhow::Result;
use clap::{Parser, Subcommand};
use murmur_core::config::{
    self, CleanupBackend, Config as CoreConfig, IpcConfig, OverlayStyle, TranscriptionBackend,
};
use murmur_core::ipc::{Command, StatusJson};
use owo_colors::OwoColorize;
use std::path::{Path, PathBuf};
use std::process::Command as ProcessCommand;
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
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Status { json } => cmd_status(json).await,
        Commands::Reload => cmd_send_command(Command::Reload).await,
        Commands::Stop => cmd_send_command(Command::Stop).await,
        Commands::Tui => cmd_tui().await,
        Commands::Init {
            force,
            profile,
            fetch_models,
            split_models,
        } => cmd_init(force, profile, fetch_models, split_models),
        Commands::Doctor => cmd_doctor(),
        Commands::Models {
            cmd: ModelsCmd::Fetch { split },
        } => cmd_models_fetch(split),
        Commands::Models {
            cmd: ModelsCmd::List,
        } => cmd_models_list(),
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
            "murmurctl models fetch --split"
        } else {
            "murmurctl models fetch"
        };
        println!("Next steps:");
        println!("  1. Download models: {fetch_cmd}");
        println!("  2. Check setup:     murmurctl doctor");
        println!("  3. Start daemon:    systemctl --user enable --now murmurd");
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
        "run `murmurctl init` to create it",
    );

    if cfg.pipeline.profile != "default" {
        push_path_check(
            &mut checks,
            "active profile",
            &config::profile_path(&cfg.pipeline.profile),
            true,
            "run `murmurctl init --force` or choose another [pipeline].profile",
        );
    }

    push_command_check(
        &mut checks,
        "hyprctl",
        true,
        "required for Hyprland hotkey and focused-window metadata",
    );
    if cfg.screen.enabled
        && cfg.pipeline.screen_context != murmur_core::config::ScreenContextMode::None
    {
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
                "run `murmurctl models fetch`",
            );
            match &cfg.llm.mmproj_path {
                Some(path) => push_path_check(
                    &mut checks,
                    "Gemma mmproj",
                    path,
                    true,
                    "run `murmurctl models fetch`",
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
                "run `murmurctl models fetch --split`",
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
            "run `murmurctl models fetch --split`",
        );
    }

    if cfg.screen.enabled && cfg.pipeline.screen_context.includes_ocr() {
        push_path_check(
            &mut checks,
            "OCR detection model",
            &cfg.screen.detection_model_path,
            true,
            "run `murmurctl models fetch --split`",
        );
        push_path_check(
            &mut checks,
            "OCR recognition model",
            &cfg.screen.recognition_model_path,
            true,
            "run `murmurctl models fetch --split`",
        );
    }

    let profile_wants_gpu = cfg.llm.gpu_layers != 0 && !cfg.llm.allow_cpu;
    if profile_wants_gpu && hw.nvidia.is_none() {
        checks.push(Check {
            level: CheckLevel::Fail,
            label: "NVIDIA GPU".into(),
            detail: format!(
                "profile '{}' expects CUDA; run `murmurctl init --profile chromebook --force` for CPU",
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
            "{} {} required check{} failed. Fix those, then rerun `murmurctl doctor`.",
            "✗".red(),
            failed,
            if failed == 1 { "" } else { "s" }
        );
    }

    Ok(())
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
