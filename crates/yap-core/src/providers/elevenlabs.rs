//! ElevenLabs, direct: streams raw PCM so sound starts on the first bytes.

use serde_json::json;

use super::{AudioResponse, Services, SpeechRequest, Voice, byte_stream, send};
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
        let page: serde_json::Value = send(NAME, req)
            .await?
            .json()
            .await
            .map_err(|e| Error::network(NAME, e))?;
        for v in page["voices"].as_array().into_iter().flatten() {
            let labels = &v["labels"];
            let description = [
                &labels["accent"],
                &labels["gender"],
                if labels["descriptive"].is_null() {
                    &labels["description"]
                } else {
                    &labels["descriptive"]
                },
            ]
            .iter()
            .filter_map(|l| l.as_str())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
            out.push(Voice {
                id: v["voice_id"].as_str().unwrap_or_default().into(),
                name: v["name"].as_str().unwrap_or_default().into(),
                description,
                preview: v["preview_url"].as_str().map(Into::into),
            });
        }
        match page["next_page_token"].as_str() {
            Some(t) if page["has_more"].as_bool() == Some(true) && !t.is_empty() => {
                token = Some(t.into())
            }
            _ => return Ok(out),
        }
    }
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
