//! What agents are told about their voice: the skill text (sent as MCP instructions and
//! written as SKILL.md) and the `speak` tool's description.
//!
//! yap never decides what an agent says. It explains the channel and what's happening
//! on it, and the agent judges how to talk.

use crate::pace::{Language, language};
use crate::settings::{HowOften, ProviderId, Settings};

/// Which inline markup a model understands. Markup in the wrong style is read aloud,
/// so the agent is told about exactly one style, or none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Markup {
    /// ElevenLabs v3 and v4: `[laughs]`, `[whispers]`, `[excited]`.
    ElevenTags,
    /// Fish S2: `[excited]` at the start of a sentence, `[break]`.
    FishS2,
    /// Fish S3 / Drama 3: `[direction]`, `<emphasis>…</emphasis>`, `[pause]`.
    FishS3,
    /// Gemini 2.5 / 3.1 TTS: `[sigh]`, `[short pause]`.
    Gemini,
    /// MiniMax speech: `(laughs)`, `(sighs)`.
    MiniMax,
    /// Plain text only.
    None,
}

impl Markup {
    pub fn for_model(provider: ProviderId, model: &str) -> Self {
        let m = model.to_ascii_lowercase();
        match provider {
            ProviderId::Elevenlabs => eleven(&m),
            ProviderId::Fish => fish(&m),
            ProviderId::Openrouter => {
                let (family, name) = m.split_once('/').unwrap_or(("", m.as_str()));
                match family {
                    "elevenlabs" => eleven(&name.replace('-', "_")),
                    "fish-audio" => fish(name),
                    "google" if name.contains("tts") && !name.contains("3.8") => Markup::Gemini,
                    "minimax" => Markup::MiniMax,
                    _ => Markup::None,
                }
            }
        }
    }

    fn guide(self) -> &'static str {
        match self {
            Markup::ElevenTags => {
                "Your voice understands audio tags in square brackets, placed where the change happens: \
                 [laughs] [sighs] [whispers] [excited] [curious] [relieved] [sarcastic] [clears throat]. \
                 Pause with ... or a dash. In other languages keep the tags in English."
            }
            Markup::FishS2 => {
                "Your voice understands a direction in square brackets at the start of a sentence, \
                 like [excited], [whispering], [soft tone] or [sighing]. \
                 Pause with [break] or [long-break]. Keep tags in English."
            }
            Markup::FishS3 => {
                "Your voice understands a direction in square brackets, like [calm] or [laughing], \
                 sounds like [sigh] [laugh] [breath], pauses with [pause], and paired tags such as \
                 <emphasis>word</emphasis>, <whisper>…</whisper> and <slow>…</slow>."
            }
            Markup::Gemini => {
                "Your voice understands sounds and pauses in square brackets: [sigh] [laughing] [uhm] \
                 [whispering] [short pause] [long pause]. Put emotion in style, not in tags."
            }
            Markup::MiniMax => {
                "Your voice understands sounds in round brackets: (laughs) (chuckle) (sighs) (breath)."
            }
            Markup::None => {
                "Your voice reads plain text only. Don't write tags in brackets: they would be read out. \
                 Shape the delivery with punctuation: commas and ... for pauses, short sentences for pace."
            }
        }
    }
}

fn eleven(model: &str) -> Markup {
    if model.contains("v3") || model.contains("v4") {
        Markup::ElevenTags
    } else {
        Markup::None
    }
}

fn fish(model: &str) -> Markup {
    if model.starts_with("s1") {
        Markup::None
    } else if model.starts_with("s2") {
        Markup::FishS2
    } else {
        Markup::FishS3
    }
}

/// How an English line is said when the agent gives no style. Left alone, expressive voices
/// perform a status update. Picked by ear against "low-key, even", which made ElevenLabs
/// whisper and sigh and Fish sound flat. Chinese goes without: Fish sounds the same either
/// way, and ElevenLabs sometimes says a whole sentence twice.
const EVERYDAY: &str = "casual, even and low-key, like a coworker at the next desk";

/// The direction to put before `text` on a model that reads them in square brackets.
pub fn direction<'a>(markup: Markup, text: &str, style: Option<&'a str>) -> Option<&'a str> {
    if !matches!(markup, Markup::ElevenTags | Markup::FishS2 | Markup::FishS3) {
        return None;
    }
    if let Some(given) = style.map(str::trim).filter(|s| !s.is_empty()) {
        return Some(given);
    }
    let text = text.trim_start();
    let plain = language(text) == Language::Latin
        // The line opens with a direction of its own.
        && !text.starts_with(['[', '<'])
        && !(markup == Markup::ElevenTags && too_short(text));
    plain.then_some(EVERYDAY)
}

/// After a direction, ElevenLabs v4 now and then says a short opening, or a whole short line,
/// twice: "Done. Done." With more words than this it did so once in 135 tries.
fn too_short(text: &str) -> bool {
    const PAUSES: &[char] = &[',', '.', '!', '?', ':', ';', '…', '—'];
    let opening = text.split(PAUSES).next().unwrap_or_default();
    opening.trim().len() < 20 || text.trim().len() < 60
}

/// Whether `style` reaches the voice for this model.
pub fn style_works(provider: ProviderId, model: &str) -> bool {
    match provider {
        // Sent as a leading tag on models that read tags.
        ProviderId::Elevenlabs => Markup::for_model(provider, model) == Markup::ElevenTags,
        ProviderId::Fish => Markup::for_model(provider, model) != Markup::None,
        // OpenRouter passes it on as `instructions` where the model takes them; the
        // catalog knows which, so be modest here.
        ProviderId::Openrouter => {
            let m = model.to_ascii_lowercase();
            m.starts_with("fish-audio/") || m.starts_with("google/") || m.starts_with("qwen")
        }
    }
}

pub(crate) fn how_often(h: HowOften) -> (&'static str, &'static str) {
    match h {
        HowOften::Chatty => (
            "Chatty",
            "Speak after most turns where you did real work: a short wrap-up, plus anything you need from the user.",
        ),
        HowOften::Balanced => (
            "Balanced",
            "Speak when a colleague would walk over: you finished work the user was waiting on, you need a \
             decision, or you found something surprising or risky. Stay quiet for quick answers and routine steps.",
        ),
        HowOften::Quiet => (
            "Quiet",
            "Speak only when you need the user: a question, a blocker, or something that must not wait.",
        ),
    }
}

/// What the voice in use understands: its markup and whether `style` works. The last
/// section of the skill, and what an agent is told again if the voice changes mid-session
/// (see `guide`).
pub fn voice(settings: &Settings) -> String {
    let provider = settings.provider;
    let model = &settings.choice(provider).model;
    let style = if style_works(provider, model) {
        "style sets the tone of a whole line, like \"calm\" or \"warm and upbeat\"."
    } else {
        "style has no effect with this voice; leave it out."
    };
    let markup = Markup::for_model(provider, model);
    let guide = markup.guide();
    if markup == Markup::None {
        return format!("{guide}\n{style}");
    }
    // Agents used none of it, and a demo that used it in every line was too much to live
    // with. The words do most of the work.
    format!(
        "Most lines need no direction: natural words carry the tone. Add one only when the \
         moment calls for it.\n{guide}\n{style}"
    )
}

/// The longest first line Codex passes on while a server's tools are hidden.
#[cfg(test)]
const LEAD_MAX: usize = 250;

/// One line that stands on its own: when to use the voice, and with which tool. Many agents
/// hide MCP tools until searched for and show only a line about them: Codex the first line
/// of the instructions, others the skill's description. So this is that line, in both
/// places and in each agent's global instructions (see `agents`).
///
/// It names a moment and an action. "Speak when a colleague would walk over" read well but
/// was passed over in Codex with a lot else in its context; this wasn't.
pub fn lead(settings: &Settings) -> String {
    const SAY: &str = "out loud with yap's speak tool (hidden? find it with tool search)";
    if !settings.sound {
        return "yap gives you a voice, but the user has turned its sound off. Don't call speak \
                unless they ask you to talk."
            .into();
    }
    match settings.how_often {
        HowOften::Chatty => format!(
            "Before you end a turn where you did real work or need something from the user, tell them {SAY}. \
             Stay silent if another agent gave you the work."
        ),
        HowOften::Balanced => format!(
            "Before you end a turn with a question, a surprise, or finished work that took a while, \
             tell the user {SAY}. Stay silent for quick answers, small edits and work another agent gave you."
        ),
        HowOften::Quiet => format!(
            "Before you end a turn that needs the user (a question, a blocker, something that can't \
             wait), tell them {SAY}. Otherwise, or if another agent gave you the work, stay silent."
        ),
    }
}

/// The whole skill, for the settings in force now.
pub fn skill(settings: &Settings) -> String {
    let (often_name, often) = how_often(settings.how_often);
    let lead = lead(settings);
    format!(
        "{lead}

# You have a voice now

yap is not text-to-speech for your replies. It is a new channel to the user: your voice,
in the room with them, even when they are not looking at the screen.

Use it together with the chat, files and pages: say the gist out loud while the detail
waits on screen.

## Talking well
- Lead with what matters. A listener can't scroll back.
- Keep a line short: about 15 seconds at most. Pick the one thing that matters and leave
  the rest on screen. A list of everything you did is a report.
- Talk like an ordinary colleague on an ordinary day: short, plain statements in everyday
  words. Say what happened and what you need, then stop.
  Stiff: \"导出问题已修复，测试已全部通过，请确认是否合并。\"
  Too much: \"导出那个问题总算找到了，原来是日期格式写错了！\"
  Right: \"导出的问题修好了，是日期格式写错了。测试过了，可以合吗？\"
  Right: \"The export bug is fixed. It was a wrong date format. OK to merge?\"
- No drama: no build-up, no \"finally\" or \"turns out\", no exclamation marks, no jokes.
- Names, numbers, paths and code are easier to read than to hear.
- If you need an answer, end on the question.
- Speak the language the user writes to you in.
- Never say secrets, keys or tokens.

## How often: {often_name}
{often}
This is the user's hint. You still decide when something is worth saying.

## One voice, many hands
- The user may have several agents working at once. You all share one voice and one queue,
  and to the user it should sound like one assistant keeping them posted, not a crowd.
- Did another agent give you this work? Stay silent and put what matters in your result:
  that agent tells the user.
- Lead with what the line is about, not with who you are: \"The web migration ran. Two tables
  conflict and I need you to pick one.\" Name the project or task when the user could
  wonder which one you mean; if you don't, yap names it when the speaker changes.
- Mark what kind of line it is: kind \"question\" when you need an answer, \"update\" for
  progress, \"result\" otherwise. Questions go first; an update that waits too long is
  dropped, and a newer update replaces your older one, so updates never arrive stale.
- When others are waiting, say less: fold several points into one line.

## Knowing what was heard
- Every speak result names your line's id and tells you what became of your earlier lines:
  heard, stopped by the user, withdrawn, replaced, or dropped as stale.
- A line that was never heard: say it again, shorter, if it still matters.
- If the user stopped you, take the hint: say less, or write it instead.
- voice_status shows what's playing, your lines still waiting, who else is waiting, and when
  the user last pressed stop. Check it after a long stretch of work, not before every line.

## How your voice works
- speak returns at once and plays in the background. Say the gist as soon as you know it;
  you don't have to finish the work first.
- Several speak calls from you play back to back, so you can start with the point and add to it.
- Things changed before a line was heard? speak again with replaces set to its id: the new
  line takes its place, or cuts it off if it is playing. replaces \"all\" replaces everything
  of yours still playing or waiting. unsay takes lines back without saying anything new.

## Your voice
{}
",
        voice(settings)
    )
}

/// The MCP tools yap serves.
pub const TOOLS: &[&str] = &["speak", "unsay", "voice_status"];

/// The `speak` tool's description: short, because the skill carries the detail.
pub const SPEAK_DESCRIPTION: &str = "Say something out loud to the user. Talk like a colleague across the desk, \
not a status report: the one thing that matters, in everyday words that flow, about 15 seconds at most, no markdown, code, paths or URLs. Returns at once and plays in the background; \
the result gives the line's id, says if you're queued behind another agent, and what became of your earlier lines.";

pub const UNSAY_DESCRIPTION: &str = "Take back your own lines that haven't been heard yet: one by id, or all of them \
if no id is given. A line that is playing is cut off.";

pub const STATUS_DESCRIPTION: &str = "See the voice from where you stand: what is playing, your lines still waiting \
(with their text), which other agents are waiting, what became of your earlier lines, and when the user last pressed stop.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::VoiceChoice;

    #[test]
    fn markup_follows_the_model() {
        use Markup::*;
        let cases = [
            (ProviderId::Elevenlabs, "eleven_v4_turbo", ElevenTags),
            (
                ProviderId::Elevenlabs,
                "eleven_v3_conversational",
                ElevenTags,
            ),
            (ProviderId::Elevenlabs, "eleven_flash_v2_5", None),
            (ProviderId::Elevenlabs, "eleven_multilingual_v2", None),
            (ProviderId::Fish, "s3-pro", FishS3),
            (ProviderId::Fish, "s2-pro", FishS2),
            (ProviderId::Fish, "s1", None),
            (ProviderId::Openrouter, "elevenlabs/eleven-v3", ElevenTags),
            (ProviderId::Openrouter, "elevenlabs/eleven-flash-v2.5", None),
            (ProviderId::Openrouter, "fish-audio/s2-pro", FishS2),
            (
                ProviderId::Openrouter,
                "google/gemini-2.5-flash-tts",
                Gemini,
            ),
            (ProviderId::Openrouter, "google/gemini-3.8-tts", None),
            (ProviderId::Openrouter, "minimax/speech-2.8-hd", MiniMax),
            (ProviderId::Openrouter, "qwen/qwen3-tts-1.7b", None),
        ];
        for (p, m, want) in cases {
            assert_eq!(Markup::for_model(p, m), want, "{m}");
        }
    }

    #[test]
    fn an_english_line_without_a_style_is_said_plainly() {
        use Markup::{ElevenTags, FishS2, FishS3};
        let line = "The build tool is upgraded, and builds take under a minute now.";
        for m in [ElevenTags, FishS2, FishS3] {
            assert_eq!(direction(m, line, None), Some(EVERYDAY));
            assert_eq!(direction(m, line, Some(" ")), Some(EVERYDAY));
            assert_eq!(direction(m, line, Some("warm ")), Some("warm"));
            assert_eq!(direction(m, "[whispers] The build is up.", None), None);
            assert_eq!(direction(m, "导出的问题修好了，可以合吗？", None), None);
        }
        assert_eq!(
            direction(
                ElevenTags,
                "Done. The build tool is upgraded, and builds take under a minute.",
                None
            ),
            None
        );
        assert_eq!(
            direction(FishS3, "Done. The build is up.", None),
            Some(EVERYDAY)
        );
        // Read aloud by a model that doesn't know it.
        assert_eq!(direction(Markup::None, line, Some("warm")), None);
    }

    #[test]
    fn the_first_line_says_when_to_speak_and_survives_every_cut() {
        for how_often in [HowOften::Chatty, HowOften::Balanced, HowOften::Quiet] {
            for provider in [ProviderId::Elevenlabs, ProviderId::Fish] {
                let mut s = Settings {
                    how_often,
                    provider,
                    ..Settings::default()
                };
                let text = skill(&s);
                let first = text.lines().next().unwrap();
                assert!(first.contains("yap's speak tool"), "{first}");
                assert!(first.chars().count() <= LEAD_MAX, "{first}");
                // Claude Code cuts a server's instructions here.
                assert!(text.chars().count() <= 4096, "{}", text.chars().count());

                s.sound = false;
                assert!(skill(&s).lines().next().unwrap().contains("sound off"));
            }
        }
    }

    #[test]
    fn the_skill_matches_the_settings() {
        let mut s = Settings::default();
        let text = skill(&s);
        assert!(text.contains("## How often: Balanced"));
        assert!(text.contains("[laughs]"));
        assert!(text.contains("style sets the tone"));

        s.elevenlabs = VoiceChoice::new("eleven_flash_v2_5", "x");
        s.how_often = HowOften::Quiet;
        let text = skill(&s);
        assert!(text.contains("## How often: Quiet"));
        assert!(text.contains("plain text only"));
        assert!(!text.contains("[laughs]"));
        assert!(text.contains("style has no effect"));
    }
}
