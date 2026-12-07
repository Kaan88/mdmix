//! Windows Core Audio reads and writes.
//!
//! Reads: endpoints, topology parts, the speaker mask, the meter. Writes: an endpoint's scalar volume and mute
//! (`IAudioEndpointVolume::SetMasterVolumeLevelScalar` / `SetMute`) and a topology part's mute and level
//! (`IAudioMute::SetMute`, `IAudioVolumeLevel::SetLevelUniform`), all with a null event context.
//!
//! COM rules kept here: every public entry point first joins the calling thread to the MTA ([`ComGuard`]) and drops
//! all its interface pointers before the guard goes; pointers are never handed to another thread (the types that
//! hold them are `!Send`).

#![deny(unsafe_op_in_unsafe_fn)]

use std::ffi::c_void;
use std::marker::PhantomData;

use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{E_FAIL, PROPERTYKEY};
use windows::Win32::Media::Audio::Endpoints::{IAudioEndpointVolume, IAudioMeterInformation};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_EXCLUSIVE, DEVICE_STATE_ACTIVE, EDataFlow, IAudioClient, IAudioMute,
    IAudioVolumeLevel, IDeviceTopology, IMMDevice, IMMDeviceEnumerator, IPart, MMDeviceEnumerator,
    PKEY_AudioEndpoint_PhysicalSpeakers, PKEY_AudioEngine_DeviceFormat, WAVEFORMATEX,
    WAVEFORMATEXTENSIBLE, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{
    CLSCTX_ALL, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, STGM_READ,
};
use windows::Win32::System::Variant::{VT_BLOB, VT_LPWSTR, VT_UI4};
use windows::core::{GUID, HRESULT, IUnknown, Interface, PCWSTR, PWSTR, Result};

use crate::{
    DeviceFormat, EndpointVolume, Flow, FormatCache, FormatChoices, LevelRange, Probe,
    TopologyControl, build_mixer, is_g6_endpoint, monitoring_label, round_percent, round2,
};

/// Joins the calling thread to the MTA and leaves it again on drop (only when this guard joined it). The raw-pointer
/// marker makes it `!Send` and `!Sync`, so it can't be dropped on another thread.
pub(crate) struct ComGuard(bool, PhantomData<*const ()>);

impl ComGuard {
    pub(crate) fn new() -> Self {
        // SAFETY: plain call with no pointers; an error (e.g. the thread already is an STA) just means we don't
        // own an initialisation and must not call CoUninitialize.
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        ComGuard(hr.is_ok(), PhantomData)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx of `new` on this same thread (the guard isn't Send);
            // every interface pointer was dropped before it (see the field order of `Meter`, locals elsewhere).
            unsafe { CoUninitialize() };
        }
    }
}

/// Copies a COM-allocated wide string and frees it.
fn take_string(p: PWSTR) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: `p` came from a Core Audio call that hands back a NUL-terminated string allocated with
    // CoTaskMemAlloc; we read it once and free it once.
    unsafe {
        let s = String::from_utf16_lossy(p.as_wide());
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

/// Reads a string or u32 property and clears the variant.
enum Prop {
    Text(String),
    U32(u32),
    Blob(Vec<u8>),
    Other,
}

fn property(dev: &IMMDevice, key: &PROPERTYKEY) -> Result<Prop> {
    // SAFETY: COM calls on interface pointers we own; `GetValue` fills `pv`, which we read by its type tag
    // (`vt`) only, and then release with PropVariantClear.
    unsafe {
        let store = dev.OpenPropertyStore(STGM_READ)?;
        let mut pv: PROPVARIANT = store.GetValue(key)?;
        let inner = &pv.Anonymous.Anonymous;
        let prop = if inner.vt == VT_LPWSTR {
            let p = inner.Anonymous.pwszVal;
            if p.is_null() {
                Prop::Text(String::new())
            } else {
                Prop::Text(String::from_utf16_lossy(p.as_wide()))
            }
        } else if inner.vt == VT_UI4 {
            Prop::U32(inner.Anonymous.ulVal)
        } else if inner.vt == VT_BLOB {
            let blob = inner.Anonymous.blob;
            if blob.pBlobData.is_null() {
                Prop::Blob(Vec::new())
            } else {
                // The blob owns `cbSize` bytes at `pBlobData` until PropVariantClear below.
                Prop::Blob(
                    std::slice::from_raw_parts(blob.pBlobData, blob.cbSize as usize).to_vec(),
                )
            }
        } else {
            Prop::Other
        };
        let _ = PropVariantClear(&mut pv);
        Ok(prop)
    }
}

pub(crate) fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: creates the system's device enumerator object; no pointers passed.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER) }
}

/// `_g6_devices`: active endpoints of one direction whose name looks like a G6, in enumeration order.
pub(crate) fn g6_devices(
    en: &IMMDeviceEnumerator,
    flow: EDataFlow,
) -> Result<Vec<(String, IMMDevice)>> {
    let mut out = Vec::new();
    // SAFETY: COM calls on interface pointers we own; indexes stay below the count the collection reported.
    unsafe {
        let devices = en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        for i in 0..devices.GetCount()? {
            let dev = devices.Item(i)?;
            let name = match property(&dev, &PKEY_Device_FriendlyName)? {
                Prop::Text(t) => t,
                _ => String::new(),
            };
            if is_g6_endpoint(&name) {
                out.push((name, dev));
            }
        }
    }
    Ok(out)
}

pub(crate) fn device_id(dev: &IMMDevice) -> Result<String> {
    // SAFETY: GetId returns a CoTaskMem string that `take_string` frees.
    unsafe { dev.GetId().map(take_string) }
}

/// `_default_id`: the default (console role) endpoint of a direction, if there is one.
fn default_id(en: &IMMDeviceEnumerator, flow: EDataFlow) -> Option<String> {
    // SAFETY: plain COM calls on pointers we own.
    unsafe { en.GetDefaultAudioEndpoint(flow, eConsole).ok() }.and_then(|d| device_id(&d).ok())
}

fn endpoints(en: &IMMDeviceEnumerator) -> Result<Vec<EndpointVolume>> {
    let mut results = Vec::new();
    for (flow, kind) in [(eRender, Flow::Playback), (eCapture, Flow::Recording)] {
        let default = default_id(en, flow);
        for (name, dev) in g6_devices(en, flow)? {
            // SAFETY: Activate gives us our own reference to the endpoint's volume interface; the getters write
            // to the locals we pass.
            let (db, scalar, muted) = unsafe {
                let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None)?;
                (
                    vol.GetMasterVolumeLevel()?,
                    vol.GetMasterVolumeLevelScalar()?,
                    vol.GetMute()?,
                )
            };
            // NaN or infinity can't be rounded, which ends up as `mixer: null`
            let level_percent = round_percent(f64::from(scalar)).ok_or(E_FAIL)?;
            results.push(EndpointVolume {
                name,
                flow: kind,
                level_db: round2(f64::from(db)),
                level_percent,
                muted: muted.as_bool(),
                is_default: default.as_deref() == Some(device_id(&dev)?.as_str()),
            });
        }
    }
    Ok(results)
}

/// `_part_activate`: a control interface of a topology part, or `None` when the part doesn't have it.
fn part_activate<T: Interface>(part: &IPart) -> Option<T> {
    let mut raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: Activate writes an owned interface pointer for the IID we ask for into `raw` on success; we wrap it
    // as that same interface type exactly once.
    unsafe {
        part.Activate(CLSCTX_ALL.0, &T::IID, Some(&mut raw)).ok()?;
        if raw.is_null() {
            None
        } else {
            Some(T::from_raw(raw))
        }
    }
}

fn read_part(part: &IPart) -> Result<Option<TopologyControl>> {
    // the per-channel dB level interface, read through the IAudioVolumeLevel IID
    let level = part_activate::<IAudioVolumeLevel>(part);
    let mute = part_activate::<IAudioMute>(part);
    if level.is_none() && mute.is_none() {
        return Ok(None);
    }
    // SAFETY: COM calls on pointers we own; channel indexes stay below the reported channel count.
    unsafe {
        let mut ctl = TopologyControl {
            name: take_string(part.GetName()?),
            ..Default::default()
        };
        if let Some(level) = level {
            for ch in 0..level.GetChannelCount()? {
                ctl.level_db.push(round2(f64::from(level.GetLevel(ch)?)));
            }
            let (mut lo, mut hi, mut step) = (0.0f32, 0.0f32, 0.0f32);
            // A part that doesn't report a range keeps its level read only; it doesn't make the whole mixer fail.
            if level.GetLevelRange(0, &mut lo, &mut hi, &mut step).is_ok() {
                ctl.level_range = LevelRange {
                    min_db: f64::from(lo),
                    max_db: f64::from(hi),
                    step_db: f64::from(step),
                }
                .checked();
            }
        }
        if let Some(mute) = mute {
            ctl.muted = Some(mute.GetMute()?.as_bool());
        }
        Ok(Some(ctl))
    }
}

/// Every volume/mute part on the playback endpoints' upstream paths, in the read's order.
fn monitoring_parts(en: &IMMDeviceEnumerator) -> Result<Vec<IPart>> {
    let mut parts = Vec::new();
    // Global IDs seen on any endpoint: a part upstream of both Speakers and SPDIF Out is listed once.
    let mut seen: Vec<String> = Vec::new();
    for (_name, dev) in g6_devices(en, eRender)? {
        // SAFETY: COM calls on pointers we own; part indexes stay below the count the list reported.
        unsafe {
            let topo: IDeviceTopology = dev.Activate(CLSCTX_ALL, None)?;
            let device_side = topo.GetConnector(0)?.GetConnectedTo()?;
            let start: IPart = device_side.cast()?;
            let mut stack = vec![start];
            while let Some(part) = stack.pop() {
                let pid = take_string(part.GetGlobalId()?);
                if seen.contains(&pid) {
                    continue;
                }
                seen.push(pid);
                let mut incoming = Vec::new();
                if let Ok(list) = part.EnumPartsIncoming() {
                    for i in 0..list.GetCount()? {
                        incoming.push(list.GetPart(i)?);
                    }
                }
                parts.push(part);
                stack.extend(incoming);
            }
        }
    }
    Ok(parts)
}

/// `monitoring`: walk upstream from the playback endpoint's connector and collect every volume/mute part.
fn monitoring(en: &IMMDeviceEnumerator) -> Result<Vec<TopologyControl>> {
    let mut controls: Vec<(String, TopologyControl)> = Vec::new();
    for part in monitoring_parts(en)? {
        if let Some(ctl) = read_part(&part)? {
            let mut key = ctl.name.clone();
            while controls.iter().any(|(k, _)| *k == key) {
                key.push('\'');
            }
            controls.push((key, ctl));
        }
    }
    Ok(controls.into_iter().map(|(_, c)| c).collect())
}

/// `speaker_mask`: PKEY_AudioEndpoint_PhysicalSpeakers of the first G6 playback endpoint that has one.
fn speaker_mask(en: &IMMDeviceEnumerator) -> Result<Option<u32>> {
    for (_name, dev) in g6_devices(en, eRender)? {
        if let Prop::U32(mask) = property(&dev, &PKEY_AudioEndpoint_PhysicalSpeakers)? {
            return Ok(Some(mask));
        }
    }
    Ok(None)
}

/// `read_mixer` on Windows: `None` on any Core Audio error.
pub fn read_mixer() -> Option<crate::Mixer> {
    let _com = ComGuard::new();
    fn all() -> Result<crate::Mixer> {
        let en = enumerator()?;
        let eps = endpoints(&en)?;
        let mon = monitoring(&en)?;
        let mask = speaker_mask(&en)?;
        Ok(build_mixer(&eps, &mon, mask))
    }
    all().ok()
}

pub(crate) fn core_error(e: windows::core::Error) -> String {
    format!("Core Audio refused: {e}")
}

/// The G6 endpoint a write targets: the one `short` names, or for `None` the default endpoint of that direction when
/// it is a G6 and otherwise the first one — the same pick the read makes for the playback master.
pub(crate) fn endpoint_of(
    flow: EDataFlow,
    short: Option<&str>,
) -> std::result::Result<IMMDevice, String> {
    let en = enumerator().map_err(core_error)?;
    let mut devices = g6_devices(&en, flow).map_err(core_error)?;
    if devices.is_empty() {
        return Err("Windows has no G6 audio endpoint.".into());
    }
    if let Some(want) = short {
        return devices
            .into_iter()
            .find(|(name, _)| crate::short_name(name).eq_ignore_ascii_case(want))
            .map(|(_, dev)| dev)
            .ok_or_else(|| format!("Windows has no G6 endpoint named {want}."));
    }
    let default = default_id(&en, flow);
    let found = default.and_then(|id| {
        devices
            .iter()
            .position(|(_, dev)| device_id(dev).ok().as_deref() == Some(id.as_str()))
    });
    Ok(devices.swap_remove(found.unwrap_or(0)).1)
}

pub(crate) fn flow_of(flow: Flow) -> EDataFlow {
    match flow {
        Flow::Playback => eRender,
        Flow::Recording => eCapture,
    }
}

/// `set_endpoint_volume`: `IAudioEndpointVolume::SetMasterVolumeLevelScalar` on the G6 endpoint, null event context.
pub fn set_endpoint_volume(
    flow: Flow,
    short: Option<&str>,
    percent: i64,
) -> std::result::Result<(), String> {
    let _com = ComGuard::new();
    let dev = endpoint_of(flow_of(flow), short)?;
    // SAFETY: Activate gives this thread its own reference to the endpoint's volume interface; the scalar is
    // 0.0..=1.0 (clamped by `scalar_of_percent`) and the event context is null, as for Windows' own mixer.
    unsafe {
        let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).map_err(core_error)?;
        vol.SetMasterVolumeLevelScalar(crate::scalar_of_percent(percent), std::ptr::null())
            .map_err(|e| format!("Windows did not take the volume: {e}"))
    }
}

/// `set_endpoint_mute`: `IAudioEndpointVolume::SetMute` on the G6 endpoint, null event context.
pub fn set_endpoint_mute(
    flow: Flow,
    short: Option<&str>,
    muted: bool,
) -> std::result::Result<(), String> {
    let _com = ComGuard::new();
    let dev = endpoint_of(flow_of(flow), short)?;
    // SAFETY: as `set_endpoint_volume`: an owned interface pointer used on this thread only.
    unsafe {
        let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None).map_err(core_error)?;
        vol.SetMute(muted, std::ptr::null())
            .map_err(|e| format!("Windows did not take the mute: {e}"))
    }
}

/// The monitoring part with this mixer label: the ' Mute' part for a mute, the one with a level for a level.
fn monitoring_part(strip: &str, mute: bool) -> std::result::Result<IPart, String> {
    let en = enumerator().map_err(core_error)?;
    for part in monitoring_parts(&en).map_err(core_error)? {
        // SAFETY: GetName returns a CoTaskMem string that `take_string` frees.
        let name = unsafe { part.GetName() }
            .map(take_string)
            .map_err(core_error)?;
        if monitoring_label(&name) != strip {
            continue;
        }
        let is_mute = name.ends_with(" Mute");
        if is_mute == mute {
            let has_control = if mute {
                part_activate::<IAudioMute>(&part).is_some()
            } else {
                part_activate::<IAudioVolumeLevel>(&part).is_some()
            };
            if has_control {
                return Ok(part);
            }
        }
    }
    Err(format!(
        "Windows has no G6 monitoring part named {strip} {}.",
        if mute { "to mute" } else { "with a level" }
    ))
}

/// `set_monitoring_mute`: `IAudioMute::SetMute` on the part the read groups under `strip`.
pub fn set_monitoring_mute(strip: &str, muted: bool) -> std::result::Result<(), String> {
    let _com = ComGuard::new();
    let part = monitoring_part(strip, true)?;
    let mute = part_activate::<IAudioMute>(&part)
        .ok_or_else(|| format!("Windows' {strip} part has no mute control."))?;
    // SAFETY: an owned interface pointer used on this thread only; null event context.
    unsafe {
        mute.SetMute(muted, None)
            .map_err(|e| format!("Windows did not take the {strip} mute: {e}"))
    }
}

/// `set_monitoring_level`: `IAudioVolumeLevel::SetLevelUniform` on the part the read groups under `strip`, with the
/// level clamped to the range the part reports right now.
pub fn set_monitoring_level(strip: &str, db: f64) -> std::result::Result<(), String> {
    let _com = ComGuard::new();
    let part = monitoring_part(strip, false)?;
    let level = part_activate::<IAudioVolumeLevel>(&part)
        .ok_or_else(|| format!("Windows' {strip} part has no level control."))?;
    // SAFETY: an owned interface pointer used on this thread only; `GetLevelRange` writes the three locals.
    unsafe {
        let (mut lo, mut hi, mut step) = (0.0f32, 0.0f32, 0.0f32);
        level
            .GetLevelRange(0, &mut lo, &mut hi, &mut step)
            .map_err(|e| format!("Windows did not report the {strip} level range: {e}"))?;
        let range = LevelRange {
            min_db: f64::from(lo),
            max_db: f64::from(hi),
            step_db: f64::from(step),
        };
        let range = range
            .checked()
            .ok_or_else(|| format!("Windows reported an unusable {strip} level range."))?;
        level
            .SetLevelUniform(crate::clamp_db(db, range) as f32, None)
            .map_err(|e| format!("Windows did not take the {strip} level: {e}"))
    }
}

/// IAudioMeterInformation of the G6 playback endpoint. Field order matters: the interface is released before the
/// COM guard leaves the apartment. While it exists, the opening thread stays in the MTA.
pub struct Meter {
    meter: IAudioMeterInformation,
    _com: ComGuard,
}

impl Meter {
    pub fn peak(&self) -> f64 {
        // SAFETY: COM call on a pointer this struct owns, used only on the thread that created it (`Meter` is
        // `!Send` because the interface pointer is).
        unsafe { self.meter.GetPeakValue() }.map_or(0.0, f64::from)
    }

    /// The peak of each metering channel (0..1), left first. An endpoint that meters one channel gives that reading
    /// for both; a failed read gives `[0.0, 0.0]`.
    pub fn peaks(&self) -> [f64; 2] {
        // SAFETY: COM calls on a pointer this struct owns, used only on the thread that created it (`Meter` is
        // `!Send` because the interface pointer is). `values` is sized to the count the endpoint reported.
        let channels = unsafe { self.meter.GetMeteringChannelCount() }
            .map(|n| n.min(8) as usize)
            .unwrap_or(0);
        if channels == 0 {
            return [0.0, 0.0];
        }
        let mut values = vec![0.0f32; channels];
        if unsafe { self.meter.GetChannelsPeakValues(&mut values) }.is_err() {
            return [0.0, 0.0];
        }
        if channels == 1 {
            [f64::from(values[0]); 2]
        } else {
            [f64::from(values[0]), f64::from(values[1])]
        }
    }
}

pub fn open_meter() -> Option<Meter> {
    let com = ComGuard::new();
    let en = enumerator().ok()?;
    let (_name, dev) = g6_devices(&en, eRender).ok()?.into_iter().next()?;
    // SAFETY: Activate gives us our own reference to the meter interface.
    let meter: IAudioMeterInformation = unsafe { dev.Activate(CLSCTX_ALL, None) }.ok()?;
    Some(Meter { meter, _com: com })
}

// ---- the default device format --------------------------------------------------------------------------------

/// `WAVEFORMATEXTENSIBLE` from the bytes `DeviceFormat::wave_format` builds.
fn wave_format(f: &DeviceFormat, float: bool) -> WAVEFORMATEXTENSIBLE {
    const _: () = assert!(std::mem::size_of::<WAVEFORMATEXTENSIBLE>() == crate::WAVE_FORMAT_LEN);
    let bytes = f.wave_format(float);
    // SAFETY: `bytes` is exactly the size of the (packed, plain-data) struct, checked above; any bit pattern is a
    // valid value of it, and the read is unaligned-safe.
    unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast::<WAVEFORMATEXTENSIBLE>()) }
}

/// The format Windows uses now for `dev`, and when it is no PCM choice its description.
fn current_format(dev: &IMMDevice) -> (Option<DeviceFormat>, Option<String>) {
    match property(dev, &PKEY_AudioEngine_DeviceFormat) {
        Ok(Prop::Blob(b)) => match DeviceFormat::parse(&b) {
            Some(f) => (Some(f), None),
            None => (None, crate::describe_format(&b)),
        },
        _ => (None, None),
    }
}

/// `read_formats`: the current format and, unless `cache` holds them, the PCM formats the endpoint takes in exclusive
/// mode (query only; no stream is opened). The probe stops at the first answer that says the endpoint can't be asked.
pub fn read_formats(
    flow: Flow,
    short: Option<&str>,
    cache: &mut FormatCache,
    probe: bool,
) -> Option<FormatChoices> {
    let _com = ComGuard::new();
    let dev = endpoint_of(flow_of(flow), short).ok()?;
    let id = device_id(&dev).ok()?;
    let (current, current_text) = current_format(&dev);
    let shown = |c: FormatChoices| FormatChoices {
        current_text: current_text.clone(),
        ..c
    };
    let now = std::time::Instant::now();
    if let Some((list, state)) = cache.fresh(&id, flow, current.as_ref(), now) {
        return Some(shown(crate::choices(current, list, state)));
    }
    if !probe {
        return Some(shown(crate::choices(current, &[], Probe::NotYet)));
    }
    // SAFETY: Activate gives this thread its own reference to the endpoint's audio client.
    let client: IAudioClient = unsafe { dev.Activate(CLSCTX_ALL, None) }.ok()?;
    let channels = crate::format_channels(flow, current.as_ref());
    let mask = match flow {
        Flow::Playback => current.map(|c| c.mask),
        Flow::Recording => None,
    };
    let mut taken = Vec::new();
    let mut state = Probe::Done;
    for f in crate::format_candidates(&channels, mask) {
        let wf = wave_format(&f, false);
        // SAFETY: `wf` lives across the call; exclusive mode gives no closest match, so none is asked for.
        let hr = unsafe {
            client.IsFormatSupported(
                AUDCLNT_SHAREMODE_EXCLUSIVE,
                (&raw const wf).cast::<WAVEFORMATEX>(),
                None,
            )
        };
        match crate::probe_answer(hr.0) {
            Ok(true) => taken.push(f),
            Ok(false) => {}
            Err(e) => {
                state = Probe::Refused(e);
                taken.clear();
                break;
            }
        }
    }
    let supported = crate::supported_list(taken);
    cache.remember(&id, flow, current.as_ref(), now, supported.clone(), state);
    Some(shown(crate::choices(current, &supported, state)))
}

/// `CPolicyConfigClient` and the Windows 7+ `IPolicyConfig` (undocumented; the interface Windows' own sound panel
/// uses). Its methods after IUnknown's three: GetMixFormat, GetDeviceFormat, ResetDeviceFormat, SetDeviceFormat, ...
const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
const SET_DEVICE_FORMAT_SLOT: usize = 6;

type SetDeviceFormat = unsafe extern "system" fn(
    this: *mut c_void,
    device: PCWSTR,
    endpoint: *const WAVEFORMATEX,
    mix: *const WAVEFORMATEX,
) -> HRESULT;

/// `set_device_format`: `IPolicyConfig::SetDeviceFormat` with the PCM format and its float mix format.
pub fn set_device_format(
    flow: Flow,
    short: Option<&str>,
    format: DeviceFormat,
) -> std::result::Result<(), String> {
    let _com = ComGuard::new();
    let dev = endpoint_of(flow_of(flow), short)?;
    let id: Vec<u16> = device_id(&dev)
        .map_err(core_error)?
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let endpoint = wave_format(&format, false);
    let mix = wave_format(&format, true);
    // SAFETY: CoCreateInstance gives an owned IUnknown; `query` writes an owned IPolicyConfig pointer, which `policy`
    // takes over (released on drop). Slot 6 of its vtable is SetDeviceFormat with the signature above; the id and
    // both formats outlive the call.
    unsafe {
        let unk: IUnknown = CoCreateInstance(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL)
            .map_err(|e| format!("Windows' policy config is not there: {e}"))?;
        let mut raw: *mut c_void = std::ptr::null_mut();
        unk.query(&IID_POLICY_CONFIG, &mut raw)
            .ok()
            .map_err(|e| format!("Windows' policy config has no IPolicyConfig: {e}"))?;
        if raw.is_null() {
            return Err("Windows' policy config has no IPolicyConfig.".into());
        }
        let policy = IUnknown::from_raw(raw);
        let vtable = *(policy.as_raw() as *const *const usize);
        let set: SetDeviceFormat = std::mem::transmute(*vtable.add(SET_DEVICE_FORMAT_SLOT));
        set(
            policy.as_raw(),
            PCWSTR(id.as_ptr()),
            (&raw const endpoint).cast::<WAVEFORMATEX>(),
            (&raw const mix).cast::<WAVEFORMATEX>(),
        )
        .ok()
        .map_err(|e| format!("Windows did not take the format: {e}"))
    }
}
