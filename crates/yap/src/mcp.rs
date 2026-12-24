//! `yap mcp`: the MCP server an agent starts. It talks to the local yap server, starting
//! it when needed.

use serde_json::{Value, json};
use yap_core::paths::Paths;
use yap_core::settings::Settings;
use yap_mcp::{Backend, Refusal, Session};

use crate::daemon::{CliResult, Client};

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
        client.ensure(&self.paths).await?;
        client.ask(path, &body).await.map_err(|answer| Refusal {
            message: answer["error"]
                .as_str()
                .unwrap_or("request failed")
                .to_string(),
            user_must_fix: answer["fix"] == "settings",
        })
    }

    async fn warm(&self) {
        // In the background: the handshake shouldn't wait for yap to start.
        let paths = self.paths.clone();
        tokio::spawn(async move {
            let client = Client::new(&paths);
            if client.ensure(&paths).await.is_ok() {
                let _ = client.post("/api/warm", &json!({})).await;
            }
        });
    }
}

pub async fn run(paths: Paths) -> CliResult {
    yap_mcp::serve(
        Local { paths },
        Session::current(),
        tokio::io::stdin(),
        tokio::io::stdout(),
    )
    .await
    .map_err(|e| e.to_string())
}
