//! What yap says on screen after it updates itself: one line under the menu bar icon, and
//! a little more for whoever clicks it. Built into the app rather than fetched, so what a
//! user reads is covered by the app's own signature.

use serde::Serialize;

use crate::VERSION;
use crate::settings::Settings;
use crate::update::is_newer;

/// What one release has to say. Only for a change people will notice: a release with
/// nothing here updates silently.
struct Note {
    version: &'static str,
    /// What the bubble shows at once. One short line; the bubble has room for about 40
    /// characters.
    line: &'static str,
    /// Finishes `line` once the bubble is open.
    detail: &'static str,
    /// The rest of the news.
    more: &'static [&'static str],
}

/// Newest first.
const NOTES: &[Note] = &[
    Note {
        version: "0.3.9",
        line: "Your Mac can sleep on its own again.",
        detail: "yap was keeping it awake after speaking.",
        more: &[],
    },
    Note {
        version: "0.3.8",
        line: "Only the agent you talk to speaks now.",
        detail: "Agents it starts report to it instead.",
        more: &["Quit yap and it stays closed until you open it."],
    },
];

/// The most paragraphs an open bubble shows.
const MOST: usize = 3;

/// The note to show: the version running now, and what is new since the last note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Update {
    pub version: &'static str,
    pub line: &'static str,
    pub detail: &'static str,
    pub more: Vec<&'static str>,
}

/// The note this user hasn't seen, if there is one. Someone new has nothing to catch up on.
pub fn unseen(settings: &Settings) -> Option<Update> {
    if settings.is_new() {
        return None;
    }
    since(NOTES, &settings.noted, VERSION)
}

/// One note, however many versions went by: the newest leads, older ones add their line.
fn since(notes: &[Note], seen: &str, current: &'static str) -> Option<Update> {
    let mut fresh = notes
        .iter()
        .filter(|n| !is_newer(n.version, current) && is_newer(n.version, seen));
    let newest = fresh.next()?;
    let more = newest.more.iter().copied().chain(fresh.map(|n| n.line));
    Some(Update {
        version: current,
        line: newest.line,
        detail: newest.detail,
        more: more.take(MOST - 1).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOME: &[Note] = &[
        Note {
            version: "0.6.0",
            line: "Six.",
            detail: "",
            more: &["Six more."],
        },
        Note {
            version: "0.5.0",
            line: "Five.",
            detail: "",
            more: &["Five more."],
        },
        Note {
            version: "0.4.0",
            line: "Four.",
            detail: "",
            more: &[],
        },
    ];

    #[test]
    fn several_versions_make_one_note() {
        let n = since(SOME, "0.3.9", "0.6.2").unwrap();
        assert_eq!((n.version, n.line), ("0.6.2", "Six."));
        assert_eq!(n.more, ["Six more.", "Five."], "three paragraphs at most");
        // Before notes existed, nothing was recorded.
        assert_eq!(since(SOME, "", "0.6.2"), Some(n));
    }

    #[test]
    fn a_release_with_nothing_to_say_says_nothing() {
        assert_eq!(since(SOME, "0.6.0", "0.6.1"), None);
        assert_eq!(since(SOME, "0.6.1", "0.6.0"), None, "after going back");
        assert_eq!(
            since(SOME, "0.4.0", "0.5.1").unwrap().line,
            "Five.",
            "not a later version's news"
        );
    }

    #[test]
    fn notes_fit_the_bubble() {
        for n in NOTES {
            assert!(n.line.len() <= 42, "{}", n.line);
        }
        assert!(
            NOTES
                .windows(2)
                .all(|w| is_newer(w[0].version, w[1].version))
        );
    }
}
