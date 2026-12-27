mod audio;
mod cleanup;
mod engine;
mod ipc;
mod levels;
mod long;
mod paste;
mod recorder;
mod speech;
mod window;
mod worker;

use anyhow::Result;
use tracing_subscriber::{fmt, EnvFilter};

#[tokio::main]
async fn main() -> Result<()> {
    fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("murmurd=info".parse()?))
        .init();
    recorder::run(murmur_core::config::load()?).await
}
