//! One mouth for the whole Mac. Every agent's lines go through this queue, so two agents
//! never talk over each other.
//!
//! What was said is never kept: events and logs carry ids, agent names and outcomes only.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::Serialize;
use tokio::sync::{Notify, broadcast};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::audio::{AudioOut, ByteReader, Playback, decode};
use crate::chunk::chunk_text;
use crate::error::{Error, Result};
use crate::keys::KeyStore;
use crate::providers::{AudioResponse, Services, SpeechRequest};
use crate::settings::{ProviderId, Settings, VoiceChoice};

/// What the speaker needs from the outside world.
pub struct Deps {
    pub settings_path: PathBuf,
    pub keys: Arc<dyn KeyStore>,
    pub services: Arc<Services>,
    pub out: Arc<dyn AudioOut>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Queued {
        id: u64,
        agent: String,
        waiting: usize,
    },
    Speaking {
        id: u64,
        agent: String,
        waiting: usize,
    },
    Finished(Finished),
    /// Nothing playing and nothing waiting.
    Idle,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Finished {
    pub id: u64,
    pub agent: String,
    pub outcome: Outcome,
    /// From the moment the line started to the first sound, in milliseconds.
    pub first_sound_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Outcome {
    Done,
    Stopped,
    Failed { message: String },
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Said {
    /// `ahead` lines will play first.
    Queued { id: u64, ahead: usize },
    /// Sound is off; nothing was queued.
    SoundOff,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct State {
    pub sound: bool,
    /// The agent speaking right now.
    pub speaking: Option<String>,
    pub waiting: usize,
}

struct Utterance {
    id: u64,
    text: String,
    style: Option<String>,
    agent: String,
    /// Audio already being made for this line while an earlier one plays.
    prepared: Option<Prepared>,
}

/// What a line's audio is made with. If any of it changes before the line plays,
/// audio made in advance is thrown away.
#[derive(Clone, PartialEq)]
struct Voice {
    provider: ProviderId,
    choice: VoiceChoice,
    speed: f32,
}

/// Requests already sent for a line.
struct Prepared {
    voice: Voice,
    requests: AbortAll,
}

struct Current {
    agent: String,
    cancel: CancellationToken,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Utterance>,
    current: Option<Current>,
}

struct Inner {
    deps: Deps,
    queue: Mutex<Queue>,
    wake: Notify,
    events: broadcast::Sender<Event>,
    recent: Mutex<VecDeque<Finished>>,
    next_id: AtomicU64,
    runtime: tokio::runtime::Handle,
}

#[derive(Clone)]
pub struct Speaker {
    inner: Arc<Inner>,
}

impl Speaker {
    /// Must be called inside a Tokio runtime: it starts the worker that plays the queue.
    pub fn new(deps: Deps) -> Self {
        let inner = Arc::new(Inner {
            deps,
            queue: Mutex::default(),
            wake: Notify::new(),
            events: broadcast::channel(256).0,
            recent: Mutex::default(),
            next_id: AtomicU64::new(1),
            runtime: tokio::runtime::Handle::current(),
        });
        tokio::spawn(worker(inner.clone()));
        Self { inner }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Event> {
        self.inner.events.subscribe()
    }

    pub fn say(&self, text: &str, style: Option<&str>, agent: &str) -> Result<Said> {
        let settings = Settings::load(&self.inner.deps.settings_path)?;
        if !settings.sound {
            return Ok(Said::SoundOff);
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (ahead, waiting) = {
            let mut q = self.inner.lock();
            q.waiting.push_back(Utterance {
                id,
                text: text.trim().to_string(),
                style: style.map(str::to_string).filter(|s| !s.trim().is_empty()),
                agent: agent.to_string(),
                prepared: None,
            });
            let waiting = q.waiting.len();
            (waiting - 1 + usize::from(q.current.is_some()), waiting)
        };
        self.inner.emit(Event::Queued {
            id,
            agent: agent.to_string(),
            waiting,
        });
        self.inner.wake.notify_one();
        self.inner.prepare_next();
        Ok(Said::Queued { id, ahead })
    }

    /// Keys were changed by another process.
    pub fn keys_changed(&self) {
        self.inner.deps.keys.forget();
    }

    /// Open a connection to the service in use, so the next line skips the handshake.
    /// Call it when an agent session starts or the service changes.
    pub fn warm(&self) {
        if let Ok(s) = Settings::load(&self.inner.deps.settings_path) {
            let services = self.inner.deps.services.clone();
            self.inner
                .runtime
                .spawn(async move { services.warm(s.provider).await });
        }
    }

    /// Silence now, and drop everything waiting.
    pub fn stop(&self) {
        let (dropped, current) = {
            let mut q = self.inner.lock();
            let dropped: Vec<Utterance> = q.waiting.drain(..).collect();
            (dropped, q.current.as_ref().map(|c| c.cancel.clone()))
        };
        for u in dropped {
            self.inner.finish(Finished {
                id: u.id,
                agent: u.agent,
                outcome: Outcome::Stopped,
                first_sound_ms: None,
            });
        }
        if let Some(c) = current {
            c.cancel();
        }
    }

    pub fn state(&self) -> State {
        let sound = Settings::load(&self.inner.deps.settings_path)
            .map(|s| s.sound)
            .unwrap_or(true);
        let q = self.inner.lock();
        State {
            sound,
            speaking: q.current.as_ref().map(|c| c.agent.clone()),
            waiting: q.waiting.len(),
        }
    }

    /// Resolves when line `id` has finished, however it finished.
    pub async fn wait(&self, id: u64) -> Option<Finished> {
        let mut rx = self.subscribe();
        loop {
            if let Some(f) = self.inner.recent_finished(id) {
                return Some(f);
            }
            match rx.recv().await {
                Ok(Event::Finished(f)) if f.id == id => return Some(f),
                Ok(_) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, e: Event) {
        let _ = self.events.send(e);
    }

    fn finish(&self, f: Finished) {
        {
            let mut recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
            recent.push_back(f.clone());
            if recent.len() > 64 {
                recent.pop_front();
            }
        }
        self.emit(Event::Finished(f));
    }

    fn recent_finished(&self, id: u64) -> Option<Finished> {
        let recent = self.recent.lock().unwrap_or_else(|e| e.into_inner());
        recent.iter().find(|f| f.id == id).cloned()
    }

    /// While a line plays, start making the audio for the next one, so it follows
    /// without a gap.
    fn prepare_next(&self) {
        let (id, text, style) = {
            let q = self.lock();
            let Some(next) = q.waiting.front() else {
                return;
            };
            if q.current.is_none() || next.prepared.is_some() {
                return;
            }
            (next.id, next.text.clone(), next.style.clone())
        };
        // Failures (no key yet, say) surface when the line itself plays.
        let Ok(prepared) = prepare(&self.deps, &self.runtime, &text, style.as_deref()) else {
            return;
        };
        let mut q = self.lock();
        if let Some(next) = q.waiting.front_mut()
            && next.id == id
            && next.prepared.is_none()
        {
            next.prepared = Some(prepared);
        }
        // Otherwise the line was dropped or already prepared: `prepared` aborts on drop.
    }
}

async fn worker(inner: Arc<Inner>) {
    loop {
        let next = {
            let mut q = inner.lock();
            q.waiting.pop_front().map(|u| {
                let cancel = CancellationToken::new();
                q.current = Some(Current {
                    agent: u.agent.clone(),
                    cancel: cancel.clone(),
                });
                (u, cancel, q.waiting.len())
            })
        };
        let Some((mut u, cancel, waiting)) = next else {
            inner.wake.notified().await;
            continue;
        };
        inner.emit(Event::Speaking {
            id: u.id,
            agent: u.agent.clone(),
            waiting,
        });

        let started = Instant::now();
        let result = speak(&inner, &mut u, &cancel).await;
        let (outcome, first_sound_ms) = match result {
            Ok(first) if cancel.is_cancelled() => (Outcome::Stopped, first),
            Err(_) if cancel.is_cancelled() => (Outcome::Stopped, None),
            Ok(first) => (Outcome::Done, first),
            Err(e) => (
                Outcome::Failed {
                    message: e.to_string(),
                },
                None,
            ),
        };
        tracing::info!(
            id = u.id,
            agent = %u.agent,
            outcome = ?outcome,
            first_sound_ms,
            total_ms = started.elapsed().as_millis() as u64,
            "line finished"
        );
        let idle = {
            let mut q = inner.lock();
            q.current = None;
            q.waiting.is_empty()
        };
        inner.finish(Finished {
            id: u.id,
            agent: u.agent,
            outcome,
            first_sound_ms,
        });
        if idle {
            inner.emit(Event::Idle);
        }
    }
}

/// Aborts every request it holds when dropped, so an early return never leaves
/// syntheses running in the background.
struct AbortAll(Vec<JoinHandle<Result<AudioResponse>>>);

impl Drop for AbortAll {
    fn drop(&mut self) {
        for h in &self.0 {
            h.abort();
        }
    }
}

fn current_voice(settings: &Settings) -> Voice {
    Voice {
        provider: settings.provider,
        choice: settings.choice(settings.provider).clone(),
        speed: settings.speed,
    }
}

/// Send the requests for a line: every piece at once, to be played in order.
fn prepare(
    deps: &Deps,
    runtime: &tokio::runtime::Handle,
    text: &str,
    style: Option<&str>,
) -> Result<Prepared> {
    let settings = Settings::load(&deps.settings_path)?;
    let voice = current_voice(&settings);
    let provider = voice.provider;
    let key = deps
        .keys
        .get(provider)?
        .ok_or(Error::MissingKey(provider))?;
    let pieces = if Services::streams(provider) {
        vec![text.to_string()]
    } else {
        chunk_text(text)
    };
    let requests = pieces
        .into_iter()
        .map(|piece| {
            let services = deps.services.clone();
            let (key, voice, style) = (key.clone(), voice.clone(), style.map(str::to_string));
            runtime.spawn(async move {
                let req = SpeechRequest {
                    text: &piece,
                    style: style.as_deref(),
                    speed: voice.speed,
                    choice: &voice.choice,
                    key: &key,
                };
                services.synthesize(voice.provider, &req).await
            })
        })
        .collect();
    Ok(Prepared {
        voice,
        requests: AbortAll(requests),
    })
}

/// Speak one line. Returns how long the first sound took.
async fn speak(
    inner: &Arc<Inner>,
    u: &mut Utterance,
    cancel: &CancellationToken,
) -> Result<Option<u64>> {
    let t0 = Instant::now();
    let deps = &inner.deps;
    let settings = Settings::load(&deps.settings_path)?;
    // Use audio made in advance only if it was made with the voice in use now.
    let mut prepared = match u.prepared.take() {
        Some(p) if p.voice == current_voice(&settings) => p,
        _ => prepare(deps, &inner.runtime, &u.text, u.style.as_deref())?,
    };
    // Now that this line's requests are out, get the next line going.
    inner.prepare_next();

    let first: Arc<OnceLock<u64>> = Arc::default();
    let playback = deps.out.start()?;

    for request in prepared.requests.0.iter_mut() {
        let response = tokio::select! {
            r = request => r.map_err(|e| Error::Audio(e.to_string()))??,
            _ = cancel.cancelled() => {
                playback.stop();
                return Ok(first.get().copied());
            }
        };
        play(response, &playback, &first, t0, cancel).await?;
        if cancel.is_cancelled() {
            return Ok(first.get().copied());
        }
    }

    // Everything is decoded; wait for the last sound to play out.
    while playback.pending() > 0 {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(15)) => {}
            _ = cancel.cancelled() => {
                playback.stop();
                break;
            }
        }
    }
    Ok(first.get().copied())
}

/// Stream one response into the speakers.
async fn play(
    response: AudioResponse,
    playback: &Arc<dyn Playback>,
    first: &Arc<OnceLock<u64>>,
    t0: Instant,
    cancel: &CancellationToken,
) -> Result<()> {
    let (tx, reader) = ByteReader::new();
    let mut body = response.body;
    let pump = tokio::spawn(async move {
        while let Some(chunk) = body.next().await {
            let failed = chunk.is_err();
            if tx.send(chunk).is_err() || failed {
                break;
            }
        }
    });
    let (pb, first) = (playback.clone(), first.clone());
    let format = response.format;
    let decoding = tokio::task::spawn_blocking(move || {
        decode(format, reader, |channels, rate, samples| {
            first.get_or_init(|| t0.elapsed().as_millis() as u64);
            pb.append(channels, rate, samples);
        })
    });
    tokio::select! {
        r = decoding => r.map_err(|e| Error::Audio(e.to_string()))?,
        _ = cancel.cancelled() => {
            pump.abort();
            playback.stop();
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::FileKeys;
    use crate::providers::Endpoints;
    use crate::settings::ProviderId;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use wiremock::matchers::{method, path_regex};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// How long fake sound "plays" once appended.
    #[derive(Default, Clone, Copy)]
    enum Hold {
        #[default]
        None,
        UntilStopped,
        For(Duration),
    }

    /// Records what would have played.
    #[derive(Default)]
    struct FakeOut {
        hold: Hold,
        samples: Arc<AtomicUsize>,
    }

    struct FakePlayback {
        hold: Hold,
        started: Instant,
        samples: Arc<AtomicUsize>,
        stopped: AtomicBool,
    }

    impl AudioOut for FakeOut {
        fn start(&self) -> Result<Arc<dyn Playback>> {
            Ok(Arc::new(FakePlayback {
                hold: self.hold,
                started: Instant::now(),
                samples: self.samples.clone(),
                stopped: AtomicBool::new(false),
            }))
        }
    }

    impl Playback for FakePlayback {
        fn append(&self, _: u16, _: u32, samples: Vec<f32>) {
            if !self.stopped.load(Ordering::SeqCst) {
                self.samples.fetch_add(samples.len(), Ordering::SeqCst);
            }
        }
        fn stop(&self) {
            self.stopped.store(true, Ordering::SeqCst);
        }
        fn pending(&self) -> usize {
            let playing = match self.hold {
                Hold::None => false,
                Hold::UntilStopped => true,
                Hold::For(d) => self.started.elapsed() < d,
            };
            usize::from(playing && !self.stopped.load(Ordering::SeqCst))
        }
    }

    struct Rig {
        speaker: Speaker,
        samples: Arc<AtomicUsize>,
        settings: PathBuf,
        _dir: tempfile::TempDir,
        server: MockServer,
    }

    async fn rig(hold: Hold, key: Option<&str>) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("settings.toml");
        let keys = Arc::new(FileKeys::new(dir.path().join("keys.toml")));
        if let Some(k) = key {
            keys.set(ProviderId::Elevenlabs, k).unwrap();
        }
        let server = MockServer::start().await;
        // 0.1 s of 24 kHz mono silence.
        Mock::given(method("POST"))
            .and(path_regex("^/v1/text-to-speech/.+/stream$"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0u8; 4800]))
            .mount(&server)
            .await;
        let out = FakeOut {
            hold,
            samples: Arc::default(),
        };
        let samples = out.samples.clone();
        let services = Services::new(Endpoints {
            elevenlabs: server.uri(),
            ..Endpoints::default()
        });
        let speaker = Speaker::new(Deps {
            settings_path: settings.clone(),
            keys,
            services: Arc::new(services),
            out: Arc::new(out),
        });
        Rig {
            speaker,
            samples,
            settings,
            _dir: dir,
            server,
        }
    }

    fn queued_id(s: Said) -> u64 {
        match s {
            Said::Queued { id, .. } => id,
            Said::SoundOff => panic!("expected the line to be queued"),
        }
    }

    #[tokio::test]
    async fn a_line_plays_through() {
        let r = rig(Hold::None, Some("k")).await;
        let id = queued_id(r.speaker.say("Tests pass.", None, "Claude Code").unwrap());
        let f = r.speaker.wait(id).await.unwrap();
        assert_eq!(f.outcome, Outcome::Done);
        assert_eq!(f.agent, "Claude Code");
        assert!(f.first_sound_ms.is_some());
        assert_eq!(r.samples.load(Ordering::SeqCst), 2400);
        let sent = &r.server.received_requests().await.unwrap()[0];
        assert_eq!(sent.headers["xi-api-key"], "k");
        assert!(
            sent.url
                .query()
                .unwrap()
                .contains("output_format=pcm_24000")
        );
    }

    #[tokio::test]
    async fn lines_wait_their_turn_and_stop_clears_everything() {
        let r = rig(Hold::UntilStopped, Some("k")).await;
        let mut events = r.speaker.subscribe();
        let first = queued_id(r.speaker.say("one", None, "Codex").unwrap());
        // Let the first line start before queueing the rest.
        loop {
            if let Ok(Event::Speaking { .. }) = events.recv().await {
                break;
            }
        }
        let Said::Queued { id: second, ahead } = r.speaker.say("two", None, "Cursor").unwrap()
        else {
            panic!()
        };
        assert_eq!(ahead, 1);
        let state = r.speaker.state();
        assert_eq!(state.speaking.as_deref(), Some("Codex"));
        assert_eq!(state.waiting, 1);

        r.speaker.stop();
        assert_eq!(
            r.speaker.wait(first).await.unwrap().outcome,
            Outcome::Stopped
        );
        assert_eq!(
            r.speaker.wait(second).await.unwrap().outcome,
            Outcome::Stopped
        );
        // The worker is free again.
        let third = queued_id(r.speaker.say("three", None, "Codex").unwrap());
        r.speaker.stop();
        assert_eq!(
            r.speaker.wait(third).await.unwrap().outcome,
            Outcome::Stopped
        );
    }

    #[tokio::test]
    async fn sound_off_queues_nothing() {
        let r = rig(Hold::None, Some("k")).await;
        let s = Settings {
            sound: false,
            ..Settings::default()
        };
        s.save(&r.settings).unwrap();
        assert_eq!(r.speaker.say("hi", None, "Codex").unwrap(), Said::SoundOff);
        assert!(!r.speaker.state().sound);
    }

    #[tokio::test]
    async fn a_missing_key_fails_with_a_readable_reason() {
        let r = rig(Hold::None, None).await;
        let id = queued_id(r.speaker.say("hi", None, "Codex").unwrap());
        match r.speaker.wait(id).await.unwrap().outcome {
            Outcome::Failed { message } => assert!(message.contains("No ElevenLabs key")),
            o => panic!("unexpected {o:?}"),
        }
    }

    #[tokio::test]
    async fn service_errors_are_reported() {
        let dir = tempfile::tempdir().unwrap();
        let keys = Arc::new(FileKeys::new(dir.path().join("keys.toml")));
        keys.set(ProviderId::Elevenlabs, "bad").unwrap();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(
                ResponseTemplate::new(401)
                    .set_body_string(r#"{"detail":{"message":"Invalid API key"}}"#),
            )
            .mount(&server)
            .await;
        let speaker = Speaker::new(Deps {
            settings_path: dir.path().join("settings.toml"),
            keys,
            services: Arc::new(Services::new(Endpoints {
                elevenlabs: server.uri(),
                ..Endpoints::default()
            })),
            out: Arc::new(FakeOut::default()),
        });
        let id = queued_id(speaker.say("hi", None, "Codex").unwrap());
        match speaker.wait(id).await.unwrap().outcome {
            Outcome::Failed { message } => {
                assert_eq!(
                    message,
                    "ElevenLabs said 401: Invalid API key (check the key)"
                )
            }
            o => panic!("unexpected {o:?}"),
        }
    }

    async fn requests(r: &Rig) -> Vec<wiremock::Request> {
        r.server.received_requests().await.unwrap()
    }

    #[tokio::test]
    async fn the_next_line_is_made_while_this_one_plays() {
        let r = rig(Hold::For(Duration::from_millis(300)), Some("k")).await;
        let mut events = r.speaker.subscribe();
        let a = queued_id(r.speaker.say("one", None, "Codex").unwrap());
        let b = queued_id(r.speaker.say("two", None, "Codex").unwrap());
        while !matches!(events.recv().await, Ok(Event::Speaking { id, .. }) if id == a) {}
        tokio::time::sleep(Duration::from_millis(100)).await;
        // Line one is still playing, and line two's audio has already been asked for.
        assert_eq!(r.speaker.state().speaking.as_deref(), Some("Codex"));
        assert_eq!(requests(&r).await.len(), 2);
        assert_eq!(r.speaker.wait(b).await.unwrap().outcome, Outcome::Done);
        // Line two used the audio made in advance instead of asking again.
        assert_eq!(requests(&r).await.len(), 2);
    }

    #[tokio::test]
    async fn audio_made_in_advance_is_dropped_when_the_voice_changes() {
        let r = rig(Hold::For(Duration::from_millis(300)), Some("k")).await;
        let mut events = r.speaker.subscribe();
        let a = queued_id(r.speaker.say("one", None, "Codex").unwrap());
        let b = queued_id(r.speaker.say("two", None, "Codex").unwrap());
        while !matches!(events.recv().await, Ok(Event::Speaking { id, .. }) if id == a) {}
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut s = Settings::default();
        s.elevenlabs.voice = "another-voice".into();
        s.save(&r.settings).unwrap();
        assert_eq!(r.speaker.wait(b).await.unwrap().outcome, Outcome::Done);
        let sent = requests(&r).await;
        assert_eq!(sent.len(), 3);
        assert!(sent[2].url.path().contains("another-voice"));
    }

    #[tokio::test]
    async fn stop_drops_audio_made_in_advance() {
        let r = rig(Hold::UntilStopped, Some("k")).await;
        let mut events = r.speaker.subscribe();
        let a = queued_id(r.speaker.say("one", None, "Codex").unwrap());
        let b = queued_id(r.speaker.say("two", None, "Codex").unwrap());
        while !matches!(events.recv().await, Ok(Event::Speaking { id, .. }) if id == a) {}
        r.speaker.stop();
        assert_eq!(r.speaker.wait(b).await.unwrap().outcome, Outcome::Stopped);
        r.speaker.wait(a).await;
        tokio::time::sleep(Duration::from_millis(50)).await;
        // At most line one made a sound; line two's audio was never played.
        assert!(r.samples.load(Ordering::SeqCst) <= 2400);
    }

    #[tokio::test]
    async fn warming_opens_a_connection_without_sending_anything() {
        let server = MockServer::start().await;
        Mock::given(method("HEAD"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let services = Services::new(Endpoints {
            elevenlabs: server.uri(),
            ..Endpoints::default()
        });
        services.warm(ProviderId::Elevenlabs).await;
        let sent = server.received_requests().await.unwrap();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].body.is_empty());
        assert!(!sent[0].headers.contains_key("xi-api-key"));
    }

    #[test]
    fn events_never_carry_the_words() {
        let e = Event::Queued {
            id: 1,
            agent: "Codex".into(),
            waiting: 0,
        };
        let json = serde_json::to_string(&e).unwrap();
        assert_eq!(
            json,
            r#"{"event":"queued","id":1,"agent":"Codex","waiting":0}"#
        );
    }
}
