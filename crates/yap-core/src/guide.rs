//! Keeping open sessions up to date. An agent reads the skill once, when its session
//! starts. When something in it changes later, the answer to the session's next line says
//! so, once, and points to the skill, which yap has rewritten by then. Otherwise nothing
//! is added.
//!
//! The answer states what changed and leaves the instructions to the skill. Agents are
//! right to distrust orders in a tool's output: told there how to talk, Claude Code refused
//! and complained to the user. Told that the skill changed, it read the skill.
//!
//! `yap mcp` lives as long as its session, so after an update it still runs the old
//! version. It only keeps [`Known`] and hands it back; what changed, and how to say so,
//! is decided here, in the yap that is running now.

use serde::{Deserialize, Serialize};

use crate::settings::{HowOften, Settings};
use crate::skill::{self, Markup};

/// Goes up by one when the skill changes how agents talk, not for a typo or a nicer
/// sentence: every open session that speaks reads the skill again, about 1000 tokens.
const EDITION: u32 = 1;

/// What a session has been told so far. Never anything the agent said.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Known {
    edition: u32,
    how_often: HowOften,
    /// What the voice can do, not which voice it is.
    voice: String,
}

impl Known {
    /// What the skill tells a session that starts now.
    pub fn now(settings: &Settings) -> Self {
        let provider = settings.provider;
        let model = &settings.choice(provider).model;
        let markup = Markup::for_model(provider, model);
        let style = skill::style_works(provider, model);
        Self {
            edition: EDITION,
            how_often: settings.how_often,
            voice: format!("{markup:?}{}", if style { "+style" } else { "" }),
        }
    }
}

/// News for a session, and what it knows once it has read it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct News {
    pub text: String,
    pub known: Known,
}

/// What changed since a session was told `known`; usually nothing.
pub fn news(settings: &Settings, known: &Known) -> Option<News> {
    let now = Known::now(settings);
    let mut out: Vec<String> = Vec::new();
    // A newer `yap mcp` than this yap has nothing to learn from it.
    if known.edition < now.edition {
        out.push(
            "yap was updated since this session started, and its guide changed. The yap skill \
             has the new version."
                .into(),
        );
    }
    if known.how_often != now.how_often {
        let (name, _) = skill::how_often(settings.how_often);
        out.push(format!(
            "The user changed how often you should speak to {name}. The yap skill says what \
             that means."
        ));
    }
    if known.voice != now.voice {
        out.push(format!(
            "Your voice changed since this session started. From now on: {}",
            skill::voice(settings)
        ));
    }
    (!out.is_empty()).then(|| News {
        text: out.join("\n\n"),
        known: now,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::VoiceChoice;

    #[test]
    fn nothing_changed_is_no_news() {
        let s = Settings::default();
        assert_eq!(news(&s, &Known::now(&s)), None);
    }

    #[test]
    fn a_new_edition_is_told_once() {
        let s = Settings::default();
        let old = Known {
            edition: EDITION - 1,
            ..Known::now(&s)
        };
        let n = news(&s, &old).unwrap();
        assert!(n.text.contains("The yap skill has"), "{}", n.text);
        assert_eq!(news(&s, &n.known), None);
        let newer = Known {
            edition: EDITION + 1,
            ..Known::now(&s)
        };
        assert_eq!(news(&s, &newer), None);
    }

    #[test]
    fn a_setting_the_user_changed_is_told() {
        let mut s = Settings::default();
        let known = Known::now(&s);
        s.how_often = HowOften::Quiet;
        s.elevenlabs = VoiceChoice::new("eleven_flash_v2_5", "x");
        let n = news(&s, &known).unwrap();
        assert!(n.text.contains("speak to Quiet"), "{}", n.text);
        assert!(n.text.contains("plain text only"), "{}", n.text);
        assert!(!n.text.contains("yap was updated"), "{}", n.text);
        assert_eq!(news(&s, &n.known), None);

        // Another voice that can do the same is no news.
        let known = Known::now(&s);
        s.elevenlabs = VoiceChoice::new("eleven_flash_v2_5", "y");
        assert_eq!(news(&s, &known), None);
    }

    #[test]
    fn what_a_session_knows_survives_the_trip() {
        let k = Known::now(&Settings::default());
        let v = serde_json::to_value(&k).unwrap();
        assert_eq!(serde_json::from_value::<Known>(v).unwrap(), k);
    }
}
