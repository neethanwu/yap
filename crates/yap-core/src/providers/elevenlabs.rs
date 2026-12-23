//! ElevenLabs, direct: streams raw PCM so sound starts on the first bytes.

use serde_json::json;

use super::{
    AudioResponse, Browse, LiveModel, PAGE, Services, Sort, SpeechRequest, UseCase, Voice,
    byte_stream, send,
};
use crate::audio::AudioFormat;
use crate::error::{Error, Result};
use crate::pace;
use crate::settings::ProviderId;
use crate::skill::{Markup, direction};

const NAME: &str = "ElevenLabs";
const SAMPLE_RATE: u32 = 24000;

pub async fn synthesize(s: &Services, req: &SpeechRequest<'_>) -> Result<AudioResponse> {
    if req.choice.voice.is_empty() {
        return Err(Error::MissingVoice(ProviderId::Elevenlabs));
    }
    let model = if req.choice.model.is_empty() {
        "eleven_v4_turbo"
    } else {
        &req.choice.model
    };
    let url = format!(
        "{}/v1/text-to-speech/{}/stream",
        s.endpoints.elevenlabs, req.choice.voice
    );
    // Models that read audio tags take the line's style as a leading tag.
    let markup = Markup::for_model(ProviderId::Elevenlabs, model);
    let text = match direction(markup, req.text, req.style) {
        Some(style) => format!("[{style}] {}", req.text),
        None => req.text.to_string(),
    };
    // The v4 models take a speed and ignore it; the others accept 0.7–1.2.
    let range = (!model.starts_with("eleven_v4")).then_some((0.7, 1.2));
    let (speed, speed_left) = pace::split(req.speed, range);
    let mut body = json!({ "text": text, "model_id": model });
    if let Some(speed) = speed {
        body["voice_settings"] = json!({ "speed": speed });
    }
    let res = send(
        NAME,
        s.client
            .post(url)
            .query(&[("output_format", format!("pcm_{SAMPLE_RATE}"))])
            .header("xi-api-key", req.key)
            .json(&body),
    )
    .await?;
    Ok(AudioResponse {
        format: AudioFormat::Pcm16 {
            sample_rate: SAMPLE_RATE,
            channels: 1,
        },
        body: byte_stream(res),
        speed_left,
    })
}

/// All of the user's voices, every page.
pub async fn voices(s: &Services, key: &str) -> Result<Vec<Voice>> {
    let mut out = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut req = s
            .client
            .get(format!("{}/v2/voices", s.endpoints.elevenlabs))
            .header("xi-api-key", key)
            .query(&[("page_size", "100")]);
        if let Some(t) = &token {
            req = req.query(&[("next_page_token", t)]);
        }
        let page = get_json(req).await?;
        out.extend(
            page["voices"]
                .as_array()
                .into_iter()
                .flatten()
                .map(own_voice),
        );
        match page["next_page_token"].as_str() {
            Some(t) if page["has_more"].as_bool() == Some(true) && !t.is_empty() => {
                token = Some(t.into())
            }
            _ => return Ok(out),
        }
    }
}

async fn get_json(req: reqwest::RequestBuilder) -> Result<serde_json::Value> {
    send(NAME, req)
        .await?
        .json()
        .await
        .map_err(|e| Error::network(NAME, e))
}

fn text(v: &serde_json::Value) -> Option<String> {
    v.as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(tidy)
}

/// ElevenLabs labels are lower case with underscores: "middle_aged", "american".
fn tidy(s: &str) -> String {
    let s = s.replace('_', " ");
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => s,
    }
}

/// ElevenLabs' own voices are named like "Bella - Professional, Bright, Warm": the name,
/// and what it sounds like.
fn split_name(full: &str) -> (String, Option<String>) {
    match full.split_once(" - ") {
        Some((name, about)) if !name.trim().is_empty() && !about.trim().is_empty() => {
            (name.trim().into(), Some(about.trim().into()))
        }
        _ => (full.trim().into(), None),
    }
}

/// A voice in the user's account.
fn own_voice(v: &serde_json::Value) -> Voice {
    let labels = &v["labels"];
    let (name, about) = split_name(v["name"].as_str().unwrap_or_default());
    Voice {
        id: v["voice_id"].as_str().unwrap_or_default().into(),
        name,
        description: about
            .or_else(|| text(&labels["descriptive"]))
            .or_else(|| text(&labels["description"]))
            .unwrap_or_default(),
        accent: text(&labels["accent"]),
        gender: text(&labels["gender"]),
        language: text(&labels["language"]),
        age: text(&labels["age"]),
        use_case: use_case_label(&labels["use_case"]),
        uses: None,
        preview: v["preview_url"].as_str().map(Into::into),
        owner: None,
    }
}

/// ElevenLabs' labels and filters say "middle_aged" and "narrative_story".
fn use_case(u: UseCase) -> &'static str {
    match u {
        UseCase::Conversational => "conversational",
        UseCase::Narration => "narrative_story",
        UseCase::Characters => "characters_animation",
        UseCase::Educational => "informative_educational",
        UseCase::SocialMedia => "social_media",
    }
}

/// "narrative_story" → "Narration": the names the panel's filter uses.
fn use_case_label(v: &serde_json::Value) -> Option<String> {
    let raw = v.as_str()?;
    Some(
        match raw {
            "conversational" => "Conversational",
            "narrative_story" => "Narration",
            "characters_animation" => "Characters",
            "informative_educational" => "Educational",
            "social_media" => "Social media",
            _ => return text(v),
        }
        .into(),
    )
}

/// The filters both of ElevenLabs' lists take.
fn filters(browse: &Browse) -> Vec<(&'static str, String)> {
    let mut q = Vec::new();
    if let Some(g) = &browse.gender {
        q.push(("gender", g.clone()));
    }
    if let Some(a) = &browse.age {
        q.push(("age", a.clone()));
    }
    if let Some(l) = &browse.language {
        q.push(("language", l.clone()));
    }
    if let Some(u) = browse.use_case {
        q.push(("use_cases", use_case(u).into()));
    }
    q
}

/// ElevenLabs' own voices, or the shared library in another order, filtered or searched.
pub async fn library(
    s: &Services,
    key: &str,
    query: Option<&str>,
    browse: &Browse,
) -> Result<Vec<Voice>> {
    let search = query.map(str::trim).filter(|q| !q.is_empty());
    if browse.sort == Sort::Official && search.is_none() {
        // ElevenLabs' own voices are few: one page holds them all.
        if browse.page > 0 {
            return Ok(Vec::new());
        }
        let page = get_json(
            s.client
                .get(format!("{}/v2/voices", s.endpoints.elevenlabs))
                .header("xi-api-key", key)
                .query(&[("page_size", "100"), ("voice_type", "default")])
                .query(&filters(browse)),
        )
        .await?;
        return Ok(page["voices"]
            .as_array()
            .into_iter()
            .flatten()
            .map(own_voice)
            .collect());
    }
    let sort = match browse.sort {
        Sort::Trending => "trending",
        Sort::Popular => "cloned_by_count",
        Sort::Newest => "created_date",
        // A search in "Official" ranks by what is used, since the search reaches past
        // ElevenLabs' own voices.
        Sort::Official => "trending",
    };
    let mut req = s
        .client
        .get(format!("{}/v1/shared-voices", s.endpoints.elevenlabs))
        .header("xi-api-key", key)
        .query(&[
            ("page_size", PAGE.to_string()),
            ("page", browse.page.to_string()),
            ("sort", sort.into()),
        ])
        .query(&filters(browse));
    if let Some(q) = search {
        req = req.query(&[("search", q)]);
    }
    let page = get_json(req).await?;
    Ok(page["voices"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            let (name, about) = split_name(v["name"].as_str().unwrap_or_default());
            Voice {
                id: v["voice_id"].as_str().unwrap_or_default().into(),
                name,
                description: about
                    .or_else(|| text(&v["descriptive"]))
                    .or_else(|| text(&v["description"]).map(|d| d.chars().take(80).collect()))
                    .unwrap_or_default(),
                accent: text(&v["accent"]),
                gender: text(&v["gender"]),
                language: text(&v["language"]),
                age: text(&v["age"]),
                use_case: use_case_label(&v["use_case"]),
                uses: v["cloned_by_count"].as_u64(),
                preview: v["preview_url"].as_str().map(Into::into),
                owner: v["public_owner_id"].as_str().map(Into::into),
            }
        })
        .collect())
}

pub async fn voice_name(s: &Services, key: &str, id: &str) -> Result<String> {
    let v = get_json(
        s.client
            .get(format!("{}/v1/voices/{id}", s.endpoints.elevenlabs))
            .header("xi-api-key", key),
    )
    .await?;
    Ok(split_name(v["name"].as_str().unwrap_or_default()).0)
}

/// Add a shared voice to the user's voices. Returns its id there.
pub async fn add_shared(
    s: &Services,
    key: &str,
    owner: &str,
    id: &str,
    name: &str,
) -> Result<String> {
    let j = get_json(
        s.client
            .post(format!(
                "{}/v1/voices/add/{owner}/{id}",
                s.endpoints.elevenlabs
            ))
            .header("xi-api-key", key)
            .json(&json!({ "new_name": name })),
    )
    .await?;
    Ok(j["voice_id"].as_str().unwrap_or(id).to_string())
}

/// Every model that speaks.
pub async fn models(s: &Services, key: &str) -> Result<Vec<LiveModel>> {
    let j = get_json(
        s.client
            .get(format!("{}/v1/models", s.endpoints.elevenlabs))
            .header("xi-api-key", key),
    )
    .await?;
    Ok(j.as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["can_do_text_to_speech"].as_bool() != Some(false))
        .filter_map(|m| {
            Some(LiveModel {
                id: m["model_id"].as_str()?.to_string(),
                name: m["name"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect())
}

pub async fn check_key(s: &Services, key: &str) -> Result<()> {
    send(
        NAME,
        s.client
            .get(format!("{}/v2/voices", s.endpoints.elevenlabs))
            .header("xi-api-key", key)
            .query(&[("page_size", "1")]),
    )
    .await
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_carry_what_the_voice_sounds_like() {
        assert_eq!(
            split_name("Bella - Professional, Bright, Warm"),
            ("Bella".into(), Some("Professional, Bright, Warm".into()))
        );
        assert_eq!(split_name("my voice 1"), ("my voice 1".into(), None));
        assert_eq!(split_name("Jean-Luc"), ("Jean-Luc".into(), None));
    }
}
