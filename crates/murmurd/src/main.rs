mod audio;
mod cleanup;
mod delivery;
mod engine;
mod focus;
mod ipc;
mod kept;
mod levels;
mod live;
mod long;
mod paste;
mod recorder;
mod rewind;
mod silk;
mod sounds;
mod speech;
mod textbox;
mod transcriber;
mod window;
mod words;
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
