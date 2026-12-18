//! Lower other apps' sound while yap speaks, without pausing them.
//!
//! macOS has no volume per app, so yap borrows one: a Core Audio process tap (macOS 14.2+)
//! over the apps that are playing, muted at the source, and played back here a little
//! quieter. When yap is done the sound comes back up, then the tap goes and the apps play
//! straight to the speakers again. The sound only passes through: nothing is kept.
//!
//! Off by default. The first tap makes macOS ask whether yap may use other apps' audio.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How loud other sound is while yap speaks.
pub const LEVEL: f32 = 0.3;
/// How long the fade down and back up takes.
pub const FADE: Duration = Duration::from_millis(300);

/// Turns other sound down and back up. Cheap to clone; calls never block.
#[derive(Clone, Default)]
pub struct Ducker {
    inner: Arc<Inner>,
}

#[derive(Default)]
struct Inner {
    /// Bumped by every call, so a late "up" doesn't undo a newer "down".
    generation: AtomicU64,
    /// The gain other sound should reach, as f32 bits.
    target: Arc<AtomicU32>,
    active: Mutex<Option<imp::Active>>,
}

impl Ducker {
    pub fn new() -> Self {
        let d = Self::default();
        d.inner.target.store(1f32.to_bits(), Ordering::Relaxed);
        d
    }

    /// yap started speaking: fade other sound down.
    pub fn down(&self) {
        let generation = self.inner.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.inner.target.store(LEVEL.to_bits(), Ordering::Relaxed);
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            let mut active = inner.active.lock().unwrap_or_else(|e| e.into_inner());
            if active.is_some() || inner.generation.load(Ordering::SeqCst) != generation {
                return;
            }
            match imp::Active::start(inner.target.clone()) {
                Ok(a) => *active = a,
                Err(e) => tracing::warn!("couldn't lower other sound: {e}"),
            }
        });
    }

    /// yap is done: fade other sound back up, then hand it back to the speakers.
    pub fn up(&self) {
        let generation = self.inner.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.inner.target.store(1f32.to_bits(), Ordering::Relaxed);
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            std::thread::sleep(FADE + Duration::from_millis(60));
            let mut active = inner.active.lock().unwrap_or_else(|e| e.into_inner());
            if inner.generation.load(Ordering::SeqCst) == generation {
                *active = None;
            }
        });
    }
}

/// One step of the fade toward `target`, per frame at `rate` frames a second.
fn step(current: f32, target: f32, rate: f64) -> f32 {
    let max = (1.0 / (FADE.as_secs_f64() * rate)) as f32;
    current + (target - current).clamp(-max, max)
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod imp {
    use std::ffi::{CStr, c_void};
    use std::ptr::NonNull;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use block2::RcBlock;
    use objc2::AnyThread;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2_core_audio::{
        AudioDeviceCreateIOProcIDWithBlock, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID,
        AudioDeviceStart, AudioDeviceStop, AudioHardwareCreateAggregateDevice,
        AudioHardwareCreateProcessTap, AudioHardwareDestroyAggregateDevice,
        AudioHardwareDestroyProcessTap, AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize,
        AudioObjectID, AudioObjectPropertyAddress, CATapDescription, CATapMuteBehavior,
        kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceIsStackedKey,
        kAudioAggregateDeviceMainSubDeviceKey, kAudioAggregateDeviceNameKey,
        kAudioAggregateDeviceSubDeviceListKey, kAudioAggregateDeviceTapAutoStartKey,
        kAudioAggregateDeviceTapListKey, kAudioAggregateDeviceUIDKey,
        kAudioDevicePropertyDeviceUID, kAudioDevicePropertyNominalSampleRate,
        kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyProcessObjectList,
        kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject,
        kAudioProcessPropertyIsRunningOutput, kAudioProcessPropertyPID, kAudioSubDeviceUIDKey,
        kAudioSubTapDriftCompensationKey, kAudioSubTapUIDKey,
    };
    use objc2_core_audio_types::{AudioBuffer, AudioBufferList, AudioTimeStamp};
    use objc2_core_foundation::CFDictionary;
    use objc2_foundation::{
        NSArray, NSDictionary, NSMutableDictionary, NSNumber, NSString, NSUUID,
    };

    type IoBlock = dyn Fn(
        NonNull<AudioTimeStamp>,
        NonNull<AudioBufferList>,
        NonNull<AudioTimeStamp>,
        NonNull<AudioBufferList>,
        NonNull<AudioTimeStamp>,
    );

    /// A running tap: other sound passes through here at the current gain.
    pub struct Active {
        tap: AudioObjectID,
        device: AudioObjectID,
        proc_id: AudioDeviceIOProcID,
        _block: RcBlock<IoBlock>,
    }

    // SAFETY: Core Audio objects are plain ids, usable from any thread. The block is only
    // kept alive here; Core Audio calls it on its own IO thread, and it touches nothing
    // but atomics and the buffers it is handed.
    unsafe impl Send for Active {}

    fn fail(what: &str, status: i32) -> String {
        format!("{what} failed ({status})")
    }

    fn address(selector: u32) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress {
            mSelector: selector,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        }
    }

    fn get<T: Copy + Default>(object: AudioObjectID, selector: u32) -> Option<T> {
        let mut value = T::default();
        let mut size = std::mem::size_of::<T>() as u32;
        let status = unsafe {
            AudioObjectGetPropertyData(
                object,
                NonNull::from(&address(selector)),
                0,
                std::ptr::null(),
                NonNull::from(&mut size),
                NonNull::from(&mut value).cast(),
            )
        };
        (status == 0).then_some(value)
    }

    fn get_list(object: AudioObjectID, selector: u32) -> Vec<AudioObjectID> {
        let mut size = 0u32;
        let status = unsafe {
            AudioObjectGetPropertyDataSize(
                object,
                NonNull::from(&address(selector)),
                0,
                std::ptr::null(),
                NonNull::from(&mut size),
            )
        };
        if status != 0 || size == 0 {
            return Vec::new();
        }
        let mut list =
            vec![0 as AudioObjectID; size as usize / std::mem::size_of::<AudioObjectID>()];
        let status = unsafe {
            AudioObjectGetPropertyData(
                object,
                NonNull::from(&address(selector)),
                0,
                std::ptr::null(),
                NonNull::from(&mut size),
                NonNull::new(list.as_mut_ptr())
                    .expect("a vec is never null")
                    .cast(),
            )
        };
        if status != 0 {
            return Vec::new();
        }
        list.truncate(size as usize / std::mem::size_of::<AudioObjectID>());
        list
    }

    /// The output device's UID, which the aggregate device names its speakers by.
    fn device_uid(device: AudioObjectID) -> Option<Retained<NSString>> {
        let raw: *const c_void = get(device, kAudioDevicePropertyDeviceUID)?;
        // SAFETY: the property hands over a retained CFString, toll-free bridged.
        unsafe { Retained::from_raw(raw as *mut NSString) }
    }

    /// Process objects playing sound right now, other than yap itself.
    fn others_playing() -> Vec<AudioObjectID> {
        let me = std::process::id() as i32;
        get_list(
            kAudioObjectSystemObject as AudioObjectID,
            kAudioHardwarePropertyProcessObjectList,
        )
        .into_iter()
        .filter(|&p| get::<i32>(p, kAudioProcessPropertyPID).is_some_and(|pid| pid != me))
        .filter(|&p| get::<u32>(p, kAudioProcessPropertyIsRunningOutput).is_some_and(|r| r != 0))
        .collect()
    }

    fn key(k: &CStr) -> Retained<NSString> {
        NSString::from_str(k.to_str().unwrap_or_default())
    }

    fn dict(pairs: &[(&CStr, &AnyObject)]) -> Retained<NSDictionary<NSString, AnyObject>> {
        let d = NSMutableDictionary::<NSString, AnyObject>::new();
        for (k, v) in pairs {
            unsafe { d.setObject_forKey(v, objc2::runtime::ProtocolObject::from_ref(&*key(k))) };
        }
        Retained::into_super(d)
    }

    impl Active {
        /// Tap whatever is playing and start passing it through. `Ok(None)` when
        /// nothing else is playing.
        pub fn start(target: Arc<AtomicU32>) -> Result<Option<Self>, String> {
            let processes = others_playing();
            if processes.is_empty() {
                return Ok(None);
            }
            let output: AudioObjectID = get(
                kAudioObjectSystemObject as AudioObjectID,
                kAudioHardwarePropertyDefaultOutputDevice,
            )
            .ok_or("no output device")?;
            let output_uid = device_uid(output).ok_or("no output device id")?;
            let rate: f64 = get(output, kAudioDevicePropertyNominalSampleRate).unwrap_or(48_000.0);

            let numbers: Vec<Retained<NSNumber>> =
                processes.iter().map(|&p| NSNumber::new_u32(p)).collect();
            let description = unsafe {
                CATapDescription::initStereoMixdownOfProcesses(
                    CATapDescription::alloc(),
                    &NSArray::from_retained_slice(&numbers),
                )
            };
            unsafe {
                description.setMuteBehavior(CATapMuteBehavior::MutedWhenTapped);
                description.setPrivate(true);
            }
            let mut tap: AudioObjectID = 0;
            let status = unsafe { AudioHardwareCreateProcessTap(Some(&description), &mut tap) };
            if status != 0 {
                return Err(fail("creating the tap", status));
            }
            let tap_uid = unsafe { description.UUID().UUIDString() };

            let yes = NSNumber::new_bool(true);
            let no = NSNumber::new_bool(false);
            let sub = dict(&[(kAudioSubDeviceUIDKey, &output_uid)]);
            let tap_entry = dict(&[
                (kAudioSubTapUIDKey, &tap_uid),
                (kAudioSubTapDriftCompensationKey, &yes),
            ]);
            let name = NSString::from_str("yap, lowering other sound");
            let uid = NSUUID::new().UUIDString();
            let description = dict(&[
                (kAudioAggregateDeviceNameKey, &name),
                (kAudioAggregateDeviceUIDKey, &uid),
                (kAudioAggregateDeviceMainSubDeviceKey, &output_uid),
                (kAudioAggregateDeviceIsPrivateKey, &yes),
                (kAudioAggregateDeviceIsStackedKey, &no),
                (kAudioAggregateDeviceTapAutoStartKey, &yes),
                (
                    kAudioAggregateDeviceSubDeviceListKey,
                    &NSArray::from_retained_slice(&[sub]),
                ),
                (
                    kAudioAggregateDeviceTapListKey,
                    &NSArray::from_retained_slice(&[tap_entry]),
                ),
            ]);
            let mut device: AudioObjectID = 0;
            // SAFETY: NSDictionary and CFDictionary are toll-free bridged.
            let cf: &CFDictionary =
                unsafe { &*(Retained::as_ptr(&description) as *const CFDictionary) };
            let status =
                unsafe { AudioHardwareCreateAggregateDevice(cf, NonNull::from(&mut device)) };
            if status != 0 {
                unsafe { AudioHardwareDestroyProcessTap(tap) };
                return Err(fail("creating the device", status));
            }

            // Fades start from full volume: the tap has just muted the source.
            let current = AtomicU32::new(1f32.to_bits());
            let block = RcBlock::new(
                move |_now: NonNull<AudioTimeStamp>,
                      input: NonNull<AudioBufferList>,
                      _in_time: NonNull<AudioTimeStamp>,
                      output: NonNull<AudioBufferList>,
                      _out_time: NonNull<AudioTimeStamp>| {
                    let goal = f32::from_bits(target.load(Ordering::Relaxed));
                    let mut gain = f32::from_bits(current.load(Ordering::Relaxed));
                    unsafe { pass(input, output, goal, &mut gain, rate) };
                    current.store(gain.to_bits(), Ordering::Relaxed);
                },
            );
            let mut proc_id: AudioDeviceIOProcID = None;
            let status = unsafe {
                AudioDeviceCreateIOProcIDWithBlock(
                    NonNull::from(&mut proc_id),
                    device,
                    None,
                    RcBlock::as_ptr(&block),
                )
            };
            let this = Self {
                tap,
                device,
                proc_id,
                _block: block,
            };
            if status != 0 {
                return Err(fail("listening to the device", status));
            }
            let status = unsafe { AudioDeviceStart(device, this.proc_id) };
            if status != 0 {
                return Err(fail("starting the device", status));
            }
            tracing::info!("lowering other sound while yap speaks");
            Ok(Some(this))
        }
    }

    impl Drop for Active {
        fn drop(&mut self) {
            unsafe {
                if self.proc_id.is_some() {
                    AudioDeviceStop(self.device, self.proc_id);
                    AudioDeviceDestroyIOProcID(self.device, self.proc_id);
                }
                AudioHardwareDestroyAggregateDevice(self.device);
                AudioHardwareDestroyProcessTap(self.tap);
            }
        }
    }

    fn buffers<'a>(list: NonNull<AudioBufferList>) -> &'a [AudioBuffer] {
        let list = list.as_ptr();
        // SAFETY: Core Audio hands a list of `mNumberBuffers` buffers, laid out inline.
        unsafe {
            std::slice::from_raw_parts(
                std::ptr::addr_of!((*list).mBuffers).cast::<AudioBuffer>(),
                (*list).mNumberBuffers as usize,
            )
        }
    }

    /// Copy the tap's stereo into every output channel, at the fading gain.
    ///
    /// SAFETY: `input` and `output` are the buffer lists Core Audio passes the IO block,
    /// holding 32-bit float samples.
    unsafe fn pass(
        input: NonNull<AudioBufferList>,
        output: NonNull<AudioBufferList>,
        goal: f32,
        gain: &mut f32,
        rate: f64,
    ) {
        let ins = buffers(input);
        let outs = buffers(output);
        // The tap comes after any inputs of the speakers themselves: take the last stream.
        let Some(tap) = ins.last() else { return };
        if tap.mData.is_null() || tap.mNumberChannels == 0 {
            return;
        }
        let ic = tap.mNumberChannels as usize;
        let src = unsafe {
            std::slice::from_raw_parts(tap.mData as *const f32, tap.mDataByteSize as usize / 4)
        };
        let frames_in = src.len() / ic;
        let start = *gain;
        for out in outs {
            if out.mData.is_null() || out.mNumberChannels == 0 {
                continue;
            }
            let oc = out.mNumberChannels as usize;
            let dst = unsafe {
                std::slice::from_raw_parts_mut(
                    out.mData as *mut f32,
                    out.mDataByteSize as usize / 4,
                )
            };
            let frames = (dst.len() / oc).min(frames_in);
            let mut g = start;
            for f in 0..frames {
                g = super::step(g, goal, rate);
                for c in 0..oc {
                    dst[f * oc + c] = src[f * ic + c.min(ic - 1)] * g;
                }
            }
            *gain = g;
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use std::sync::Arc;
    use std::sync::atomic::AtomicU32;

    pub struct Active;

    impl Active {
        pub fn start(_target: Arc<AtomicU32>) -> Result<Option<Self>, String> {
            Ok(None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fades_take_the_fade_time() {
        let rate = 48_000.0;
        let mut g = 1.0;
        let frames = (FADE.as_secs_f64() * rate) as usize;
        for _ in 0..frames / 2 {
            g = step(g, LEVEL, rate);
        }
        assert!(g < 1.0 && g > LEVEL, "halfway down: {g}");
        for _ in 0..frames {
            g = step(g, LEVEL, rate);
        }
        assert_eq!(g, LEVEL);
        g = step(g, 1.0, rate);
        assert!(g > LEVEL);
    }
}
