//! How fast a line is said. The user picks a speed around 1×, and 1× is a natural pace,
//! not whatever the service makes by default: voices read slower than people talk, and
//! Chinese more so than English.
//!
//! A service that takes a speed gets it, within its range. What it can't do, yap does
//! itself with [`Stretch`], which changes the pace and keeps the pitch.

use crate::settings::ProviderId;

/// How much faster than the voice's own reading English is said at 1×. Voices read it at
/// about 4.3 syllables a second (measured on 2026-12-23), pauses included, which is slow
/// for someone telling you something. Chosen by ear for Fish and ElevenLabs v4.
fn latin(provider: ProviderId, model: &str) -> f32 {
    if is_fish(provider, model) {
        1.25
    } else if is_eleven_v4(model) {
        1.0
    } else {
        1.1
    }
}

fn is_eleven_v4(model: &str) -> bool {
    model.contains("eleven_v4") || model.contains("eleven-v4")
}

fn is_fish(provider: ProviderId, model: &str) -> bool {
    provider == ProviderId::Fish || model.starts_with("fish-audio/")
}

/// The same for Chinese, which voices read at about 4.8 syllables a second. Chosen by
/// ear for Fish and ElevenLabs v4; all come out at about 6.
fn chinese(provider: ProviderId, model: &str) -> f32 {
    if is_fish(provider, model) {
        1.35
    } else if is_eleven_v4(model) {
        1.25
    } else {
        // Flash v2.5 speeds up more than it is asked to. Others weren't measured.
        1.15
    }
}

/// The speed to ask for so that `text` comes out at the pace the user chose.
pub fn speed(provider: ProviderId, model: &str, text: &str, chosen: f32) -> f32 {
    let natural = match language(text) {
        Language::Chinese => chinese(provider, model),
        Language::Latin => latin(provider, model),
        Language::Other => 1.0,
    };
    (natural * chosen).clamp(0.5, 3.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Chinese,
    Latin,
    Other,
}

/// Languages that weren't measured stay as the voice reads them. Latin script counts as
/// English, the only one of its languages that was.
pub fn language(text: &str) -> Language {
    let (mut han, mut kana, mut latin_words) = (0, false, 0);
    let mut in_word = false;
    let mut markup = None;
    for c in text.chars() {
        // Directions like [calm] or <slow> aren't said.
        if let Some(close) = markup {
            if c == close {
                markup = None;
            }
            continue;
        }
        match c {
            '[' => markup = Some(']'),
            '<' => markup = Some('>'),
            _ => {}
        }
        let latin = c.is_alphabetic() && c < '\u{250}';
        if latin && !in_word {
            latin_words += 1;
        }
        in_word = latin || (in_word && matches!(c, '\'' | '\u{2019}'));
        han += usize::from(('\u{3400}'..='\u{9fff}').contains(&c));
        kana |= ('\u{3041}'..='\u{30fa}').contains(&c);
    }
    if kana {
        Language::Other
    } else if han > 0 && han >= latin_words {
        Language::Chinese
    } else if latin_words > 0 {
        Language::Latin
    } else {
        Language::Other
    }
}

/// The part of a speed a service does itself, and what is left for yap to do.
/// `range` is None when the service or the model has no speed.
pub fn split(want: f32, range: Option<(f32, f32)>) -> (Option<f64>, f32) {
    let Some((min, max)) = range else {
        return (None, want);
    };
    // Two decimals: 1.2 as an f32 is a hair over 1.2, and a service refuses that.
    let sent = (f64::from(want.clamp(min, max)) * 100.0).round() / 100.0;
    (Some(sent), want / sent as f32)
}

/// Whether what is left is worth touching the sound for.
pub fn audible(speed: f32) -> bool {
    (speed - 1.0).abs() > 0.02
}

/// Changes the pace of sound as it streams, without changing its pitch (WSOLA): the output
/// is built from overlapping windows of the input, taken closer together or further apart,
/// each moved a little to where it best continues the one before.
pub struct Stretch {
    speed: f64,
    channels: usize,
    /// Frames between windows in the output. A window is two of these.
    hop: usize,
    /// How far a window may move to fit.
    reach: usize,
    /// Input not needed yet, interleaved, and its first channel mix for matching.
    input: Vec<f32>,
    mono: Vec<f32>,
    /// Where the next window should start in `mono`.
    next: f64,
    /// Where the sound of the last window carries on in `mono`.
    follow: Option<usize>,
    /// The second half of the last window, faded out.
    tail: Vec<f32>,
}

impl Stretch {
    pub fn new(speed: f32, channels: u16, sample_rate: u32) -> Self {
        let channels = usize::from(channels.max(1));
        let hop = (sample_rate as usize / 66).max(8);
        Self {
            speed: f64::from(speed),
            channels,
            hop,
            // 10 ms each way: a whole period of the lowest voices.
            reach: sample_rate as usize / 100,
            input: Vec::new(),
            mono: Vec::new(),
            next: 0.0,
            follow: None,
            tail: vec![0.0; hop * channels],
        }
    }

    /// Take more sound; give back what is ready.
    pub fn push(&mut self, samples: &[f32]) -> Vec<f32> {
        self.input.extend_from_slice(samples);
        let n = self.channels as f32;
        self.mono.extend(
            samples
                .chunks_exact(self.channels)
                .map(|f| f.iter().sum::<f32>() / n),
        );
        self.run()
    }

    /// The sound still held back at the end.
    pub fn finish(mut self) -> Vec<f32> {
        let end = self.mono.len();
        let silence = 2 * self.hop + 2 * self.reach;
        self.input.resize((end + silence) * self.channels, 0.0);
        self.mono.resize(end + silence, 0.0);
        // Stop where the real sound does, not after the silence.
        let left = ((end as f64 - self.next).max(0.0) / self.speed) as usize;
        let mut out = self.run();
        out.truncate(left * self.channels);
        out
    }

    fn run(&mut self) -> Vec<f32> {
        let (hop, ch) = (self.hop, self.channels);
        let mut out = Vec::new();
        loop {
            let at = self.next as usize;
            let need = (at + self.reach).max(self.follow.unwrap_or(0)) + 2 * hop;
            if need > self.mono.len() {
                break;
            }
            let start = match self.follow {
                Some(f) => self.best(at, f),
                None => at,
            };
            for i in 0..hop {
                // The first window has nothing to fade in over.
                let up = match self.follow {
                    Some(_) => fade(i, hop),
                    None => 1.0,
                };
                for c in 0..ch {
                    out.push(self.tail[i * ch + c] + self.input[(start + i) * ch + c] * up);
                    self.tail[i * ch + c] =
                        self.input[(start + hop + i) * ch + c] * (1.0 - fade(i, hop));
                }
            }
            self.follow = Some(start + hop);
            self.next += hop as f64 * self.speed;
            self.forget();
        }
        out
    }

    /// The start near `at` whose sound is most like what follows the last window.
    fn best(&self, at: usize, follow: usize) -> usize {
        let want = &self.mono[follow..follow + self.hop];
        let mut best = (f32::MIN, at);
        for start in at.saturating_sub(self.reach)..=at + self.reach {
            let (mut dot, mut energy) = (0.0f32, 1e-6f32);
            for (a, b) in want
                .iter()
                .zip(&self.mono[start..start + self.hop])
                .step_by(2)
            {
                dot += a * b;
                energy += b * b;
            }
            let score = dot / energy.sqrt();
            // In silence everything fits: stay near where it should be.
            if score > best.0 + 1e-6
                || (score >= best.0 - 1e-6 && start.abs_diff(at) < best.1.abs_diff(at))
            {
                best = (score, start);
            }
        }
        best.1
    }

    /// Drop input no later window can reach.
    fn forget(&mut self) {
        let keep = (self.next as usize)
            .saturating_sub(self.reach)
            .min(self.follow.unwrap_or(0));
        // Not every time: moving the rest down costs too.
        if keep > 32 * self.hop {
            self.mono.drain(..keep);
            self.input.drain(..keep * self.channels);
            self.next -= keep as f64;
            self.follow = self.follow.map(|f| f - keep);
        }
    }
}

/// A raised cosine from 0 to 1.
fn fade(i: usize, n: usize) -> f32 {
    0.5 - 0.5 * (std::f32::consts::PI * (i as f32 + 0.5) / n as f32).cos()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_language_has_its_own_pace() {
        for (text, want) in [
            ("Tests pass, and it's on your screen.", Language::Latin),
            ("新的测试版可以装了，你先用用看。", Language::Chinese),
            ("jotto 1.4 已经合进 main 了。", Language::Chinese),
            ("The label now reads 设置, as you asked.", Language::Latin),
            ("[calm] 好了，<slow>你看看</slow>", Language::Chinese),
            ("テストは全部通りました。", Language::Other),
            ("Всё готово.", Language::Other),
            ("", Language::Other),
        ] {
            assert_eq!(language(text), want, "{text}");
        }
        use ProviderId::{Elevenlabs, Fish, Openrouter};
        for (provider, model, zh, en) in [
            (Fish, "s3-pro", 1.35, 1.25),
            (Elevenlabs, "eleven_v4_turbo", 1.25, 1.0),
            (Elevenlabs, "eleven_flash_v2_5", 1.15, 1.1),
            (Openrouter, "fish-audio/s2-pro", 1.35, 1.25),
            (Openrouter, "elevenlabs/eleven-v4-turbo", 1.25, 1.0),
            (Openrouter, "elevenlabs/eleven-flash-v2.5", 1.15, 1.1),
        ] {
            assert_eq!(speed(provider, model, "好了。", 1.0), zh, "{model}");
            assert_eq!(speed(provider, model, "好了。", 1.5), zh * 1.5, "{model}");
            assert_eq!(speed(provider, model, "Done.", 1.0), en, "{model}");
        }
    }

    #[test]
    fn a_service_does_what_it_can_and_the_rest_is_left() {
        assert_eq!(split(1.32, None), (None, 1.32));
        assert_eq!(split(1.1, Some((0.5, 2.0))).0, Some(1.1));
        let (sent, left) = split(1.5, Some((0.7, 1.2)));
        // Exactly 1.2: ElevenLabs through OpenRouter refuses 1.2000000477.
        assert_eq!(sent, Some(1.2));
        assert!((left - 1.25).abs() < 1e-4);
        assert!(!audible(split(1.375, Some((0.5, 2.0))).1));
    }

    /// A 200 Hz tone, `ms` long.
    fn tone(rate: u32, channels: usize, ms: usize) -> Vec<f32> {
        (0..rate as usize * ms / 1000)
            .flat_map(|i| {
                let x = 0.5 * (std::f32::consts::TAU * 200.0 * i as f32 / rate as f32).sin();
                std::iter::repeat_n(x, channels)
            })
            .collect()
    }

    #[test]
    fn stretching_changes_the_length_and_keeps_the_pitch() {
        for (rate, channels) in [(24000, 1), (44100, 2)] {
            for speed in [0.8, 1.1, 1.25, 1.5] {
                let input = tone(rate, channels, 1500);
                let mut s = Stretch::new(speed, channels as u16, rate);
                // In uneven pieces, as they come off the network.
                let mut out = Vec::new();
                for piece in input.chunks(777 * channels) {
                    out.extend(s.push(piece));
                }
                out.extend(s.finish());

                let secs = out.len() as f32 / channels as f32 / rate as f32;
                assert!(
                    (secs - 1.5 / speed).abs() < 0.04,
                    "{speed}x of 1.5 s took {secs} s"
                );
                let left: Vec<f32> = out.iter().step_by(channels).copied().collect();
                let ups = left
                    .windows(2)
                    .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
                    .count();
                let hz = ups as f32 / secs;
                assert!((hz - 200.0).abs() < 6.0, "{speed}x came out at {hz} Hz");
                // No clicks or dips where windows meet.
                let step = std::f32::consts::TAU * 200.0 / rate as f32 * 0.5;
                let body = &left[..left.len() - rate as usize / 20];
                assert!(body.windows(2).all(|w| (w[1] - w[0]).abs() < step * 1.5));
            }
        }
    }

    #[test]
    fn short_and_silent_sound_is_fine() {
        assert!(Stretch::new(1.2, 1, 24000).finish().len() < 1000);
        let mut s = Stretch::new(1.2, 1, 24000);
        let mut out = s.push(&[0.0; 24000]);
        out.extend(s.finish());
        assert!(out.iter().all(|x| *x == 0.0));
        assert!((out.len() as f32 - 20000.0).abs() < 1000.0);
    }
}
