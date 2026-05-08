use anyhow::Result;
use murmur_core::config::Config;
use std::path::PathBuf;

pub fn config_path() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_default();
            PathBuf::from(home).join(".config")
        });
    base.join("murmur/config.toml")
}

pub fn load_or_default() -> Result<Config> {
    let path = config_path();
    if !path.exists() {
        tracing::info!("No config found at {}, using defaults", path.display());
        return Ok(Config::default());
    }
    let raw = std::fs::read_to_string(&path)?;
    let cfg: Config = toml::from_str(&raw)?;
    tracing::info!("Config loaded from {}", path.display());
    Ok(cfg)
}
