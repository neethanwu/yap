//! OpenRouter: one key for many speech models. Its public catalog says which voices,
//! formats and options each model takes, so nothing about models is hard-coded here.

use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::json;
use tokio::sync::Mutex;

use super::{AudioResponse, Services, SpeechRequest, Voice, byte_stream, send};
use crate::audio::AudioFormat;
use crate::error::{Error, Result};
use crate::pace;

const NAME: &str = "OpenRouter";
const CATALOG_TTL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OpenRouterModel {
    pub id: String,
    pub name: String,
    /// None means the model takes any voice id.
    pub voices: Option<Vec<String>>,
    pub formats: Vec<String>,
    pub speed: Option<(f32, f32)>,
    pub instructions: bool,
}

#[derive(Default)]
pub struct CatalogCache(Mutex<Option<(Instant, Vec<OpenRouterModel>)>>);

pub async fn catalog(s: &Services) -> Result<Vec<OpenRouterModel>> {
    let mut cache = s.openrouter_catalog.0.lock().await;
    if let Some((at, models)) = cache.as_ref()
        && at.elapsed() < CATALOG_TTL
    {
        return Ok(models.clone());
    }
    let j: serde_json::Value = send(
        NAME,
        s.client
            .get(format!("{}/audio/speech/models", s.endpoints.openrouter)),
    )
    .await?
    .json()
    .await
    .map_err(|e| Error::network(NAME, e))?;
    let models = parse_catalog(&j);
    *cache = Some((Instant::now(), models.clone()));
    Ok(models)
}

fn parse_catalog(j: &serde_json::Value) -> Vec<OpenRouterModel> {
    j["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let id = m["id"].as_str()?.to_string();
            let p = &m["output_modalities"][0]["supported_parameters"];
            let strings = |v: &serde_json::Value| {
                v.as_array().map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect::<Vec<_>>()
                })
            };
            Some(OpenRouterModel {
                name: m["name"].as_str().unwrap_or(&id).to_string(),
                voices: (p["voice"]["type"] == "enum")
                    .then(|| strings(&p["voice"]["values"]))
                    .flatten(),
                formats: strings(&p["response_format"]["values"])
                    .unwrap_or_else(|| vec!["mp3".into()]),
                speed: (p["speed"]["type"] == "range").then(|| {
                    (
                        p["speed"]["min"].as_f64().unwrap_or(0.5) as f32,
                        p["speed"]["max"].as_f64().unwrap_or(2.0) as f32,
                    )
                }),
                instructions: !p["instructions"].is_null(),
                id,
            })
        })
        .collect()
}

pub async fn synthesize(s: &Services, req: &SpeechRequest<'_>) -> Result<AudioResponse> {
    let model_id = if req.choice.model.is_empty() {
        "elevenlabs/eleven-flash-v2.5"
    } else {
        &req.choice.model
    };
    // Without the catalog we still try, with safe defaults.
    let models = catalog(s).await.unwrap_or_default();
    let model = models.iter().find(|m| m.id == model_id);

    // mp3 and wav carry their own sample rate; raw pcm from an unknown model doesn't.
    let (format, audio) = match model.map(|m| &m.formats) {
        Some(f) if !f.iter().any(|x| x == "mp3") && f.iter().any(|x| x == "wav") => {
            ("wav", AudioFormat::Wav)
        }
        _ => ("mp3", AudioFormat::Mp3),
    };
    let mut body = json!({ "model": model_id, "input": req.text, "response_format": format });
    if !req.choice.voice.is_empty() {
        body["voice"] = json!(req.choice.voice);
    }
    if let (Some(style), Some(true)) = (req.style, model.map(|m| m.instructions)) {
        body["instructions"] = json!(style);
    }
    let (speed, speed_left) = pace::split(req.speed, model.and_then(|m| m.speed));
    if let Some(speed) = speed.filter(|s| *s != 1.0) {
        body["speed"] = json!(speed);
    }
    let res = send(
        NAME,
        s.client
            .post(format!("{}/audio/speech", s.endpoints.openrouter))
            .bearer_auth(req.key)
            .header("X-Title", "yap")
            .json(&body),
    )
    .await?;
    Ok(AudioResponse {
        format: audio,
        body: byte_stream(res),
        speed_left,
    })
}

pub async fn voices(s: &Services, model: &str) -> Result<Vec<Voice>> {
    let models = catalog(s).await?;
    Ok(models
        .into_iter()
        .find(|m| m.id == model)
        .and_then(|m| m.voices)
        // Gemini takes any of its voices by name but OpenRouter doesn't list them.
        .or_else(|| {
            model
                .contains("gemini")
                .then(|| GEMINI.iter().map(|v| v.to_string()).collect())
        })
        .unwrap_or_default()
        .into_iter()
        .map(|id| {
            let (name, gender, description) = match known(&id) {
                Some((g, d)) => (title(&id), Some(g.to_string()), d.to_string()),
                None => (id.clone(), None, String::new()),
            };
            Voice {
                id,
                name,
                gender,
                description,
                ..Voice::default()
            }
        })
        .collect())
}

pub fn voice_name(id: &str) -> String {
    if known(id).is_some() {
        title(id)
    } else {
        id.into()
    }
}

/// Google's voices for Gemini speech, as its docs list them.
const GEMINI: [&str; 30] = [
    "Zephyr",
    "Puck",
    "Charon",
    "Kore",
    "Fenrir",
    "Leda",
    "Orus",
    "Aoede",
    "Callirrhoe",
    "Autonoe",
    "Enceladus",
    "Iapetus",
    "Umbriel",
    "Algieba",
    "Despina",
    "Erinome",
    "Algenib",
    "Rasalgethi",
    "Laomedeia",
    "Achernar",
    "Alnilam",
    "Schedar",
    "Gacrux",
    "Pulcherrima",
    "Achird",
    "Zubenelgenubi",
    "Vindemiatrix",
    "Sadachbia",
    "Sadaltager",
    "Sulafat",
];

/// "sarah" → "Sarah".
fn title(id: &str) -> String {
    let mut c = id.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// OpenRouter lists voice ids only. For the voices people meet first, the vendors say
/// what they sound like: ElevenLabs' default voices and Google's Gemini voices.
fn known(id: &str) -> Option<(&'static str, &'static str)> {
    Some(match id.to_lowercase().as_str() {
        // ElevenLabs
        "sarah" => ("Female", "Mature, reassuring, confident"),
        "laura" => ("Female", "Enthusiast, quirky"),
        "alice" => ("Female", "Clear, engaging educator"),
        "matilda" => ("Female", "Knowledgeable, professional"),
        "jessica" => ("Female", "Playful, bright, warm"),
        "bella" => ("Female", "Professional, bright, warm"),
        "lily" => ("Female", "Velvety actress"),
        "george" => ("Male", "Warm, captivating storyteller"),
        "charlie" => ("Male", "Deep, confident, energetic"),
        "callum" => ("Male", "Husky trickster"),
        "harry" => ("Male", "Fierce warrior"),
        "liam" => ("Male", "Energetic social media creator"),
        "will" => ("Male", "Relaxed optimist"),
        "eric" => ("Male", "Smooth, trustworthy"),
        "chris" => ("Male", "Charming, down-to-earth"),
        "brian" => ("Male", "Deep, resonant, comforting"),
        "daniel" => ("Male", "Steady broadcaster"),
        "bill" => ("Male", "Wise, mature, balanced"),
        "roger" => ("Male", "Laid-back, casual, resonant"),
        "adam" => ("Male", "Dominant, firm"),
        "river" => ("Neutral", "Relaxed, neutral, informative"),
        // Gemini
        "zephyr" => ("Female", "Bright"),
        "puck" => ("Male", "Upbeat"),
        "charon" => ("Male", "Informative"),
        "kore" => ("Female", "Firm"),
        "fenrir" => ("Male", "Excitable"),
        "leda" => ("Female", "Youthful"),
        "orus" => ("Male", "Firm"),
        "aoede" => ("Female", "Breezy"),
        "callirrhoe" => ("Female", "Easy-going"),
        "autonoe" => ("Female", "Bright"),
        "enceladus" => ("Male", "Breathy"),
        "iapetus" => ("Male", "Clear"),
        "umbriel" => ("Male", "Easy-going"),
        "algieba" => ("Male", "Smooth"),
        "despina" => ("Female", "Smooth"),
        "erinome" => ("Female", "Clear"),
        "algenib" => ("Male", "Gravelly"),
        "rasalgethi" => ("Male", "Informative"),
        "laomedeia" => ("Female", "Upbeat"),
        "achernar" => ("Female", "Soft"),
        "alnilam" => ("Male", "Firm"),
        "schedar" => ("Male", "Even"),
        "gacrux" => ("Female", "Mature"),
        "pulcherrima" => ("Female", "Forward"),
        "achird" => ("Male", "Friendly"),
        "zubenelgenubi" => ("Male", "Casual"),
        "vindemiatrix" => ("Female", "Gentle"),
        "sadachbia" => ("Male", "Lively"),
        "sadaltager" => ("Male", "Knowledgeable"),
        "sulafat" => ("Female", "Warm"),
        _ => return None,
    })
}

pub async fn check_key(s: &Services, key: &str) -> Result<()> {
    send(
        NAME,
        s.client
            .get(format!("{}/key", s.endpoints.openrouter))
            .bearer_auth(key),
    )
    .await
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_entries_parse() {
        let j = json!({ "data": [
            { "id": "elevenlabs/eleven-v4", "name": "ElevenLabs: Eleven v4",
              "output_modalities": [{ "type": "speech", "supported_parameters": {
                  "voice": { "type": "enum", "values": ["sarah", "george"] },
                  "response_format": { "type": "enum", "values": ["mp3", "pcm"] } } }] },
            { "id": "google/gemini-2.5-flash-tts",
              "output_modalities": [{ "type": "speech", "supported_parameters": {
                  "voice": { "type": "string" },
                  "speed": { "type": "range", "min": 0.25, "max": 4.0 },
                  "instructions": { "type": "string" } } }] }
        ]});
        let m = parse_catalog(&j);
        assert_eq!(m.len(), 2);
        assert_eq!(
            m[0].voices.as_deref(),
            Some(&["sarah".to_string(), "george".to_string()][..])
        );
        assert!(!m[0].instructions);
        assert_eq!(m[1].name, "google/gemini-2.5-flash-tts");
        assert_eq!(m[1].voices, None);
        assert_eq!(m[1].speed, Some((0.25, 4.0)));
        assert!(m[1].instructions);
        assert_eq!(m[1].formats, ["mp3"]);
    }
}
