//! ElevenLabs, direct: streams raw PCM so sound starts on the first bytes.

use serde_json::json;

use super::{AudioResponse, LiveModel, Services, SpeechRequest, Voice, byte_stream, send};
use crate::audio::AudioFormat;
use crate::error::{Error, Result};
use crate::settings::ProviderId;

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
    let tagged;
    let text = match req.style {
        Some(style)
            if crate::skill::Markup::for_model(ProviderId::Elevenlabs, model)
                == crate::skill::Markup::ElevenTags =>
        {
            tagged = format!("[{}] {}", style.trim(), req.text);
            tagged.as_str()
        }
        _ => req.text,
    };
    let body = json!({
        "text": text,
        "model_id": model,
        // ElevenLabs accepts 0.7–1.2.
        "voice_settings": { "speed": req.speed.clamp(0.7, 1.2) },
    });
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
        preview: v["preview_url"].as_str().map(Into::into),
        owner: None,
    }
}

/// ElevenLabs' own voices, or a search of the shared library.
pub async fn library(s: &Services, key: &str, query: Option<&str>) -> Result<Vec<Voice>> {
    let Some(q) = query.map(str::trim).filter(|q| !q.is_empty()) else {
        let page = get_json(
            s.client
                .get(format!("{}/v2/voices", s.endpoints.elevenlabs))
                .header("xi-api-key", key)
                .query(&[("page_size", "100"), ("voice_type", "default")]),
        )
        .await?;
        return Ok(page["voices"]
            .as_array()
            .into_iter()
            .flatten()
            .map(own_voice)
            .collect());
    };
    let page = get_json(
        s.client
            .get(format!("{}/v1/shared-voices", s.endpoints.elevenlabs))
            .header("xi-api-key", key)
            .query(&[("page_size", "30"), ("search", q)]),
    )
    .await?;
    Ok(page["voices"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| {
            let (name, about) = split_name(v["name"].as_str().unwrap_or_default());
            (v, name, about)
        })
        .map(|(v, name, about)| Voice {
            id: v["voice_id"].as_str().unwrap_or_default().into(),
            name,
            description: about
                .or_else(|| text(&v["descriptive"]))
                .or_else(|| text(&v["use_case"]))
                .unwrap_or_default(),
            accent: text(&v["accent"]),
            gender: text(&v["gender"]),
            language: text(&v["language"]),
            preview: v["preview_url"].as_str().map(Into::into),
            owner: v["public_owner_id"].as_str().map(Into::into),
        })
        .collect())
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
        assert_eq!(split_name("neethan 1"), ("neethan 1".into(), None));
        assert_eq!(split_name("Jean-Luc"), ("Jean-Luc".into(), None));
    }
}
