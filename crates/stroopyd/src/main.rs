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
mod mute;
mod paste;
mod recorder;
mod rewind;
mod screen;
mod silk;
mod sounds;
mod speech;
mod terminal;
mod textbox;
mod transcriber;
mod window;
mod words;
mod worker;

use anyhow::Result;
use tracing_subscriber::{fmt, EnvFilter};

#[tokio::main]
async fn main() -> Result<()> {
    if terminal::start() {
        terminal::quietly("Getting ready...");
        if let Err(error) = run().await {
            terminal::error(&error);
            std::process::exit(1);
        }
        // Below the ^C.
        terminal::say("\nBye!");
        return Ok(());
    }
    fmt()
        .with_env_filter(EnvFilter::from_default_env().add_directive("stroopyd=info".parse()?))
        .init();
    run().await
}

async fn run() -> Result<()> {
    recorder::run(stroopy_core::config::load()?).await
}
