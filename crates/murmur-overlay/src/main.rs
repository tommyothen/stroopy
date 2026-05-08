mod app;
mod spectrum;

use anyhow::Result;
use murmur_core::config::Config;
use tracing_subscriber::{EnvFilter, fmt};

fn main() -> Result<()> {
    fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("murmur_overlay=info".parse()?))
        .init();

    let cfg = load_config();
    tracing::info!("murmur-overlay starting");

    app::run(cfg).map_err(|e| anyhow::anyhow!("iced error: {}", e))
}

fn load_config() -> Config {
    let path = config_path();
    if path.exists() {
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|raw| toml::from_str(&raw).ok())
            .unwrap_or_default()
    } else {
        Config::default()
    }
}

pub fn config_path() -> std::path::PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_default();
            std::path::PathBuf::from(home).join(".config")
        });
    base.join("murmur/config.toml")
}
