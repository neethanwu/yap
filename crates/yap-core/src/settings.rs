//! `~/.yap/settings.toml`: everything the user chooses, except keys (those live in the
//! keychain, see [`crate::keys`]).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderId {
    Elevenlabs,
    Fish,
    Openrouter,
}

impl ProviderId {
    pub const ALL: [ProviderId; 3] = [
        ProviderId::Elevenlabs,
        ProviderId::Fish,
        ProviderId::Openrouter,
    ];

    /// The id used in settings, keychain accounts and URLs.
    pub fn id(self) -> &'static str {
        match self {
            ProviderId::Elevenlabs => "elevenlabs",
            ProviderId::Fish => "fish",
            ProviderId::Openrouter => "openrouter",
        }
    }

    /// The name people know it by.
    pub fn name(self) -> &'static str {
        match self {
            ProviderId::Elevenlabs => "ElevenLabs",
            ProviderId::Fish => "Fish Audio",
            ProviderId::Openrouter => "OpenRouter",
        }
    }

    /// Picked up once, on first run, so people who already export a key get zero setup.
    pub fn env_var(self) -> &'static str {
        match self {
            ProviderId::Elevenlabs => "ELEVENLABS_API_KEY",
            ProviderId::Fish => "FISH_API_KEY",
            ProviderId::Openrouter => "OPENROUTER_API_KEY",
        }
    }

    pub fn parse(s: &str) -> Option<ProviderId> {
        let s = s.trim().to_ascii_lowercase();
        ProviderId::ALL.into_iter().find(|p| {
            p.id() == s || p.name().to_ascii_lowercase().replace(' ', "") == s.replace(' ', "")
        })
    }
}

/// The user's hint for how often agents speak. Agents still decide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HowOften {
    Chatty,
    #[default]
    Balanced,
    Quiet,
}

/// The model and voice chosen for one service.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceChoice {
    pub model: String,
    pub voice: String,
}

impl VoiceChoice {
    pub fn new(model: &str, voice: &str) -> Self {
        Self {
            model: model.into(),
            voice: voice.into(),
        }
    }
}

pub const SPEEDS: [f32; 4] = [0.9, 1.0, 1.1, 1.25];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Sound on or off. Off means agents are told to write instead.
    pub sound: bool,
    pub provider: ProviderId,
    pub speed: f32,
    pub how_often: HowOften,
    /// The first-run menu has been shown.
    pub welcomed: bool,
    pub elevenlabs: VoiceChoice,
    pub fish: VoiceChoice,
    pub openrouter: VoiceChoice,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            sound: true,
            provider: ProviderId::Elevenlabs,
            speed: 1.0,
            how_often: HowOften::Balanced,
            welcomed: false,
            // Sarah, one of ElevenLabs' default voices, available on every account.
            elevenlabs: VoiceChoice::new("eleven_v4_turbo", "EXAVITQu4vr4xnSDxMaL"),
            fish: VoiceChoice::new("s3-pro", ""),
            openrouter: VoiceChoice::new("elevenlabs/eleven-flash-v2.5", "sarah"),
        }
    }
}

impl Settings {
    pub fn choice(&self, p: ProviderId) -> &VoiceChoice {
        match p {
            ProviderId::Elevenlabs => &self.elevenlabs,
            ProviderId::Fish => &self.fish,
            ProviderId::Openrouter => &self.openrouter,
        }
    }

    pub fn choice_mut(&mut self, p: ProviderId) -> &mut VoiceChoice {
        match p {
            ProviderId::Elevenlabs => &mut self.elevenlabs,
            ProviderId::Fish => &mut self.fish,
            ProviderId::Openrouter => &mut self.openrouter,
        }
    }

    /// A missing file means defaults. A broken file is an error: overwriting it would
    /// throw away whatever the user wrote.
    pub fn load(path: &Path) -> Result<Settings> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Settings::default()),
            Err(e) => return Err(settings_error(path, e)),
        };
        let mut s: Settings = toml::from_str(&text).map_err(|e| settings_error(path, e))?;
        if !s.speed.is_finite() {
            s.speed = 1.0;
        }
        s.speed = s.speed.clamp(0.5, 2.0);
        Ok(s)
    }

    /// Written to a temporary file and renamed, so a crash never leaves half a file.
    pub fn save(&self, path: &Path) -> Result<()> {
        let text = toml::to_string_pretty(self).map_err(|e| settings_error(path, e))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| settings_error(path, e))?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(|e| settings_error(path, e))?;
        std::fs::rename(&tmp, path).map_err(|e| settings_error(path, e))
    }
}

fn settings_error(path: &Path, e: impl std::fmt::Display) -> Error {
    Error::Settings {
        path: path.display().to_string(),
        message: e.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let s = Settings::load(&dir.path().join("settings.toml")).unwrap();
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/settings.toml");
        let mut s = Settings {
            provider: ProviderId::Fish,
            how_often: HowOften::Quiet,
            ..Settings::default()
        };
        s.fish.voice = "abc".into();
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), s);
    }

    #[test]
    fn partial_file_fills_in_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "provider = \"openrouter\"\nspeed = 9\n").unwrap();
        let s = Settings::load(&path).unwrap();
        assert_eq!(s.provider, ProviderId::Openrouter);
        assert_eq!(s.speed, 2.0);
        assert_eq!(s.elevenlabs, Settings::default().elevenlabs);
    }

    #[test]
    fn broken_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        std::fs::write(&path, "provider = ").unwrap();
        assert!(Settings::load(&path).is_err());
    }

    #[test]
    fn provider_names_parse() {
        assert_eq!(
            ProviderId::parse("ElevenLabs"),
            Some(ProviderId::Elevenlabs)
        );
        assert_eq!(ProviderId::parse("fish audio"), Some(ProviderId::Fish));
        assert_eq!(
            ProviderId::parse("openrouter"),
            Some(ProviderId::Openrouter)
        );
        assert_eq!(ProviderId::parse("openai"), None);
    }
}
