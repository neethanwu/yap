//! `yap mcp`: the MCP server an agent starts. It talks to the local yap server, starting
//! it when needed.

use serde_json::{Value, json};
use yap_core::paths::Paths;
use yap_core::quit;
use yap_core::settings::Settings;
use yap_mcp::{Backend, Refusal, Session};

use crate::daemon::{CliResult, Client};
use crate::started_by;

struct Local {
    paths: Paths,
}

impl Backend for Local {
    async fn skill(&self) -> String {
        // A broken settings file still gets the agent a skill, with the defaults.
        let settings = Settings::load(&self.paths.settings()).unwrap_or_default();
        yap_core::skill::skill(&settings)
    }

    async fn known(&self) -> Value {
        let settings = Settings::load(&self.paths.settings()).unwrap_or_default();
        json!(yap_core::guide::Known::now(&settings))
    }

    async fn post(&self, path: &str, body: Value) -> Result<Value, Refusal> {
        let client = Client::new(&self.paths);
        if stays_closed(&client, &self.paths).await {
            return Err(Refusal::UserQuit);
        }
        client.ensure(&self.paths).await.map_err(Refusal::Failed)?;
        client.ask(path, &body).await.map_err(|answer| {
            let message = answer["error"]
                .as_str()
                .unwrap_or("request failed")
                .to_string();
            if answer["fix"] == "settings" {
                Refusal::UserMustFix(message)
            } else {
                Refusal::Failed(message)
            }
        })
    }

    async fn warm(&self) {
        // In the background: the handshake shouldn't wait for yap to start.
        let paths = self.paths.clone();
        tokio::spawn(async move {
            let client = Client::new(&paths);
            if !stays_closed(&client, &paths).await && client.ensure(&paths).await.is_ok() {
                let _ = client.post("/api/warm", &json!({})).await;
            }
        });
    }
}

/// The user quit yap, so an agent doesn't open it again.
async fn stays_closed(client: &Client, paths: &Paths) -> bool {
    quit::by_user(paths) && client.health().await.is_none()
}

pub async fn run(paths: Paths) -> CliResult {
    yap_mcp::serve(
        Local { paths },
        Session::current(started_by::another_agent()),
        tokio::io::stdin(),
        tokio::io::stdout(),
    )
    .await
    .map_err(|e| e.to_string())
}
