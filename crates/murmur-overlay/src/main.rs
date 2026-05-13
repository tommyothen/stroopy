mod app;
mod spectrum;

use anyhow::Result;
use murmur_core::config::Config;
use tracing_subscriber::{fmt, EnvFilter};

fn main() -> Result<()> {
    fmt()
        .with_env_filter(
            EnvFilter::from_default_env().add_directive("murmur_overlay=info".parse()?),
        )
        .init();

    let cfg = load_config();
    tracing::info!("murmur-overlay starting");

    app::run(cfg).map_err(|e| anyhow::anyhow!("iced error: {}", e))
}

fn load_config() -> Config {
    murmur_core::config::load_or_default().unwrap_or_default()
}

pub fn config_path() -> std::path::PathBuf {
    murmur_core::config::config_path()
}
