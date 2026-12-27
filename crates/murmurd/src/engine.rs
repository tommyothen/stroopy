//! Runs or connects to the models.
//!
//! Local models run in `llama-server` child processes, so a model crash can't
//! take the daemon down with it. The next request starts a crashed server again.

use anyhow::{bail, Context, Result};
use murmur_core::config::Engine;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

const START_TIMEOUT: Duration = Duration::from_secs(60);

/// One model slot. `post` works the same for local and remote models.
pub struct Client {
    http: reqwest::Client,
    engine: Engine,
    llama_server: PathBuf,
    local: Mutex<Option<Server>>,
}

struct Server {
    child: Child,
    port: u16,
}

impl Client {
    pub fn new(engine: Engine, llama_server: PathBuf) -> Self {
        Self {
            http: reqwest::Client::new(),
            engine,
            llama_server,
            local: Mutex::new(None),
        }
    }

    /// Loads a local model now, so the first dictation doesn't wait for it.
    pub async fn warm_up(&self) -> Result<()> {
        self.base_url().await.map(drop)
    }

    /// Model name to send. llama-server ignores it.
    pub fn model(&self) -> &str {
        match &self.engine {
            Engine::Local { .. } => "local",
            Engine::Api { model, .. } => model,
        }
    }

    /// Starts a POST to an endpoint such as `chat/completions`.
    pub async fn post(&self, endpoint: &str) -> Result<reqwest::RequestBuilder> {
        let request = self
            .http
            .post(format!("{}/{endpoint}", self.base_url().await?));
        let Engine::Api {
            api_key_env: Some(var),
            ..
        } = &self.engine
        else {
            return Ok(request);
        };
        let key = std::env::var(var).with_context(|| format!("${var} is not set"))?;
        Ok(request.bearer_auth(key))
    }

    async fn base_url(&self) -> Result<String> {
        let (model, mmproj) = match &self.engine {
            Engine::Api { url, .. } => return Ok(url.trim_end_matches('/').to_owned()),
            Engine::Local { model, mmproj } => (model, mmproj),
        };
        let mut slot = self.local.lock().await;
        if let Some(server) = slot.as_mut() {
            match server.child.try_wait()? {
                None => return Ok(server.url()),
                Some(status) => tracing::warn!("llama-server stopped ({status}), restarting it"),
            }
        }
        for path in [Some(model), mmproj.as_ref()].into_iter().flatten() {
            if !path.exists() {
                bail!("model not found: {}", path.display());
            }
        }

        // Ask the kernel for a free port, then hand it to the server.
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let mut command = Command::new(&self.llama_server);
        command
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["--parallel", "1", "--ctx-size", "4096", "--jinja"])
            .arg("--model")
            .arg(model)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(mmproj) = mmproj {
            command.arg("--mmproj").arg(mmproj);
        }
        // kill_on_drop doesn't run if murmurd itself is killed.
        unsafe {
            command.pre_exec(
                || match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) {
                    0 => Ok(()),
                    _ => Err(std::io::Error::last_os_error()),
                },
            );
        }
        let started = Instant::now();
        let child = command
            .spawn()
            .with_context(|| format!("could not run {}", self.llama_server.display()))?;
        let mut server = Server { child, port };
        self.wait_until_ready(&mut server).await?;
        tracing::info!(
            "loaded {} in {:.1}s",
            model.display(),
            started.elapsed().as_secs_f32()
        );
        let url = server.url();
        *slot = Some(server);
        Ok(url)
    }

    async fn wait_until_ready(&self, server: &mut Server) -> Result<()> {
        let health = format!("http://127.0.0.1:{}/health", server.port);
        let deadline = Instant::now() + START_TIMEOUT;
        while Instant::now() < deadline {
            if let Some(status) = server.child.try_wait()? {
                bail!("llama-server stopped while loading ({status})");
            }
            if let Ok(response) = self.http.get(&health).send().await {
                if response.status().is_success() {
                    return Ok(());
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        bail!(
            "llama-server was not ready after {}s",
            START_TIMEOUT.as_secs()
        )
    }
}

impl Server {
    fn url(&self) -> String {
        format!("http://127.0.0.1:{}/v1", self.port)
    }
}

/// Turns an HTTP error into one that includes the server's explanation.
pub async fn json<T: serde::de::DeserializeOwned>(response: reqwest::Response) -> Result<T> {
    let status = response.status();
    let body = response.text().await?;
    if !status.is_success() {
        bail!("{status}: {}", body.chars().take(300).collect::<String>());
    }
    serde_json::from_str(&body).context("unexpected reply from the model server")
}
