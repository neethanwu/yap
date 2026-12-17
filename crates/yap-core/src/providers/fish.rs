//! Fish Audio, direct. Fish has no model list, so its models ship with yap.

use serde_json::json;

use super::{AudioResponse, Services, SpeechRequest, Voice, byte_stream, send};
use crate::audio::AudioFormat;
use crate::error::{Error, Result};

const NAME: &str = "Fish Audio";

pub async fn synthesize(s: &Services, req: &SpeechRequest<'_>) -> Result<AudioResponse> {
    let model = if req.choice.model.is_empty() {
        "s3-pro"
    } else {
        &req.choice.model
    };
    // Fish reads a bracketed direction at the start as the delivery for the line.
    let text = match req.style.map(str::trim).filter(|s| !s.is_empty()) {
        Some(style) => format!("[{style}] {}", req.text),
        None => req.text.to_string(),
    };
    let mut body = json!({
        "text": text,
        "format": "mp3",
        "mp3_bitrate": 128,
        "latency": "low",
        "prosody": { "speed": req.speed },
    });
    if !req.choice.voice.is_empty() {
        body["reference_id"] = json!(req.choice.voice);
    }
    let res = send(
        NAME,
        s.client
            .post(format!("{}/v1/tts", s.endpoints.fish))
            .bearer_auth(req.key)
            .header("model", model)
            .json(&body),
    )
    .await?;
    Ok(AudioResponse {
        format: AudioFormat::Mp3,
        body: byte_stream(res),
    })
}

/// The user's own voices.
pub async fn voices(s: &Services, key: &str) -> Result<Vec<Voice>> {
    page(s, key, &[("page_size", "100"), ("self", "true")]).await
}

/// Fish's library. Without a query: voices Fish has licensed from their owners, so the
/// first list never offers someone's cloned voice. A search, most used first, reaches
/// the whole community library.
pub async fn library(s: &Services, key: &str, query: Option<&str>) -> Result<Vec<Voice>> {
    match query.map(str::trim).filter(|q| !q.is_empty()) {
        Some(q) => {
            page(
                s,
                key,
                &[("page_size", "30"), ("title", q), ("sort_by", "task_count")],
            )
            .await
        }
        None => page(s, key, &[("page_size", "60"), ("licensed", "true")]).await,
    }
}

async fn page(s: &Services, key: &str, query: &[(&str, &str)]) -> Result<Vec<Voice>> {
    let j: serde_json::Value = send(
        NAME,
        s.client
            .get(format!("{}/model", s.endpoints.fish))
            .bearer_auth(key)
            .query(query),
    )
    .await?
    .json()
    .await
    .map_err(|e| Error::network(NAME, e))?;
    Ok(j["items"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| Voice {
            id: v["_id"].as_str().unwrap_or_default().into(),
            name: v["title"].as_str().unwrap_or_default().trim().into(),
            description: v["description"]
                .as_str()
                .unwrap_or_default()
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .chars()
                .take(80)
                .collect(),
            language: v["languages"]
                .as_array()
                .map(|l| {
                    l.iter()
                        .filter_map(|x| x.as_str())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .filter(|l| !l.is_empty()),
            preview: v["samples"][0]["audio"].as_str().map(Into::into),
            ..Voice::default()
        })
        .collect())
}

pub async fn check_key(s: &Services, key: &str) -> Result<()> {
    page(s, key, &[("page_size", "1"), ("self", "true")])
        .await
        .map(|_| ())
}
