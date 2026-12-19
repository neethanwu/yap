//! Moving over from the early TypeScript prototype.
//!
//! The prototype kept everything in `~/.yap/config.json`, API keys included, and a log of
//! what agents said in `~/.yap/history.jsonl`. The first time this yap runs where that
//! config is, it:
//! - moves the ElevenLabs, Fish Audio and OpenRouter keys into the keychain (never over
//!   a key already there), and drops the OpenAI and system-voice settings, which this
//!   yap doesn't have;
//! - carries the service, speed, how often and each service's voice into settings, when
//!   this yap has no settings of its own yet;
//! - deletes the history and the prototype's log: yap no longer keeps what was said;
//! - keeps the config as `config.json.old`, with the keys taken out;
//! - points every agent the prototype connected at this yap.
//!
//! It runs at most once: the config is gone afterwards.

use std::path::Path;

use serde_json::Value;

use crate::agents;
use crate::error::Result;
use crate::keys::KeyStore;
use crate::paths::Paths;
use crate::settings::{HowOften, ProviderId, SPEEDS, Settings};

/// What moving over did, for the log.
#[derive(Debug, Default, PartialEq)]
pub struct Moved {
    pub keys: Vec<ProviderId>,
    pub settings: bool,
    pub agents: Vec<String>,
    /// Agents that couldn't be pointed at this yap, with why.
    pub agent_problems: Vec<(String, String)>,
}

/// Move over from the prototype if its config is there. `None` when there's nothing to
/// do. Agent setup that fails is reported, not fatal: the rest still happens.
pub fn from_prototype(
    paths: &Paths,
    keys: &dyn KeyStore,
    env: &agents::Env,
) -> Result<Option<Moved>> {
    let config_path = paths.home.join("config.json");
    let Ok(text) = std::fs::read_to_string(&config_path) else {
        return Ok(None);
    };
    // An unreadable config still gets cleared away; there's just nothing to carry over.
    let mut config: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    let mut moved = Moved::default();

    for p in ProviderId::ALL {
        let key = config["providers"][p.id()]["apiKey"]
            .as_str()
            .map(str::trim)
            .unwrap_or_default();
        if !key.is_empty() && !keys.has(p)? {
            keys.set(p, key)?;
            moved.keys.push(p);
        }
    }

    let settings_path = paths.settings();
    if !settings_path.exists() && config.is_object() {
        settings_from(&config).save(&settings_path)?;
        moved.settings = true;
    }

    // Agents the prototype connected: take its entry out first, so the backup yap keeps
    // of each file is the user's own and turning the agent off later leaves no trace,
    // then set up this yap.
    let skill = crate::skill::skill(&Settings::load(&settings_path).unwrap_or_default());
    drop_prototype_markers(&env.home.join(".codex/config.toml"));
    for agent in agents::list(env) {
        if agent.installed && agent.connected {
            let again = agents::disconnect(env, agent.id)
                .and_then(|_| agents::connect(env, agent.id, &skill));
            match again {
                Ok(_) => moved.agents.push(agent.id.to_string()),
                Err(e) => moved
                    .agent_problems
                    .push((agent.id.to_string(), e.to_string())),
            }
        }
    }

    // Keys stay in the keychain only; what's left of the config is kept for reference.
    if let Some(providers) = config["providers"].as_object_mut() {
        for p in providers.values_mut() {
            if let Some(p) = p.as_object_mut() {
                p.remove("apiKey");
            }
        }
    }
    let kept = if config.is_null() {
        text
    } else {
        serde_json::to_string_pretty(&config).unwrap_or_default()
    };
    let file_error = |path: &Path, e: std::io::Error| crate::error::Error::Settings {
        path: path.display().to_string(),
        message: e.to_string(),
    };
    let old_path = paths.home.join("config.json.old");
    write_private(&old_path, &kept).map_err(|e| file_error(&old_path, e))?;
    std::fs::remove_file(&config_path).map_err(|e| file_error(&config_path, e))?;
    for old in ["history.jsonl", "daemon.log"] {
        let _ = std::fs::remove_file(paths.home.join(old));
    }
    Ok(Some(moved))
}

/// The prototype fenced its Codex entry with `# yap:start` / `# yap:end` comments; they
/// would outlive the entry.
fn drop_prototype_markers(path: &Path) {
    let Ok(text) = std::fs::read_to_string(path) else {
        return;
    };
    let kept: Vec<&str> = text
        .lines()
        .filter(|l| !matches!(l.trim(), "# yap:start" | "# yap:end"))
        .collect();
    if kept.len() != text.lines().count() {
        let mut out = kept.join("\n");
        if text.ends_with('\n') {
            out.push('\n');
        }
        let _ = std::fs::write(path, out);
    }
}

fn settings_from(config: &Value) -> Settings {
    let mut s = Settings::default();
    if let Some(on) = config["enabled"].as_bool() {
        s.sound = on;
    }
    if let Some(p) = config["provider"].as_str().and_then(ProviderId::parse) {
        s.provider = p;
    }
    if let Some(speed) = config["speed"].as_f64() {
        // The nearest speed this yap offers.
        s.speed = SPEEDS
            .iter()
            .copied()
            .min_by(|a, b| {
                (f64::from(*a) - speed)
                    .abs()
                    .total_cmp(&(f64::from(*b) - speed).abs())
            })
            .unwrap_or(1.0);
    }
    s.how_often = match config["chattiness"].as_str() {
        Some("every_turn") => HowOften::Chatty,
        Some("on_request") => HowOften::Quiet,
        _ => HowOften::Balanced,
    };
    // Voices carry over; models stay this yap's defaults, which it knows work.
    for p in ProviderId::ALL {
        if let Some(voice) = config["providers"][p.id()]["voice"].as_str()
            && !voice.trim().is_empty()
        {
            let choice = s.choice_mut(p);
            choice.voice = voice.trim().to_string();
            choice.voice_name = String::new();
        }
    }
    s
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    std::fs::write(path, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::FileKeys;
    use std::path::PathBuf;

    struct Setup {
        _dir: tempfile::TempDir,
        paths: Paths,
        keys: FileKeys,
        env: agents::Env,
    }

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("yap");
        let agent_home = dir.path().join("me");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&agent_home).unwrap();
        let keys = FileKeys::new(home.join("keys.toml"));
        let env = agents::Env {
            home: agent_home.clone(),
            command: PathBuf::from("/Applications/yap.app/Contents/MacOS/yap"),
            claude_cli: None,
            bin_dirs: vec![],
        };
        Setup {
            paths: Paths {
                home,
                agent_home,
                port: 0,
            },
            keys,
            env,
            _dir: dir,
        }
    }

    const PROTOTYPE: &str = r#"{
      "enabled": true,
      "provider": "fish",
      "providers": {
        "openrouter": { "apiKey": "sk-or-old", "model": "elevenlabs/eleven-flash-v2.5", "voice": "sarah" },
        "elevenlabs": { "apiKey": "", "model": "eleven_flash_v2_5", "voice": "" },
        "fish": { "apiKey": " fish-old ", "model": "s3-pro", "voice": "abc123" },
        "openai": { "apiKey": "sk-openai", "voice": "alloy" },
        "system": { "voice": "" }
      },
      "speed": 1.2,
      "volume": 1,
      "chattiness": "every_turn",
      "style": "",
      "language": "auto",
      "maxSeconds": 20
    }"#;

    #[test]
    fn nothing_to_do_without_the_prototype() {
        let s = setup();
        assert_eq!(from_prototype(&s.paths, &s.keys, &s.env).unwrap(), None);
        assert!(!s.paths.settings().exists());
    }

    #[test]
    fn keys_settings_and_history_move_over_once() {
        let s = setup();
        let home = &s.paths.home;
        std::fs::write(home.join("config.json"), PROTOTYPE).unwrap();
        std::fs::write(
            home.join("history.jsonl"),
            "{\"text\":\"something said\"}\n",
        )
        .unwrap();
        std::fs::write(home.join("daemon.log"), "said: something\n").unwrap();

        let moved = from_prototype(&s.paths, &s.keys, &s.env).unwrap().unwrap();
        assert_eq!(moved.keys.len(), 2);
        assert!(
            moved.keys.contains(&ProviderId::Fish) && moved.keys.contains(&ProviderId::Openrouter)
        );
        assert_eq!(
            s.keys.get(ProviderId::Openrouter).unwrap().as_deref(),
            Some("sk-or-old")
        );
        assert_eq!(
            s.keys.get(ProviderId::Fish).unwrap().as_deref(),
            Some("fish-old")
        );
        assert_eq!(s.keys.get(ProviderId::Elevenlabs).unwrap(), None);

        let settings = Settings::load(&s.paths.settings()).unwrap();
        assert!(moved.settings);
        assert_eq!(settings.provider, ProviderId::Fish);
        assert!((settings.speed - 1.25).abs() < f32::EPSILON);
        assert_eq!(settings.how_often, HowOften::Chatty);
        assert_eq!(settings.fish.voice, "abc123");
        assert_eq!(settings.openrouter.voice, "sarah");
        assert_eq!(
            settings.fish.model,
            Settings::default().fish.model,
            "models stay ours"
        );
        assert_eq!(
            settings.elevenlabs.voice,
            Settings::default().elevenlabs.voice
        );

        // What was said is gone; the config is kept without any key.
        assert!(!home.join("history.jsonl").exists());
        assert!(!home.join("daemon.log").exists());
        assert!(!home.join("config.json").exists());
        let old = std::fs::read_to_string(home.join("config.json.old")).unwrap();
        assert!(
            !old.contains("sk-or-old") && !old.contains("fish-old") && !old.contains("sk-openai")
        );
        assert!(old.contains("\"chattiness\""));

        // Once only.
        assert_eq!(from_prototype(&s.paths, &s.keys, &s.env).unwrap(), None);
    }

    #[test]
    fn existing_keys_and_settings_win() {
        let s = setup();
        s.keys.set(ProviderId::Openrouter, "sk-or-new").unwrap();
        let mine = Settings {
            provider: ProviderId::Elevenlabs,
            ..Settings::default()
        };
        mine.save(&s.paths.settings()).unwrap();
        std::fs::write(s.paths.home.join("config.json"), PROTOTYPE).unwrap();

        let moved = from_prototype(&s.paths, &s.keys, &s.env).unwrap().unwrap();
        assert_eq!(moved.keys, vec![ProviderId::Fish]);
        assert!(!moved.settings);
        assert_eq!(
            s.keys.get(ProviderId::Openrouter).unwrap().as_deref(),
            Some("sk-or-new")
        );
        assert_eq!(
            Settings::load(&s.paths.settings()).unwrap().provider,
            ProviderId::Elevenlabs
        );
    }

    #[test]
    fn a_broken_config_is_still_cleared_away() {
        let s = setup();
        std::fs::write(s.paths.home.join("config.json"), "{ not json").unwrap();
        std::fs::write(s.paths.home.join("history.jsonl"), "said\n").unwrap();
        let moved = from_prototype(&s.paths, &s.keys, &s.env).unwrap().unwrap();
        assert!(moved.keys.is_empty() && !moved.settings);
        assert!(!s.paths.home.join("config.json").exists());
        assert!(!s.paths.home.join("history.jsonl").exists());
        assert!(
            !s.paths.settings().exists(),
            "nothing to carry, nothing written"
        );
    }

    #[test]
    fn agents_the_prototype_connected_point_at_this_yap() {
        let s = setup();
        let me = &s.env.home;
        // Codex as the prototype left it, and Claude app never connected.
        std::fs::create_dir_all(me.join(".codex")).unwrap();
        std::fs::write(
            me.join(".codex/config.toml"),
            "model = \"gpt-5\"\n\n# yap:start\n[mcp_servers.yap]\ncommand = \"/Users/me/.yap/bin/yap\"\nargs = [\"mcp\"]\n# yap:end\n",
        )
        .unwrap();
        std::fs::write(s.paths.home.join("config.json"), PROTOTYPE).unwrap();

        let moved = from_prototype(&s.paths, &s.keys, &s.env).unwrap().unwrap();
        assert_eq!(moved.agents, vec!["codex".to_string()]);
        assert!(moved.agent_problems.is_empty());
        let doc: toml::Table =
            toml::from_str(&std::fs::read_to_string(me.join(".codex/config.toml")).unwrap())
                .unwrap();
        assert_eq!(
            doc["mcp_servers"]["yap"]["command"].as_str(),
            Some("/Applications/yap.app/Contents/MacOS/yap")
        );
        assert_eq!(doc["model"].as_str(), Some("gpt-5"));
        assert!(me.join(".agents/skills/yap/SKILL.md").exists());

        // Turning Codex off afterwards leaves no yap, the prototype's included.
        agents::disconnect(&s.env, "codex").unwrap();
        let text = std::fs::read_to_string(me.join(".codex/config.toml")).unwrap();
        assert!(
            !text.contains("mcp_servers") && !text.contains("yap:"),
            "{text}"
        );
        assert!(text.contains("model = \"gpt-5\""));
    }
}
