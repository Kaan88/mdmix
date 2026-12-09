//! Core Audio and policy-config calls for [`crate::settings`]. Same COM rules as `win.rs`: each entry point joins
//! the MTA for the duration of the call and keeps its interface pointers on that thread.
//!
//! `IPolicyConfig` is undocumented (it is what the Sound control panel uses); the Windows 7+ IID and the
//! `CPolicyConfigClient` CLSID below are the ones every tool that switches the default device uses.

#![deny(unsafe_op_in_unsafe_fn)]

use windows::Win32::Media::Audio::{
    EDataFlow, ERole, IMMDevice, eCapture, eCommunications, eConsole, eMultimedia, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::core::{GUID, HSTRING, PCWSTR};

use crate::Flow;
use crate::settings::{
    DefaultRole, EndpointDefaults, OsSettings, SpeakerEndpoint, SpeakerSetup, apply_speaker_setup,
    balance_of, balance_write, write_balance,
};
use crate::win::{ComGuard, core_error, device_id, endpoint_of, enumerator, flow_of, g6_devices};
use std::ffi::c_void;

use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    PKEY_AudioEndpoint_PhysicalSpeakers, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
};
use windows::Win32::Media::KernelStreaming::WAVE_FORMAT_EXTENSIBLE;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Variant::{VARENUM, VT_EMPTY, VT_UI4};
use windows::core::BOOL;

const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

pub(crate) use policy::IPolicyConfig;

/// The vtable keeps Windows' method names.
#[allow(non_snake_case)]
mod policy {
    use std::ffi::c_void;

    use windows::Win32::Foundation::PROPERTYKEY;
    use windows::Win32::Media::Audio::{ERole, WAVEFORMATEX};
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::core::{BOOL, HRESULT, IUnknown, IUnknown_Vtbl, PCWSTR, interface};

    /// The Windows 7+ `IPolicyConfig` vtable, in its order. Only some methods are called; the rest keep the layout.
    #[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
    pub unsafe trait IPolicyConfig: IUnknown {
        pub fn GetMixFormat(&self, id: PCWSTR, format: *mut *mut WAVEFORMATEX) -> HRESULT;
        pub fn GetDeviceFormat(
            &self,
            id: PCWSTR,
            default: BOOL,
            format: *mut *mut WAVEFORMATEX,
        ) -> HRESULT;
        pub fn ResetDeviceFormat(&self, id: PCWSTR) -> HRESULT;
        pub fn SetDeviceFormat(
            &self,
            id: PCWSTR,
            endpoint_format: *mut WAVEFORMATEX,
            mix_format: *mut WAVEFORMATEX,
        ) -> HRESULT;
        pub fn GetProcessingPeriod(
            &self,
            id: PCWSTR,
            default: BOOL,
            default_period: *mut i64,
            min_period: *mut i64,
        ) -> HRESULT;
        pub fn SetProcessingPeriod(&self, id: PCWSTR, period: *mut i64) -> HRESULT;
        pub fn GetShareMode(&self, id: PCWSTR, mode: *mut c_void) -> HRESULT;
        pub fn SetShareMode(&self, id: PCWSTR, mode: *mut c_void) -> HRESULT;
        pub fn GetPropertyValue(
            &self,
            id: PCWSTR,
            fx_store: BOOL,
            key: *const PROPERTYKEY,
            value: *mut PROPVARIANT,
        ) -> HRESULT;
        pub fn SetPropertyValue(
            &self,
            id: PCWSTR,
            fx_store: BOOL,
            key: *const PROPERTYKEY,
            value: *mut PROPVARIANT,
        ) -> HRESULT;
        pub fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
        pub fn SetEndpointVisibility(&self, id: PCWSTR, visible: BOOL) -> HRESULT;
    }
}

pub(crate) fn policy_config() -> std::result::Result<IPolicyConfig, String> {
    // SAFETY: creates the in-process policy config object; no pointers passed.
    unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) }
        .map_err(|e| format!("Windows' policy config is not available: {e}"))
}

/// The G6 endpoint with this short name in either direction.
pub(crate) fn endpoint_named(short: &str) -> std::result::Result<(Flow, IMMDevice), String> {
    let en = enumerator().map_err(core_error)?;
    let mut names = Vec::new();
    for (flow, kind) in [(eRender, Flow::Playback), (eCapture, Flow::Recording)] {
        for (name, dev) in g6_devices(&en, flow).map_err(core_error)? {
            let s = crate::short_name(&name);
            if s.eq_ignore_ascii_case(short) {
                return Ok((kind, dev));
            }
            names.push(s.to_string());
        }
    }
    if names.is_empty() {
        Err("Windows has no G6 audio endpoint.".into())
    } else {
        Err(format!(
            "Windows has no G6 endpoint named {short}; it has {}.",
            names.join(", ")
        ))
    }
}

pub fn set_default_endpoint(short: &str, role: DefaultRole) -> std::result::Result<(), String> {
    let _com = ComGuard::new();
    let (flow, dev) = endpoint_named(short)?;
    make_default(&dev, flow_of(flow), short, role)
}

pub fn set_default_endpoint_of(
    flow: Flow,
    short: Option<&str>,
    role: DefaultRole,
) -> std::result::Result<(), String> {
    let _com = ComGuard::new();
    let dev = endpoint_of(flow_of(flow), short)?;
    let name = short.unwrap_or(match flow {
        Flow::Playback => "the G6 playback endpoint",
        Flow::Recording => "the G6 recording endpoint",
    });
    make_default(&dev, flow_of(flow), name, role)
}

/// Sets each role, then reads every one back with `GetDefaultAudioEndpoint`: the call's success alone doesn't say
/// Windows made the switch.
fn make_default(
    dev: &IMMDevice,
    flow: EDataFlow,
    short: &str,
    role: DefaultRole,
) -> std::result::Result<(), String> {
    let own = device_id(dev).map_err(core_error)?;
    let id = HSTRING::from(own.as_str());
    let policy = policy_config()?;
    let mut roles = Vec::new();
    if role.device() {
        roles.extend([eConsole, eMultimedia]);
    }
    if role.communication() {
        roles.push(eCommunications);
    }
    let en = enumerator().map_err(core_error)?;
    let name = |r: ERole| match r {
        x if x == eConsole => "console",
        x if x == eMultimedia => "multimedia",
        _ => "communications",
    };
    let before: Vec<Option<String>> = roles.iter().map(|r| default_of(&en, flow, *r)).collect();
    // Every role is tried, even after one fails, and every one is read back, so the error says which changed.
    let errors: Vec<Option<String>> = roles
        .iter()
        .map(|r| {
            // SAFETY: `id` is a NUL-terminated wide string that outlives the call; the role is a plain enum.
            unsafe { policy.SetDefaultEndpoint(PCWSTR(id.as_ptr()), *r) }
                .ok()
                .err()
                .map(|e| e.to_string())
        })
        .collect();
    let got: Vec<crate::settings::RoleOutcome> = roles
        .iter()
        .zip(before)
        .zip(errors)
        .map(|((r, before), set_error)| crate::settings::RoleOutcome {
            role: name(*r),
            before,
            set_error,
            after: default_of(&en, flow, *r),
        })
        .collect();
    crate::settings::check_defaults(short, &own, &got)
}

fn default_of(
    en: &windows::Win32::Media::Audio::IMMDeviceEnumerator,
    flow: EDataFlow,
    role: ERole,
) -> Option<String> {
    // SAFETY: plain COM call on a pointer we own.
    unsafe { en.GetDefaultAudioEndpoint(flow, role).ok() }.and_then(|d| device_id(&d).ok())
}

fn read_defaults() -> windows::core::Result<Vec<EndpointDefaults>> {
    let en = enumerator()?;
    let mut out = Vec::new();
    for (flow, kind) in [(eRender, Flow::Playback), (eCapture, Flow::Recording)] {
        let console = default_of(&en, flow, eConsole);
        let comms = default_of(&en, flow, eCommunications);
        for (name, dev) in g6_devices(&en, flow)? {
            let id = Some(device_id(&dev)?);
            out.push(EndpointDefaults {
                name: crate::short_name(&name).to_string(),
                flow: kind,
                default_device: id == console,
                default_communication: id == comms,
            });
        }
    }
    Ok(out)
}

fn channel_volumes(dev: &IMMDevice) -> windows::core::Result<(IAudioEndpointVolume, Vec<f32>)> {
    // SAFETY: Activate gives this thread its own reference; channel indexes stay below the reported count.
    unsafe {
        let vol: IAudioEndpointVolume = dev.Activate(CLSCTX_ALL, None)?;
        let mut levels = Vec::new();
        for ch in 0..vol.GetChannelCount()? {
            levels.push(vol.GetChannelVolumeLevelScalar(ch)?);
        }
        Ok((vol, levels))
    }
}

fn read_balance() -> windows::core::Result<Vec<(Flow, String, i64)>> {
    let en = enumerator()?;
    let mut out = Vec::new();
    for (flow, kind) in [(eRender, Flow::Playback), (eCapture, Flow::Recording)] {
        for (name, dev) in g6_devices(&en, flow)? {
            if let Some(b) = balance_of(&channel_volumes(&dev)?.1) {
                out.push((kind, crate::short_name(&name).to_string(), b));
            }
        }
    }
    Ok(out)
}

pub fn set_balance(
    flow: Flow,
    short: Option<&str>,
    balance: i64,
) -> std::result::Result<(), String> {
    let _com = ComGuard::new();
    let dev = endpoint_of(flow_of(flow), short)?;
    let (vol, levels) = channel_volumes(&dev).map_err(core_error)?;
    let new = balance_write(&levels, balance)?;
    // A channel refused after another was written puts that one back (`write_balance`).
    write_balance(&levels, new, |ch, level| {
        // SAFETY: an owned interface pointer used on this thread only; channel 0 and 1 exist (checked above);
        // the level is 0..1 (a new one, or one read from the endpoint); null event context, as for the other
        // writes.
        unsafe { vol.SetChannelVolumeLevelScalar(ch, level, std::ptr::null()) }
            .map_err(|e| e.to_string())
    })
}

/// A copy of `format` with `channels` channels and `mask`, the block size and byte rate to match. Only an
/// extensible format can carry a channel mask; anything else is refused.
fn with_channels(format: &WAVEFORMATEXTENSIBLE, channels: u16, mask: u32) -> WAVEFORMATEXTENSIBLE {
    let mut f = *format;
    let bytes = f.Format.wBitsPerSample / 8;
    f.Format.nChannels = channels;
    f.Format.nBlockAlign = channels * bytes;
    f.Format.nAvgBytesPerSec = f.Format.nSamplesPerSec * u32::from(f.Format.nBlockAlign);
    f.dwChannelMask = mask;
    f
}

/// The G6 playback endpoint through `IPolicyConfig`, for [`apply_speaker_setup`].
struct PolicyEndpoint {
    policy: IPolicyConfig,
    id: HSTRING,
}

impl PolicyEndpoint {
    fn pid(&self) -> PCWSTR {
        PCWSTR(self.id.as_ptr())
    }

    /// The device format (`mix: false`) or mix format, when it is an extensible one.
    fn read(&self, mix: bool) -> Option<WAVEFORMATEXTENSIBLE> {
        let mut p: *mut WAVEFORMATEX = std::ptr::null_mut();
        // SAFETY: `id` outlives the call; Windows hands back a CoTaskMem block, read as WAVEFORMATEXTENSIBLE only
        // when its tag and size say so, copied, and freed once.
        unsafe {
            let hr = if mix {
                self.policy.GetMixFormat(self.pid(), &mut p)
            } else {
                self.policy.GetDeviceFormat(self.pid(), BOOL(0), &mut p)
            };
            if hr.is_err() || p.is_null() {
                return None;
            }
            let f = &*p;
            let out = (u32::from(f.wFormatTag) == WAVE_FORMAT_EXTENSIBLE
                && usize::from(f.cbSize) + std::mem::size_of::<WAVEFORMATEX>()
                    >= std::mem::size_of::<WAVEFORMATEXTENSIBLE>())
            .then(|| std::ptr::read_unaligned(p.cast::<WAVEFORMATEXTENSIBLE>()));
            CoTaskMemFree(Some(p as *const c_void));
            out
        }
    }
}

impl SpeakerEndpoint for PolicyEndpoint {
    type Format = (WAVEFORMATEXTENSIBLE, WAVEFORMATEXTENSIBLE);

    fn formats(&mut self) -> std::result::Result<Self::Format, String> {
        match (self.read(false), self.read(true)) {
            (Some(d), Some(m)) => Ok((d, m)),
            _ => Err("The G6's device format could not be read or is not an extensible one".into()),
        }
    }

    fn with_setup(&self, f: &Self::Format, setup: SpeakerSetup) -> Self::Format {
        (
            with_channels(&f.0, setup.channels(), setup.mask()),
            with_channels(&f.1, setup.channels(), setup.mask()),
        )
    }

    fn set_formats(&mut self, f: &Self::Format) -> std::result::Result<(), String> {
        let (mut d, mut m) = *f;
        // SAFETY: `id` outlives the call; both formats are ours and only read by Windows.
        unsafe {
            self.policy.SetDeviceFormat(
                self.pid(),
                (&mut d as *mut WAVEFORMATEXTENSIBLE).cast(),
                (&mut m as *mut WAVEFORMATEXTENSIBLE).cast(),
            )
        }
        .ok()
        .map_err(|e| e.to_string())
    }

    fn format_mask(&mut self) -> Option<u32> {
        self.read(false).map(|f| f.dwChannelMask)
    }

    fn set_physical_speakers(&mut self, mask: u32) -> std::result::Result<(), String> {
        let mut value = PROPVARIANT::from(mask);
        // SAFETY: `id` outlives the call; `value` is a VT_UI4 variant we own (no allocation to clear).
        unsafe {
            self.policy.SetPropertyValue(
                self.pid(),
                BOOL(0),
                &PKEY_AudioEndpoint_PhysicalSpeakers,
                &mut value,
            )
        }
        .ok()
        .map_err(|e| e.to_string())
    }

    fn physical_speakers(&mut self) -> std::result::Result<Option<u32>, String> {
        let mut value = PROPVARIANT::default();
        // SAFETY: `id` outlives the call; `value` is ours and its drop clears whatever Windows put in it.
        let got = unsafe {
            self.policy.GetPropertyValue(
                self.pid(),
                BOOL(0),
                &PKEY_AudioEndpoint_PhysicalSpeakers,
                &mut value,
            )
        }
        .ok();
        match got {
            // A key Windows reports as not found is a missing key, as VT_EMPTY is.
            Err(e) if not_found(e.code().0) => Ok(None),
            Err(e) => Err(e.to_string()),
            Ok(()) => ui4(&value),
        }
    }
}

/// HRESULTs a property read gives for a key the store does not hold.
fn not_found(hr: i32) -> bool {
    const NOT_FOUND: [u32; 3] = [
        0x8007_0490, // HRESULT_FROM_WIN32(ERROR_NOT_FOUND), also E_NOTFOUND
        0x8007_0002, // HRESULT_FROM_WIN32(ERROR_FILE_NOT_FOUND)
        0x8002_802B, // TYPE_E_ELEMENTNOTFOUND
    ];
    NOT_FOUND.contains(&(hr as u32))
}

/// A variant's value as the speaker key holds it: VT_EMPTY (no key) is `None`, VT_UI4 its value, any other type an
/// error. `u32::try_from` would read VT_EMPTY as 0.
fn ui4_of(vt: VARENUM, value: u32) -> std::result::Result<Option<u32>, String> {
    if vt == VT_EMPTY {
        Ok(None)
    } else if vt == VT_UI4 {
        Ok(Some(value))
    } else {
        Err(format!(
            "Windows holds the speaker key as variant type {}, not a number.",
            vt.0
        ))
    }
}

fn ui4(value: &PROPVARIANT) -> std::result::Result<Option<u32>, String> {
    // SAFETY: the tag is read first, and the u32 member is passed on only when the tag says it holds one.
    unsafe {
        let inner = &value.Anonymous.Anonymous;
        let v = if inner.vt == VT_UI4 {
            inner.Anonymous.ulVal
        } else {
            0
        };
        ui4_of(inner.vt, v)
    }
}

pub fn set_speaker_setup(setup: SpeakerSetup) -> std::result::Result<(), String> {
    let _com = ComGuard::new();
    let dev = endpoint_of(eRender, None)?;
    let id = HSTRING::from(device_id(&dev).map_err(core_error)?);
    let mut ep = PolicyEndpoint {
        policy: policy_config()?,
        id,
    };
    apply_speaker_setup(&mut ep, setup)
}

pub fn read_settings() -> OsSettings {
    let _com = ComGuard::new();
    OsSettings {
        defaults: read_defaults().ok(),
        balance: read_balance().ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_not_found_key_is_a_missing_one_and_other_types_are_errors() {
        assert!(not_found(0x8007_0490u32 as i32));
        assert!(not_found(0x8002_802Bu32 as i32));
        assert!(!not_found(0x8000_4005u32 as i32)); // E_FAIL
        assert_eq!(ui4_of(VT_EMPTY, 0), Ok(None));
        assert_eq!(ui4_of(VT_UI4, 0x3f), Ok(Some(0x3f)));
        assert!(ui4_of(windows::Win32::System::Variant::VT_LPWSTR, 0).is_err());
    }

    #[test]
    fn only_a_ui4_variant_is_a_mask() {
        assert_eq!(ui4(&PROPVARIANT::default()), Ok(None));
        assert_eq!(ui4(&PROPVARIANT::from(0x60Fu32)), Ok(Some(0x60F)));
        assert_eq!(ui4(&PROPVARIANT::from(0u32)), Ok(Some(0)));
        assert!(ui4(&PROPVARIANT::from(3i32)).is_err());
        assert!(ui4(&PROPVARIANT::from("3")).is_err());
    }
}
