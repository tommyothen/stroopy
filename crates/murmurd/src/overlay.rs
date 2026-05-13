//! Auto-spawning of the murmur-overlay child process.

use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};
use std::process::Stdio;

pub fn spawn() -> Result<()> {
    let bin = locate_binary()?;
    tracing::info!("Spawning overlay: {}", bin.display());

    let mut cmd = std::process::Command::new(&bin);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit());

    let child = cmd.spawn()?;
    tracing::info!("Overlay spawned (pid {})", child.id());

    // Reap on death so we don't leave zombies. We don't restart automatically
    // — that's a v1.0 polish item.
    std::thread::spawn(move || {
        let mut child = child;
        match child.wait() {
            Ok(status) => tracing::warn!("Overlay exited: {}", status),
            Err(e) => tracing::warn!("Overlay wait failed: {}", e),
        }
    });

    Ok(())
}

fn locate_binary() -> Result<PathBuf> {
    if let Ok(p) = std::env::var("MURMUR_OVERLAY_BIN") {
        let path = PathBuf::from(p);
        if path.exists() {
            return Ok(path);
        }
    }

    if let Ok(this) = std::env::current_exe() {
        if let Some(dir) = this.parent() {
            let sibling = dir.join("murmur-overlay");
            if sibling.exists() {
                return Ok(sibling);
            }

            if is_cargo_profile_dir(dir) {
                if let Some(target_dir) = dir.parent() {
                    for profile in ["release", "debug"] {
                        let candidate = target_dir.join(profile).join("murmur-overlay");
                        if candidate.exists() {
                            tracing::warn!(
                                "Overlay binary missing next to {}; using {}",
                                this.display(),
                                candidate.display()
                            );
                            return Ok(candidate);
                        }
                    }
                }
            }
        }
    }

    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if let Some(workspace) = manifest_dir.parent().and_then(Path::parent) {
        for profile in ["release", "debug"] {
            let candidate = workspace
                .join("target")
                .join(profile)
                .join("murmur-overlay");
            if candidate.exists() {
                return Ok(candidate);
            }
        }
    }

    // Fall back to PATH lookup
    if let Ok(output) = std::process::Command::new("which")
        .arg("murmur-overlay")
        .output()
    {
        if output.status.success() {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !path.is_empty() {
                return Ok(PathBuf::from(path));
            }
        }
    }

    Err(anyhow!(
        "Could not locate murmur-overlay binary. Build it with `cargo build --release -p murmur-overlay`, set MURMUR_OVERLAY_BIN, or place it next to murmurd."
    ))
}

fn is_cargo_profile_dir(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| matches!(name, "debug" | "release"))
}
