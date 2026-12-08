//! Core Audio for the macOS backend: [`Hal`] on `AudioObject` properties (`AudioObjectGetPropertyData` and
//! `AudioObjectSetPropertyData`). Only this module of the macOS code is unsafe; the mapping is in `mac_logic.rs`.

use std::ffi::c_void;
use std::mem::{MaybeUninit, size_of};
use std::ptr::{NonNull, null};
use std::time::{Duration, Instant};

use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectHasProperty,
    AudioObjectID, AudioObjectPropertyAddress, AudioObjectSetPropertyData,
    AudioStreamRangedDescription, kAudioDevicePropertyDataSource,
    kAudioDevicePropertyDataSourceNameForIDCFString, kAudioDevicePropertyDataSources,
    kAudioDevicePropertyMute, kAudioDevicePropertyStreams, kAudioDevicePropertyVolumeDecibels,
    kAudioDevicePropertyVolumeScalar, kAudioHardwarePropertyDefaultInputDevice,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyDevices,
    kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyScopeInput,
    kAudioObjectPropertyScopeOutput, kAudioObjectSystemObject,
    kAudioStreamPropertyAvailablePhysicalFormats, kAudioStreamPropertyPhysicalFormat,
};
use objc2_core_audio_types::{
    AudioStreamBasicDescription, AudioValueTranslation, kAudioFormatLinearPCM,
};
use objc2_core_foundation::{CFRetained, CFString};

use crate::Flow;
use crate::mac_logic::{Asbd, DeviceId, Hal};

/// How long a setter waits for Core Audio to show an asynchronous change.
const SETTLE: Duration = Duration::from_secs(2);
const SETTLE_STEP: Duration = Duration::from_millis(20);

const SYSTEM: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

fn addr(selector: u32, scope: u32, element: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: scope,
        mElement: element,
    }
}

fn scope(flow: Flow) -> u32 {
    match flow {
        Flow::Playback => kAudioObjectPropertyScopeOutput,
        Flow::Recording => kAudioObjectPropertyScopeInput,
    }
}

fn status_text(status: i32) -> String {
    let b = status.to_be_bytes();
    if b.iter().all(|c| c.is_ascii_graphic() || *c == b' ') {
        format!("Core Audio error '{}'", String::from_utf8_lossy(&b))
    } else {
        format!("Core Audio error {status}")
    }
}

/// A fixed-size property. `T` is plain data (numbers or a `repr(C)` struct of them).
fn get<T: Copy>(obj: AudioObjectID, a: AudioObjectPropertyAddress) -> Option<T> {
    let mut v = MaybeUninit::<T>::uninit();
    let mut size = size_of::<T>() as u32;
    // SAFETY: `a` and `size` live across the call; `v` has room for `size` bytes, and Core Audio writes at most that
    // many. The value is used only when Core Audio said it wrote exactly a `T`.
    let status = unsafe {
        AudioObjectGetPropertyData(
            obj,
            NonNull::from(&a),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::new_unchecked(v.as_mut_ptr().cast::<c_void>()),
        )
    };
    // SAFETY: Core Audio filled all of `v` (status 0, full size), and `T` is plain data.
    (status == 0 && size as usize == size_of::<T>()).then(|| unsafe { v.assume_init() })
}

/// An array property of `T`s.
fn get_vec<T: Copy>(obj: AudioObjectID, a: AudioObjectPropertyAddress) -> Option<Vec<T>> {
    let mut size = 0u32;
    // SAFETY: `a` and `size` live across the call.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(obj, NonNull::from(&a), 0, null(), NonNull::from(&mut size))
    };
    if status != 0 {
        return None;
    }
    let n = size as usize / size_of::<T>();
    let mut v: Vec<T> = Vec::with_capacity(n);
    if n == 0 {
        return Some(v);
    }
    let mut size = (n * size_of::<T>()) as u32;
    // SAFETY: `v` has capacity for `size` bytes (n `T`s); Core Audio writes at most `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            obj,
            NonNull::from(&a),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::new_unchecked(v.as_mut_ptr().cast::<c_void>()),
        )
    };
    if status != 0 {
        return None;
    }
    // SAFETY: Core Audio wrote `size` bytes, whole `T`s of plain data.
    unsafe { v.set_len((size as usize / size_of::<T>()).min(n)) };
    Some(v)
}

fn set<T: Copy>(
    obj: AudioObjectID,
    a: AudioObjectPropertyAddress,
    value: &T,
) -> Result<(), String> {
    // SAFETY: `a` and `value` live across the call; Core Audio reads `size_of::<T>()` bytes of `value`.
    let status = unsafe {
        AudioObjectSetPropertyData(
            obj,
            NonNull::from(&a),
            0,
            null(),
            size_of::<T>() as u32,
            NonNull::from(value).cast::<c_void>(),
        )
    };
    if status == 0 {
        Ok(())
    } else {
        Err(status_text(status))
    }
}

/// A CFString Core Audio hands over (+1), as a `String`.
fn take_string(p: *const CFString) -> Option<String> {
    let p = NonNull::new(p.cast_mut())?;
    // SAFETY: Core Audio returns a retained CFString that the caller releases; `CFRetained` releases it once.
    let s = unsafe { CFRetained::from_raw(p) };
    Some(s.to_string())
}

/// Waits until `done` holds or [`SETTLE`] has passed.
fn settle(mut done: impl FnMut() -> bool) {
    let end = Instant::now() + SETTLE;
    while !done() && Instant::now() < end {
        std::thread::sleep(SETTLE_STEP);
    }
}

fn asbd(d: &AudioStreamBasicDescription) -> Asbd {
    Asbd {
        rate: d.mSampleRate,
        pcm: d.mFormatID == kAudioFormatLinearPCM,
        flags: d.mFormatFlags,
        bytes_per_frame: d.mBytesPerFrame,
        channels: d.mChannelsPerFrame,
        bits: d.mBitsPerChannel,
    }
}

/// Core Audio itself.
pub(crate) struct CoreAudio;

impl CoreAudio {
    fn first_stream(&self, dev: DeviceId, flow: Flow) -> Option<AudioObjectID> {
        get_vec::<AudioObjectID>(dev, addr(kAudioDevicePropertyStreams, scope(flow), 0))?
            .first()
            .copied()
    }

    /// The physical format of the first stream as Core Audio holds it, and the stream.
    fn raw_format(&self, dev: DeviceId, flow: Flow) -> Option<AudioStreamBasicDescription> {
        let stream = self.first_stream(dev, flow)?;
        get(
            stream,
            addr(
                kAudioStreamPropertyPhysicalFormat,
                kAudioObjectPropertyScopeGlobal,
                0,
            ),
        )
    }

    fn default_selector(flow: Flow) -> u32 {
        match flow {
            Flow::Playback => kAudioHardwarePropertyDefaultOutputDevice,
            Flow::Recording => kAudioHardwarePropertyDefaultInputDevice,
        }
    }
}

impl Hal for CoreAudio {
    fn devices(&mut self) -> Result<Vec<DeviceId>, String> {
        get_vec(
            SYSTEM,
            addr(
                kAudioHardwarePropertyDevices,
                kAudioObjectPropertyScopeGlobal,
                0,
            ),
        )
        .ok_or_else(|| "Core Audio did not list the audio devices.".into())
    }

    fn name(&mut self, dev: DeviceId) -> Option<String> {
        take_string(get(
            dev,
            addr(kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal, 0),
        )?)
    }

    fn default_device(&mut self, flow: Flow) -> Option<DeviceId> {
        get(
            SYSTEM,
            addr(
                Self::default_selector(flow),
                kAudioObjectPropertyScopeGlobal,
                0,
            ),
        )
        .filter(|d: &DeviceId| *d != 0)
    }

    fn set_default_device(&mut self, flow: Flow, dev: DeviceId) -> Result<(), String> {
        set(
            SYSTEM,
            addr(
                Self::default_selector(flow),
                kAudioObjectPropertyScopeGlobal,
                0,
            ),
            &dev,
        )?;
        settle(|| self.default_device(flow) == Some(dev));
        Ok(())
    }

    fn channels(&mut self, dev: DeviceId, flow: Flow) -> u32 {
        self.raw_format(dev, flow)
            .map_or(0, |f| f.mChannelsPerFrame)
    }

    fn has_volume(&mut self, dev: DeviceId, flow: Flow, element: u32) -> bool {
        let a = addr(kAudioDevicePropertyVolumeScalar, scope(flow), element);
        // SAFETY: `a` lives across the call, which only reads it.
        unsafe { AudioObjectHasProperty(dev, NonNull::from(&a)) }
    }

    fn volume(&mut self, dev: DeviceId, flow: Flow, element: u32) -> Option<f32> {
        get(
            dev,
            addr(kAudioDevicePropertyVolumeScalar, scope(flow), element),
        )
    }

    fn volume_db(&mut self, dev: DeviceId, flow: Flow, element: u32) -> Option<f32> {
        get(
            dev,
            addr(kAudioDevicePropertyVolumeDecibels, scope(flow), element),
        )
    }

    fn set_volume(
        &mut self,
        dev: DeviceId,
        flow: Flow,
        element: u32,
        v: f32,
    ) -> Result<(), String> {
        let v = v.clamp(0.0, 1.0);
        set(
            dev,
            addr(kAudioDevicePropertyVolumeScalar, scope(flow), element),
            &v,
        )?;
        // The device moves in steps, so near enough is there.
        settle(|| {
            self.volume(dev, flow, element)
                .is_some_and(|g| (g - v).abs() < 0.01)
        });
        Ok(())
    }

    fn mute(&mut self, dev: DeviceId, flow: Flow, element: u32) -> Option<bool> {
        get::<u32>(dev, addr(kAudioDevicePropertyMute, scope(flow), element)).map(|m| m != 0)
    }

    fn set_mute(&mut self, dev: DeviceId, flow: Flow, element: u32, m: bool) -> Result<(), String> {
        set(
            dev,
            addr(kAudioDevicePropertyMute, scope(flow), element),
            &u32::from(m),
        )?;
        settle(|| self.mute(dev, flow, element) == Some(m));
        Ok(())
    }

    fn data_sources(&mut self, dev: DeviceId, flow: Flow) -> Vec<(u32, String)> {
        let ids: Vec<u32> =
            get_vec(dev, addr(kAudioDevicePropertyDataSources, scope(flow), 0)).unwrap_or_default();
        ids.into_iter()
            .filter_map(|mut id| {
                let mut name: *const CFString = std::ptr::null();
                let mut t = AudioValueTranslation {
                    mInputData: NonNull::from(&mut id).cast(),
                    mInputDataSize: size_of::<u32>() as u32,
                    mOutputData: NonNull::from(&mut name).cast(),
                    mOutputDataSize: size_of::<*const CFString>() as u32,
                };
                let a = addr(
                    kAudioDevicePropertyDataSourceNameForIDCFString,
                    scope(flow),
                    0,
                );
                let mut size = size_of::<AudioValueTranslation>() as u32;
                // SAFETY: `t` points at `id` and `name`, which outlive the call; Core Audio reads the id and writes
                // a retained CFString pointer into `name`.
                let status = unsafe {
                    AudioObjectGetPropertyData(
                        dev,
                        NonNull::from(&a),
                        0,
                        null(),
                        NonNull::from(&mut size),
                        NonNull::from(&mut t).cast::<c_void>(),
                    )
                };
                if status != 0 {
                    return None;
                }
                take_string(name).map(|n| (id, n))
            })
            .collect()
    }

    fn data_source(&mut self, dev: DeviceId, flow: Flow) -> Option<u32> {
        get(dev, addr(kAudioDevicePropertyDataSource, scope(flow), 0))
    }

    fn set_data_source(&mut self, dev: DeviceId, flow: Flow, id: u32) -> Result<(), String> {
        set(
            dev,
            addr(kAudioDevicePropertyDataSource, scope(flow), 0),
            &id,
        )?;
        settle(|| self.data_source(dev, flow) == Some(id));
        Ok(())
    }

    fn formats(&mut self, dev: DeviceId, flow: Flow) -> Vec<Asbd> {
        let Some(stream) = self.first_stream(dev, flow) else {
            return Vec::new();
        };
        get_vec::<AudioStreamRangedDescription>(
            stream,
            addr(
                kAudioStreamPropertyAvailablePhysicalFormats,
                kAudioObjectPropertyScopeGlobal,
                0,
            ),
        )
        .unwrap_or_default()
        .iter()
        .map(|d| asbd(&d.mFormat))
        .collect()
    }

    fn format(&mut self, dev: DeviceId, flow: Flow) -> Option<Asbd> {
        self.raw_format(dev, flow).as_ref().map(asbd)
    }

    fn set_format(&mut self, dev: DeviceId, flow: Flow, f: &Asbd) -> Result<(), String> {
        let stream = self
            .first_stream(dev, flow)
            .ok_or("Core Audio shows no stream for the G6.")?;
        // The offered description itself, so every field Core Audio compares is as it listed it.
        let offered = get_vec::<AudioStreamRangedDescription>(
            stream,
            addr(
                kAudioStreamPropertyAvailablePhysicalFormats,
                kAudioObjectPropertyScopeGlobal,
                0,
            ),
        )
        .unwrap_or_default()
        .into_iter()
        .map(|d| d.mFormat)
        .find(|d| asbd(d) == *f)
        .ok_or("Core Audio no longer offers that format.")?;
        set(
            stream,
            addr(
                kAudioStreamPropertyPhysicalFormat,
                kAudioObjectPropertyScopeGlobal,
                0,
            ),
            &offered,
        )?;
        settle(|| self.format(dev, flow) == Some(*f));
        Ok(())
    }
}
