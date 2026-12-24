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

/// Changes to how the skill tells agents to talk, oldest first: the heading of the section
/// each one is in, so an agent knows where to look. Not for a typo or a nicer sentence:
/// every open session that speaks reads the skill again, about 1000 tokens. Sessions
/// remember how many they have seen, so never remove one.
const CHANGES: &[&str] = &[];

/// What a session has been told so far. Never anything the agent said.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Known {
    /// How many of `CHANGES`.
    changes: usize,
    how_often: HowOften,
    /// What the voice can do, not which voice it is.
    voice: String,
}

impl Known {
    /// What the skill tells a session that starts now.
    pub fn now(settings: &Settings) -> Self {
        Self::after(settings, CHANGES)
    }

    fn after(settings: &Settings, changes: &[&str]) -> Self {
        let provider = settings.provider;
        let model = &settings.choice(provider).model;
        let markup = Markup::for_model(provider, model);
        let style = skill::style_works(provider, model);
        Self {
            changes: changes.len(),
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
    news_since(settings, known, CHANGES)
}

fn news_since(settings: &Settings, known: &Known, changes: &[&str]) -> Option<News> {
    let now = Known::after(settings, changes);
    let mut out: Vec<String> = Vec::new();
    // None for a `yap mcp` newer than this yap.
    let mut parts: Vec<String> = Vec::new();
    for heading in changes.iter().skip(known.changes) {
        let part = format!("\"{heading}\"");
        if !parts.contains(&part) {
            parts.push(part);
        }
    }
    if !parts.is_empty() {
        out.push(format!(
            "yap was updated since this session started, and this part of its guide changed: \
             {}. The yap skill has the new version.",
            parts.join(", ")
        ));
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
    fn a_change_is_told_once_and_says_where() {
        let s = Settings::default();
        let old = Known::after(&s, &[]);
        let changes = &["Talking well", "Your voice", "Talking well"];
        let n = news_since(&s, &old, changes).unwrap();
        assert_eq!(
            n.text,
            "yap was updated since this session started, and this part of its guide changed: \
             \"Talking well\", \"Your voice\". The yap skill has the new version."
        );
        assert_eq!(news_since(&s, &n.known, changes), None);
        // Only what came after the ones already told.
        let first = Known::after(&s, &changes[..1]);
        let text = news_since(&s, &first, &changes[..2]).unwrap().text;
        assert!(text.contains("changed: \"Your voice\"."), "{text}");
        // A session newer than this yap has nothing to learn from it.
        assert_eq!(news_since(&s, &n.known, &[]), None);
    }

    #[test]
    fn every_change_names_a_section_of_the_skill() {
        let skill = skill::skill(&Settings::default());
        for heading in CHANGES.iter().chain(&["Talking well", "Your voice"]) {
            assert!(skill.contains(&format!("\n## {heading}\n")), "{heading}");
        }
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
