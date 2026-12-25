//! The local HTTP server: the API the CLI, the MCP server, the menu bar and the settings
//! page all talk to. It only listens on 127.0.0.1 and refuses requests from other sites.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures_util::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::broadcast;
use tokio_stream::wrappers::BroadcastStream;
use tokio_util::sync::CancellationToken;
use yap_core::agents;
use yap_core::catalog::{self, Catalog, Shelf};
use yap_core::guide;
use yap_core::keys::{self, KeyStore};
use yap_core::paths::{HOST, Paths};
use yap_core::providers::{Browse, Services, Sort, UseCase, Voice};
use yap_core::settings::{Patch, ProviderId, Settings, VoiceChoice};
use yap_core::speaker::{Kind, Line, Replaces, Said, Speaker, TryVoice, Who};
use yap_core::update;
use yap_core::{Error, VERSION};

mod pages;

/// What the server works with. The key store and services are the speaker's own.
pub struct Context {
    pub speaker: Speaker,
    pub keys: Arc<dyn KeyStore>,
    pub services: Arc<Services>,
    pub paths: Paths,
    /// The menu bar app, when yap runs as one: it shows settings in its own window.
    pub shell: Option<tokio::sync::mpsc::UnboundedSender<Show>>,
    /// Set when this yap is an installed app that keeps itself up to date.
    pub updates: Option<Updates>,
}

/// How an installed yap.app updates itself.
#[derive(Debug, Clone)]
pub struct Updates {
    /// The installed yap.app.
    pub bundle: std::path::PathBuf,
    /// Where `latest.json` lives.
    pub releases: String,
    /// Restart the binary directly rather than through Launch Services (tests).
    pub direct: bool,
}

/// A window the menu bar app should bring up.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "page", rename_all = "snake_case", deny_unknown_fields)]
pub enum Show {
    /// Settings, optionally at a place in the page: `key` or `voices`.
    Settings {
        #[serde(default)]
        at: Option<String>,
    },
    /// The first-run checklist under the menu bar icon.
    Welcome,
}

/// The last word from a service on a saved key.
#[derive(Debug, Clone, Serialize)]
struct KeyCheck {
    works: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    problem: Option<String>,
}

struct Inner {
    ctx: Context,
    catalog: Catalog,
    checks: Mutex<HashMap<ProviderId, KeyCheck>>,
    /// Settings are read, changed and written one request at a time.
    writing: tokio::sync::Mutex<()>,
    /// Something in the state changed: settings, keys, agents.
    changed: broadcast::Sender<()>,
    shutdown: CancellationToken,
    /// Lowers other apps' sound while yap speaks, when the user wants that.
    ducker: yap_core::duck::Ducker,
    update: Mutex<update::Status>,
    /// Someone pressed "Check for updates".
    check_now: tokio::sync::Notify,
}

#[derive(Clone)]
struct App(Arc<Inner>);

impl std::ops::Deref for App {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

pub fn router(ctx: Context, shutdown: CancellationToken) -> Router {
    let catalog = Catalog::new(ctx.services.clone(), ctx.paths.cache());
    let port = ctx.paths.port;
    let ducker = yap_core::duck::Ducker::new();
    lower_others_while_speaking(&ctx, ducker.clone(), shutdown.clone());
    let app = App(Arc::new(Inner {
        ctx,
        catalog,
        checks: Mutex::default(),
        writing: tokio::sync::Mutex::new(()),
        changed: broadcast::channel(16).0,
        shutdown,
        ducker,
        update: Mutex::default(),
        check_now: tokio::sync::Notify::new(),
    }));
    keep_up_to_date(app.clone());
    Router::new()
        .route("/api/health", get(health))
        .route("/api/state", get(state))
        .route("/api/settings", post(change_settings))
        .route("/api/keys/{provider}", put(save_key).delete(remove_key))
        .route("/api/keys/{provider}/check", post(check_key))
        .route("/api/models", get(models))
        .route("/api/voices", get(voices))
        .route("/api/voices/use", post(use_voice))
        .route("/api/voices/name", post(name_voice))
        .route("/api/preview", post(preview))
        .route("/api/agents", get(list_agents))
        .route("/api/agents/{id}", post(switch_agent))
        .route("/api/say", post(say))
        .route("/api/unsay", post(unsay))
        .route("/api/session", post(session))
        .route("/api/skill", get(skill))
        .route("/api/stop", post(stop))
        .route("/api/warm", post(warm))
        .route("/api/keys-changed", post(keys_changed))
        .route("/api/shutdown", post(shut_down))
        .route("/api/update", post(check_for_update))
        .route("/api/show", post(show))
        .route("/api/events", get(events))
        .route("/SKILL.md", get(skill_file))
        .merge(pages::routes())
        .layer(middleware::from_fn_with_state(port, guard))
        .with_state(app)
}

/// Serve until `shutdown` is cancelled. Fails if the port is taken.
pub async fn serve(ctx: Context, shutdown: CancellationToken) -> std::io::Result<()> {
    let addr: SocketAddr = format!("{HOST}:{}", ctx.paths.port)
        .parse()
        .map_err(std::io::Error::other)?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!("yap {VERSION} listening on http://{addr}");
    refresh_skill_files(&ctx);
    let app = router(ctx, shutdown.clone());
    let stopping = shutdown.clone();
    let server = axum::serve(listener, app)
        .with_graceful_shutdown(async move { stopping.cancelled().await });
    // Event streams end on shutdown, but a client that never reads could hold the
    // graceful shutdown open forever: give everything a second, then stop anyway.
    tokio::select! {
        r = server => r,
        () = async {
            shutdown.cancelled().await;
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        } => Ok(()),
    }
}

/// Rewrite the skill files of connected agents if this version words the skill
/// differently, so an update reaches agents that read SKILL.md and not only MCP.
fn refresh_skill_files(ctx: &Context) {
    let paths = ctx.paths.clone();
    tokio::task::spawn_blocking(move || {
        // A broken settings file is the settings page's to report; leave the files be.
        let Ok(settings) = Settings::load(&paths.settings()) else {
            return;
        };
        let skill = yap_core::skill::skill(&settings);
        let env = agents::Env::detect(&paths);
        if let Err(e) = agents::refresh_skills(&env, &skill) {
            tracing::warn!("couldn't refresh the skill files: {e}");
        }
        // Once: agents connected before 0.3.2 don't have their line yet. If the user deletes
        // one later, it stays deleted.
        if !paths.lines_added().exists() {
            match agents::add_missing_lines(&env, &skill) {
                Ok(()) => {
                    let _ = std::fs::write(paths.lines_added(), "");
                }
                Err(e) => tracing::warn!("couldn't tell the agents when to speak: {e}"),
            }
        }
    });
}

/// With "Lower other sounds while speaking" on, other apps fade down when a line starts
/// and back up once nothing is left to say.
fn lower_others_while_speaking(
    ctx: &Context,
    ducker: yap_core::duck::Ducker,
    shutdown: CancellationToken,
) {
    let mut events = ctx.speaker.subscribe();
    let settings = ctx.paths.settings();
    tokio::spawn(async move {
        let mut down = false;
        loop {
            let event = tokio::select! {
                e = events.recv() => e,
                () = shutdown.cancelled() => break,
            };
            match event {
                Ok(yap_core::speaker::Event::Speaking { .. }) if !down => {
                    if Settings::load(&settings).is_ok_and(|s| s.lower_others) {
                        ducker.down();
                        down = true;
                    }
                }
                Ok(yap_core::speaker::Event::Idle) if down => {
                    ducker.up();
                    down = false;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                _ => {}
            }
        }
        if down {
            ducker.up();
        }
    });
}

/// Only our own origin may drive the server: this blocks DNS rebinding and other sites
/// posting to localhost.
async fn guard(State(port): State<u16>, req: Request, next: Next) -> Response {
    match check(req.method(), req.headers(), port) {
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

async fn health(State(app): State<App>) -> Json<Value> {
    Json(json!({
        "ok": true,
        "version": VERSION,
        "pid": std::process::id(),
        "app": app.ctx.shell.is_some(),
    }))
}

// ---- State ----------------------------------------------------------------------------

impl Inner {
    fn settings(&self) -> Result<Settings, Error> {
        Settings::load(&self.ctx.paths.settings())
    }

    fn agent_env(&self) -> agents::Env {
        agents::Env::detect(&self.ctx.paths)
    }

    fn key(&self, p: ProviderId) -> Result<Option<String>, Error> {
        self.ctx.keys.get(p)
    }

    fn notify(&self) {
        let _ = self.changed.send(());
    }

    /// Everything the settings page and the menu bar show. Never carries a key, only
    /// its masked form, and nothing an agent said.
    fn state(&self) -> Value {
        let speaker = self.ctx.speaker.state();
        let (settings, settings_error) = match self.settings() {
            Ok(s) => (s, None),
            Err(e) => (Settings::default(), Some(e.to_string())),
        };
        let checks = self
            .checks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut services = serde_json::Map::new();
        for p in ProviderId::ALL {
            let choice = settings.choice(p);
            let key = match self.key(p) {
                Ok(Some(k)) => json!({
                    "saved": true,
                    "masked": keys::masked(&k),
                    "check": checks.get(&p),
                }),
                Ok(None) => json!({ "saved": false }),
                Err(e) => json!({ "saved": false, "problem": e.to_string() }),
            };
            services.insert(
                p.id().into(),
                json!({
                    "name": p.name(),
                    "model": choice.model,
                    "model_name": catalog::model_name(p, &choice.model),
                    "voice": choice.voice,
                    "voice_name": choice.voice_name,
                    "key": key,
                }),
            );
        }
        json!({
            "version": VERSION,
            "sound": settings.sound,
            "speaking": speaker.speaking,
            "project": speaker.project,
            "waiting": speaker.waiting,
            "provider": settings.provider,
            "speed": settings.speed,
            "how_often": settings.how_often,
            "welcomed": settings.welcomed,
            "all_set_shown": settings.all_set_shown,
            "login_item_added": settings.login_item_added,
            "lower_others": settings.lower_others,
            // What an update changed, until the user has been told.
            "note": yap_core::notes::unseen(&settings),
            "services": services,
            "agents": agents::list(&self.agent_env()),
            "settings_error": settings_error,
            "update": self.update.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        })
    }

    /// Change settings, and tell whoever depends on them.
    async fn change(&self, patch: Patch) -> Result<(), Error> {
        let _one_at_a_time = self.writing.lock().await;
        let mut settings = self.settings()?;
        let changed = settings.apply(patch)?;
        settings.save(&self.ctx.paths.settings())?;
        if changed.skill {
            // The markup agents are told about depends on the model.
            let env = self.agent_env();
            let skill = yap_core::skill::skill(&settings);
            tokio::task::spawn_blocking(move || agents::refresh_skills(&env, &skill))
                .await
                .map_err(|e| Error::Agent(e.to_string()))??;
        }
        if changed.provider {
            self.ctx.speaker.warm();
        }
        self.notify();
        Ok(())
    }
}

async fn state(State(app): State<App>) -> Json<Value> {
    Json(app.state())
}

async fn change_settings(State(app): State<App>, Json(patch): Json<Patch>) -> Response {
    let lower_others = patch.lower_others == Some(true);
    match app.change(patch).await {
        Ok(()) => {
            if lower_others && app.ctx.speaker.state().speaking.is_none() {
                // A taste right away: whatever is playing dips and comes back, and macOS
                // asks for permission now rather than in the middle of a line.
                app.ducker.down();
                let app = app.clone();
                tokio::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
                    // If a line started meanwhile, it brings the sound back when done.
                    if app.ctx.speaker.state().speaking.is_none() {
                        app.ducker.up();
                    }
                });
            }
            Json(app.state()).into_response()
        }
        Err(e) => fail(e),
    }
}

// ---- Keys -----------------------------------------------------------------------------

fn provider(id: &str) -> Result<ProviderId, Response> {
    ProviderId::parse(id).ok_or_else(|| {
        error(
            StatusCode::NOT_FOUND,
            &format!("yap doesn't know a service called \"{id}\""),
        )
    })
}

#[derive(Deserialize)]
struct KeyBody {
    key: String,
}

/// Check a key with the service, and keep it only if it works.
async fn save_key(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(b): Json<KeyBody>,
) -> Response {
    let p = match provider(&id) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let key = b.key.trim();
    if key.is_empty() {
        return error(StatusCode::BAD_REQUEST, "the key is empty");
    }
    if let Err(e) = app.ctx.services.check_key(p, key).await {
        return fail(e);
    }
    if let Err(e) = app.ctx.keys.set(p, key) {
        return fail(e);
    }
    app.checks.lock().unwrap_or_else(|e| e.into_inner()).insert(
        p,
        KeyCheck {
            works: true,
            problem: None,
        },
    );
    app.ctx.speaker.warm();
    app.notify();
    Json(json!({ "ok": true, "masked": keys::masked(key) })).into_response()
}

async fn remove_key(State(app): State<App>, Path(id): Path<String>) -> Response {
    let p = match provider(&id) {
        Ok(p) => p,
        Err(r) => return r,
    };
    if let Err(e) = app.ctx.keys.remove(p) {
        return fail(e);
    }
    app.checks
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&p);
    app.notify();
    Json(json!({ "ok": true })).into_response()
}

/// Ask the service whether the saved key still works.
async fn check_key(State(app): State<App>, Path(id): Path<String>) -> Response {
    let p = match provider(&id) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let key = match app.key(p) {
        Ok(Some(k)) => k,
        Ok(None) => return fail(Error::MissingKey(p)),
        Err(e) => return fail(e),
    };
    let check = match app.ctx.services.check_key(p, &key).await {
        Ok(()) => KeyCheck {
            works: true,
            problem: None,
        },
        // Only a refusal says the key is bad; being offline says nothing about it.
        Err(e @ Error::Service { .. }) => KeyCheck {
            works: false,
            problem: Some(e.to_string()),
        },
        Err(e) => return fail(e),
    };
    app.checks
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(p, check.clone());
    app.notify();
    Json(check).into_response()
}

// ---- Lists ----------------------------------------------------------------------------

#[derive(Deserialize)]
struct ListQuery {
    provider: Option<String>,
    shelf: Option<Shelf>,
    q: Option<String>,
    #[serde(default)]
    fresh: bool,
    // Browsing a library: written out, since a flattened struct can't read numbers
    // from a query string.
    #[serde(default)]
    sort: Sort,
    gender: Option<String>,
    age: Option<String>,
    language: Option<String>,
    use_case: Option<UseCase>,
    #[serde(default)]
    page: u32,
    /// The voices of this model rather than the one in use (OpenRouter's voices come
    /// with the model).
    model: Option<String>,
}

impl ListQuery {
    fn provider(&self, settings: &Settings) -> Result<ProviderId, Response> {
        match &self.provider {
            Some(id) => provider(id),
            None => Ok(settings.provider),
        }
    }
}

async fn models(State(app): State<App>, Query(q): Query<ListQuery>) -> Response {
    let settings = match app.settings() {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let p = match q.provider(&settings) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let key = app.key(p).ok().flatten();
    Json(app.catalog.models(p, key.as_deref(), q.fresh).await).into_response()
}

async fn voices(State(app): State<App>, Query(q): Query<ListQuery>) -> Response {
    let settings = match app.settings() {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let p = match q.provider(&settings) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let key = app.key(p).ok().flatten();
    let mut choice = settings.choice(p).clone();
    if let Some(m) = q.model.as_deref().filter(|m| !m.is_empty()) {
        choice.model = m.into();
    }
    let listed = app
        .catalog
        .voices(
            p,
            key.as_deref(),
            &choice,
            q.shelf.unwrap_or(Shelf::Mine),
            &Browse {
                search: q.q.clone().filter(|s| !s.trim().is_empty()),
                sort: q.sort,
                gender: q.gender.clone().filter(|s| !s.is_empty()),
                age: q.age.clone().filter(|s| !s.is_empty()),
                language: q.language.clone().filter(|s| !s.is_empty()),
                use_case: q.use_case,
                page: q.page,
            },
            q.fresh,
        )
        .await;
    match listed {
        Ok(l) => Json(l).into_response(),
        Err(e) => fail(e),
    }
}

#[derive(Deserialize)]
struct NameVoice {
    provider: String,
}

/// A voice chosen without its name (from the command line, or before yap kept names):
/// ask the service once and keep it.
async fn name_voice(State(app): State<App>, Json(b): Json<NameVoice>) -> Response {
    let p = match provider(&b.provider) {
        Ok(p) => p,
        Err(r) => return r,
    };
    let settings = match app.settings() {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let choice = settings.choice(p);
    if choice.voice.is_empty() || !choice.voice_name.is_empty() {
        return Json(app.state()).into_response();
    }
    let voice = choice.voice.clone();
    let key = app.key(p).ok().flatten();
    let name = match app.ctx.services.voice_name(p, key.as_deref(), &voice).await {
        Ok(n) if !n.is_empty() => n,
        Ok(_) => return Json(app.state()).into_response(),
        Err(e) => return fail(e),
    };
    // Only if the voice is still the one asked about.
    if app.settings().is_ok_and(|s| s.choice(p).voice == voice) {
        let patch = Patch {
            service: Some(p),
            voice_name: Some(name),
            ..Patch::default()
        };
        if let Err(e) = app.change(patch).await {
            return fail(e);
        }
    }
    Json(app.state()).into_response()
}

#[derive(Deserialize)]
struct UseVoice {
    provider: Option<String>,
    voice: Voice,
    /// Also switch to this model.
    model: Option<String>,
    speed: Option<f32>,
}

/// Choose a voice, and the service it belongs to. A library voice is added to the
/// user's voices first.
async fn use_voice(State(app): State<App>, Json(b): Json<UseVoice>) -> Response {
    let settings = match app.settings() {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let p = match &b.provider {
        Some(id) => match provider(id) {
            Ok(p) => p,
            Err(r) => return r,
        },
        None => settings.provider,
    };
    let id = match b.voice.owner {
        Some(_) => {
            let key = match app.key(p) {
                Ok(Some(k)) => k,
                Ok(None) => return fail(Error::MissingKey(p)),
                Err(e) => return fail(e),
            };
            match app.ctx.services.adopt(p, &key, &b.voice).await {
                Ok(id) => id,
                Err(e) => return fail(e),
            }
        }
        None => b.voice.id.clone(),
    };
    let patch = Patch {
        provider: Some(p),
        service: Some(p),
        voice: Some(id),
        voice_name: Some(b.voice.name.clone()),
        model: b.model,
        speed: b.speed,
        ..Patch::default()
    };
    match app.change(patch).await {
        Ok(()) => Json(app.state()).into_response(),
        Err(e) => fail(e),
    }
}

#[derive(Deserialize)]
struct PreviewBody {
    provider: Option<String>,
    model: Option<String>,
    voice: Option<String>,
    /// For the default line, "Hi, I'm <name>…".
    name: Option<String>,
    text: Option<String>,
    speed: Option<f32>,
}

/// Say a line in a voice, to hear it before choosing it. A new preview cuts off the last.
async fn preview(State(app): State<App>, Json(b): Json<PreviewBody>) -> Response {
    let settings = match app.settings() {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let p = match &b.provider {
        Some(id) => match provider(id) {
            Ok(p) => p,
            Err(r) => return r,
        },
        None => settings.provider,
    };
    let current = settings.choice(p);
    fn given(v: &Option<String>) -> Option<&str> {
        v.as_deref().map(str::trim).filter(|v| !v.is_empty())
    }
    let choice = VoiceChoice::new(
        given(&b.model).unwrap_or(&current.model),
        given(&b.voice).unwrap_or(&current.voice),
    );
    let text = match (&b.text, &b.name) {
        (Some(t), _) if !t.trim().is_empty() => t.trim().to_string(),
        (_, Some(n)) => {
            format!("Hi, I'm {n}. This is how I'll sound when your agents talk to you.")
        }
        _ => "This is how I'll sound when your agents talk to you.".to_string(),
    };
    let line = Line {
        text: &text,
        kind: Kind::Question,
        replaces: Some(Replaces::All),
        try_voice: Some(TryVoice {
            provider: p,
            choice,
            speed: b.speed,
        }),
        ..Line::default()
    };
    match app
        .ctx
        .speaker
        .say(line, &Who::session("settings", "yap", None))
    {
        Ok(said) => Json(said).into_response(),
        Err(e) => fail(e),
    }
}

// ---- Agents ---------------------------------------------------------------------------

async fn list_agents(State(app): State<App>) -> Json<Value> {
    Json(json!(agents::list(&app.agent_env())))
}

#[derive(Deserialize)]
struct Switch {
    on: bool,
}

/// Connect or disconnect one agent.
async fn switch_agent(
    State(app): State<App>,
    Path(id): Path<String>,
    Json(b): Json<Switch>,
) -> Response {
    let settings = match app.settings() {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    let env = app.agent_env();
    let skill = yap_core::skill::skill(&settings);
    let done = tokio::task::spawn_blocking(move || {
        if b.on {
            agents::connect(&env, &id, &skill)
        } else {
            agents::disconnect(&env, &id)
        }
    })
    .await
    .map_err(|e| Error::Agent(e.to_string()))
    .and_then(|r| r);
    app.notify();
    match done {
        Ok(message) => Json(json!({ "ok": true, "message": message })).into_response(),
        Err(e) => fail(e),
    }
}

// ---- Speech ---------------------------------------------------------------------------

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
    /// What the session has been told (`guide::Known`). Left as it came, so one we can't
    /// read never costs the user a line.
    known: Option<serde_json::Value>,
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
        try_voice: None,
    };
    let said = match app.ctx.speaker.say(line, &who) {
        Ok(s) => s,
        Err(e) => return fail(e),
    };
    match said {
        Said::Queued { id, .. } if b.wait => match app.ctx.speaker.wait(id).await {
            Some(f) => Json(json!({ "status": "finished", "finished": f })).into_response(),
            None => error(StatusCode::SERVICE_UNAVAILABLE, "yap is shutting down"),
        },
        said => {
            let mut answer = json!(said);
            if let Some(news) = app.news(&said, b.known) {
                answer["news"] = json!(news);
            }
            Json(answer).into_response()
        }
    }
}

impl Inner {
    /// What changed since a session was told what it knows. Not while sound is off: the
    /// agent isn't talking, and would forget it.
    fn news(&self, said: &Said, known: Option<serde_json::Value>) -> Option<guide::News> {
        if !matches!(said, Said::Queued { .. }) {
            return None;
        }
        let known = serde_json::from_value(known?).ok()?;
        guide::news(&self.settings().ok()?, &known)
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
    Json(app.ctx.speaker.unsay(&b.caller.who(), b.id)).into_response()
}

/// What one session can see of the voice. Hands over its reports.
async fn session(State(app): State<App>, Json(c): Json<Caller>) -> Response {
    Json(app.ctx.speaker.outlook(&c.who())).into_response()
}

/// The skill text for the settings in force now.
async fn skill(State(app): State<App>) -> Response {
    match app.settings() {
        Ok(s) => Json(json!({ "skill": yap_core::skill::skill(&s) })).into_response(),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// The skill as a page of its own, for "Open SKILL.md".
async fn skill_file(State(app): State<App>) -> Response {
    match app.settings() {
        Ok(s) => pages::skill_file(yap_core::skill::skill(&s)),
        Err(e) => error(StatusCode::INTERNAL_SERVER_ERROR, &e.to_string()),
    }
}

/// An agent session started or the service changed: get a connection ready.
async fn warm(State(app): State<App>) -> Json<serde_json::Value> {
    app.ctx.speaker.warm();
    Json(json!({ "ok": true }))
}

/// `yap key` changed a key in another process: read them again.
async fn keys_changed(State(app): State<App>) -> Json<serde_json::Value> {
    app.ctx.speaker.keys_changed();
    Json(json!({ "ok": true }))
}

async fn stop(State(app): State<App>) -> Json<serde_json::Value> {
    app.ctx.speaker.stop();
    Json(json!({ "ok": true }))
}

/// Ask the menu bar app to show a window. 404 when yap runs without one (`yap serve`),
/// so the caller can open the browser instead.
async fn show(State(app): State<App>, Json(what): Json<Show>) -> Response {
    match &app.ctx.shell {
        Some(shell) if shell.send(what).is_ok() => Json(json!({ "ok": true })).into_response(),
        _ => error(StatusCode::NOT_FOUND, "yap isn't running as a menu bar app"),
    }
}

// ---- Updates ----------------------------------------------------------------------------

impl Inner {
    fn set_update(&self, status: update::Status) {
        *self.update.lock().unwrap_or_else(|e| e.into_inner()) = status;
        self.notify();
    }

    fn quiet(&self) -> bool {
        let s = self.ctx.speaker.state();
        s.speaking.is_none() && s.waiting == 0
    }
}

/// Look for a new version at launch, every six hours, and when asked. An
/// installed app downloads it, checks it, and installs it once nothing is being said.
/// Any other yap (a development build) only says whether there is one.
fn keep_up_to_date(app: App) {
    tokio::spawn(async move {
        let client = reqwest::Client::new();
        let macos = update::macos_version();
        let releases = app
            .ctx
            .updates
            .as_ref()
            .map_or_else(|| update::RELEASES.to_string(), |u| u.releases.clone());
        let mut asked = false;
        loop {
            if app.ctx.updates.is_some() || asked {
                if asked {
                    app.set_update(update::Status::Checking);
                }
                match update::check(&client, &releases, VERSION, &macos).await {
                    Ok(None) => app.set_update(update::Status::UpToDate {
                        checked_at: now_secs(),
                    }),
                    Ok(Some(release)) => match &app.ctx.updates {
                        Some(updates) => {
                            if install_update(&app, &client, updates, &release).await {
                                return;
                            }
                        }
                        None => app.set_update(update::Status::Available {
                            version: release.version,
                        }),
                    },
                    Err(e) => {
                        tracing::info!("update check: {e}");
                        // Quietly try again later; say so only when someone asked.
                        app.set_update(if asked {
                            update::Status::Failed {
                                reason: e.to_string(),
                            }
                        } else {
                            update::Status::Idle
                        });
                    }
                }
            }
            // A look that couldn't reach the site (offline at login, say) is tried
            // again sooner than the regular six hours.
            let missed = matches!(
                *app.update.lock().unwrap_or_else(|e| e.into_inner()),
                update::Status::Idle | update::Status::Failed { .. }
            );
            let wait = if app.ctx.updates.is_some() && missed {
                std::time::Duration::from_secs(30 * 60)
            } else {
                update::EVERY
            };
            tokio::select! {
                () = app.check_now.notified() => asked = true,
                () = tokio::time::sleep(wait) => asked = false,
                () = app.shutdown.cancelled() => return,
            }
        }
    });
}

/// Download, check, wait for quiet, hand over and quit. False when it didn't happen.
async fn install_update(
    app: &App,
    client: &reqwest::Client,
    updates: &Updates,
    release: &update::Release,
) -> bool {
    let version = release.version.clone();
    app.set_update(update::Status::Downloading {
        version: version.clone(),
    });
    let staged = match update::download(client, release, &updates.bundle).await {
        Ok(staged) => staged,
        Err(e) => {
            tracing::warn!("update to {version}: {e}");
            app.set_update(update::Status::Failed {
                reason: e.to_string(),
            });
            return false;
        }
    };
    app.set_update(update::Status::Ready {
        version: version.clone(),
    });
    // Never cut a line off: wait until nothing has been said for a moment.
    loop {
        if app.quiet() {
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            if app.quiet() {
                break;
            }
        }
        tokio::select! {
            () = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
            () = app.shutdown.cancelled() => return true,
        }
    }
    app.set_update(update::Status::Installing {
        version: version.clone(),
    });
    match update::install(
        &updates.bundle,
        &staged,
        &version,
        app.ctx.paths.port,
        updates.direct,
    ) {
        Ok(()) => {
            tracing::info!("updating to {version}");
            app.shutdown.cancel();
            true
        }
        Err(e) => {
            tracing::warn!("update to {version}: {e}");
            app.set_update(update::Status::Failed {
                reason: e.to_string(),
            });
            false
        }
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

async fn check_for_update(State(app): State<App>) -> Json<serde_json::Value> {
    app.check_now.notify_one();
    Json(json!({ "ok": true }))
}

async fn shut_down(State(app): State<App>) -> Json<serde_json::Value> {
    app.ctx.speaker.stop();
    app.shutdown.cancel();
    Json(json!({ "ok": true }))
}

/// Live updates: `state` (everything, as `/api/state` gives it) first and whenever
/// settings, keys or agents change; `speaker` for each line queued, spoken and finished.
/// Neither carries anything an agent said.
async fn events(State(app): State<App>) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let state_event = |app: &App| {
        SseEvent::default()
            .event("state")
            .json_data(app.state())
            .unwrap_or_default()
    };
    let hello = state_event(&app);
    let speaker = BroadcastStream::new(app.ctx.speaker.subscribe()).filter_map(|e| async move {
        let e = e.ok()?;
        SseEvent::default()
            .event("speaker")
            .json_data(e)
            .ok()
            .map(Ok)
    });
    let changes = {
        let app = app.clone();
        BroadcastStream::new(app.changed.subscribe())
            .map(move |_| Ok::<_, Infallible>(state_event(&app)))
    };
    let live = futures_util::stream::select(speaker, changes);
    let stopping = app.shutdown.clone();
    let stream = futures_util::stream::once(async { Ok(hello) })
        .chain(live)
        .take_until(async move { stopping.cancelled().await });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

/// An error as an answer with the right status, and words a person can act on.
fn fail(e: Error) -> Response {
    let status = match &e {
        // Something the user can fix in settings.
        Error::MissingKey(_) | Error::MissingVoice(_) => StatusCode::CONFLICT,
        Error::Invalid(_) => StatusCode::BAD_REQUEST,
        Error::Service {
            status: 401 | 403, ..
        } => StatusCode::UNPROCESSABLE_ENTITY,
        Error::Service { .. } | Error::Network { .. } => StatusCode::BAD_GATEWAY,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    // Only the user can fix these, in settings: agents are told to stop trying.
    let in_settings = matches!(
        e,
        Error::MissingKey(_)
            | Error::MissingVoice(_)
            | Error::Service {
                status: 401 | 403,
                ..
            }
    );
    let mut body = json!({ "error": e.to_string() });
    if in_settings {
        body["fix"] = json!("settings");
    }
    (status, Json(body)).into_response()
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
    use yap_core::providers::Endpoints;
    use yap_core::providers::Services;
    use yap_core::speaker::Deps;

    const PORT: u16 = 7999;

    fn app(dir: &tempfile::TempDir) -> Router {
        app_with(dir, Services::default())
    }

    fn app_with(dir: &tempfile::TempDir, services: Services) -> Router {
        let paths = Paths {
            home: dir.path().to_path_buf(),
            agent_home: dir.path().join("home"),
            port: PORT,
        };
        let keys: Arc<dyn KeyStore> = Arc::new(FileKeys::new(dir.path().join("keys.toml")));
        let services = Arc::new(services);
        let speaker = Speaker::new(Deps {
            settings_path: paths.settings(),
            keys: keys.clone(),
            services: services.clone(),
            out: Arc::new(Discard),
        });
        let ctx = Context {
            speaker,
            keys,
            services,
            paths,
            shell: None,
            updates: None,
        };
        router(ctx, CancellationToken::new())
    }

    fn send(method: &str, path: &str, body: &str) -> axum::http::Request<Body> {
        axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header("host", "127.0.0.1:7999")
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    #[tokio::test]
    async fn pages_are_built_in_and_locked_down() {
        let dir = tempfile::tempdir().unwrap();
        let res = app(&dir).oneshot(send("GET", "/", "")).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let csp = res.headers()[header::CONTENT_SECURITY_POLICY]
            .to_str()
            .unwrap();
        assert!(csp.contains("default-src 'self'"));
        let html = res.into_body().collect().await.unwrap().to_bytes();
        let html = String::from_utf8_lossy(&html);
        assert!(
            html.contains(&format!("v{VERSION}")),
            "the header shows the version"
        );
        assert!(!html.contains("<!--header-->"));

        for path in [
            "/guide",
            "/welcome",
            "/assets/welcome.js",
            "/menu",
            "/assets/menu.js",
            "/note",
            "/assets/note.css",
            "/assets/note.js",
            "/assets/app.css",
            "/assets/settings.js",
            "/assets/guide.js",
            "/assets/fluid.js",
            "/assets/mark.svg",
            "/assets/fonts/Geist-Variable.woff2",
            "/assets/fonts/GeistMono-Variable.woff2",
            "/assets/fonts/Allo-Variable.woff2",
            "/SKILL.md",
        ] {
            let res = app(&dir).oneshot(send("GET", path, "")).await.unwrap();
            assert_eq!(res.status(), StatusCode::OK, "{path}");
        }

        // Another site can't load them through a rebinding name either.
        let req = axum::http::Request::builder()
            .uri("/")
            .header("host", "evil.example:7999")
            .body(Body::empty())
            .unwrap();
        let res = app(&dir).oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn state_shows_a_key_only_masked() {
        let dir = tempfile::tempdir().unwrap();
        FileKeys::new(dir.path().join("keys.toml"))
            .set(ProviderId::Elevenlabs, "sk_secretsecretsecret4f2a")
            .unwrap();
        let (s, body) = call(app(&dir), get("/api/state", "127.0.0.1:7999")).await;
        assert_eq!(s, StatusCode::OK);
        let el = &body["services"]["elevenlabs"];
        assert_eq!(el["key"]["masked"], "sk_••••••••••••4f2a");
        assert_eq!(el["model_name"], "v4 Turbo");
        assert_eq!(body["services"]["fish"]["key"]["saved"], false);
        assert!(!body.to_string().contains("secretsecret"));
    }

    #[tokio::test]
    async fn settings_change_and_bad_fields_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (s, body) = call(
            app(&dir),
            send(
                "POST",
                "/api/settings",
                r#"{"how_often":"quiet","speed":1.1}"#,
            ),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["how_often"], "quiet");
        let saved = Settings::load(&dir.path().join("settings.toml")).unwrap();
        assert_eq!(saved.speed, 1.1);
        let (s, _) = call(app(&dir), send("POST", "/api/settings", r#"{"volume":3}"#)).await;
        assert!(s.is_client_error());
        let (s, _) = call(app(&dir), send("POST", "/api/settings", r#"{"model":" "}"#)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_key_is_kept_only_if_the_service_takes_it() {
        use wiremock::matchers::{header, method};
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(header("xi-api-key", "good-key-0123456789"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"voices":[]})))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_json(json!({"detail":{"message":"Invalid API key"}})),
            )
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let services = || {
            Services::new(Endpoints {
                elevenlabs: server.uri(),
                ..Endpoints::default()
            })
        };
        let keys = FileKeys::new(dir.path().join("keys.toml"));

        let (s, body) = call(
            app_with(&dir, services()),
            send(
                "PUT",
                "/api/keys/elevenlabs",
                r#"{"key":"bad-key-0123456789"}"#,
            ),
        )
        .await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(body["error"].as_str().unwrap().contains("Invalid API key"));
        assert_eq!(keys.get(ProviderId::Elevenlabs).unwrap(), None);

        let (s, body) = call(
            app_with(&dir, services()),
            send(
                "PUT",
                "/api/keys/elevenlabs",
                r#"{"key":" good-key-0123456789 "}"#,
            ),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["masked"], "••••••••••••6789");
        assert_eq!(
            keys.get(ProviderId::Elevenlabs).unwrap().as_deref(),
            Some("good-key-0123456789")
        );
        let (s, _) = call(app(&dir), send("DELETE", "/api/keys/elevenlabs", "")).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(keys.get(ProviderId::Elevenlabs).unwrap(), None);
        let (s, _) = call(app(&dir), send("DELETE", "/api/keys/openai", "")).await;
        assert_eq!(s, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn models_come_from_the_built_in_list_without_a_key() {
        let dir = tempfile::tempdir().unwrap();
        let (s, body) = call(
            app(&dir),
            get("/api/models?provider=fish", "127.0.0.1:7999"),
        )
        .await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(body["source"], "built_in");
        assert_eq!(body["items"][0]["id"], "s3-pro");
        assert_eq!(
            body["items"][0]["note"],
            "Fastest · expressive · recommended"
        );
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
    async fn a_session_hears_what_changed_with_its_next_line() {
        let dir = tempfile::tempdir().unwrap();
        FileKeys::new(dir.path().join("keys.toml"))
            .set(ProviderId::Elevenlabs, "k")
            .unwrap();
        // Nothing answers here, so the lines fail in the background.
        let nowhere = || {
            Services::new(Endpoints {
                elevenlabs: "http://127.0.0.1:1".into(),
                ..Endpoints::default()
            })
        };
        let say = async |body: serde_json::Value| {
            let req = send("POST", "/api/say", &body.to_string());
            let (s, answer) = call(app_with(&dir, nowhere()), req).await;
            assert_eq!(s, StatusCode::OK, "{answer}");
            assert_eq!(answer["status"], "queued");
            answer
        };
        let save = |s: &Settings| s.save(&dir.path().join("settings.toml")).unwrap();
        let mut settings = Settings {
            elevenlabs: VoiceChoice::new("eleven_v4_turbo", "x"),
            ..Settings::default()
        };
        save(&settings);
        let known = json!(guide::Known::now(&settings));

        let a = say(json!({"text": "hi", "known": known})).await;
        assert!(a.get("news").is_none(), "{a}");

        settings.elevenlabs = VoiceChoice::new("eleven_flash_v2_5", "x");
        save(&settings);
        let a = say(json!({"text": "hi", "known": known})).await;
        let text = a["news"]["text"].as_str().unwrap();
        assert!(text.starts_with("Your voice changed"), "{text}");
        let a = say(json!({"text": "hi", "known": a["news"]["known"]})).await;
        assert!(a.get("news").is_none(), "{a}");

        // `yap mcp` from before this, and one we can't read, still get their line said.
        for body in [json!({"text": "hi"}), json!({"text": "hi", "known": "?"})] {
            assert!(say(body).await.get("news").is_none());
        }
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
        // Agents are told to stop trying until the user fixes it.
        assert_eq!(body["fix"], "settings");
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
