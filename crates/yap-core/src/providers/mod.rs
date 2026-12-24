//! The three speech services. Each turns text into a stream of audio bytes, lists voices,
//! and checks a key.

mod elevenlabs;
mod fish;
mod openrouter;

use std::pin::Pin;

use bytes::Bytes;
use futures_util::Stream;
use serde::{Deserialize, Serialize};

use crate::audio::AudioFormat;
use crate::error::{Error, Result};
use crate::settings::{ProviderId, VoiceChoice};

pub use openrouter::OpenRouterModel;

/// Base URLs, overridable so tests can point at a mock server.
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub elevenlabs: String,
    pub fish: String,
    pub openrouter: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            elevenlabs: "https://api.elevenlabs.io".into(),
            fish: "https://api.fish.audio".into(),
            openrouter: "https://openrouter.ai/api/v1".into(),
        }
    }
}

/// One HTTP client for every service, plus the OpenRouter catalog cache.
pub struct Services {
    client: reqwest::Client,
    endpoints: Endpoints,
    openrouter_catalog: openrouter::CatalogCache,
}

impl Default for Services {
    fn default() -> Self {
        Self::new(Endpoints::default())
    }
}

pub struct SpeechRequest<'a> {
    pub text: &'a str,
    /// Tone for the whole line. Each service uses it only if it can.
    pub style: Option<&'a str>,
    pub speed: f32,
    pub choice: &'a VoiceChoice,
    pub key: &'a str,
}

pub type ByteStream = Pin<Box<dyn Stream<Item = std::result::Result<Bytes, String>> + Send>>;

pub struct AudioResponse {
    pub format: AudioFormat,
    pub body: ByteStream,
    /// How much faster it still has to be played: the part of the speed the service
    /// couldn't do (see `pace`).
    pub speed_left: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct Voice {
    pub id: String,
    pub name: String,
    /// What it sounds like, e.g. "Playful, bright, warm".
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gender: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// "Young", "Middle aged", "Old".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub age: Option<String>,
    /// What it is made for: "Conversational", "Narration"…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_case: Option<String>,
    /// How many people use it, as the service counts them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uses: Option<u64>,
    /// A sample the service hosts, so previews don't spend the user's credits.
    pub preview: Option<String>,
    /// For a library voice: who shared it. It is added to the user's voices before use.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

/// How to browse a service's library: an order and a few filters, the ones every
/// library here can answer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Browse {
    /// Words to search for.
    pub search: Option<String>,
    pub sort: Sort,
    /// female, male, neutral
    pub gender: Option<String>,
    /// young, middle_aged, old
    pub age: Option<String>,
    /// An ISO 639-1 code: en, zh, ja…
    pub language: Option<String>,
    pub use_case: Option<UseCase>,
    /// From 0.
    pub page: u32,
}

impl Browse {
    /// The first page of the service's own voices, the one list worth keeping.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sort {
    /// The service's own voices.
    #[default]
    Official,
    /// What the service ranks up now.
    Trending,
    /// Most used.
    Popular,
    Newest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UseCase {
    Conversational,
    Narration,
    Characters,
    Educational,
    SocialMedia,
}

/// Library pages are this long.
pub const PAGE: u32 = 30;

/// A model as the service lists it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LiveModel {
    pub id: String,
    pub name: String,
}

impl Services {
    pub fn new(endpoints: Endpoints) -> Self {
        let client = reqwest::Client::builder()
            .user_agent(concat!("yap/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(std::time::Duration::from_secs(10))
            // Keep a warmed-up connection around between lines.
            .pool_idle_timeout(std::time::Duration::from_secs(90))
            .tcp_keepalive(std::time::Duration::from_secs(30))
            .build()
            .expect("the HTTP client always builds with these options");
        Self {
            client,
            endpoints,
            openrouter_catalog: Default::default(),
        }
    }

    /// Whether the service streams audio back as it's made. Text for services that don't
    /// is split into sentences first (see [`crate::chunk`]).
    pub fn streams(p: ProviderId) -> bool {
        p == ProviderId::Elevenlabs
    }

    /// Open (or refresh) a connection to a service so the next request skips the
    /// TCP and TLS handshakes. Sends no key and no text; the answer is ignored.
    pub async fn warm(&self, p: ProviderId) {
        let base = match p {
            ProviderId::Elevenlabs => &self.endpoints.elevenlabs,
            ProviderId::Fish => &self.endpoints.fish,
            ProviderId::Openrouter => &self.endpoints.openrouter,
        };
        let started = std::time::Instant::now();
        let r = self
            .client
            .head(base)
            .timeout(std::time::Duration::from_secs(5))
            .send()
            .await;
        tracing::debug!(
            service = p.name(),
            ok = r.is_ok(),
            ms = started.elapsed().as_millis() as u64,
            "warmed"
        );
    }

    pub async fn synthesize(
        &self,
        p: ProviderId,
        req: &SpeechRequest<'_>,
    ) -> Result<AudioResponse> {
        match p {
            ProviderId::Elevenlabs => elevenlabs::synthesize(self, req).await,
            ProviderId::Fish => fish::synthesize(self, req).await,
            ProviderId::Openrouter => openrouter::synthesize(self, req).await,
        }
    }

    pub async fn voices(
        &self,
        p: ProviderId,
        key: Option<&str>,
        choice: &VoiceChoice,
    ) -> Result<Vec<Voice>> {
        match p {
            ProviderId::Elevenlabs => {
                elevenlabs::voices(self, key.ok_or(Error::MissingKey(p))?).await
            }
            ProviderId::Fish => fish::voices(self, key.ok_or(Error::MissingKey(p))?).await,
            ProviderId::Openrouter => openrouter::voices(self, &choice.model).await,
        }
    }

    /// Voices beyond the user's own. The first list is the service's own voices;
    /// community voices come in with another order, a filter or a search.
    pub async fn library(
        &self,
        p: ProviderId,
        key: Option<&str>,
        query: Option<&str>,
        browse: &Browse,
    ) -> Result<Vec<Voice>> {
        match p {
            ProviderId::Elevenlabs => {
                elevenlabs::library(self, key.ok_or(Error::MissingKey(p))?, query, browse).await
            }
            ProviderId::Fish => {
                fish::library(self, key.ok_or(Error::MissingKey(p))?, query, browse).await
            }
            // OpenRouter's voices come with the model.
            ProviderId::Openrouter => Ok(Vec::new()),
        }
    }

    /// The name of one voice, for a voice chosen somewhere that didn't say it.
    pub async fn voice_name(&self, p: ProviderId, key: Option<&str>, id: &str) -> Result<String> {
        match p {
            ProviderId::Elevenlabs => {
                elevenlabs::voice_name(self, key.ok_or(Error::MissingKey(p))?, id).await
            }
            ProviderId::Fish => fish::voice_name(self, key.ok_or(Error::MissingKey(p))?, id).await,
            ProviderId::Openrouter => Ok(openrouter::voice_name(id)),
        }
    }

    /// Make a library voice usable: add it to the user's voices if the service needs
    /// that. Returns the id to use.
    pub async fn adopt(&self, p: ProviderId, key: &str, voice: &Voice) -> Result<String> {
        match (p, &voice.owner) {
            (ProviderId::Elevenlabs, Some(owner)) => {
                elevenlabs::add_shared(self, key, owner, &voice.id, &voice.name).await
            }
            _ => Ok(voice.id.clone()),
        }
    }

    /// The models the service lists, or None when it has no list (Fish).
    pub async fn models(&self, p: ProviderId, key: Option<&str>) -> Result<Option<Vec<LiveModel>>> {
        match p {
            ProviderId::Elevenlabs => elevenlabs::models(self, key.ok_or(Error::MissingKey(p))?)
                .await
                .map(Some),
            ProviderId::Fish => Ok(None),
            ProviderId::Openrouter => Ok(Some(
                openrouter::catalog(self)
                    .await?
                    .into_iter()
                    .map(|m| LiveModel {
                        id: m.id,
                        name: m.name,
                    })
                    .collect(),
            )),
        }
    }

    /// Ok if the service accepts the key.
    pub async fn check_key(&self, p: ProviderId, key: &str) -> Result<()> {
        match p {
            ProviderId::Elevenlabs => elevenlabs::check_key(self, key).await,
            ProviderId::Fish => fish::check_key(self, key).await,
            ProviderId::Openrouter => openrouter::check_key(self, key).await,
        }
    }

    pub async fn openrouter_models(&self) -> Result<Vec<OpenRouterModel>> {
        openrouter::catalog(self).await
    }
}

/// How long to wait for a service to start answering before trying a new connection.
#[cfg(not(test))]
const ANSWER_WITHIN: std::time::Duration = std::time::Duration::from_secs(8);
#[cfg(test)]
const ANSWER_WITHIN: std::time::Duration = std::time::Duration::from_millis(300);

/// Send a request, turning failures into errors a person can act on.
///
/// A connection kept from earlier can die silently (a sleeping Mac, a router that
/// forgot it). A request sent into one hangs until TCP gives up, over a minute. So if
/// no answer starts within `ANSWER_WITHIN`, the request is sent again once on a new
/// connection.
async fn send(service: &'static str, req: reqwest::RequestBuilder) -> Result<reqwest::Response> {
    let retry = req.try_clone();
    let res = match tokio::time::timeout(ANSWER_WITHIN, req.send()).await {
        Ok(r) => r,
        Err(_) => {
            let Some(retry) = retry else {
                return Err(Error::network(service, "no answer in time"));
            };
            tracing::warn!(service, "no answer in time, sending again");
            match tokio::time::timeout(ANSWER_WITHIN, retry.send()).await {
                Ok(r) => r,
                Err(_) => return Err(Error::network(service, "no answer in time")),
            }
        }
    }
    .map_err(|e| Error::network(service, without_url(e)))?;
    let status = res.status();
    if status.is_success() {
        return Ok(res);
    }
    let body = res.text().await.unwrap_or_default();
    let mut message = service_message(&body).unwrap_or(body);
    message.truncate(300);
    let hint = match status.as_u16() {
        401 | 403 => " (check the key)",
        402 => " (out of credits)",
        429 => " (too many requests; try again shortly)",
        _ => "",
    };
    Err(Error::Service {
        service,
        status: status.as_u16(),
        message: format!("{}{hint}", message.trim()),
    })
}

/// The human part of a JSON error body, whatever shape the service uses.
fn service_message(body: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let pick = |v: &serde_json::Value| v.as_str().map(str::to_string);
    pick(&v["error"]["message"])
        .or_else(|| pick(&v["detail"]["message"]))
        .or_else(|| pick(&v["message"]))
        .or_else(|| pick(&v["detail"]))
        .or_else(|| pick(&v["error"]))
}

/// reqwest errors include the URL, which can carry a voice id; keep messages short.
fn without_url(e: reqwest::Error) -> String {
    let e = e.without_url();
    if e.is_timeout() {
        "timed out".into()
    } else if e.is_connect() {
        "no connection".into()
    } else {
        e.to_string()
    }
}

fn byte_stream(res: reqwest::Response) -> ByteStream {
    use futures_util::StreamExt;
    Box::pin(res.bytes_stream().map(|r| r.map_err(without_url)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_request_that_gets_no_answer_is_sent_again() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        // The first try hangs, as on a dead connection; the second answers.
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_delay(std::time::Duration::from_secs(5)))
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; 480]))
            .mount(&server)
            .await;
        let services = Services::new(Endpoints {
            elevenlabs: server.uri(),
            ..Endpoints::default()
        });
        let choice = VoiceChoice::new("m", "v");
        let req = SpeechRequest {
            text: "hi",
            style: None,
            speed: 1.0,
            choice: &choice,
            key: "k",
        };
        let started = std::time::Instant::now();
        services
            .synthesize(ProviderId::Elevenlabs, &req)
            .await
            .unwrap();
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn each_service_gets_the_speed_it_can_do() {
        use wiremock::matchers::method;
        use wiremock::{Mock, MockServer, ResponseTemplate};
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; 480]))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "data": [
                    { "id": "flash", "output_modalities": [{ "supported_parameters": {
                        "speed": { "type": "range", "min": 0.7, "max": 1.2 } } }] },
                    { "id": "gemini", "output_modalities": [{ "supported_parameters": {} }] }
                ]})),
            )
            .mount(&server)
            .await;
        let services = Services::new(Endpoints {
            elevenlabs: server.uri(),
            fish: server.uri(),
            openrouter: server.uri(),
        });
        use ProviderId::{Elevenlabs, Fish, Openrouter};
        for (provider, model, at, sent, left) in [
            (Fish, "s3-pro", "/prosody/speed", Some(1.5), 1.0),
            (
                Elevenlabs,
                "eleven_flash_v2_5",
                "/voice_settings/speed",
                Some(1.2),
                1.25,
            ),
            (
                Elevenlabs,
                "eleven_v4_turbo",
                "/voice_settings/speed",
                None,
                1.5,
            ),
            (Openrouter, "flash", "/speed", Some(1.2), 1.25),
            (Openrouter, "gemini", "/speed", None, 1.5),
        ] {
            let choice = VoiceChoice::new(model, "v");
            let req = SpeechRequest {
                text: "hi",
                style: None,
                speed: 1.5,
                choice: &choice,
                key: "k",
            };
            let r = services.synthesize(provider, &req).await.unwrap();
            assert!((r.speed_left - left).abs() < 1e-4, "{model}");
            let all = server.received_requests().await.unwrap();
            let body: serde_json::Value = all.last().unwrap().body_json().unwrap();
            let got = body.pointer(at).and_then(serde_json::Value::as_f64);
            assert_eq!(got, sent, "{model}");
        }
    }

    #[test]
    fn service_messages_are_found_in_any_shape() {
        assert_eq!(
            service_message(r#"{"error":{"message":"bad key"}}"#).as_deref(),
            Some("bad key")
        );
        assert_eq!(
            service_message(r#"{"detail":{"status":"x","message":"quota"}}"#).as_deref(),
            Some("quota")
        );
        assert_eq!(
            service_message(r#"{"detail":"nope"}"#).as_deref(),
            Some("nope")
        );
        assert_eq!(service_message("<html>"), None);
    }
}
