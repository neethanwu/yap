//! The local HTTP server: the API the CLI, the MCP server, the menu bar and the settings
//! page all talk to. It only listens on 127.0.0.1 and refuses requests from other sites.
//!
//! M1 has speech only; settings, agents and the pages come in M3.

use std::convert::Infallible;
use std::net::SocketAddr;

use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{Stream, StreamExt};
use serde::Deserialize;
use serde_json::json;
use tokio_stream::wrappers::BroadcastStream;
use tokio_util::sync::CancellationToken;
use yap_core::VERSION;
use yap_core::paths::HOST;
use yap_core::speaker::{Kind, Line, Replaces, Said, Speaker, Who};

#[derive(Clone)]
struct App {
    speaker: Speaker,
    port: u16,
    shutdown: CancellationToken,
}

pub fn router(speaker: Speaker, port: u16, shutdown: CancellationToken) -> Router {
    let app = App {
        speaker,
        port,
        shutdown,
    };
    Router::new()
        .route("/api/health", get(health))
        .route("/api/state", get(state))
        .route("/api/say", post(say))
        .route("/api/unsay", post(unsay))
        .route("/api/session", post(session))
        .route("/api/skill", get(skill))
        .route("/api/stop", post(stop))
        .route("/api/warm", post(warm))
        .route("/api/keys-changed", post(keys_changed))
        .route("/api/shutdown", post(shut_down))
        .route("/api/events", get(events))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

/// Serve until `shutdown` is cancelled. Fails if the port is taken.
pub async fn serve(
    speaker: Speaker,
    port: u16,
    shutdown: CancellationToken,
) -> std::io::Result<()> {
    let addr: SocketAddr = format!("{HOST}:{port}")
        .parse()
        .map_err(std::io::Error::other)?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("yap {VERSION} listening on http://{addr}");
    let app = router(speaker, port, shutdown.clone());
    axum::serve(listener, app)
        .with_graceful_shutdown(async move { shutdown.cancelled().await })
        .await
}

/// Only our own origin may drive the server: this blocks DNS rebinding and other sites
/// posting to localhost.
async fn guard(State(app): State<App>, req: Request, next: Next) -> Response {
    match check(req.method(), req.headers(), app.port) {
        Ok(()) => next.run(req).await,
        Err(why) => (StatusCode::FORBIDDEN, Json(json!({ "error": why }))).into_response(),
    }
}

fn check(method: &Method, headers: &HeaderMap, port: u16) -> Result<(), &'static str> {
    let ours = [format!("{HOST}:{port}"), format!("localhost:{port}")];
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if !ours.iter().any(|o| o == host) {
        return Err("bad host");
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        let origin = origin.to_str().unwrap_or("");
        if !ours.iter().any(|o| origin == format!("http://{o}")) {
            return Err("bad origin");
        }
    }
    let json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|h| h.to_str().ok())
        .is_some_and(|c| c.starts_with("application/json"));
    if *method == Method::POST && !json {
        return Err("json only");
    }
    Ok(())
}

async fn health() -> Json<serde_json::Value> {
    Json(json!({ "ok": true, "version": VERSION, "pid": std::process::id() }))
}

async fn state(State(app): State<App>) -> Json<yap_core::speaker::State> {
    Json(app.speaker.state())
}

/// Who is calling. Never carries anything the agent said.
#[derive(Deserialize)]
struct Caller {
    agent: Option<String>,
    /// One agent session, e.g. one `yap mcp` process. Lines from a session keep their
    /// order, and replacing or taking back lines only reaches that session's own.
    session: Option<String>,
    /// The folder the agent works in.
    project: Option<String>,
}

impl Caller {
    fn who(&self) -> Who {
        let agent = self
            .agent
            .as_deref()
            .filter(|a| !a.trim().is_empty())
            .unwrap_or("yap");
        match self.session.as_deref().filter(|s| !s.is_empty()) {
            Some(id) => Who::session(id, agent, self.project.as_deref()),
            None => Who::named(agent),
        }
    }
}

/// A line id, or "all".
#[derive(Deserialize)]
#[serde(untagged)]
enum ReplacesArg {
    Line(u64),
    Word(String),
}

#[derive(Deserialize)]
struct SayBody {
    text: String,
    style: Option<String>,
    #[serde(flatten)]
    caller: Caller,
    #[serde(default)]
    kind: Kind,
    replaces: Option<ReplacesArg>,
    /// Older callers: the same as `replaces: "all"`.
    #[serde(default)]
    interrupt: bool,
    #[serde(default)]
    wait: bool,
}

async fn say(State(app): State<App>, Json(b): Json<SayBody>) -> Response {
    if b.text.trim().is_empty() {
        return error(StatusCode::BAD_REQUEST, "text is required");
    }
    let replaces = match b.replaces {
        Some(ReplacesArg::Line(id)) => Some(Replaces::Line(id)),
        Some(ReplacesArg::Word(w)) if w == "all" => Some(Replaces::All),
        Some(ReplacesArg::Word(_)) => {
            return error(StatusCode::BAD_REQUEST, "replaces is a line id or \"all\"");
        }
        None => b.interrupt.then_some(Replaces::All),
    };
    let who = b.caller.who();
    let line = Line {
        text: &b.text,
        style: b.style.as_deref(),
        kind: b.kind,
        replaces,
    };
    let said = match app.speaker.say(line, &who) {
        Ok(s) => s,
        // Something the user can fix in settings.
        Err(e @ (yap_core::Error::MissingKey(_) | yap_core::Error::MissingVoice(_))) => {
            return error(StatusCode::CONFLICT, &e.to_string());
        }
        Err(e) => return error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    };
    match said {
        Said::Queued { id, .. } if b.wait => match app.speaker.wait(id).await {
            Some(f) => Json(json!({ "status": "finished", "finished": f })).into_response(),
            None => error(StatusCode::SERVICE_UNAVAILABLE, "yap is shutting down"),
        },
        said => Json(said).into_response(),
    }
}

#[derive(Deserialize)]
struct UnsayBody {
    #[serde(flatten)]
    caller: Caller,
    /// One line; all of the session's lines when left out.
    id: Option<u64>,
}

/// A session takes back its own lines.
async fn unsay(State(app): State<App>, Json(b): Json<UnsayBody>) -> Response {
    Json(app.speaker.unsay(&b.caller.who(), b.id)).into_response()
}

/// What one session can see of the voice. Hands over its reports.
async fn session(State(app): State<App>, Json(c): Json<Caller>) -> Response {
    Json(app.speaker.outlook(&c.who())).into_response()
}

/// The skill text for the settings in force now.
async fn skill(State(app): State<App>) -> Response {
    match app.speaker.settings() {
        Ok(s) => Json(json!({ "skill": yap_core::skill::skill(&s) })).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// An agent session started or the service changed: get a connection ready.
async fn warm(State(app): State<App>) -> Json<serde_json::Value> {
    app.speaker.warm();
    Json(json!({ "ok": true }))
}

/// `yap key` changed a key in another process: read them again.
async fn keys_changed(State(app): State<App>) -> Json<serde_json::Value> {
    app.speaker.keys_changed();
    Json(json!({ "ok": true }))
}

async fn stop(State(app): State<App>) -> Json<serde_json::Value> {
    app.speaker.stop();
    Json(json!({ "ok": true }))
}

async fn shut_down(State(app): State<App>) -> Json<serde_json::Value> {
    app.speaker.stop();
    app.shutdown.cancel();
    Json(json!({ "ok": true }))
}

async fn events(State(app): State<App>) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let hello = SseEvent::default()
        .event("state")
        .json_data(app.speaker.state())
        .unwrap_or_default();
    let stream = BroadcastStream::new(app.speaker.subscribe()).filter_map(|e| async move {
        let e = e.ok()?;
        SseEvent::default()
            .event("speaker")
            .json_data(e)
            .ok()
            .map(Ok)
    });
    Sse::new(futures_util::stream::once(async { Ok(hello) }).chain(stream))
        .keep_alive(KeepAlive::default())
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http_body_util::BodyExt;
    use std::sync::Arc;
    use tower::ServiceExt;
    use yap_core::audio::Discard;
    use yap_core::keys::FileKeys;
    use yap_core::providers::Services;
    use yap_core::speaker::Deps;

    const PORT: u16 = 7999;

    fn app(dir: &tempfile::TempDir) -> Router {
        let speaker = Speaker::new(Deps {
            settings_path: dir.path().join("settings.toml"),
            keys: Arc::new(FileKeys::new(dir.path().join("keys.toml"))),
            services: Arc::new(Services::default()),
            out: Arc::new(Discard),
        });
        router(speaker, PORT, CancellationToken::new())
    }

    async fn call(app: Router, req: axum::http::Request<Body>) -> (StatusCode, serde_json::Value) {
        let res = app.oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    fn get(path: &str, host: &str) -> axum::http::Request<Body> {
        axum::http::Request::get(path)
            .header("host", host)
            .body(Body::empty())
            .unwrap()
    }

    #[tokio::test]
    async fn health_answers_on_our_host_only() {
        let dir = tempfile::tempdir().unwrap();
        let (s, body) = call(app(&dir), get("/api/health", "127.0.0.1:7999")).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["version"], VERSION);
        let (s, _) = call(app(&dir), get("/api/health", "localhost:7999")).await;
        assert_eq!(s, StatusCode::OK);
        let (s, body) = call(app(&dir), get("/api/health", "evil.example:7999")).await;
        assert_eq!(s, StatusCode::FORBIDDEN);
        assert_eq!(body["error"], "bad host");
    }

    #[tokio::test]
    async fn other_sites_cannot_post() {
        let dir = tempfile::tempdir().unwrap();
        let req = axum::http::Request::post("/api/stop")
            .header("host", "127.0.0.1:7999")
            .header("origin", "https://evil.example")
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        assert_eq!(call(app(&dir), req).await.0, StatusCode::FORBIDDEN);
        // A form post (no JSON) is refused too: browsers can send those cross-site freely.
        let req = axum::http::Request::post("/api/stop")
            .header("host", "127.0.0.1:7999")
            .header("content-type", "text/plain")
            .body(Body::from("{}"))
            .unwrap();
        assert_eq!(call(app(&dir), req).await.0, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn say_reports_a_missing_key_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let req = axum::http::Request::post("/api/say")
            .header("host", "127.0.0.1:7999")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"text":"hi","agent":"Codex","wait":true}"#))
            .unwrap();
        let (s, body) = call(app(&dir), req).await;
        assert_eq!(s, StatusCode::CONFLICT);
        assert_eq!(
            body["error"],
            "No ElevenLabs key yet. Add one in yap settings."
        );
    }

    #[tokio::test]
    async fn empty_text_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let req = axum::http::Request::post("/api/say")
            .header("host", "127.0.0.1:7999")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"text":"  "}"#))
            .unwrap();
        assert_eq!(call(app(&dir), req).await.0, StatusCode::BAD_REQUEST);
    }
}
