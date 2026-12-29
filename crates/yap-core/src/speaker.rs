//! One mouth for the whole Mac. Every agent's lines go through this queue, so two agents
//! never talk over each other.
//!
//! What was said is never kept: events and logs carry ids, agent names and outcomes only.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, broadcast};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::audio::{AudioOut, ByteReader, Playback, decode};
use crate::chunk::chunk_text;
use crate::error::{Error, Result};
use crate::keys::KeyStore;
use crate::pace::{self, Stretch};
use crate::providers::{AudioResponse, Services, SpeechRequest};
use crate::settings::{ProviderId, Settings, VoiceChoice};

/// What the speaker needs from the outside world.
pub struct Deps {
    pub settings_path: PathBuf,
    pub keys: Arc<dyn KeyStore>,
    pub services: Arc<Services>,
    pub out: Arc<dyn AudioOut>,
}

/// What kind of line it is. Decides who goes first, and whether a line may go stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Progress. Goes last, replaces the same session's older update, and is dropped
    /// if it waits longer than `UPDATE_GOES_STALE`.
    Update,
    /// Done, failed, found something.
    #[default]
    Result,
    /// Needs an answer from the user. Goes ahead of other sessions' lines.
    Question,
}

impl Kind {
    fn rank(self) -> u8 {
        match self {
            Kind::Update => 0,
            Kind::Result => 1,
            Kind::Question => 2,
        }
    }
}

/// An update that waited this long is old news and isn't said.
pub const UPDATE_GOES_STALE: Duration = Duration::from_secs(20);
/// If more than one session spoke within this window, a change of speaker is announced.
const SEVERAL_SPEAKERS: Duration = Duration::from_secs(600);

/// Who is talking: one agent session. Never carries anything the agent said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Who {
    /// Lines with the same key come from the same session and keep their order.
    key: String,
    pub agent: String,
    /// The folder the agent works in, e.g. "yap".
    pub project: Option<String>,
}

impl Who {
    /// A caller without a session, such as `yap say`.
    pub fn named(agent: &str) -> Self {
        Self {
            key: format!("agent:{agent}"),
            agent: agent.to_string(),
            project: None,
        }
    }

    /// One agent session, such as one `yap mcp` process.
    pub fn session(id: &str, agent: &str, project: Option<&str>) -> Self {
        Self {
            key: format!("session:{id}"),
            agent: agent.to_string(),
            project: project.map(str::to_string).filter(|p| !p.is_empty()),
        }
    }

    /// "Codex · yap", for people reading.
    pub fn label(&self) -> String {
        match &self.project {
            Some(p) => format!("{} · {p}", self.agent),
            None => self.agent.clone(),
        }
    }

    /// "Codex, yap.", said before the line when the speaker changes.
    fn announcement(&self) -> String {
        match &self.project {
            Some(p) => format!("{}, {p}.", self.agent),
            None => format!("{}.", self.agent),
        }
    }
}

/// Which of a session's own lines a new line takes the place of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replaces {
    /// One line, by id: if it is waiting the new line takes its place in the queue; if
    /// it is playing it is cut off and the new line goes next.
    Line(u64),
    /// Everything of the session's that is playing or waiting.
    All,
}

/// A voice to try instead of the one in settings: previews in the settings page.
#[derive(Debug, Clone, PartialEq)]
pub struct TryVoice {
    pub provider: ProviderId,
    pub choice: VoiceChoice,
    /// The speed in settings if None.
    pub speed: Option<f32>,
}

/// One line to say.
#[derive(Debug, Clone, Default)]
pub struct Line<'a> {
    pub text: &'a str,
    pub style: Option<&'a str>,
    pub kind: Kind,
    pub replaces: Option<Replaces>,
    /// Say it in this voice. Such a line is never announced.
    pub try_voice: Option<TryVoice>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    Queued {
        id: u64,
        agent: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        project: Option<String>,
        waiting: usize,
    },
    Speaking {
        id: u64,
        agent: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        project: Option<String>,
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
    /// The user pressed stop, or the session cut itself off.
    Stopped,
    /// An update that went stale or was replaced by a newer one.
    Dropped,
    Failed {
        message: String,
    },
}

/// What became of a line, as the session that said it is told.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "fate", rename_all = "snake_case")]
pub enum Fate {
    /// Played to the end.
    Heard,
    /// The user pressed stop: while it played, or before it got its turn.
    StoppedByUser {
        while_playing: bool,
    },
    /// The session took it back, or replaced it.
    Withdrawn,
    /// A newer update from the same session took its place.
    Replaced,
    /// An update that waited too long.
    Stale,
    Failed {
        message: String,
    },
}

impl Fate {
    fn outcome(&self) -> Outcome {
        match self {
            Fate::Heard => Outcome::Done,
            Fate::StoppedByUser { .. } | Fate::Withdrawn => Outcome::Stopped,
            Fate::Replaced | Fate::Stale => Outcome::Dropped,
            Fate::Failed { message } => Outcome::Failed {
                message: message.clone(),
            },
        }
    }
}

/// One line's fate.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Report {
    pub id: u64,
    #[serde(flatten)]
    pub fate: Fate,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Said {
    Queued {
        id: u64,
        /// Lines that will play first, including the one playing now.
        ahead: usize,
        /// Who is speaking or next in line before this line, if it isn't the caller.
        #[serde(skip_serializing_if = "Option::is_none")]
        behind: Option<String>,
        /// How many other sessions have lines waiting.
        others_waiting: usize,
        /// The user stopped one of this session's lines since it last spoke.
        you_were_stopped: bool,
        /// What became of this session's earlier lines since it last asked.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        since_last: Vec<Report>,
    },
    /// Sound is off; nothing was queued.
    SoundOff,
}

/// Lines a session took back.
#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Unsaid {
    /// Every line withdrawn, in queue order.
    pub withdrawn: Vec<u64>,
    /// The one among them that was cut off while playing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cut_off: Option<u64>,
}

/// What one session can see of the voice: its own lines in full, others only by name.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Outlook {
    pub sound: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playing: Option<Playing>,
    /// This session's lines that are waiting, in the order they will play.
    pub yours: Vec<Waiting>,
    /// Other sessions with lines waiting, in the order they will first speak.
    pub others: Vec<Others>,
    /// What became of this session's lines since it last asked.
    pub since_last: Vec<Report>,
    /// Seconds since the user last pressed stop, within the last ten minutes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_stopped_secs_ago: Option<u64>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Playing {
    /// "Codex · web".
    pub who: String,
    pub kind: Kind,
    pub yours: bool,
    /// Only for the session's own line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub secs: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Waiting {
    pub id: u64,
    pub text: String,
    pub kind: Kind,
    /// Lines that play before it, including the one playing now.
    pub ahead: usize,
    pub waited_secs: u64,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Others {
    pub who: String,
    pub lines: usize,
    pub questions: usize,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct State {
    pub sound: bool,
    /// The agent speaking right now.
    pub speaking: Option<String>,
    /// The folder that agent works in.
    pub project: Option<String>,
    pub waiting: usize,
}

struct Utterance {
    id: u64,
    text: String,
    style: Option<String>,
    who: Who,
    kind: Kind,
    queued: Instant,
    try_voice: Option<TryVoice>,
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
    /// The "Codex, yap." said first, if the audio was made with one.
    announcement: Option<String>,
    requests: AbortAll,
}

struct Current {
    id: u64,
    who: Who,
    kind: Kind,
    /// Kept only while it plays, so the session can see its own line.
    text: String,
    started: Instant,
    cancel: CancellationToken,
    /// Set, and already reported, when the line was cut off before it ended.
    fate: Option<Fate>,
}

/// Reports wait this long for their session to ask; sessions come and go.
const REPORTS_KEPT: Duration = Duration::from_secs(600);
/// At most this many reports per session.
const MAX_REPORTS: usize = 20;

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Utterance>,
    current: Option<Current>,
    /// The session whose line played last.
    last: Option<String>,
    /// When each session last started a line.
    spoke: HashMap<String, Instant>,
    /// What became of each session's lines, until it asks.
    reports: HashMap<String, Vec<(Instant, Report)>>,
    /// When the user last pressed stop.
    user_stopped: Option<Instant>,
}

impl Queue {
    /// What to say before `who`'s line, if the speaker changes while several talk.
    /// Nothing if the line already names the project: the listener knows what it's about.
    fn announcement(&self, who: &Who, text: &str, previous: Option<&str>) -> Option<String> {
        if previous == Some(who.key.as_str()) {
            return None;
        }
        if let Some(p) = &who.project
            && text.to_lowercase().contains(&p.to_lowercase())
        {
            return None;
        }
        let others = self
            .spoke
            .iter()
            .filter(|(k, t)| **k != who.key && t.elapsed() < SEVERAL_SPEAKERS)
            .count();
        (others > 0).then(|| who.announcement())
    }

    /// Where a new line goes: after this session's own lines, and after every line
    /// that matters as much or more.
    fn slot(&self, who: &Who, kind: Kind) -> usize {
        self.waiting
            .iter()
            .rposition(|u| u.who.key == who.key || u.kind.rank() >= kind.rank())
            .map_or(0, |i| i + 1)
    }

    /// The line playing now, unless it has already been cut off.
    fn playing(&self) -> Option<&Current> {
        self.current.as_ref().filter(|c| c.fate.is_none())
    }

    fn report(&mut self, key: &str, id: u64, fate: Fate) {
        self.reports.retain(|_, v| {
            v.retain(|(t, _)| t.elapsed() < REPORTS_KEPT);
            !v.is_empty()
        });
        let v = self.reports.entry(key.to_string()).or_default();
        v.push((Instant::now(), Report { id, fate }));
        if v.len() > MAX_REPORTS {
            v.remove(0);
        }
    }

    fn take_reports(&mut self, key: &str) -> Vec<Report> {
        self.reports
            .remove(key)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, r)| r)
            .collect()
    }

    /// Cut off the line playing now with `fate`, if `which` says so. Returns its id.
    fn cut(&mut self, which: impl Fn(&Current) -> bool, fate: Fate) -> Option<u64> {
        let c = self
            .current
            .as_mut()
            .filter(|c| c.fate.is_none() && which(c))?;
        c.fate = Some(fate.clone());
        c.cancel.cancel();
        let (key, id) = (c.who.key.clone(), c.id);
        self.report(&key, id, fate);
        Some(id)
    }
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

    pub fn say(&self, line: Line<'_>, who: &Who) -> Result<Said> {
        let settings = Settings::load(&self.inner.deps.settings_path)?;
        if !settings.sound {
            return Ok(Said::SoundOff);
        }
        // Say so now rather than after the line was queued, so the caller knows.
        let provider = line
            .try_voice
            .as_ref()
            .map_or(settings.provider, |t| t.provider);
        if !self.inner.deps.keys.has(provider)? {
            return Err(Error::MissingKey(provider));
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let mut new = Some(Utterance {
            id,
            text: line.text.trim().to_string(),
            style: line
                .style
                .map(str::to_string)
                .filter(|s| !s.trim().is_empty()),
            who: who.clone(),
            kind: line.kind,
            queued: Instant::now(),
            try_voice: line.try_voice.clone(),
            prepared: None,
        });
        let mine = |u: &Utterance| u.who.key == who.key;
        let mut gone: Vec<(Utterance, Fate)> = Vec::new();
        let said = {
            let mut q = self.inner.lock();
            let mut cut = None;
            match line.replaces {
                Some(Replaces::All) => {
                    cut = q.cut(|c| c.who.key == who.key, Fate::Withdrawn);
                    gone.extend(
                        take_where(&mut q.waiting, mine)
                            .into_iter()
                            .map(|u| (u, Fate::Withdrawn)),
                    );
                }
                Some(Replaces::Line(old)) => {
                    cut = q.cut(|c| c.who.key == who.key && c.id == old, Fate::Withdrawn);
                    if let Some(i) = q.waiting.iter().position(|u| mine(u) && u.id == old)
                        && let Some(u) = new.take()
                    {
                        // Take its place, so a correction doesn't lose its turn.
                        let old = std::mem::replace(&mut q.waiting[i], u);
                        gone.push((old, Fate::Withdrawn));
                    }
                }
                None => {}
            }
            if line.kind == Kind::Update {
                // A newer update says the same thing better.
                gone.extend(
                    take_where(&mut q.waiting, |u| {
                        mine(u) && u.kind == Kind::Update && u.id != id
                    })
                    .into_iter()
                    .map(|u| (u, Fate::Replaced)),
                );
            }
            if let Some(u) = new.take() {
                // A correction of the line just cut off goes next.
                let slot = if cut.is_some() {
                    0
                } else {
                    q.slot(who, line.kind)
                };
                q.waiting.insert(slot, u);
            }
            for (u, fate) in &gone {
                q.report(&u.who.key, u.id, fate.clone());
            }
            let slot = q.waiting.iter().position(|u| u.id == id).unwrap_or(0);
            let playing = q.playing();
            // Whoever else goes first: the one speaking now, else the first in line.
            let behind = playing
                .map(|c| &c.who)
                .into_iter()
                .chain(q.waiting.iter().take(slot).map(|u| &u.who))
                .find(|w| w.key != who.key)
                .map(Who::label);
            let ahead = slot + usize::from(playing.is_some());
            let others: HashSet<&str> = q
                .waiting
                .iter()
                .filter(|u| u.who.key != who.key)
                .map(|u| u.who.key.as_str())
                .collect();
            let others_waiting = others.len();
            let since_last = q.take_reports(&who.key);
            Said::Queued {
                id,
                ahead,
                behind,
                others_waiting,
                you_were_stopped: since_last
                    .iter()
                    .any(|r| matches!(r.fate, Fate::StoppedByUser { .. })),
                since_last,
            }
        };
        for (u, fate) in &gone {
            self.inner.finish(u.id, &u.who, fate, None);
        }
        let waiting = self.inner.lock().waiting.len();
        self.inner.emit(Event::Queued {
            id,
            agent: who.agent.clone(),
            project: who.project.clone(),
            waiting,
        });
        self.inner.wake.notify_one();
        self.inner.prepare_next();
        Ok(said)
    }

    /// Take back a session's own lines: one by id, or all of them. A line that is
    /// playing is cut off.
    pub fn unsay(&self, who: &Who, id: Option<u64>) -> Unsaid {
        let which = |key: &str, line: u64| key == who.key && id.is_none_or(|i| i == line);
        let (cut_off, gone) = {
            let mut q = self.inner.lock();
            let cut_off = q.cut(|c| which(&c.who.key, c.id), Fate::Withdrawn);
            let gone = take_where(&mut q.waiting, |u| which(&u.who.key, u.id));
            for u in &gone {
                q.report(&u.who.key, u.id, Fate::Withdrawn);
            }
            (cut_off, gone)
        };
        for u in &gone {
            self.inner.finish(u.id, &u.who, &Fate::Withdrawn, None);
        }
        Unsaid {
            withdrawn: cut_off
                .into_iter()
                .chain(gone.iter().map(|u| u.id))
                .collect(),
            cut_off,
        }
    }

    /// What `who` can see of the voice now. Hands over its reports.
    pub fn outlook(&self, who: &Who) -> Outlook {
        let sound = Settings::load(&self.inner.deps.settings_path)
            .map(|s| s.sound)
            .unwrap_or(true);
        let mut q = self.inner.lock();
        let playing = q.playing().map(|c| {
            let yours = c.who.key == who.key;
            Playing {
                who: c.who.label(),
                kind: c.kind,
                yours,
                id: yours.then_some(c.id),
                text: yours.then(|| c.text.clone()),
                secs: c.started.elapsed().as_secs(),
            }
        });
        let before = usize::from(playing.is_some());
        let yours = q
            .waiting
            .iter()
            .enumerate()
            .filter(|(_, u)| u.who.key == who.key)
            .map(|(i, u)| Waiting {
                id: u.id,
                text: u.text.clone(),
                kind: u.kind,
                ahead: i + before,
                waited_secs: u.queued.elapsed().as_secs(),
            })
            .collect();
        let mut others: Vec<(String, Others)> = Vec::new();
        for u in q.waiting.iter().filter(|u| u.who.key != who.key) {
            let i = match others.iter().position(|(k, _)| *k == u.who.key) {
                Some(i) => i,
                None => {
                    others.push((
                        u.who.key.clone(),
                        Others {
                            who: u.who.label(),
                            lines: 0,
                            questions: 0,
                        },
                    ));
                    others.len() - 1
                }
            };
            others[i].1.lines += 1;
            others[i].1.questions += usize::from(u.kind == Kind::Question);
        }
        let user_stopped_secs_ago = q
            .user_stopped
            .map(|t| t.elapsed())
            .filter(|d| *d < SEVERAL_SPEAKERS)
            .map(|d| d.as_secs());
        Outlook {
            sound,
            playing,
            yours,
            others: others.into_iter().map(|(_, o)| o).collect(),
            since_last: q.take_reports(&who.key),
            user_stopped_secs_ago,
        }
    }

    /// The settings in force now.
    pub fn settings(&self) -> Result<Settings> {
        Settings::load(&self.inner.deps.settings_path)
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

    /// The user pressed stop: silence now, and drop everything waiting. Every session
    /// that lost a line is told so the next time it speaks.
    pub fn stop(&self) {
        let dropped = {
            let mut q = self.inner.lock();
            q.user_stopped = Some(Instant::now());
            q.cut(
                |_| true,
                Fate::StoppedByUser {
                    while_playing: true,
                },
            );
            let dropped: Vec<Utterance> = q.waiting.drain(..).collect();
            for u in &dropped {
                q.report(
                    &u.who.key,
                    u.id,
                    Fate::StoppedByUser {
                        while_playing: false,
                    },
                );
            }
            dropped
        };
        for u in &dropped {
            self.inner.finish(
                u.id,
                &u.who,
                &Fate::StoppedByUser {
                    while_playing: false,
                },
                None,
            );
        }
    }

    pub fn state(&self) -> State {
        let sound = Settings::load(&self.inner.deps.settings_path)
            .map(|s| s.sound)
            .unwrap_or(true);
        let q = self.inner.lock();
        let who = q.current.as_ref().map(|c| &c.who);
        State {
            sound,
            speaking: who.map(|w| w.agent.clone()),
            project: who.and_then(|w| w.project.clone()),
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

/// Remove and return the lines that match.
fn take_where(waiting: &mut VecDeque<Utterance>, f: impl Fn(&Utterance) -> bool) -> Vec<Utterance> {
    let (taken, kept): (Vec<_>, Vec<_>) = waiting.drain(..).partition(|u| f(u));
    waiting.extend(kept);
    taken
}

impl Inner {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn emit(&self, e: Event) {
        let _ = self.events.send(e);
    }

    /// Announce that a line is done with. Its report was already filed under the lock.
    fn finish(&self, id: u64, who: &Who, fate: &Fate, first_sound_ms: Option<u64>) {
        let f = Finished {
            id,
            agent: who.agent.clone(),
            outcome: fate.outcome(),
            first_sound_ms,
        };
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
        let (id, text, style, announcement, try_voice) = {
            let q = self.lock();
            let Some(next) = q.waiting.front() else {
                return;
            };
            let Some(current) = &q.current else {
                return;
            };
            if next.prepared.is_some() {
                return;
            }
            let announcement = next
                .try_voice
                .is_none()
                .then(|| q.announcement(&next.who, &next.text, Some(&current.who.key)))
                .flatten();
            (
                next.id,
                next.text.clone(),
                next.style.clone(),
                announcement,
                next.try_voice.clone(),
            )
        };
        // Failures (no key yet, say) surface when the line itself plays.
        let Ok(settings) = Settings::load(&self.deps.settings_path) else {
            return;
        };
        let Ok(prepared) = prepare(
            &self.deps,
            &self.runtime,
            &text,
            style.as_deref(),
            announcement,
            voice_for(&settings, try_voice.as_ref()),
        ) else {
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
        let mut stale = Vec::new();
        let next = {
            let mut q = inner.lock();
            let next = loop {
                match q.waiting.pop_front() {
                    Some(u) if u.kind == Kind::Update && u.queued.elapsed() > UPDATE_GOES_STALE => {
                        stale.push(u);
                    }
                    other => break other,
                }
            };
            for u in &stale {
                q.report(&u.who.key, u.id, Fate::Stale);
            }
            next.map(|u| {
                let cancel = CancellationToken::new();
                let announcement = u
                    .try_voice
                    .is_none()
                    .then(|| q.announcement(&u.who, &u.text, q.last.as_deref()))
                    .flatten();
                q.last = Some(u.who.key.clone());
                q.spoke.insert(u.who.key.clone(), Instant::now());
                q.spoke.retain(|_, t| t.elapsed() < SEVERAL_SPEAKERS);
                q.current = Some(Current {
                    id: u.id,
                    who: u.who.clone(),
                    kind: u.kind,
                    text: u.text.clone(),
                    started: Instant::now(),
                    cancel: cancel.clone(),
                    fate: None,
                });
                (u, cancel, announcement, q.waiting.len())
            })
        };
        for u in &stale {
            inner.finish(u.id, &u.who, &Fate::Stale, None);
        }
        let Some((mut u, cancel, announcement, waiting)) = next else {
            inner.wake.notified().await;
            continue;
        };
        inner.emit(Event::Speaking {
            id: u.id,
            agent: u.who.agent.clone(),
            project: u.who.project.clone(),
            waiting,
        });

        let started = Instant::now();
        let result = speak(&inner, &mut u, announcement, &cancel).await;
        let (fate, idle) = {
            let mut q = inner.lock();
            let cut = q.current.take().and_then(|c| c.fate);
            let reported = cut.is_some();
            let fate = match (cut, &result) {
                // Already reported by whoever cut it off.
                (Some(f), _) => f,
                (None, Ok(_)) => Fate::Heard,
                (None, Err(e)) => Fate::Failed {
                    message: e.to_string(),
                },
            };
            if !reported {
                q.report(&u.who.key, u.id, fate.clone());
            }
            (fate, q.waiting.is_empty())
        };
        let first_sound_ms = result.ok().flatten();
        tracing::info!(
            id = u.id,
            agent = %u.who.agent,
            outcome = ?fate.outcome(),
            first_sound_ms,
            total_ms = started.elapsed().as_millis() as u64,
            "line finished"
        );
        inner.finish(u.id, &u.who, &fate, first_sound_ms);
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

/// The voice a line is said in: the one it asks to try, else the one in settings.
fn voice_for(settings: &Settings, try_voice: Option<&TryVoice>) -> Voice {
    match try_voice {
        Some(t) => Voice {
            provider: t.provider,
            choice: t.choice.clone(),
            speed: t.speed.unwrap_or(settings.speed),
        },
        None => Voice {
            provider: settings.provider,
            choice: settings.choice(settings.provider).clone(),
            speed: settings.speed,
        },
    }
}

/// Send the requests for a line: every piece at once, to be played in order.
fn prepare(
    deps: &Deps,
    runtime: &tokio::runtime::Handle,
    text: &str,
    style: Option<&str>,
    announcement: Option<String>,
    voice: Voice,
) -> Result<Prepared> {
    let provider = voice.provider;
    let key = deps
        .keys
        .get(provider)?
        .ok_or(Error::MissingKey(provider))?;
    // From the whole line, so every piece of it goes at one pace.
    let speed = pace::speed(provider, &voice.choice.model, text, voice.speed);
    let mut pieces = if Services::streams(provider) {
        vec![text.to_string()]
    } else {
        chunk_text(text)
    };
    if let Some(a) = &announcement {
        // Its own short request, so it plays while the line is still being made.
        pieces.insert(0, a.clone());
    }
    let requests = pieces
        .into_iter()
        .map(|piece| {
            let services = deps.services.clone();
            let (key, voice, style) = (key.clone(), voice.clone(), style.map(str::to_string));
            runtime.spawn(async move {
                let req = SpeechRequest {
                    text: &piece,
                    style: style.as_deref(),
                    speed,
                    choice: &voice.choice,
                    key: &key,
                };
                services.synthesize(voice.provider, &req).await
            })
        })
        .collect();
    Ok(Prepared {
        voice,
        announcement,
        requests: AbortAll(requests),
    })
}

/// Speak one line. Returns how long the first sound took.
async fn speak(
    inner: &Arc<Inner>,
    u: &mut Utterance,
    announcement: Option<String>,
    cancel: &CancellationToken,
) -> Result<Option<u64>> {
    let t0 = Instant::now();
    let deps = &inner.deps;
    let settings = Settings::load(&deps.settings_path)?;
    // Use audio made in advance only if it was made with the voice in use now, and
    // with the announcement this line needs now (the order may have changed).
    let voice = voice_for(&settings, u.try_voice.as_ref());
    let mut prepared = match u.prepared.take() {
        Some(p) if p.voice == voice && p.announcement == announcement => p,
        _ => prepare(
            deps,
            &inner.runtime,
            &u.text,
            u.style.as_deref(),
            announcement,
            voice,
        )?,
    };
    // Now that this line's requests are out, get the next line going.
    inner.prepare_next();

    let first: Arc<OnceLock<u64>> = Arc::default();
    // Opening the device can take a while; the requests above must not wait for it.
    let out = deps.out.clone();
    let playback = tokio::task::spawn_blocking(move || out.start())
        .await
        .map_err(|e| Error::Audio(e.to_string()))??;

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
    let (format, speed) = (response.format, response.speed_left);
    let decoding = tokio::task::spawn_blocking(move || {
        let append = |channels, rate, samples: Vec<f32>| {
            if !samples.is_empty() {
                first.get_or_init(|| t0.elapsed().as_millis() as u64);
                pb.append(channels, rate, samples);
            }
        };
        if !pace::audible(speed) {
            return decode(format, reader, append);
        }
        let mut stretch: Option<(Stretch, u16, u32)> = None;
        let decoded = decode(format, reader, |channels, rate, samples| {
            let (s, ..) = stretch
                .get_or_insert_with(|| (Stretch::new(speed, channels, rate), channels, rate));
            append(channels, rate, s.push(&samples));
        });
        if let Some((s, channels, rate)) = stretch {
            append(channels, rate, s.finish());
        }
        decoded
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
        let out = FakeOut {
            hold,
            samples: Arc::default(),
        };
        let samples = out.samples.clone();
        rig_with(Arc::new(out), samples, key).await
    }

    async fn rig_with(out: Arc<dyn AudioOut>, samples: Arc<AtomicUsize>, key: Option<&str>) -> Rig {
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
        let services = Services::new(Endpoints {
            elevenlabs: server.uri(),
            ..Endpoints::default()
        });
        let speaker = Speaker::new(Deps {
            settings_path: settings.clone(),
            keys,
            services: Arc::new(services),
            out,
        });
        Rig {
            speaker,
            samples,
            settings,
            _dir: dir,
            server,
        }
    }

    fn line(text: &str) -> Line<'_> {
        Line {
            text,
            ..Line::default()
        }
    }

    fn kind(text: &str, kind: Kind) -> Line<'_> {
        Line {
            text,
            kind,
            ..Line::default()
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
        let id = queued_id(
            r.speaker
                .say(line("Tests pass."), &Who::named("Claude Code"))
                .unwrap(),
        );
        let f = r.speaker.wait(id).await.unwrap();
        assert_eq!(f.outcome, Outcome::Done);
        assert_eq!(f.agent, "Claude Code");
        assert!(f.first_sound_ms.is_some());
        // v4 Turbo ignores a speed, so it isn't sent one.
        assert_eq!(r.samples.load(Ordering::SeqCst), 2400);
        let sent = &r.server.received_requests().await.unwrap()[0];
        assert!(!String::from_utf8_lossy(&sent.body).contains("speed"));
        assert_eq!(sent.headers["xi-api-key"], "k");
        assert!(
            sent.url
                .query()
                .unwrap()
                .contains("output_format=pcm_24000")
        );
    }

    /// The whole way through the real speakers: a line that ends, then one the user stops.
    #[tokio::test]
    #[ignore = "opens the speakers, silently, for about half a minute"]
    async fn the_mac_can_sleep_once_yap_is_quiet() {
        use crate::audio::{Speakers, speaker_tests::keeps_awake};
        let r = rig_with(Arc::new(Speakers::default()), Arc::default(), Some("k")).await;
        for stop in [false, true] {
            let id = queued_id(r.speaker.say(line("hi"), &Who::named("Codex")).unwrap());
            if stop {
                tokio::time::sleep(Duration::from_millis(60)).await;
                r.speaker.stop();
            }
            let f = r.speaker.wait(id).await.unwrap();
            let ended = Instant::now();
            assert!(keeps_awake(), "closed too soon");
            while keeps_awake() {
                assert!(ended.elapsed() < Duration::from_secs(15), "never closed");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            eprintln!("{:?}: closed after {:?}", f.outcome, ended.elapsed());
            assert!(ended.elapsed() > Duration::from_secs(9));
        }
    }

    #[tokio::test]
    async fn a_speed_the_service_cannot_do_is_done_here() {
        let r = rig(Hold::None, Some("k")).await;
        let id = queued_id(r.speaker.say(line("好了。"), &Who::named("Codex")).unwrap());
        r.speaker.wait(id).await.unwrap();
        // 100 ms from the service, at the pace for Chinese.
        let samples = r.samples.load(Ordering::SeqCst);
        assert!((1700..2150).contains(&samples), "{samples}");
    }

    #[tokio::test]
    async fn lines_wait_their_turn_and_stop_clears_everything() {
        let r = rig(Hold::UntilStopped, Some("k")).await;
        let mut events = r.speaker.subscribe();
        let first = queued_id(r.speaker.say(line("one"), &Who::named("Codex")).unwrap());
        // Let the first line start before queueing the rest.
        loop {
            if let Ok(Event::Speaking { .. }) = events.recv().await {
                break;
            }
        }
        let Said::Queued {
            id: second, ahead, ..
        } = r.speaker.say(line("two"), &Who::named("Cursor")).unwrap()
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
        let third = queued_id(r.speaker.say(line("three"), &Who::named("Codex")).unwrap());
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
        assert_eq!(
            r.speaker.say(line("hi"), &Who::named("Codex")).unwrap(),
            Said::SoundOff
        );
        assert!(!r.speaker.state().sound);
    }

    #[tokio::test]
    async fn a_missing_key_fails_with_a_readable_reason() {
        let r = rig(Hold::None, None).await;
        let e = r.speaker.say(line("hi"), &Who::named("Codex")).unwrap_err();
        assert_eq!(
            e.to_string(),
            "No ElevenLabs key yet. Add one in yap settings."
        );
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
        let id = queued_id(speaker.say(line("hi"), &Who::named("Codex")).unwrap());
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
        let a = queued_id(r.speaker.say(line("one"), &Who::named("Codex")).unwrap());
        let b = queued_id(r.speaker.say(line("two"), &Who::named("Codex")).unwrap());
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
        let a = queued_id(r.speaker.say(line("one"), &Who::named("Codex")).unwrap());
        let b = queued_id(r.speaker.say(line("two"), &Who::named("Codex")).unwrap());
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
        let a = queued_id(r.speaker.say(line("one"), &Who::named("Codex")).unwrap());
        let b = queued_id(r.speaker.say(line("two"), &Who::named("Codex")).unwrap());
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

    /// Start a line that holds the speakers until stopped, and wait until it plays.
    async fn hold_the_floor(r: &Rig, who: &Who) -> u64 {
        let mut events = r.speaker.subscribe();
        let id = queued_id(r.speaker.say(line("holding"), who).unwrap());
        while !matches!(events.recv().await, Ok(Event::Speaking { id: s, .. }) if s == id) {}
        id
    }

    fn order(r: &Rig) -> Vec<String> {
        r.speaker
            .inner
            .lock()
            .waiting
            .iter()
            .map(|u| u.text.clone())
            .collect()
    }

    #[tokio::test]
    async fn questions_go_first_but_a_session_keeps_its_own_order() {
        let r = rig(Hold::UntilStopped, Some("k")).await;
        let (codex, cursor) = (
            Who::session("1", "Codex", Some("yap")),
            Who::session("2", "Cursor", Some("web")),
        );
        hold_the_floor(&r, &Who::named("Terminal")).await;
        r.speaker
            .say(kind("c-update", Kind::Update), &codex)
            .unwrap();
        r.speaker.say(line("c-result"), &codex).unwrap();
        let said = r
            .speaker
            .say(kind("u-question", Kind::Question), &cursor)
            .unwrap();
        // Cursor's question goes ahead of Codex's lines...
        assert_eq!(order(&r), ["u-question", "c-update", "c-result"]);
        let Said::Queued {
            ahead,
            behind,
            others_waiting,
            ..
        } = said
        else {
            panic!()
        };
        assert_eq!(ahead, 1);
        assert_eq!(behind.as_deref(), Some("Terminal"));
        assert_eq!(others_waiting, 1);
        // ...and Cursor's later result stays behind its own question.
        r.speaker.say(line("u-result"), &cursor).unwrap();
        assert_eq!(
            order(&r),
            ["u-question", "c-update", "c-result", "u-result"]
        );
        r.speaker.stop();
    }

    #[tokio::test]
    async fn a_newer_update_replaces_the_older_one() {
        let r = rig(Hold::UntilStopped, Some("k")).await;
        let codex = Who::session("1", "Codex", None);
        hold_the_floor(&r, &Who::named("Terminal")).await;
        let old = queued_id(r.speaker.say(kind("50%", Kind::Update), &codex).unwrap());
        r.speaker.say(kind("80%", Kind::Update), &codex).unwrap();
        assert_eq!(order(&r), ["80%"]);
        assert_eq!(r.speaker.wait(old).await.unwrap().outcome, Outcome::Dropped);
        r.speaker.stop();
    }

    #[tokio::test]
    async fn stale_updates_are_not_said() {
        let r = rig(Hold::None, Some("k")).await;
        let codex = Who::session("1", "Codex", None);
        let id = queued_id(
            r.speaker
                .say(kind("old news", Kind::Update), &codex)
                .unwrap(),
        );
        // Age the line past the limit before the worker gets to it.
        {
            let mut q = r.speaker.inner.lock();
            if let Some(u) = q.waiting.iter_mut().find(|u| u.id == id) {
                u.queued -= UPDATE_GOES_STALE + Duration::from_secs(1);
            }
        }
        let outcome = r.speaker.wait(id).await.unwrap().outcome;
        // The worker may have started it before we aged it; otherwise it was dropped.
        assert!(matches!(outcome, Outcome::Dropped | Outcome::Done));
    }

    #[tokio::test]
    async fn interrupt_cuts_off_only_your_own_lines() {
        let r = rig(Hold::UntilStopped, Some("k")).await;
        let (codex, cursor) = (
            Who::session("1", "Codex", None),
            Who::session("2", "Cursor", None),
        );
        let mine = hold_the_floor(&r, &codex).await;
        let queued = queued_id(r.speaker.say(line("more"), &codex).unwrap());
        let theirs = queued_id(r.speaker.say(line("theirs"), &cursor).unwrap());
        let fix = Line {
            text: "correction",
            replaces: Some(Replaces::All),
            ..Line::default()
        };
        let said = r.speaker.say(fix, &codex).unwrap();
        // The correction goes ahead of Cursor's line.
        assert_eq!(order(&r), ["correction", "theirs"]);
        assert_eq!(
            r.speaker.wait(mine).await.unwrap().outcome,
            Outcome::Stopped
        );
        assert_eq!(
            r.speaker.wait(queued).await.unwrap().outcome,
            Outcome::Stopped
        );
        let Said::Queued {
            you_were_stopped,
            since_last,
            ..
        } = said
        else {
            panic!()
        };
        // Cutting yourself off doesn't count as the user stopping you.
        assert!(!you_were_stopped);
        assert_eq!(
            since_last,
            [
                Report {
                    id: mine,
                    fate: Fate::Withdrawn
                },
                Report {
                    id: queued,
                    fate: Fate::Withdrawn
                }
            ]
        );
        // Cursor's line is untouched.
        assert_eq!(r.speaker.inner.recent_finished(theirs), None);
        r.speaker.stop();
    }

    #[tokio::test]
    async fn a_session_hears_that_the_user_stopped_it() {
        let r = rig(Hold::UntilStopped, Some("k")).await;
        let codex = Who::session("1", "Codex", None);
        hold_the_floor(&r, &codex).await;
        r.speaker.stop();
        let Said::Queued {
            you_were_stopped, ..
        } = r.speaker.say(line("again"), &codex).unwrap()
        else {
            panic!()
        };
        assert!(you_were_stopped);
        let Said::Queued {
            you_were_stopped, ..
        } = r.speaker.say(line("and again"), &codex).unwrap()
        else {
            panic!()
        };
        assert!(!you_were_stopped, "told once only");
        r.speaker.stop();
    }

    fn texts_sent(sent: &[wiremock::Request]) -> Vec<String> {
        sent.iter()
            .map(|r| {
                let v: serde_json::Value = serde_json::from_slice(&r.body).unwrap();
                v["text"].as_str().unwrap_or_default().to_string()
            })
            .collect()
    }

    #[tokio::test]
    async fn a_change_of_speaker_is_announced_only_when_several_talk() {
        let r = rig(Hold::None, Some("k")).await;
        let codex = Who::session("1", "Codex", Some("yap"));
        let cursor = Who::session("2", "Cursor", None);
        let a = queued_id(r.speaker.say(line("first"), &codex).unwrap());
        r.speaker.wait(a).await;
        let b = queued_id(r.speaker.say(line("second"), &codex).unwrap());
        r.speaker.wait(b).await;
        let c = queued_id(r.speaker.say(line("third"), &cursor).unwrap());
        r.speaker.wait(c).await;
        let d = queued_id(r.speaker.say(line("fourth"), &codex).unwrap());
        r.speaker.wait(d).await;
        assert_eq!(
            texts_sent(&requests(&r).await),
            [
                "first",
                "second",
                "Cursor.",
                "third",
                "Codex, yap.",
                "fourth"
            ]
        );
    }

    #[tokio::test]
    async fn a_replacement_takes_the_waiting_lines_place() {
        let r = rig(Hold::UntilStopped, Some("k")).await;
        let (codex, cursor) = (
            Who::session("1", "Codex", None),
            Who::session("2", "Cursor", None),
        );
        hold_the_floor(&r, &Who::named("Terminal")).await;
        let old = queued_id(r.speaker.say(line("old"), &codex).unwrap());
        r.speaker.say(line("theirs"), &cursor).unwrap();
        r.speaker.say(line("after"), &codex).unwrap();
        let fix = Line {
            text: "new",
            replaces: Some(Replaces::Line(old)),
            ..Line::default()
        };
        let Said::Queued {
            ahead, since_last, ..
        } = r.speaker.say(fix, &codex).unwrap()
        else {
            panic!()
        };
        assert_eq!(order(&r), ["new", "theirs", "after"]);
        assert_eq!(ahead, 1);
        assert_eq!(
            since_last,
            [Report {
                id: old,
                fate: Fate::Withdrawn
            }]
        );
        // Replacing a line that is already gone just says the new one.
        let late = Line {
            text: "late",
            replaces: Some(Replaces::Line(old)),
            ..Line::default()
        };
        r.speaker.say(late, &codex).unwrap();
        assert_eq!(order(&r), ["new", "theirs", "after", "late"]);
        r.speaker.stop();
    }

    #[tokio::test]
    async fn replacing_the_playing_line_cuts_it_off_and_goes_next() {
        let r = rig(Hold::UntilStopped, Some("k")).await;
        let (codex, cursor) = (
            Who::session("1", "Codex", None),
            Who::session("2", "Cursor", None),
        );
        let playing = hold_the_floor(&r, &codex).await;
        r.speaker
            .say(kind("question", Kind::Question), &cursor)
            .unwrap();
        let fix = Line {
            text: "fixed",
            replaces: Some(Replaces::Line(playing)),
            ..Line::default()
        };
        r.speaker.say(fix, &codex).unwrap();
        assert_eq!(order(&r), ["fixed", "question"]);
        assert_eq!(
            r.speaker.wait(playing).await.unwrap().outcome,
            Outcome::Stopped
        );
        r.speaker.stop();
    }

    #[tokio::test]
    async fn unsay_takes_back_only_your_own_lines() {
        let r = rig(Hold::UntilStopped, Some("k")).await;
        let (codex, cursor) = (
            Who::session("1", "Codex", None),
            Who::session("2", "Cursor", None),
        );
        let playing = hold_the_floor(&r, &codex).await;
        let a = queued_id(r.speaker.say(line("a"), &codex).unwrap());
        r.speaker.say(line("theirs"), &cursor).unwrap();
        let b = queued_id(r.speaker.say(line("b"), &codex).unwrap());

        let one = r.speaker.unsay(&codex, Some(b));
        assert_eq!(
            one,
            Unsaid {
                withdrawn: vec![b],
                cut_off: None
            }
        );
        // Cursor can't take back Codex's lines.
        assert_eq!(r.speaker.unsay(&cursor, Some(a)), Unsaid::default());
        let all = r.speaker.unsay(&codex, None);
        assert_eq!(
            all,
            Unsaid {
                withdrawn: vec![playing, a],
                cut_off: Some(playing)
            }
        );
        assert_eq!(order(&r), ["theirs"]);
        let fates: Vec<Fate> = r
            .speaker
            .outlook(&codex)
            .since_last
            .into_iter()
            .map(|r| r.fate)
            .collect();
        assert_eq!(fates, [Fate::Withdrawn, Fate::Withdrawn, Fate::Withdrawn]);
        r.speaker.stop();
    }

    #[tokio::test]
    async fn each_reply_says_what_became_of_earlier_lines() {
        let r = rig(Hold::None, Some("k")).await;
        let codex = Who::session("1", "Codex", None);
        let a = queued_id(r.speaker.say(line("first"), &codex).unwrap());
        r.speaker.wait(a).await;
        let Said::Queued { since_last, .. } = r.speaker.say(line("second"), &codex).unwrap() else {
            panic!()
        };
        assert_eq!(
            since_last,
            [Report {
                id: a,
                fate: Fate::Heard
            }]
        );
        // Told once only.
        let outlook = r.speaker.outlook(&codex);
        assert!(outlook.since_last.iter().all(|r| r.id != a));
    }

    #[tokio::test]
    async fn the_outlook_shows_your_words_and_only_names_others() {
        let r = rig(Hold::UntilStopped, Some("k")).await;
        let codex = Who::session("1", "Codex", Some("web"));
        let cursor = Who::session("2", "Cursor", Some("api"));
        let playing = hold_the_floor(&r, &codex).await;
        r.speaker
            .say(kind("secret plan", Kind::Question), &cursor)
            .unwrap();
        let mine = queued_id(r.speaker.say(line("my next line"), &codex).unwrap());

        let seen = r.speaker.outlook(&codex);
        let p = seen.playing.as_ref().unwrap();
        assert!(p.yours);
        assert_eq!(p.id, Some(playing));
        assert_eq!(p.text.as_deref(), Some("holding"));
        assert_eq!(seen.yours.len(), 1);
        assert_eq!(seen.yours[0].id, mine);
        assert_eq!(seen.yours[0].text, "my next line");
        assert_eq!(seen.yours[0].ahead, 2);
        assert_eq!(
            seen.others,
            [Others {
                who: "Cursor · api".into(),
                lines: 1,
                questions: 1
            }]
        );

        let theirs = r.speaker.outlook(&cursor);
        let p = theirs.playing.unwrap();
        assert!(!p.yours);
        assert_eq!((p.id, p.text), (None, None));
        let json = serde_json::to_string(&r.speaker.outlook(&cursor)).unwrap();
        assert!(!json.contains("my next line") && !json.contains("holding"));

        r.speaker.stop();
        let after = r.speaker.outlook(&codex);
        assert_eq!(after.user_stopped_secs_ago, Some(0));
        assert_eq!(
            after.since_last,
            [
                Report {
                    id: playing,
                    fate: Fate::StoppedByUser {
                        while_playing: true
                    }
                },
                Report {
                    id: mine,
                    fate: Fate::StoppedByUser {
                        while_playing: false
                    }
                },
            ]
        );
    }

    #[tokio::test]
    async fn a_line_that_names_its_project_is_not_announced() {
        let r = rig(Hold::None, Some("k")).await;
        let codex = Who::session("1", "Codex", Some("web"));
        let cursor = Who::session("2", "Cursor", Some("api"));
        let a = queued_id(r.speaker.say(line("first"), &codex).unwrap());
        r.speaker.wait(a).await;
        let b = queued_id(r.speaker.say(line("API build passed."), &cursor).unwrap());
        r.speaker.wait(b).await;
        let c = queued_id(r.speaker.say(line("third"), &codex).unwrap());
        r.speaker.wait(c).await;
        assert_eq!(
            texts_sent(&requests(&r).await),
            ["first", "API build passed.", "Codex, web.", "third"]
        );
    }

    #[tokio::test]
    async fn a_voice_on_trial_is_used_and_never_announced() {
        let r = rig(Hold::None, Some("k")).await;
        let codex = Who::session("1", "Codex", None);
        let a = queued_id(r.speaker.say(line("first"), &codex).unwrap());
        r.speaker.wait(a).await;
        let trial = Line {
            text: "Hi, I'm Alice.",
            try_voice: Some(TryVoice {
                provider: ProviderId::Elevenlabs,
                choice: VoiceChoice::new("eleven_flash_v2_5", "alice-id"),
                speed: None,
            }),
            ..Line::default()
        };
        let b = queued_id(
            r.speaker
                .say(trial, &Who::session("settings", "yap", None))
                .unwrap(),
        );
        r.speaker.wait(b).await;
        let sent = requests(&r).await;
        assert_eq!(texts_sent(&sent), ["first", "Hi, I'm Alice."]);
        assert!(sent[1].url.path().contains("alice-id"));
        let body: serde_json::Value = serde_json::from_slice(&sent[1].body).unwrap();
        assert_eq!(body["model_id"], "eleven_flash_v2_5");
    }

    #[test]
    fn events_never_carry_the_words() {
        let e = Event::Queued {
            id: 1,
            agent: "Codex".into(),
            project: None,
            waiting: 0,
        };
        let json = serde_json::to_string(&e).unwrap();
        assert_eq!(
            json,
            r#"{"event":"queued","id":1,"agent":"Codex","waiting":0}"#
        );
    }
}
