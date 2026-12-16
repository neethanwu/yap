//! Turning audio bytes into sound as they arrive.
//!
//! A service's response body is fed into a blocking [`ByteReader`], decoded on a worker
//! thread ([`decode`]) and appended to a [`Playback`] piece by piece, so the first words
//! play while the rest is still downloading.

use std::io::Read;
use std::num::NonZero;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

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

/// The default output device, through rodio. The device is opened on first use and kept
/// open on its own thread.
#[derive(Default)]
pub struct Speakers {
    mixer: OnceLock<std::result::Result<rodio::mixer::Mixer, String>>,
}

impl Speakers {
    fn mixer(&self) -> Result<&rodio::mixer::Mixer> {
        self.mixer
            .get_or_init(|| {
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::Builder::new()
                    .name("yap-audio".into())
                    .spawn(
                        move || match rodio::DeviceSinkBuilder::open_default_sink() {
                            Ok(mut sink) => {
                                sink.log_on_drop(false);
                                let _ = tx.send(Ok(sink.mixer().clone()));
                                // Keep the device open for the life of the process.
                                loop {
                                    std::thread::park();
                                }
                            }
                            Err(e) => {
                                let _ = tx.send(Err(e.to_string()));
                            }
                        },
                    )
                    .map_err(|e| e.to_string())?;
                rx.recv().map_err(|e| e.to_string())?
            })
            .as_ref()
            .map_err(|e| Error::Audio(e.clone()))
    }
}

impl AudioOut for Speakers {
    fn start(&self) -> Result<Arc<dyn Playback>> {
        let player = rodio::Player::connect_new(self.mixer()?);
        Ok(Arc::new(RodioPlayback {
            player: Arc::new(player),
            stopped: AtomicBool::new(false),
        }))
    }
}

struct RodioPlayback {
    player: Arc<rodio::Player>,
    stopped: AtomicBool,
}

/// How long a stopped line takes to fade out. A hard cut clicks and sounds broken.
pub const FADE_OUT: std::time::Duration = std::time::Duration::from_millis(80);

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

/// Plays through the real speakers, so it's opt-in: `cargo test -p yap-core -- --ignored`.
#[cfg(test)]
mod speaker_tests {
    use super::*;
    use std::time::{Duration, Instant};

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
}
