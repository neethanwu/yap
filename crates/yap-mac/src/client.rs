//! The shell's side of the local API: the event stream it listens to, and the requests
//! its panels send. Runs on the Tokio runtime; results go to the main thread.

use std::time::Duration;

use futures_util::StreamExt;
use serde_json::Value;

/// What the main thread hears.
#[derive(Debug)]
pub enum Msg {
    /// Everything `/api/state` gives.
    State(Value),
    /// A line queued, speaking, finished; or idle.
    Speaker(Value),
    /// The event stream dropped.
    Lost,
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
    runtime: tokio::runtime::Handle,
}

impl Client {
    pub fn new(base: String, runtime: tokio::runtime::Handle) -> Self {
        Self {
            http: reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("the local client always builds"),
            base,
            runtime,
        }
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    /// Listen for state and speaker events until the process ends, reconnecting when the
    /// stream drops.
    pub fn listen(&self, send: impl Fn(Msg) + Send + Sync + 'static) {
        let this = self.clone();
        self.runtime.spawn(async move {
            loop {
                if let Err(e) = this.stream(&send).await {
                    tracing::debug!("menu bar lost the event stream: {e}");
                }
                send(Msg::Lost);
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }

    async fn stream(&self, send: &(impl Fn(Msg) + Send + Sync)) -> Result<(), reqwest::Error> {
        let res = self
            .http
            .get(format!("{}/api/events", self.base))
            .send()
            .await?
            .error_for_status()?;
        let mut body = res.bytes_stream();
        let mut buf = String::new();
        while let Some(chunk) = body.next().await {
            buf.push_str(&String::from_utf8_lossy(&chunk?));
            while let Some(end) = buf.find("\n\n") {
                let block: String = buf.drain(..end + 2).collect();
                if let Some(msg) = parse(&block) {
                    send(msg);
                }
            }
        }
        Ok(())
    }

    /// Fire and forget: the event stream brings back whatever changed.
    pub fn post(&self, path: &str, body: Value) {
        let req = self.http.post(format!("{}{path}", self.base)).json(&body);
        let path = path.to_string();
        self.runtime.spawn(async move {
            match req.send().await {
                Ok(r) if !r.status().is_success() => {
                    tracing::warn!("menu bar: {path} answered {}", r.status());
                }
                Err(e) => tracing::warn!("menu bar: {path} failed: {e}"),
                Ok(_) => {}
            }
        });
    }
}

/// One server-sent event block.
fn parse(block: &str) -> Option<Msg> {
    let mut event = "message";
    let mut data = String::new();
    for line in block.lines() {
        if let Some(v) = line.strip_prefix("event:") {
            event = v.trim();
        } else if let Some(v) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(v.strip_prefix(' ').unwrap_or(v));
        }
    }
    let value: Value = serde_json::from_str(&data).ok()?;
    match event {
        "state" => Some(Msg::State(value)),
        "speaker" => Some(Msg::Speaker(value)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_event_blocks() {
        let m = parse("event: speaker\ndata: {\"event\":\"idle\"}\n\n");
        assert!(matches!(m, Some(Msg::Speaker(v)) if v["event"] == "idle"));
        assert!(parse(": keep-alive\n\n").is_none());
    }
}
