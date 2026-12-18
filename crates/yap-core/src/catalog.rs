//! Lists for the settings page: models and voices, with what yap knows about them.
//!
//! A list opens from the cache at once and is then fetched fresh; when a service can't be
//! reached the page keeps the cached list, or for models the one built into yap.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::providers::{Browse, LiveModel, Services, Voice};
use crate::settings::{ProviderId, VoiceChoice};

/// Public lists (a service's own voices, OpenRouter's models) are fetched again after this.
const PUBLIC_FOR: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, Deserialize)]
struct Note {
    name: String,
    note: String,
    rank: u32,
}

/// `models.toml`, parsed once.
fn notes() -> &'static BTreeMap<String, BTreeMap<String, Note>> {
    static NOTES: OnceLock<BTreeMap<String, BTreeMap<String, Note>>> = OnceLock::new();
    NOTES.get_or_init(|| toml::from_str(include_str!("models.toml")).expect("models.toml is valid"))
}

fn notes_for(p: ProviderId) -> Vec<(&'static String, &'static Note)> {
    let mut v: Vec<_> = notes()
        .get(p.id())
        .map(|m| m.iter().collect())
        .unwrap_or_default();
    v.sort_by_key(|(_, n)| n.rank);
    v
}

/// The name people know a model by.
pub fn model_name(p: ProviderId, id: &str) -> String {
    notes()
        .get(p.id())
        .and_then(|m| m.get(id))
        .map_or_else(|| id.to_string(), |n| n.name.clone())
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Model {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Listed by the service but not in yap's notes: "New from <service>".
    pub new: bool,
}

/// Where a list came from.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// Fetched just now.
    Live,
    /// From the cache, to show at once; fetch again with `fresh`.
    Cached,
    /// The service couldn't be reached; this is the last list that came back.
    Offline,
    /// Built into yap: the service has no list, or couldn't be reached and nothing was cached.
    BuiltIn,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Listed<T> {
    pub items: Vec<T>,
    pub source: Source,
    /// How old the list is, for "updated 3 minutes ago".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub age_secs: Option<u64>,
    /// Why a fresh list couldn't be had.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Which voices to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shelf {
    /// The user's own voices (for OpenRouter: the model's voices).
    Mine,
    /// The service's own voices, or a search of its library.
    Library,
}

#[derive(Serialize, Deserialize)]
struct Saved<T> {
    saved_at: u64,
    items: Vec<T>,
}

pub struct Catalog {
    services: Arc<Services>,
    dir: PathBuf,
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

impl Catalog {
    pub fn new(services: Arc<Services>, dir: PathBuf) -> Self {
        Self { services, dir }
    }

    /// The models for a service: yap's notes first, in its order, then any new ones.
    pub async fn models(&self, p: ProviderId, key: Option<&str>, fresh: bool) -> Listed<Model> {
        let built_in = || {
            notes_for(p)
                .into_iter()
                .map(|(id, n)| (id.clone(), n.name.clone()))
                .map(|(id, name)| LiveModel { id, name })
                .collect::<Vec<_>>()
        };
        let listed = self
            .cached(
                &format!("models-{}", p.id()),
                Some(PUBLIC_FOR),
                fresh,
                || async {
                    match self.services.models(p, key).await? {
                        Some(m) => Ok(m),
                        None => Ok(built_in()),
                    }
                },
            )
            .await;
        let listed = match listed {
            Ok(l) if p == ProviderId::Fish => Listed {
                source: Source::BuiltIn,
                age_secs: None,
                ..l
            },
            Ok(l) => l,
            Err(e) => Listed {
                items: built_in(),
                source: Source::BuiltIn,
                age_secs: None,
                error: Some(e.to_string()),
            },
        };
        Listed {
            items: annotate(p, listed.items),
            source: listed.source,
            age_secs: listed.age_secs,
            error: listed.error,
        }
    }

    pub async fn voices(
        &self,
        p: ProviderId,
        key: Option<&str>,
        choice: &VoiceChoice,
        shelf: Shelf,
        browse: &Browse,
        fresh: bool,
    ) -> Result<Listed<Voice>> {
        let query = browse
            .search
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty());
        let kept = query.is_none() && (shelf == Shelf::Mine || browse.is_default());
        if !kept || p == ProviderId::Openrouter {
            // Only the first lists are kept; searches, other orders and filters are
            // asked each time. OpenRouter's voices come from its cached catalog.
            let items = match (shelf, p) {
                (Shelf::Mine, _) => {
                    let all = self.services.voices(p, key, choice).await?;
                    filter(all, query)
                }
                (Shelf::Library, _) => self.services.library(p, key, query, browse).await?,
            };
            return Ok(Listed {
                items,
                source: Source::Live,
                age_secs: None,
                error: None,
            });
        }
        match shelf {
            // The user's own voices change when they add one, so they are always fetched
            // again; the cache only makes the panel open at once.
            Shelf::Mine => {
                self.cached(&format!("voices-{}-mine", p.id()), None, fresh, || {
                    self.services.voices(p, key, choice)
                })
                .await
            }
            Shelf::Library => {
                self.cached(
                    &format!("voices-{}-official", p.id()),
                    Some(PUBLIC_FOR),
                    fresh,
                    || self.services.library(p, key, None, browse),
                )
                .await
            }
        }
    }

    /// Serve `name` from the cache unless `fresh` or it is older than `keep`; otherwise
    /// fetch it, and fall back to the cache when that fails.
    async fn cached<T, F, Fut>(
        &self,
        name: &str,
        keep: Option<Duration>,
        fresh: bool,
        fetch: F,
    ) -> Result<Listed<T>>
    where
        T: Serialize + DeserializeOwned + Clone,
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<Vec<T>>>,
    {
        let path = self.dir.join(format!("{name}.json"));
        let saved: Option<Saved<T>> = std::fs::read(&path)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok());
        let age = |s: &Saved<T>| now().saturating_sub(s.saved_at);
        if !fresh
            && let Some(s) = &saved
            && keep.is_none_or(|k| age(s) < k.as_secs())
        {
            return Ok(Listed {
                items: s.items.clone(),
                source: Source::Cached,
                age_secs: Some(age(s)),
                error: None,
            });
        }
        match fetch().await {
            Ok(items) => {
                let save = Saved {
                    saved_at: now(),
                    items: items.clone(),
                };
                if let Ok(bytes) = serde_json::to_vec(&save) {
                    let _ = std::fs::create_dir_all(&self.dir);
                    let tmp = path.with_extension("json.tmp");
                    if std::fs::write(&tmp, bytes).is_ok() {
                        let _ = std::fs::rename(&tmp, &path);
                    }
                }
                Ok(Listed {
                    items,
                    source: Source::Live,
                    age_secs: Some(0),
                    error: None,
                })
            }
            Err(e) => match saved {
                Some(s) => Ok(Listed {
                    age_secs: Some(age(&s)),
                    items: s.items,
                    source: Source::Offline,
                    error: Some(e.to_string()),
                }),
                None => Err(e),
            },
        }
    }
}

/// yap's notes for the models it knows, in its order; the rest are new.
fn annotate(p: ProviderId, live: Vec<LiveModel>) -> Vec<Model> {
    let known = notes_for(p);
    let mut out: Vec<Model> = known
        .iter()
        .filter(|(id, _)| live.iter().any(|m| m.id == **id))
        .map(|(id, n)| Model {
            id: (*id).clone(),
            name: n.name.clone(),
            note: Some(n.note.clone()),
            new: false,
        })
        .collect();
    let mut new: Vec<Model> = live
        .into_iter()
        .filter(|m| !known.iter().any(|(id, _)| **id == m.id))
        // Shown by id, as the service names it: yap hasn't tried it, so no friendly name.
        .map(|m| Model {
            name: m.id.clone(),
            id: m.id,
            note: None,
            new: true,
        })
        .collect();
    new.sort_by(|a, b| a.id.cmp(&b.id));
    out.extend(new);
    out
}

/// Voices whose name, description, accent or language contain every word of the query.
fn filter(voices: Vec<Voice>, query: Option<&str>) -> Vec<Voice> {
    let Some(q) = query else { return voices };
    let words: Vec<String> = q
        .to_lowercase()
        .split_whitespace()
        .map(String::from)
        .collect();
    voices
        .into_iter()
        .filter(|v| {
            let hay = [
                Some(v.name.as_str()),
                Some(v.description.as_str()),
                v.accent.as_deref(),
                v.gender.as_deref(),
                v.language.as_deref(),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
            words.iter().all(|w| hay.contains(w))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::Endpoints;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn notes_parse_and_cover_every_default_model() {
        let s = crate::settings::Settings::default();
        for p in ProviderId::ALL {
            let id = &s.choice(p).model;
            assert!(
                notes_for(p).iter().any(|(m, _)| *m == id),
                "{} default {id} has no note",
                p.name()
            );
        }
        assert_eq!(
            model_name(ProviderId::Elevenlabs, "eleven_v4_turbo"),
            "v4 Turbo"
        );
        assert_eq!(model_name(ProviderId::Elevenlabs, "eleven_x"), "eleven_x");
    }

    #[test]
    fn known_models_come_first_and_new_ones_are_marked() {
        let live = vec![
            LiveModel {
                id: "eleven_v5_preview".into(),
                name: "Eleven v5 Preview".into(),
            },
            LiveModel {
                id: "eleven_flash_v2_5".into(),
                name: "Eleven Flash v2.5".into(),
            },
            LiveModel {
                id: "eleven_v4_turbo".into(),
                name: "Eleven v4 Turbo".into(),
            },
        ];
        let m = annotate(ProviderId::Elevenlabs, live);
        let ids: Vec<&str> = m.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            ["eleven_v4_turbo", "eleven_flash_v2_5", "eleven_v5_preview"]
        );
        assert_eq!(
            m[0].note.as_deref(),
            Some("Fast and expressive · recommended")
        );
        assert!(m[2].new && m[2].note.is_none());
    }

    #[test]
    fn search_matches_every_word_anywhere() {
        let v = |name: &str, accent: &str| Voice {
            name: name.into(),
            description: "Warm, calm".into(),
            accent: Some(accent.into()),
            ..Voice::default()
        };
        let all = vec![v("Alice", "British"), v("Brian", "American")];
        let found = filter(all, Some("calm brit"));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Alice");
    }

    async fn catalog(server: &MockServer, dir: &tempfile::TempDir) -> Catalog {
        let services = Services::new(Endpoints {
            elevenlabs: server.uri(),
            ..Endpoints::default()
        });
        Catalog::new(Arc::new(services), dir.path().to_path_buf())
    }

    #[tokio::test]
    async fn lists_open_from_the_cache_and_survive_going_offline() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!([
                { "model_id": "eleven_v4_turbo", "name": "Eleven v4 Turbo", "can_do_text_to_speech": true },
                { "model_id": "eleven_english_sts_v2", "name": "STS", "can_do_text_to_speech": false }
            ])))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        let c = catalog(&server, &dir).await;
        let p = ProviderId::Elevenlabs;

        let first = c.models(p, Some("k"), false).await;
        assert_eq!(first.source, Source::Live);
        assert_eq!(first.items.len(), 1, "models that don't speak are left out");

        let again = c.models(p, Some("k"), false).await;
        assert_eq!(again.source, Source::Cached);
        assert_eq!(again.items, first.items);

        // The service is gone now: the cached list stays, marked offline.
        let offline = c.models(p, Some("k"), true).await;
        assert_eq!(offline.source, Source::Offline);
        assert_eq!(offline.items, first.items);
        assert!(offline.error.is_some());
    }

    #[tokio::test]
    async fn without_a_cache_the_built_in_models_stand_in() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let c = catalog(&server, &dir).await;
        let l = c.models(ProviderId::Elevenlabs, Some("k"), true).await;
        assert_eq!(l.source, Source::BuiltIn);
        assert_eq!(l.items[0].id, "eleven_v4_turbo");
        // No key yet: still a list to choose from.
        let l = c.models(ProviderId::Elevenlabs, None, true).await;
        assert_eq!(l.source, Source::BuiltIn);
        // Fish has no list of its own.
        let l = c.models(ProviderId::Fish, None, true).await;
        assert_eq!(l.source, Source::BuiltIn);
        assert_eq!(l.items[0].id, "s3-pro");
    }

    #[tokio::test]
    async fn the_library_lists_official_voices_until_the_user_searches() {
        let server = MockServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        Mock::given(method("GET"))
            .and(path("/v2/voices"))
            .and(wiremock::matchers::query_param("voice_type", "default"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "voices": [{ "voice_id": "v1", "name": "Sarah",
                    "labels": { "accent": "american", "gender": "female", "descriptive": "confident" },
                    "preview_url": "https://x/p.mp3" }],
                "has_more": false })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1/shared-voices"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "voices": [{ "voice_id": "s1", "public_owner_id": "o1", "name": "Mabel",
                    "accent": "british", "gender": "female", "descriptive": "calm" }] })))
            .mount(&server)
            .await;
        let c = catalog(&server, &dir).await;
        let choice = VoiceChoice::default();
        let p = ProviderId::Elevenlabs;
        let official = c
            .voices(
                p,
                Some("k"),
                &choice,
                Shelf::Library,
                &Browse::default(),
                false,
            )
            .await
            .unwrap();
        assert_eq!(official.items[0].name, "Sarah");
        assert_eq!(official.items[0].accent.as_deref(), Some("American"));
        assert_eq!(official.items[0].owner, None);
        let found = c
            .voices(
                p,
                Some("k"),
                &choice,
                Shelf::Library,
                &Browse {
                    search: Some("mabel".into()),
                    ..Browse::default()
                },
                false,
            )
            .await
            .unwrap();
        assert_eq!(found.items[0].owner.as_deref(), Some("o1"));
        let sent = server.received_requests().await.unwrap();
        let search = sent
            .iter()
            .find(|r| r.url.path() == "/v1/shared-voices")
            .unwrap();
        assert!(search.url.query().unwrap().contains("search=mabel"));
    }
}
