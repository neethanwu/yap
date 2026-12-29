//! Turning audio bytes into sound as they arrive.
//!
//! A service's response body is fed into a blocking [`ByteReader`], decoded on a worker
//! thread ([`decode`]) and appended to a [`Playback`] piece by piece, so the first words
//! play while the rest is still downloading.

use std::io::Read;
use std::num::NonZero;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::mpsc;

use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    /// Raw signed 16-bit little-endian samples.
    Pcm16 {
        sample_rate: u32,
        channels: u16,
    },
    Mp3,
    Wav,
}

/// Somewhere to send sound. One [`Playback`] per utterance.
pub trait AudioOut: Send + Sync {
    fn start(&self) -> Result<Arc<dyn Playback>>;
}

pub trait Playback: Send + Sync {
    /// Queue interleaved samples. Ignored after [`Playback::stop`].
    fn append(&self, channels: u16, sample_rate: u32, samples: Vec<f32>);
    /// Silence now and drop everything queued.
    fn stop(&self);
    /// Pieces still queued or playing.
    fn pending(&self) -> usize;
}

// ---------- reading a byte stream on a blocking thread ----------

pub type Chunk = std::result::Result<Bytes, String>;

/// A `Read` over chunks sent from an async task. A dropped sender reads as the end.
pub struct ByteReader {
    rx: Mutex<mpsc::UnboundedReceiver<Chunk>>,
    buf: Bytes,
}

impl ByteReader {
    pub fn new() -> (mpsc::UnboundedSender<Chunk>, ByteReader) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            tx,
            ByteReader {
                rx: Mutex::new(rx),
                buf: Bytes::new(),
            },
        )
    }
}

impl Read for ByteReader {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.buf.is_empty() {
            let next = self
                .rx
                .get_mut()
                .unwrap_or_else(|e| e.into_inner())
                .blocking_recv();
            match next {
                None => return Ok(0),
                Some(Ok(b)) => self.buf = b,
                Some(Err(e)) => return Err(std::io::Error::other(e)),
            }
        }
        let n = out.len().min(self.buf.len());
        out[..n].copy_from_slice(&self.buf[..n]);
        self.buf = self.buf.slice(n..);
        Ok(n)
    }
}

// ---------- decoding ----------

/// Decode `reader` and hand interleaved f32 samples to `emit` as they become available.
/// Blocking: run it on a blocking thread.
pub fn decode(
    format: AudioFormat,
    reader: impl Read + Send + Sync + 'static,
    mut emit: impl FnMut(u16, u32, Vec<f32>),
) -> Result<()> {
    match format {
        AudioFormat::Pcm16 {
            sample_rate,
            channels,
        } => decode_pcm16(reader, sample_rate, channels, emit),
        AudioFormat::Mp3 | AudioFormat::Wav => decode_compressed(format, reader, &mut emit),
    }
}

fn decode_pcm16(
    mut reader: impl Read,
    sample_rate: u32,
    channels: u16,
    mut emit: impl FnMut(u16, u32, Vec<f32>),
) -> Result<()> {
    // 50 ms per piece: small enough to start fast, big enough to keep overhead low.
    let block = (sample_rate as usize / 20) * channels as usize * 2;
    let mut buf = vec![0u8; block];
    let mut carry: Option<u8> = None;
    loop {
        let mut filled = 0;
        if let Some(b) = carry.take() {
            buf[0] = b;
            filled = 1;
        }
        while filled < block {
            match reader.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(Error::Audio(e.to_string())),
            }
        }
        if filled == 0 {
            return Ok(());
        }
        let even = filled & !1;
        if even < filled {
            carry = Some(buf[even]);
        }
        let samples = buf[..even]
            .chunks_exact(2)
            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
            .collect::<Vec<_>>();
        if !samples.is_empty() {
            emit(channels, sample_rate, samples);
        }
        if filled < block {
            return Ok(());
        }
    }
}

fn decode_compressed(
    format: AudioFormat,
    reader: impl Read + Send + Sync + 'static,
    emit: &mut impl FnMut(u16, u32, Vec<f32>),
) -> Result<()> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::DecoderOptions;
    use symphonia::core::errors::Error as SymError;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::{MediaSourceStream, ReadOnlySource};
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let audio_err = |e: SymError| Error::Audio(e.to_string());
    let mss = MediaSourceStream::new(Box::new(ReadOnlySource::new(reader)), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(if format == AudioFormat::Mp3 {
        "mp3"
    } else {
        "wav"
    });
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(audio_err)?;
    let mut container = probed.format;
    let track = container
        .default_track()
        .ok_or_else(|| Error::Audio("no audio in the response".into()))?;
    let track_id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(audio_err)?;

    loop {
        let packet = match container.next_packet() {
            Ok(p) => p,
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Ok(());
            }
            Err(SymError::ResetRequired) => return Ok(()),
            Err(e) => return Err(audio_err(e)),
        };
        if packet.track_id() != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(buf) => {
                let spec = *buf.spec();
                let mut samples = SampleBuffer::<f32>::new(buf.capacity() as u64, spec);
                samples.copy_interleaved_ref(buf);
                emit(
                    spec.channels.count() as u16,
                    spec.rate,
                    samples.samples().to_vec(),
                );
            }
            // A damaged frame: skip it, as players do.
            Err(SymError::DecodeError(_)) => continue,
            Err(e) => return Err(audio_err(e)),
        }
    }
}

// ---------- nowhere (tests, machines without audio) ----------

/// Accepts sound and plays nothing.
pub struct Discard;

impl AudioOut for Discard {
    fn start(&self) -> Result<Arc<dyn Playback>> {
        Ok(Arc::new(Discard))
    }
}

impl Playback for Discard {
    fn append(&self, _: u16, _: u32, _: Vec<f32>) {}
    fn stop(&self) {}
    fn pending(&self) -> usize {
        0
    }
}

// ---------- the speakers ----------

/// How long the output stays open after a line. Long enough that lines close together
/// share it. It can't stay open for good: macOS won't sleep on its own while it is.
const QUIET: Duration = Duration::from_secs(10);

/// Something opened on first use, shared by its users, and closed once nobody has used
/// it for a while.
struct Shared<D> {
    state: Arc<Mutex<Held<D>>>,
    quiet: Duration,
}

struct Held<D> {
    open: Option<D>,
    users: usize,
    /// Counts uses, so only the wait that began after the last one closes it.
    uses: u64,
}

/// One use. What is open stays open at least until this drops.
struct InUse<D: Send + 'static> {
    state: Arc<Mutex<Held<D>>>,
    quiet: Duration,
}

fn held<D>(state: &Mutex<Held<D>>) -> std::sync::MutexGuard<'_, Held<D>> {
    state.lock().unwrap_or_else(|e| e.into_inner())
}

impl<D: Send + 'static> Shared<D> {
    fn new(quiet: Duration) -> Self {
        Self {
            state: Arc::new(Mutex::new(Held {
                open: None,
                users: 0,
                uses: 0,
            })),
            quiet,
        }
    }

    /// Use what is open if it `fits`; otherwise close it and `open` another.
    fn take<T>(
        &self,
        fits: impl Fn(&D) -> bool,
        open: impl FnOnce() -> Result<D>,
        get: impl FnOnce(&D) -> T,
    ) -> Result<(T, InUse<D>)> {
        let mut h = held(&self.state);
        if !h.open.as_ref().is_some_and(fits) {
            // Close the old one before opening the new one.
            h.open = None;
            h.open = Some(open()?);
        }
        let got = h.open.as_ref().map(get).expect("just opened");
        h.users += 1;
        h.uses += 1;
        drop(h);
        Ok((
            got,
            InUse {
                state: self.state.clone(),
                quiet: self.quiet,
            },
        ))
    }
}

impl<D: Send + 'static> Drop for InUse<D> {
    fn drop(&mut self) {
        let mut h = held(&self.state);
        h.users -= 1;
        if h.users > 0 {
            return;
        }
        let uses = h.uses;
        let (state, quiet) = (self.state.clone(), self.quiet);
        let waiting = std::thread::Builder::new()
            .name("yap-quiet".into())
            .spawn(move || {
                std::thread::sleep(quiet);
                let mut h = held(&state);
                if h.users == 0 && h.uses == uses {
                    h.open = None;
                }
            });
        if waiting.is_err() {
            h.open = None;
        }
    }
}

/// The default output device, through rodio. The device is opened for a line, on its own
/// thread, and closed after [`QUIET`]. When the user switches the output (headphones, a
/// Bluetooth speaker), the next line opens the new one; a device that failed to open is
/// tried again.
pub struct Speakers {
    device: Shared<Open>,
}

impl Default for Speakers {
    fn default() -> Self {
        Self::closing_after(QUIET)
    }
}

struct Open {
    /// The device it plays on.
    device: String,
    mixer: rodio::mixer::Mixer,
    /// Dropping it closes the device.
    _keep: std::sync::mpsc::Sender<()>,
}

/// About 50 ms of audio, as a power of two, within what the device accepts. rodio asks
/// for 2048 frames at 44.1 kHz, which some Bluetooth speakers refuse (they take at most 1024).
fn buffer_frames(
    rate: u32,
    supported: &rodio::cpal::SupportedBufferSize,
) -> rodio::cpal::BufferSize {
    use rodio::cpal::{BufferSize, SupportedBufferSize};
    let want = (rate / 20).max(1).next_power_of_two();
    match supported {
        SupportedBufferSize::Range { min, max } if min <= max => {
            BufferSize::Fixed(want.clamp(*min, *max))
        }
        _ => BufferSize::Default,
    }
}

fn device_name(d: &rodio::cpal::Device) -> String {
    use rodio::cpal::traits::DeviceTrait;
    d.description()
        .map(|x| x.name().to_string())
        .unwrap_or_default()
}

fn default_device() -> Option<rodio::cpal::Device> {
    use rodio::cpal::traits::HostTrait;
    rodio::cpal::default_host().default_output_device()
}

/// Open `device` on its own thread and keep it open until the returned sender drops.
fn open(device: rodio::cpal::Device) -> std::result::Result<Open, String> {
    use rodio::cpal::traits::DeviceTrait;
    let name = device_name(&device);
    let (tx, rx) = std::sync::mpsc::channel();
    let (keep, closed) = std::sync::mpsc::channel::<()>();
    std::thread::Builder::new()
        .name("yap-audio".into())
        .spawn(move || {
            let config = device.default_output_config().map_err(|e| e.to_string());
            let sink = config.and_then(|c| {
                let buffer = buffer_frames(c.sample_rate(), c.buffer_size());
                rodio::DeviceSinkBuilder::from_device(device)
                    .map(|b| b.with_buffer_size(buffer))
                    .and_then(|b| b.open_stream())
                    .or_else(|_| rodio::DeviceSinkBuilder::open_default_sink())
                    .map_err(|e| e.to_string())
            });
            match sink {
                Ok(mut sink) => {
                    sink.log_on_drop(false);
                    let _ = tx.send(Ok(sink.mixer().clone()));
                    // Hold the device until `keep` is dropped.
                    let _ = closed.recv();
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                }
            }
        })
        .map_err(|e| e.to_string())?;
    let mixer = rx.recv().map_err(|e| e.to_string())??;
    Ok(Open {
        device: name,
        mixer,
        _keep: keep,
    })
}

impl Speakers {
    fn closing_after(quiet: Duration) -> Self {
        Self {
            device: Shared::new(quiet),
        }
    }
}

impl AudioOut for Speakers {
    fn start(&self) -> Result<Arc<dyn Playback>> {
        let device = default_device().ok_or_else(|| Error::Audio("no output device".into()))?;
        let name = device_name(&device);
        let (mixer, in_use) = self.device.take(
            |o| o.device == name,
            || {
                let o = open(device).map_err(Error::Audio)?;
                tracing::info!(device = %o.device, "audio output opened");
                Ok(o)
            },
            |o| o.mixer.clone(),
        )?;
        Ok(Arc::new(RodioPlayback {
            player: Arc::new(rodio::Player::connect_new(&mixer)),
            stopped: AtomicBool::new(false),
            _in_use: in_use,
        }))
    }
}

struct RodioPlayback {
    player: Arc<rodio::Player>,
    stopped: AtomicBool,
    _in_use: InUse<Open>,
}

/// How long a stopped line takes to fade out. A hard cut clicks and sounds broken.
pub const FADE_OUT: Duration = Duration::from_millis(80);

impl Playback for RodioPlayback {
    fn append(&self, channels: u16, sample_rate: u32, samples: Vec<f32>) {
        if self.stopped.load(Ordering::SeqCst) {
            return;
        }
        let (Some(ch), Some(rate)) = (NonZero::new(channels), NonZero::new(sample_rate)) else {
            return;
        };
        self.player
            .append(rodio::buffer::SamplesBuffer::new(ch, rate, samples));
    }

    fn stop(&self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        // Fade on a short-lived thread; the caller moves on at once.
        let player = self.player.clone();
        let _ = std::thread::Builder::new()
            .name("yap-fade".into())
            .spawn(move || {
                const STEPS: u32 = 8;
                let start = player.volume();
                for i in (0..STEPS).rev() {
                    player.set_volume(start * i as f32 / STEPS as f32);
                    std::thread::sleep(FADE_OUT / STEPS);
                }
                player.stop();
            });
    }

    fn pending(&self) -> usize {
        if self.stopped.load(Ordering::SeqCst) {
            0
        } else {
            self.player.len()
        }
    }
}

#[cfg(test)]
mod tests {
    use rodio::cpal::{BufferSize, SupportedBufferSize};

    #[test]
    fn the_buffer_fits_what_the_device_takes() {
        let bluetooth = SupportedBufferSize::Range { min: 14, max: 1024 };
        assert_eq!(buffer_frames(44_100, &bluetooth), BufferSize::Fixed(1024));
        let built_in = SupportedBufferSize::Range { min: 15, max: 4096 };
        assert_eq!(buffer_frames(48_000, &built_in), BufferSize::Fixed(4096));
        assert_eq!(buffer_frames(16_000, &built_in), BufferSize::Fixed(1024));
        assert_eq!(
            buffer_frames(48_000, &SupportedBufferSize::Unknown),
            BufferSize::Default
        );
    }

    use super::*;

    fn collect(format: AudioFormat, bytes: Vec<u8>) -> Vec<(u16, u32, Vec<f32>)> {
        let mut out = Vec::new();
        decode(format, std::io::Cursor::new(bytes), |c, r, s| {
            out.push((c, r, s))
        })
        .unwrap();
        out
    }

    #[test]
    fn pcm16_decodes_in_50ms_pieces() {
        // 0.12 s of mono 24 kHz: two full 50 ms pieces and a partial one.
        let n = 2880;
        let bytes: Vec<u8> = (0..n)
            .flat_map(|i| ((i % 100) as i16 * 100).to_le_bytes())
            .collect();
        let pieces = collect(
            AudioFormat::Pcm16 {
                sample_rate: 24000,
                channels: 1,
            },
            bytes,
        );
        let lens: Vec<usize> = pieces.iter().map(|p| p.2.len()).collect();
        assert_eq!(lens, [1200, 1200, 480]);
        assert_eq!(pieces[0].2[1], 100.0 / 32768.0);
    }

    #[test]
    fn byte_reader_handles_split_samples() {
        let (tx, reader) = ByteReader::new();
        // One sample (0x0102 = 258) split across two network chunks.
        tx.send(Ok(Bytes::from_static(&[0x02]))).unwrap();
        tx.send(Ok(Bytes::from_static(&[0x01, 0x00, 0x00])))
            .unwrap();
        drop(tx);
        let mut out = Vec::new();
        decode(
            AudioFormat::Pcm16 {
                sample_rate: 24000,
                channels: 1,
            },
            reader,
            |_, _, s| out.extend(s),
        )
        .unwrap();
        assert_eq!(out, [258.0 / 32768.0, 0.0]);
    }

    #[test]
    fn network_errors_surface() {
        let (tx, reader) = ByteReader::new();
        tx.send(Err("connection reset".into())).unwrap();
        let r = decode(
            AudioFormat::Pcm16 {
                sample_rate: 24000,
                channels: 1,
            },
            reader,
            |_, _, _| {},
        );
        assert!(r.unwrap_err().to_string().contains("connection reset"));
    }

    #[test]
    fn wav_decodes() {
        // A 10 ms 16 kHz mono WAV.
        let samples: Vec<i16> = (0..160).map(|i| (i * 50) as i16).collect();
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + data.len() as u32).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(1u16.to_le_bytes());
        wav.extend(16000u32.to_le_bytes());
        wav.extend((16000u32 * 2).to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend((data.len() as u32).to_le_bytes());
        wav.extend(&data);
        let pieces = collect(AudioFormat::Wav, wav);
        let total: usize = pieces.iter().map(|p| p.2.len()).sum();
        assert_eq!(total, 160);
        assert_eq!(pieces[0].1, 16000);
    }
}

#[cfg(test)]
mod shared_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use std::time::Instant;

    const QUIET: Duration = Duration::from_millis(200);

    /// Counts what was opened and closed.
    #[derive(Default, Clone)]
    struct Count {
        opened: Arc<AtomicUsize>,
        closed: Arc<AtomicUsize>,
    }

    struct Device(&'static str, Count);

    impl Drop for Device {
        fn drop(&mut self) {
            self.1.closed.fetch_add(1, Ordering::SeqCst);
        }
    }

    impl Count {
        fn take(&self, s: &Shared<Device>, name: &'static str) -> InUse<Device> {
            s.take(
                |d| d.0 == name,
                || {
                    self.opened.fetch_add(1, Ordering::SeqCst);
                    Ok(Device(name, self.clone()))
                },
                |_| (),
            )
            .unwrap()
            .1
        }

        fn now(&self) -> (usize, usize) {
            (
                self.opened.load(Ordering::SeqCst),
                self.closed.load(Ordering::SeqCst),
            )
        }

        fn closes(&self, n: usize) {
            let t = Instant::now();
            while self.now().1 < n {
                assert!(t.elapsed() < Duration::from_secs(5), "never closed");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    #[test]
    fn closes_after_quiet_and_opens_again() {
        let (s, c) = (Shared::new(QUIET), Count::default());
        let line = c.take(&s, "a");
        // However long the line, it stays open.
        std::thread::sleep(QUIET * 2);
        assert_eq!(c.now(), (1, 0));
        let ended = Instant::now();
        drop(line);
        c.closes(1);
        assert!(ended.elapsed() >= QUIET);
        let _line = c.take(&s, "a");
        assert_eq!(c.now(), (2, 1));
    }

    #[test]
    fn an_earlier_wait_never_closes_a_later_line() {
        let (s, c) = (Shared::new(QUIET), Count::default());
        drop(c.take(&s, "a"));
        let line = c.take(&s, "a");
        std::thread::sleep(QUIET * 2);
        assert_eq!(c.now(), (1, 0));
        drop(line);
        c.closes(1);
        assert_eq!(c.now(), (1, 1));
    }

    #[test]
    fn stays_open_until_the_last_user_is_done() {
        let (s, c) = (Shared::new(QUIET), Count::default());
        let (one, two) = (c.take(&s, "a"), c.take(&s, "a"));
        drop(one);
        std::thread::sleep(QUIET * 2);
        assert_eq!(c.now(), (1, 0));
        drop(two);
        c.closes(1);
    }

    #[test]
    fn a_new_device_takes_over_and_a_failed_one_is_tried_again() {
        let (s, c) = (Shared::new(QUIET), Count::default());
        drop(c.take(&s, "a"));
        let line = c.take(&s, "b");
        assert_eq!(c.now(), (2, 1));
        drop(line);
        c.closes(2);

        let failed = s.take(|_| true, || Err(Error::Audio("busy".into())), |_| ());
        assert!(failed.is_err());
        let _line = c.take(&s, "a");
        assert_eq!(c.now(), (3, 2));
    }
}

/// Plays through the real speakers, so it's opt-in: `cargo test -p yap-core -- --ignored`.
#[cfg(test)]
pub(crate) mod speaker_tests {
    use super::*;
    use std::time::Instant;

    fn tone(ms: u32) -> Vec<f32> {
        let rate = 24000;
        (0..rate * ms / 1000)
            .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 0.03)
            .collect()
    }

    #[test]
    #[ignore = "makes a short quiet beep"]
    fn plays_and_stops_quickly() {
        let out = Speakers::default();
        let pb = out.start().expect("an output device");
        pb.append(1, 24000, tone(150));
        let t = Instant::now();
        while pb.pending() > 0 {
            assert!(t.elapsed() < Duration::from_secs(2), "never finished");
            std::thread::sleep(Duration::from_millis(5));
        }
        let played = t.elapsed();
        assert!(
            played >= Duration::from_millis(120),
            "finished too early: {played:?}"
        );

        let pb = out.start().unwrap();
        pb.append(1, 24000, tone(2000));
        std::thread::sleep(Duration::from_millis(100));
        pb.stop();
        assert_eq!(pb.pending(), 0);
        eprintln!("150 ms tone played in {played:?}");
    }

    /// Whether this process is keeping the Mac awake with an open output.
    pub(crate) fn keeps_awake() -> bool {
        let out = std::process::Command::new("pmset")
            .args(["-g", "assertions"])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .contains(&format!("Created for PID: {}.", std::process::id()))
    }

    fn until(what: &str, f: impl Fn() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < Duration::from_secs(10), "{what}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    #[ignore = "opens the speakers, silently"]
    fn lets_the_mac_sleep_after_a_line() {
        let out = Speakers::closing_after(Duration::from_secs(1));
        for round in 0..3 {
            let t = Instant::now();
            let pb = out.start().expect("an output device");
            let opened = t.elapsed();
            pb.append(1, 24000, vec![0.0; 24000]);
            until("never kept awake", keeps_awake);
            until("never finished", || pb.pending() == 0);
            eprintln!(
                "round {round}: opened in {opened:?}, 1 s in {:?}",
                t.elapsed()
            );
            drop(pb);
            until("still keeps the Mac awake", || !keeps_awake());
        }
    }
}
