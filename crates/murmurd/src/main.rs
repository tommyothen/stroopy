mod asr;
mod audio;
mod chime;
mod config;
mod engine;
mod gpu;
mod hotkey;
mod inject;
mod ipc;
mod knowledge;
mod levels;
mod llm;
mod mode;
mod overlay;
mod pipeline;
mod screen;

use anyhow::Result;
use tracing::info;
use tracing_subscriber::{fmt, EnvFilter};

#[tokio::main]
async fn main() -> Result<()> {
    fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("murmurd=info".parse()?))
        .init();

    let cfg = config::load_or_default()?;
    info!(
        "murmurd starting — socket: {}",
        cfg.ipc.socket_path.display()
    );

    pipeline::run(cfg).await
}
