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
    /// The voice's name, when it was chosen somewhere that knew it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub voice_name: String,
}

impl VoiceChoice {
    pub fn new(model: &str, voice: &str) -> Self {
        Self {
            model: model.into(),
            voice: voice.into(),
            voice_name: String::new(),
        }
    }
}

/// A change to some settings. Absent fields stay as they are.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Patch {
    pub sound: Option<bool>,
    pub provider: Option<ProviderId>,
    pub speed: Option<f32>,
    pub how_often: Option<HowOften>,
    pub welcomed: Option<bool>,
    pub all_set_shown: Option<bool>,
    pub login_item_added: Option<bool>,
    pub noted: Option<String>,
    pub lower_others: Option<bool>,
    /// The service `model` and `voice` belong to; the one in use if left out.
    pub service: Option<ProviderId>,
    pub model: Option<String>,
    pub voice: Option<String>,
    pub voice_name: Option<String>,
}

/// What a patch changed that others need to hear about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Changed {
    /// The skill agents get depends on it: service, model in use, how often.
    pub skill: bool,
    /// The service in use: get a connection to it ready.
    pub provider: bool,
}

pub const SPEEDS: [f32; 6] = [0.8, 0.9, 1.0, 1.1, 1.25, 1.5];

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
    /// The menu has said "You're all set" once, after setup.
    pub all_set_shown: bool,
    /// yap added itself to Login Items once. If the user removes it, it stays removed.
    pub login_item_added: bool,
    /// The version whose update note was shown last. Empty before 0.3.8.
    pub noted: String,
    /// Lower other apps' sound while yap speaks. Off until the user turns it on, since
    /// macOS asks for permission the first time.
    pub lower_others: bool,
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
            all_set_shown: false,
            login_item_added: false,
            noted: String::new(),
            lower_others: false,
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

    /// yap has only just been installed: it hasn't shown itself or added itself to Login
    /// Items yet.
    pub fn is_new(&self) -> bool {
        !self.welcomed && !self.login_item_added && self.noted.is_empty()
    }

    /// Apply a patch. Speeds outside 0.5–2 are brought in range; an empty model or voice
    /// is refused.
    pub fn apply(&mut self, patch: Patch) -> Result<Changed> {
        let before = self.clone();
        if let Some(v) = patch.sound {
            self.sound = v;
        }
        if let Some(p) = patch.provider {
            self.provider = p;
        }
        if let Some(v) = patch.speed {
            if !v.is_finite() {
                return Err(Error::Invalid("speed must be a number".into()));
            }
            self.speed = v.clamp(0.5, 2.0);
        }
        if let Some(v) = patch.how_often {
            self.how_often = v;
        }
        if let Some(v) = patch.welcomed {
            self.welcomed = v;
        }
        if let Some(v) = patch.all_set_shown {
            self.all_set_shown = v;
        }
        if let Some(v) = patch.login_item_added {
            self.login_item_added = v;
        }
        if let Some(v) = patch.noted {
            self.noted = v;
        }
        if before.is_new() && !self.is_new() {
            // The first start: everything is new, so nothing is news.
            self.noted = crate::VERSION.into();
        }
        if let Some(v) = patch.lower_others {
            self.lower_others = v;
        }
        let service = patch.service.unwrap_or(self.provider);
        let choice = self.choice_mut(service);
        if let Some(m) = patch.model {
            let m = m.trim();
            if m.is_empty() {
                return Err(Error::Invalid("model can't be empty".into()));
            }
            choice.model = m.into();
        }
        if let Some(v) = patch.voice {
            let v = v.trim();
            if v.is_empty() {
                return Err(Error::Invalid("voice can't be empty".into()));
            }
            if v != choice.voice {
                choice.voice = v.into();
                choice.voice_name.clear();
            }
        }
        if let Some(n) = patch.voice_name {
            choice.voice_name = n.trim().into();
        }
        Ok(Changed {
            skill: before.sound != self.sound
                || before.provider != self.provider
                || before.how_often != self.how_often
                || before.choice(self.provider).model != self.choice(self.provider).model,
            provider: before.provider != self.provider,
        })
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
    fn a_patch_changes_only_what_it_names() {
        let mut s = Settings::default();
        let changed = s
            .apply(Patch {
                service: Some(ProviderId::Fish),
                voice: Some(" abc ".into()),
                voice_name: Some("Ada".into()),
                speed: Some(9.0),
                ..Patch::default()
            })
            .unwrap();
        assert_eq!(s.fish.voice, "abc");
        assert_eq!(s.fish.voice_name, "Ada");
        assert_eq!(s.speed, 2.0);
        assert_eq!(s.provider, ProviderId::Elevenlabs);
        assert_eq!(changed, Changed::default(), "nothing agents hear changed");

        let changed = s
            .apply(Patch {
                provider: Some(ProviderId::Fish),
                ..Patch::default()
            })
            .unwrap();
        assert!(changed.skill && changed.provider);
        // A new voice id drops the old name.
        s.apply(Patch {
            voice: Some("xyz".into()),
            ..Patch::default()
        })
        .unwrap();
        assert_eq!(s.fish.voice_name, "");
        assert!(
            s.apply(Patch {
                model: Some(" ".into()),
                ..Patch::default()
            })
            .is_err()
        );
        assert!(serde_json::from_str::<Patch>(r#"{"volume":3}"#).is_err());
    }

    #[test]
    fn someone_new_has_no_news() {
        let mut s = Settings::default();
        assert!(s.is_new() && crate::notes::unseen(&s).is_none());
        s.apply(serde_json::from_str(r#"{"login_item_added":true}"#).unwrap())
            .unwrap();
        assert_eq!(s.noted, crate::VERSION);
        assert!(crate::notes::unseen(&s).is_none());

        // Someone who has been here since before notes keeps theirs until it is shown.
        let mut s: Settings = toml::from_str("login_item_added = true").unwrap();
        s.apply(serde_json::from_str(r#"{"welcomed":true}"#).unwrap())
            .unwrap();
        assert_eq!(s.noted, "");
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
