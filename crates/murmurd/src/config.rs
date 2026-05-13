use anyhow::Result;
use murmur_core::config::Config;
use std::path::PathBuf;

pub fn config_path() -> PathBuf {
    murmur_core::config::config_path()
}

pub fn load_or_default() -> Result<Config> {
    let path = config_path();
    if !path.exists() {
        tracing::info!("No config found at {}, using defaults", path.display());
        return Ok(Config::default());
    }
    let cfg = murmur_core::config::load_or_default()?;
    tracing::info!("Config loaded from {}", path.display());
    Ok(cfg)
}
