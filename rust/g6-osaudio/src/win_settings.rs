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
use crate::settings::{DefaultRole, EndpointDefaults, OsSettings};
use crate::win::{ComGuard, core_error, device_id, enumerator, g6_devices};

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
    let (_, dev) = endpoint_named(short)?;
    let id = HSTRING::from(device_id(&dev).map_err(core_error)?);
    let policy = policy_config()?;
    let mut roles = Vec::new();
    if role.device() {
        roles.extend([eConsole, eMultimedia]);
    }
    if role.communication() {
        roles.push(eCommunications);
    }
    for r in roles {
        // SAFETY: `id` is a NUL-terminated wide string that outlives the call; the role is a plain enum.
        unsafe { policy.SetDefaultEndpoint(PCWSTR(id.as_ptr()), r) }
            .ok()
            .map_err(|e| format!("Windows did not make {short} a default device: {e}"))?;
    }
    Ok(())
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

pub fn read_settings() -> OsSettings {
    let _com = ComGuard::new();
    OsSettings {
        defaults: read_defaults().ok(),
    }
}
