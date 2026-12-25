//! Where yap keeps its state, and the overrides tests use to isolate it.
//!
//! - `YAP_HOME`: settings, cache and log (default `~/.yap`).
//! - `YAP_PORT`: the local server's port (default 7927).
//! - `YAP_AGENT_HOME`: the home directory agent configs are read from and written to.

use std::path::PathBuf;

pub const HOST: &str = "127.0.0.1";
pub const DEFAULT_PORT: u16 = 7927;

/// Paths and the port, resolved once from the environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub home: PathBuf,
    pub agent_home: PathBuf,
    pub port: u16,
}

impl Paths {
    /// Resolve from the process environment.
    pub fn from_env() -> Self {
        Self::resolve(|k| std::env::var(k).ok(), std::env::home_dir())
    }

    /// Resolve from any variable lookup, so tests don't touch the real environment.
    pub fn resolve(var: impl Fn(&str) -> Option<String>, user_home: Option<PathBuf>) -> Self {
        let user_home = user_home.unwrap_or_else(|| PathBuf::from("."));
        let set = |k: &str| var(k).filter(|v| !v.is_empty());
        Self {
            home: set("YAP_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| user_home.join(".yap")),
            agent_home: set("YAP_AGENT_HOME")
                .map(PathBuf::from)
                .unwrap_or(user_home),
            port: set("YAP_PORT")
                .and_then(|p| p.parse().ok())
                .unwrap_or(DEFAULT_PORT),
        }
    }

    pub fn settings(&self) -> PathBuf {
        self.home.join("settings.toml")
    }

    /// Made once agents connected by an older version have their line (see `agents`).
    pub fn lines_added(&self) -> PathBuf {
        self.home.join("lines-added")
    }

    /// Made when the user quits yap (see `quit`).
    pub fn quit(&self) -> PathBuf {
        self.home.join("quit")
    }

    pub fn cache(&self) -> PathBuf {
        self.home.join("cache")
    }

    pub fn log(&self) -> PathBuf {
        self.home.join("yap.log")
    }

    pub fn base_url(&self) -> String {
        format!("http://{HOST}:{}", self.port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn resolve(vars: &[(&str, &str)]) -> Paths {
        let map: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Paths::resolve(|k| map.get(k).cloned(), Some(PathBuf::from("/Users/me")))
    }

    #[test]
    fn defaults_live_under_the_user_home() {
        let p = resolve(&[]);
        assert_eq!(p.home, PathBuf::from("/Users/me/.yap"));
        assert_eq!(p.agent_home, PathBuf::from("/Users/me"));
        assert_eq!(p.port, 7927);
        assert_eq!(p.settings(), PathBuf::from("/Users/me/.yap/settings.toml"));
        assert_eq!(p.base_url(), "http://127.0.0.1:7927");
    }

    #[test]
    fn environment_overrides_everything() {
        let p = resolve(&[
            ("YAP_HOME", "/tmp/y"),
            ("YAP_AGENT_HOME", "/tmp/a"),
            ("YAP_PORT", "8123"),
        ]);
        assert_eq!(p.home, PathBuf::from("/tmp/y"));
        assert_eq!(p.agent_home, PathBuf::from("/tmp/a"));
        assert_eq!(p.port, 8123);
    }

    #[test]
    fn empty_or_bad_values_fall_back_to_defaults() {
        let p = resolve(&[("YAP_HOME", ""), ("YAP_PORT", "not-a-port")]);
        assert_eq!(p.home, PathBuf::from("/Users/me/.yap"));
        assert_eq!(p.port, 7927);
    }
}
