//! The one yap binary. What it does depends on how it was started: the menu bar app,
//! the MCP server an agent launches, or a command typed in a terminal.

mod daemon;
mod mcp;
mod started_by;

/// `println!` without the panic when stdout is closed early (`yap voices | head`).
macro_rules! out {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($t)*);
    }};
}

use std::io::{IsTerminal, Read};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use serde_json::json;
use yap_core::VERSION;
use yap_core::paths::Paths;
use yap_core::providers::Services;
use yap_core::settings::{ProviderId, Settings};
use yap_core::{agents, keys};

use daemon::{CliResult, Client};

#[derive(Parser)]
#[command(
    name = "yap",
    version,
    about = "Give your AI agents a voice.",
    disable_version_flag = true
)]
struct Cli {
    /// Print the version.
    #[arg(short = 'V', long = "version")]
    version: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Open settings (the default).
    Open,
    /// Connect yap to the agents on this Mac, then open settings.
    Setup,
    /// Say something out loud. Reads stdin when no text is given.
    Say {
        /// What to say.
        text: Vec<String>,
        /// Tone for the whole line, like "calm". Used when the voice supports it.
        #[arg(long)]
        style: Option<String>,
        /// Return as soon as the line is queued instead of when it has been said.
        #[arg(long)]
        no_wait: bool,
    },
    /// Stop talking and clear the queue.
    Stop,
    /// Show sound, voice, keys and whether yap is running.
    Status,
    /// Save or remove a speech service key (kept in the keychain).
    Key {
        #[command(subcommand)]
        action: KeyAction,
    },
    /// List the voices you can use with a service.
    Voices {
        /// elevenlabs, fish or openrouter. Defaults to the one in use.
        provider: Option<String>,
    },
    /// Switch speech service, model or voice.
    Use {
        /// elevenlabs, fish or openrouter.
        provider: String,
        /// A model id, like "eleven_v4_turbo", "s3-pro" or "fish-audio/s2-pro". Keeps the current one when left out.
        #[arg(long)]
        model: Option<String>,
        /// A voice id from `yap voices <service>`. Keeps the current one when left out.
        #[arg(long)]
        voice: Option<String>,
    },
    /// List the agents on this Mac and whether yap is connected to them.
    Agents,
    /// Connect yap to an agent (or "all" installed ones): MCP server, permission, skill.
    Connect {
        /// An agent id from `yap agents`, or "all".
        agent: String,
    },
    /// Disconnect yap from an agent, removing only what yap added.
    Disconnect {
        /// An agent id from `yap agents`, or "all".
        agent: String,
    },
    /// Run the MCP server. Agents start this for you.
    Mcp,
    /// Print the skill agents receive.
    Skill,
    /// Print the version.
    Version,
    /// Run the yap server in the foreground.
    #[command(hide = true)]
    Serve,
    /// Run the menu bar app (what opening yap.app does).
    #[command(hide = true)]
    App,
}

#[derive(Subcommand)]
enum KeyAction {
    /// Check a key with the service and save it. Reads the key from a prompt or stdin.
    Set {
        /// elevenlabs, fish or openrouter.
        provider: String,
    },
    /// Remove a saved key.
    Remove {
        /// elevenlabs, fish or openrouter.
        provider: String,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    // Opened from Finder, Login Items or `open`: no arguments, no terminal, inside yap.app.
    let launched =
        cli.command.is_none() && !std::io::stdin().is_terminal() && daemon::app_bundle().is_some();
    let command = match cli.command {
        Some(c) => c,
        None if launched => Command::App,
        None => Command::Open,
    };
    if cli.version || matches!(command, Command::Version) {
        out!("{VERSION}");
        return ExitCode::SUCCESS;
    }
    if matches!(command, Command::App) {
        return run_app(Paths::from_env());
    }
    init_logging(matches!(command, Command::Serve));
    let runtime = tokio::runtime::Runtime::new().expect("a Tokio runtime");
    match runtime.block_on(run(command, Paths::from_env())) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("yap: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The menu bar app: the server on a Tokio runtime, AppKit on this (the main) thread.
fn run_app(paths: Paths) -> ExitCode {
    log_to_file(&paths);
    move_over_from_prototype(&paths);
    let runtime = tokio::runtime::Runtime::new().expect("a Tokio runtime");
    let (shell, mut shows) = tokio::sync::mpsc::unbounded_channel::<yap_server::Show>();
    let (to_menu, menu_shows) = tokio::sync::mpsc::unbounded_channel::<yap_mac::Show>();
    runtime.spawn(async move {
        while let Some(show) = shows.recv().await {
            let _ = to_menu.send(match show {
                yap_server::Show::Settings { at } => yap_mac::Show::Settings(at),
                yap_server::Show::Welcome => yap_mac::Show::Welcome,
            });
        }
    });
    let installed = daemon::app_bundle().is_some_and(|b| {
        let home_apps =
            std::env::var_os("HOME").map(|h| std::path::Path::new(&h).join("Applications"));
        b.parent() == Some(std::path::Path::new("/Applications"))
            || home_apps.is_some_and(|h| b.parent() == Some(h.as_path()))
    });
    // An installed app keeps itself up to date. YAP_UPDATES=1 turns that on anywhere
    // (with YAP_RELEASES pointing at a test feed), and restarts the binary directly so
    // a test keeps its own home and port.
    let forced = std::env::var("YAP_UPDATES").is_ok_and(|v| v == "1");
    let updates = daemon::app_bundle()
        .filter(|_| installed || forced)
        .map(|bundle| yap_server::Updates {
            bundle,
            releases: std::env::var("YAP_RELEASES")
                .unwrap_or_else(|_| yap_core::update::RELEASES.to_string()),
            direct: forced,
        });
    let server_paths = paths.clone();
    runtime.spawn(async move {
        // The newest yap to start wins: a server already running (the CLI's, or an older
        // app's) steps aside.
        Client::new(&server_paths).shut_down().await;
        if let Err(e) = daemon::serve(&server_paths, Some(shell), updates).await {
            tracing::error!("{e}");
        }
        // Asked to shut down, or couldn't start: the menu goes with the server.
        yap_mac::quit();
    });
    yap_mac::run(
        yap_mac::Options {
            base_url: paths.base_url(),
            runtime: runtime.handle().clone(),
            login_item: installed,
            on_quit: Box::new(move || yap_core::quit::mark(&paths)),
        },
        menu_shows,
    );
    ExitCode::SUCCESS
}

/// Move keys, settings and agents over from the TypeScript prototype, once, if it was
/// used here. Never stops yap from starting.
fn move_over_from_prototype(paths: &Paths) {
    if !paths.home.join("config.json").exists() {
        return;
    }
    let keys = yap_core::keys::open(paths);
    let env = agents::Env::detect(paths);
    match yap_core::migrate::from_prototype(paths, keys.as_ref(), &env) {
        Ok(Some(moved)) => {
            let keys: Vec<&str> = moved.keys.iter().map(|p| p.name()).collect();
            tracing::info!(
                "moved over from the prototype: keys {keys:?}, settings {}, agents {:?}",
                moved.settings,
                moved.agents
            );
            for (agent, why) in moved.agent_problems {
                tracing::warn!("couldn't set up {agent} again: {why}");
            }
        }
        Ok(None) => {}
        Err(e) => tracing::warn!("couldn't move over from the prototype: {e}"),
    }
}

/// The app has no terminal: it logs to `~/.yap/yap.log`, keeping one old log.
fn log_to_file(paths: &Paths) {
    use tracing_subscriber::EnvFilter;
    let _ = std::fs::create_dir_all(&paths.home);
    let log_path = paths.log();
    if std::fs::metadata(&log_path).is_ok_and(|m| m.len() > 1_000_000) {
        let _ = std::fs::rename(&log_path, log_path.with_extension("log.1"));
    }
    let filter = EnvFilter::try_from_env("YAP_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_target(false);
    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        Ok(file) => builder.with_writer(std::sync::Mutex::new(file)).init(),
        Err(_) => builder.with_writer(std::io::stderr).init(),
    }
}

fn init_logging(serving: bool) {
    use tracing_subscriber::EnvFilter;
    let default = if serving { "info" } else { "warn" };
    let filter = EnvFilter::try_from_env("YAP_LOG").unwrap_or_else(|_| EnvFilter::new(default));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .with_target(false)
        .init();
}

async fn run(command: Command, paths: Paths) -> CliResult {
    // Before agents are set up, so the prototype's entries are cleared first.
    if matches!(command, Command::Setup | Command::Connect { .. }) {
        move_over_from_prototype(&paths);
    }
    match command {
        Command::Serve => daemon::serve(&paths, None, None).await,
        Command::App => unreachable!("runs on the main thread"),
        Command::Say {
            text,
            style,
            no_wait,
        } => say(&paths, text, style, !no_wait).await,
        Command::Stop => {
            let client = Client::new(&paths);
            if client.health().await.is_some() {
                client.post("/api/stop", &json!({})).await?;
            }
            Ok(())
        }
        Command::Status => status(&paths).await,
        Command::Key { action } => key(&paths, action).await,
        Command::Voices { provider } => voices(&paths, provider).await,
        Command::Use {
            provider,
            model,
            voice,
        } => {
            use_voice(&paths, &provider, model, voice)?;
            let client = Client::new(&paths);
            if client.health().await.is_some() {
                let _ = client.post("/api/warm", &json!({})).await;
            }
            Ok(())
        }
        Command::Mcp => mcp::run(paths).await,
        Command::Agents => {
            for a in agents::list(&agents::Env::detect(&paths)) {
                out!("{:<15} {:<15} {}", a.id, a.name, agent_state(&a));
            }
            Ok(())
        }
        Command::Connect { agent } => connect(&paths, &agent, true),
        Command::Disconnect { agent } => connect(&paths, &agent, false),
        Command::Open => open_settings(&paths).await,
        Command::Setup => {
            connect(&paths, "all", true)?;
            open_settings(&paths).await
        }
        Command::Skill => {
            let settings = load_settings(&paths)?;
            out!("{}", yap_core::skill::skill(&settings));
            Ok(())
        }
        Command::Version => {
            unreachable!("handled in main")
        }
    }
}

/// Start yap if it isn't running, then show its settings: in the app's own window when
/// the menu bar app runs, otherwise in the browser.
async fn open_settings(paths: &Paths) -> CliResult {
    let client = Client::new(paths);
    client.ensure(paths).await?;
    if client.health().await.is_some_and(|h| h.app)
        && client
            .post("/api/show", &json!({ "page": "settings" }))
            .await
            .is_ok()
    {
        return Ok(());
    }
    let url = format!("http://{}:{}/", yap_core::paths::HOST, paths.port);
    let opened = std::process::Command::new("open")
        .arg(&url)
        .status()
        .is_ok_and(|s| s.success());
    if !opened {
        out!("Settings: {url}");
    }
    Ok(())
}

fn provider_arg(s: &str) -> CliResult<ProviderId> {
    ProviderId::parse(s)
        .ok_or_else(|| format!("unknown service {s:?}; use elevenlabs, fish or openrouter"))
}

fn load_settings(paths: &Paths) -> CliResult<Settings> {
    Settings::load(&paths.settings()).map_err(|e| e.to_string())
}

async fn say(paths: &Paths, words: Vec<String>, style: Option<String>, wait: bool) -> CliResult {
    let mut text = words.join(" ");
    if text.trim().is_empty() && !std::io::stdin().is_terminal() {
        std::io::stdin()
            .read_to_string(&mut text)
            .map_err(|e| e.to_string())?;
    }
    if text.trim().is_empty() {
        return Err("nothing to say. Usage: yap say \"text\"".into());
    }
    let client = Client::new(paths);
    client.ensure(paths).await?;
    let r = client
        .post(
            "/api/say",
            &json!({ "text": text, "style": style, "agent": "Terminal", "wait": wait }),
        )
        .await?;
    match r["status"].as_str() {
        Some("sound_off") => Err("sound is off in yap, so nothing was said".into()),
        Some("queued") => {
            let ahead = r["ahead"].as_u64().unwrap_or(0);
            if ahead > 0 {
                out!("Queued behind {ahead}.");
            }
            Ok(())
        }
        Some("finished") => {
            let f = &r["finished"];
            match f["outcome"]["kind"].as_str() {
                Some("done") => {
                    if let Some(ms) = f["first_sound_ms"].as_u64() {
                        out!("First sound after {ms} ms.");
                    }
                    Ok(())
                }
                Some("stopped") => {
                    out!("Stopped.");
                    Ok(())
                }
                _ => Err(f["outcome"]["message"]
                    .as_str()
                    .unwrap_or("something went wrong")
                    .to_string()),
            }
        }
        _ => Err(format!("unexpected answer from yap: {r}")),
    }
}

async fn status(paths: &Paths) -> CliResult {
    let settings = load_settings(paths)?;
    let store = keys::open(paths);
    let p = settings.provider;
    let choice = settings.choice(p);
    out!("Sound    {}", if settings.sound { "on" } else { "off" });
    out!(
        "Voice    {} · {} · {}",
        p.name(),
        if choice.model.is_empty() {
            "default model"
        } else {
            &choice.model
        },
        if choice.voice.is_empty() {
            "no voice chosen"
        } else {
            &choice.voice
        },
    );
    let keys: Vec<String> = ProviderId::ALL
        .iter()
        .map(|&q| {
            let state = match store.has(q) {
                Ok(true) => "saved",
                Ok(false) => "none",
                Err(_) => "unreadable",
            };
            format!("{} {state}", q.name())
        })
        .collect();
    out!("Keys     {}", keys.join(" · "));
    let found: Vec<String> = agents::list(&agents::Env::detect(paths))
        .into_iter()
        .filter(|a| a.installed || a.connected)
        .map(|a| format!("{} {}", a.name, agent_state(&a)))
        .collect();
    out!(
        "Agents   {}",
        if found.is_empty() {
            "none found".into()
        } else {
            found.join(" · ")
        }
    );
    let client = Client::new(paths);
    match client.health().await {
        None if yap_core::quit::by_user(paths) => {
            out!("yap      not running (you quit it; `yap` opens it again)")
        }
        None => out!("yap      not running (starts when something speaks)"),
        Some(h) => {
            let state = client.get("/api/state").await.unwrap_or_default();
            let doing = match state["speaking"].as_str() {
                Some(agent) => {
                    let waiting = state["waiting"].as_u64().unwrap_or(0);
                    if waiting > 0 {
                        format!("{agent} is speaking · {waiting} waiting")
                    } else {
                        format!("{agent} is speaking")
                    }
                }
                None => "idle".into(),
            };
            out!("yap      {} (pid {}) · {doing}", h.version, h.pid);
        }
    }
    Ok(())
}

async fn key(paths: &Paths, action: KeyAction) -> CliResult {
    let store = keys::open(paths);
    match action {
        KeyAction::Remove { provider } => {
            let p = provider_arg(&provider)?;
            store.remove(p).map_err(|e| e.to_string())?;
            keys_changed(paths).await;
            out!("Removed the {} key.", p.name());
            Ok(())
        }
        KeyAction::Set { provider } => {
            let p = provider_arg(&provider)?;
            let key = if std::io::stdin().is_terminal() {
                rpassword::prompt_password(format!("Paste your {} key: ", p.name()))
                    .map_err(|e| e.to_string())?
            } else {
                let mut s = String::new();
                std::io::stdin()
                    .read_to_string(&mut s)
                    .map_err(|e| e.to_string())?;
                s
            };
            let key = key.trim();
            if key.is_empty() {
                return Err("no key given".into());
            }
            Services::default()
                .check_key(p, key)
                .await
                .map_err(|e| format!("{e}. The key wasn't saved."))?;
            store.set(p, key).map_err(|e| e.to_string())?;
            keys_changed(paths).await;
            out!("{} accepted the key. Saved.", p.name());
            Ok(())
        }
    }
}

/// Tell a running yap to read the keys again.
async fn keys_changed(paths: &Paths) {
    let client = Client::new(paths);
    if client.health().await.is_some() {
        let _ = client.post("/api/keys-changed", &json!({})).await;
    }
}

async fn voices(paths: &Paths, provider: Option<String>) -> CliResult {
    let settings = load_settings(paths)?;
    let p = match provider {
        Some(s) => provider_arg(&s)?,
        None => settings.provider,
    };
    let key = keys::open(paths).get(p).map_err(|e| e.to_string())?;
    let choice = settings.choice(p);
    let list = Services::default()
        .voices(p, key.as_deref(), choice)
        .await
        .map_err(|e| e.to_string())?;
    if list.is_empty() {
        out!("{} has no voices to list for this model.", p.name());
    }
    for v in list {
        let mark = if v.id == choice.voice { "*" } else { " " };
        out!("{mark} {:<24}  {:<22}  {}", v.id, v.name, v.description);
    }
    Ok(())
}

fn use_voice(
    paths: &Paths,
    provider: &str,
    model: Option<String>,
    voice: Option<String>,
) -> CliResult {
    let p = provider_arg(provider)?;
    let mut settings = load_settings(paths)?;
    settings.provider = p;
    let choice = settings.choice_mut(p);
    if let Some(m) = model {
        choice.model = m;
    }
    if let Some(v) = voice {
        choice.voice = v;
    }
    let summary = format!("{} · {} · {}", p.name(), choice.model, choice.voice);
    settings
        .save(&paths.settings())
        .map_err(|e| e.to_string())?;
    // The markup the agents are told about depends on the model.
    agents::refresh_skills(
        &agents::Env::detect(paths),
        &yap_core::skill::skill(&settings),
    )
    .map_err(|e| e.to_string())?;
    out!("Now using {summary}.");
    Ok(())
}

fn agent_state(a: &agents::Status) -> String {
    let state = match (a.installed, a.connected) {
        (_, true) => "Ready",
        (true, false) => "Off",
        (false, false) => "Not on this Mac",
    };
    match &a.note {
        Some(n) => format!("{state} · {n}"),
        None => state.to_string(),
    }
}

/// Connect or disconnect one agent, or every installed one with "all".
fn connect(paths: &Paths, id: &str, on: bool) -> CliResult {
    let env = agents::Env::detect(paths);
    let settings = load_settings(paths)?;
    let skill = yap_core::skill::skill(&settings);
    let ids: Vec<&str> = if id == "all" {
        agents::list(&env)
            .into_iter()
            .filter(|a| if on { a.installed } else { a.connected })
            .map(|a| a.id)
            .collect()
    } else {
        vec![id]
    };
    if ids.is_empty() {
        out!(
            "No agents to {}.",
            if on { "connect" } else { "disconnect" }
        );
    }
    let mut failed = false;
    for id in ids {
        let done = if on {
            agents::connect(&env, id, &skill)
        } else {
            agents::disconnect(&env, id)
        };
        match done {
            Ok(msg) => out!("{id}: {msg}"),
            Err(e) => {
                failed = true;
                eprintln!("{id}: {e}");
            }
        }
    }
    if failed {
        Err("some agents weren't changed (see above)".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn no_arguments_means_open() {
        let cli = Cli::try_parse_from(["yap"]).unwrap();
        assert!(cli.command.is_none());
    }

    #[test]
    fn say_takes_words_and_a_style() {
        let cli = Cli::try_parse_from(["yap", "say", "tests", "pass", "--style", "calm"]).unwrap();
        match cli.command {
            Some(Command::Say {
                text,
                style,
                no_wait,
            }) => {
                assert_eq!(text, ["tests", "pass"]);
                assert_eq!(style.as_deref(), Some("calm"));
                assert!(!no_wait);
            }
            _ => panic!("expected say"),
        }
    }

    #[test]
    fn use_changes_service_model_and_voice() {
        let dir = std::env::temp_dir().join(format!("yap-test-{}", std::process::id()));
        let paths = Paths::resolve(
            |k| (k == "YAP_HOME").then(|| dir.display().to_string()),
            None,
        );
        use_voice(&paths, "fish", Some("s3-pro".into()), Some("abc".into())).unwrap();
        let s = Settings::load(&paths.settings()).unwrap();
        assert_eq!(s.provider, ProviderId::Fish);
        assert_eq!(s.fish.voice, "abc");
        assert!(use_voice(&paths, "openai", None, None).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
