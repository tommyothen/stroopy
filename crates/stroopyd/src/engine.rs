//! Runs or connects to the models.
//!
//! Local models run in `llama-server` child processes, so a model crash can't
//! take the daemon down with it. The next request starts a crashed server again.

use anyhow::{anyhow, bail, Context, Result};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};
use stroopy_core::{config::Engine, COMMAND};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

const START_TIMEOUT: Duration = Duration::from_secs(60);

/// One model slot. `post` works the same for local and remote models.
pub struct Client {
    http: reqwest::Client,
    engine: Engine,
    llama_server: PathBuf,
    /// How many tokens a local model can read and write in one go. It takes
    /// memory whether they're used or not.
    pub context: u32,
    local: Mutex<Option<Server>>,
}

struct Server {
    child: Child,
    port: u16,
}

impl Client {
    pub fn new(engine: Engine, llama_server: PathBuf, context: u32) -> Self {
        Self {
            http: http(&engine),
            engine,
            llama_server,
            context,
            local: Mutex::new(None),
        }
    }

    /// Loads a local model now, so the dictation doesn't wait for it.
    pub async fn warm_up(&self) -> Result<()> {
        self.base_url().await.map(drop)
    }

    /// Frees a local model's memory. The next request loads it again.
    pub async fn unload(&self) {
        *self.local.lock().await = None;
    }

    /// Model name to send. llama-server ignores it.
    pub fn model(&self) -> &str {
        match &self.engine {
            Engine::Local { .. } => "local",
            Engine::Api { model, .. } => model,
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self.engine, Engine::Local { .. })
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
                bail!(
                    "model not found: {}. Put it there, or choose another in `{COMMAND} settings`",
                    path.display()
                );
            }
        }

        let started = Instant::now();
        // Working out whether it fits takes up to half a second, and it nearly
        // always does. If not, it gets to use what room there is.
        let server = match self.start(model, mmproj.as_ref(), "off").await {
            Ok(server) => server,
            Err(error) => {
                tracing::warn!("{error:#}, trying again with less graphics memory");
                self.start(model, mmproj.as_ref(), "on").await?
            }
        };
        tracing::info!(
            "loaded {} in {:.1}s",
            model.display(),
            started.elapsed().as_secs_f32()
        );
        let url = server.url();
        *slot = Some(server);
        Ok(url)
    }

    async fn start(&self, model: &Path, mmproj: Option<&PathBuf>, fit: &str) -> Result<Server> {
        // Ask the kernel for a free port, then hand it to the server.
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        let mut command = Command::new(&self.llama_server);
        command
            .args(["--host", "127.0.0.1", "--port", &port.to_string()])
            .args(["--parallel", "1", "--jinja", "--fit", fit])
            .args(["--ctx-size", &self.context.to_string()])
            // The scratch space grows with this. 512 for 4096 is its own default.
            .args(["--ubatch-size", &(self.context / 8).to_string()])
            .arg("--model")
            .arg(model)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(mmproj) = mmproj {
            command.arg("--mmproj").arg(mmproj);
        }
        // kill_on_drop doesn't run if stroopyd itself is killed.
        unsafe {
            command.pre_exec(
                || match libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) {
                    0 => Ok(()),
                    _ => Err(std::io::Error::last_os_error()),
                },
            );
        }
        let child = command.spawn().with_context(|| {
            format!(
                "could not run {} (install llama.cpp, which it comes with)",
                self.llama_server.display()
            )
        })?;
        let mut server = Server { child, port };
        self.wait_until_ready(&mut server).await?;
        Ok(server)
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
            tokio::time::sleep(Duration::from_millis(10)).await;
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

/// What you say goes to the address you chose and nowhere else, so redirects are
/// never followed, and models on this machine are never reached through a proxy.
fn http(engine: &Engine) -> reqwest::Client {
    let client = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    let client = match engine {
        Engine::Api { url, .. } if !on_this_machine(url) => client,
        _ => client.no_proxy(),
    };
    client.build().expect("the settings are fixed")
}

fn on_this_machine(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    let host = url.host_str().unwrap_or_default();
    let host = host.trim_matches(['[', ']']);
    host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback())
}

/// Errors leave out the reply, because servers can repeat what you said in it.
pub async fn json<T: serde::de::DeserializeOwned>(response: reqwest::Response) -> Result<T> {
    let status = response.status();
    let body = response.text().await?;
    if !status.is_success() {
        bail!("the model server said {status}");
    }
    serde_json::from_str(&body).map_err(|_| anyhow!("unexpected reply from the model server"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_which_addresses_are_this_machine() {
        for url in [
            "http://127.0.0.1:1/v1",
            "http://localhost:80",
            "http://[::1]:8/v1",
        ] {
            assert!(on_this_machine(url), "{url}");
        }
        for url in [
            "http://localhost.example.com",
            "https://api.example.com/v1",
            "nonsense",
        ] {
            assert!(!on_this_machine(url), "{url}");
        }
    }
}
