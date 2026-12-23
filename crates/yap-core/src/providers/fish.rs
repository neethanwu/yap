//! Fish Audio, direct. Fish has no model list, so its models ship with yap.

use serde_json::json;

use super::{
    AudioResponse, Browse, PAGE, Services, Sort, SpeechRequest, UseCase, Voice, byte_stream, send,
};
use crate::audio::AudioFormat;
use crate::error::{Error, Result};
use crate::pace;
use crate::settings::ProviderId;
use crate::skill::{Markup, direction};

const NAME: &str = "Fish Audio";

pub async fn synthesize(s: &Services, req: &SpeechRequest<'_>) -> Result<AudioResponse> {
    let model = if req.choice.model.is_empty() {
        "s3-pro"
    } else {
        &req.choice.model
    };
    // Fish reads a bracketed direction at the start as the delivery for the line.
    let markup = Markup::for_model(ProviderId::Fish, model);
    let text = match direction(markup, req.text, req.style) {
        Some(style) => format!("[{style}] {}", req.text),
        None => req.text.to_string(),
    };
    let (speed, speed_left) = pace::split(req.speed, Some((0.5, 2.0)));
    let mut body = json!({
        "text": text,
        "format": "mp3",
        "mp3_bitrate": 128,
        "latency": "low",
        "prosody": { "speed": speed },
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
        speed_left,
    })
}

/// The user's own voices.
pub async fn voices(s: &Services, key: &str) -> Result<Vec<Voice>> {
    page_of(s, key, &[("page_size", "100"), ("self", "true")]).await
}

/// Fish's own account, whose voices are made for anyone to use.
const OFFICIAL: &str = "d8b0991f96b44e489422ca2ddf0bd31d";

/// Fish's library. The first list is Fish's own voices, so it never offers someone's
/// cloned voice; another order, a filter or a search reaches the community.
pub async fn library(
    s: &Services,
    key: &str,
    query: Option<&str>,
    browse: &Browse,
) -> Result<Vec<Voice>> {
    let page = (browse.page + 1).to_string();
    let size = PAGE.to_string();
    let mut q: Vec<(&str, &str)> = vec![("page_size", &size), ("page_number", &page)];
    q.push((
        "sort_by",
        match browse.sort {
            Sort::Trending => "score",
            Sort::Newest => "created_at",
            Sort::Official | Sort::Popular => "task_count",
        },
    ));
    let text = query.map(str::trim).filter(|q| !q.is_empty());
    if browse.sort == Sort::Official && text.is_none() {
        q.push(("author_id", OFFICIAL));
    }
    if let Some(t) = text {
        q.push(("title", t));
    }
    // Fish's tags: "middle-aged", "character-voice", "social-media".
    let age = browse.age.as_deref().map(|a| a.replace('_', "-"));
    for tag in [browse.gender.as_deref(), age.as_deref()]
        .into_iter()
        .flatten()
        .chain(browse.use_case.map(|u| match u {
            UseCase::Conversational => "conversational",
            UseCase::Narration => "narration",
            UseCase::Characters => "character-voice",
            UseCase::Educational => "educational",
            UseCase::SocialMedia => "social-media",
        }))
    {
        q.push(("tag", tag));
    }
    if let Some(l) = &browse.language {
        q.push(("language", l));
    }
    page_of(s, key, &q).await
}

pub async fn voice_name(s: &Services, key: &str, id: &str) -> Result<String> {
    let j: serde_json::Value = send(
        NAME,
        s.client
            .get(format!("{}/model/{id}", s.endpoints.fish))
            .bearer_auth(key),
    )
    .await?
    .json()
    .await
    .map_err(|e| Error::network(NAME, e))?;
    Ok(j["title"].as_str().unwrap_or_default().trim().into())
}

async fn page_of(s: &Services, key: &str, query: &[(&str, &str)]) -> Result<Vec<Voice>> {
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
        .map(|v| {
            let tags: Vec<&str> = v["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|t| t.as_str())
                .collect();
            voice(v, &tags)
        })
        .collect())
}

/// Uploaders tag freely, sometimes both "male" and "female"; the first tags are the
/// ones they chose first, so a label is read from the first few only.
fn first_tag(tags: &[&str], of: &[(&str, &str)]) -> Option<String> {
    tags.iter()
        .take(4)
        .find_map(|t| of.iter().find(|(k, _)| k == t).map(|(_, v)| (*v).into()))
}

fn voice(v: &serde_json::Value, tags: &[&str]) -> Voice {
    Voice {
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
        gender: first_tag(
            tags,
            &[
                ("female", "Female"),
                ("male", "Male"),
                ("neutral", "Neutral"),
            ],
        ),
        age: first_tag(
            tags,
            &[
                ("young", "Young"),
                ("middle-aged", "Middle aged"),
                ("old", "Old"),
            ],
        ),
        use_case: tags.iter().find_map(|t| {
            [
                ("conversational", "Conversational"),
                ("narration", "Narration"),
                ("storytelling", "Narration"),
                ("character-voice", "Characters"),
                ("educational", "Educational"),
                ("social-media", "Social media"),
            ]
            .iter()
            .find(|(k, _)| k == t)
            .map(|(_, v)| (*v).to_string())
        }),
        uses: v["task_count"].as_u64(),
        ..Voice::default()
    }
}

pub async fn check_key(s: &Services, key: &str) -> Result<()> {
    page_of(s, key, &[("page_size", "1"), ("self", "true")])
        .await
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_come_from_the_first_tags() {
        let v = serde_json::json!({ "_id": "a", "title": " Lin ", "task_count": 1200 });
        let tags = ["female", "young", "narration", "soft", "male"];
        let voice = voice(&v, &tags);
        assert_eq!(voice.name, "Lin");
        assert_eq!(voice.gender.as_deref(), Some("Female"));
        assert_eq!(voice.age.as_deref(), Some("Young"));
        assert_eq!(voice.use_case.as_deref(), Some("Narration"));
        assert_eq!(voice.uses, Some(1200));
        // A gender tagged late is a guess, not a label.
        let late = ["soft", "calm", "deep", "warm", "male"];
        assert_eq!(super::voice(&v, &late).gender, None);
    }
}
