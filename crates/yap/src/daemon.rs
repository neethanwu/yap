//! Running the yap server, and reaching it from the CLI.
//!
//! In M4 the menu bar app owns the server. Until then `yap serve` runs it, and any
//! command that needs it starts it in the background.

use std::fs::OpenOptions;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use yap_core::VERSION;
use yap_core::audio::Speakers;
use yap_core::keys;
use yap_core::paths::Paths;
use yap_core::providers::Services;
use yap_core::speaker::{Deps, Speaker};

pub type CliResult<T = ()> = Result<T, String>;

/// Run the server in this process until Ctrl-C or `/api/shutdown`.
pub async fn serve(paths: &Paths) -> CliResult {
    std::fs::create_dir_all(&paths.home).map_err(|e| e.to_string())?;
    // Remember keys once read: the keychain is asked once, not once per line.
    let key_store: Arc<dyn keys::KeyStore> = Arc::new(keys::Remembered::new(keys::open(paths)));
    match keys::import_env(key_store.as_ref(), |k| std::env::var(k).ok()) {
        Ok(imported) => {
            for p in imported {
                tracing::info!("imported the {} key from the environment", p.name());
            }
        }
        Err(e) => tracing::warn!("couldn't import keys from the environment: {e}"),
    }
    let services = Arc::new(Services::default());
    let speaker = Speaker::new(Deps {
        settings_path: paths.settings(),
        keys: key_store.clone(),
        services: services.clone(),
        out: Arc::new(Speakers::default()),
    });
    speaker.warm();
    let shutdown = CancellationToken::new();
    let on_signal = shutdown.clone();
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        on_signal.cancel();
    });
    let ctx = yap_server::Context {
        speaker,
        keys: key_store,
        services,
        paths: paths.clone(),
    };
    yap_server::serve(ctx, shutdown)
        .await
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AddrInUse => format!(
                "port {} is taken; yap may already be running (try `yap status`)",
                paths.port
            ),
            _ => e.to_string(),
        })
}

#[derive(Deserialize)]
pub struct Health {
    pub version: String,
    pub pid: u32,
}

pub struct Client {
    http: reqwest::Client,
    base: String,
}

impl Client {
    pub fn new(paths: &Paths) -> Self {
        Self {
            http: reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("the local client always builds"),
            base: paths.base_url(),
        }
    }

    pub async fn health(&self) -> Option<Health> {
        let res = self
            .http
            .get(format!("{}/api/health", self.base))
            .timeout(Duration::from_millis(800))
            .send()
            .await
            .ok()?;
        res.json().await.ok()
    }

    /// Make sure a server of this exact version is running, starting one if needed.
    pub async fn ensure(&self, paths: &Paths) -> CliResult {
        match self.health().await {
            Some(h) if !older(&h.version, VERSION) => {
                // Ours, or newer: an agent session started before an update still runs
                // the old binary, and must not replace the new server with itself.
                return Ok(());
            }
            Some(h) => {
                // An older build is still running (after an update, or while developing).
                let _ = self.post("/api/shutdown", &serde_json::json!({})).await;
                for _ in 0..30 {
                    if self.health().await.is_none() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                tracing::debug!("replaced yap {} (pid {})", h.version, h.pid);
            }
            None => {}
        }
        spawn_server(paths)?;
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if self.health().await.is_some() {
                return Ok(());
            }
        }
        Err(format!("yap didn't start; see {}", paths.log().display()))
    }

    pub async fn get(&self, path: &str) -> CliResult<Value> {
        let res = self
            .http
            .get(format!("{}{path}", self.base))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        read(res).await
    }

    pub async fn post(&self, path: &str, body: &Value) -> CliResult<Value> {
        let res = self
            .http
            .post(format!("{}{path}", self.base))
            .json(body)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        read(res).await
    }
}

/// Whether version `a` is older than `b` (dotted numbers; anything unreadable counts as 0).
pub fn older(a: &str, b: &str) -> bool {
    let parse = |v: &str| -> Vec<u64> {
        v.split(['.', '-', '+'])
            .take(3)
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    };
    parse(a) < parse(b)
}

async fn read(res: reqwest::Response) -> CliResult<Value> {
    let ok = res.status().is_success();
    let body: Value = res.json().await.map_err(|e| e.to_string())?;
    if ok {
        Ok(body)
    } else {
        Err(body["error"]
            .as_str()
            .unwrap_or("request failed")
            .to_string())
    }
}

/// Start `yap serve` detached from this terminal, logging to `~/.yap/yap.log`.
fn spawn_server(paths: &Paths) -> CliResult {
    std::fs::create_dir_all(&paths.home).map_err(|e| e.to_string())?;
    let log_path = paths.log();
    // Keep one old log; never let it grow without bound.
    if std::fs::metadata(&log_path).is_ok_and(|m| m.len() > 1_000_000) {
        let _ = std::fs::rename(&log_path, log_path.with_extension("log.1"));
    }
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(exe);
    cmd.arg("serve")
        .stdin(Stdio::null())
        .stdout(log.try_clone().map_err(|e| e.to_string())?)
        .stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0); // Ctrl-C in this terminal shouldn't reach it.
    }
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod version_tests {
    use super::older;

    #[test]
    fn only_an_older_server_is_replaced() {
        assert!(older("0.2.0", "0.2.1"));
        assert!(older("0.2.9", "0.10.0"));
        assert!(!older("0.3.0", "0.2.9"));
        assert!(!older("0.2.1", "0.2.1"));
    }
}
