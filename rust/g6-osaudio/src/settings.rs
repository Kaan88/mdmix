//! Windows sound settings of the G6 endpoints that are not volumes: which endpoint is the Windows default device and
//! default communication device. Pure parts here, the Core Audio calls in `win_settings.rs`.

use crate::Flow;

/// Which of Windows' default-device roles to set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DefaultRole {
    /// "Set as Default Device": the console and multimedia roles (`eConsole`, `eMultimedia`).
    Device,
    /// "Set as Default Communication Device": `eCommunications`.
    Communication,
    /// Both of the above.
    Both,
}

impl DefaultRole {
    pub const ALL: [DefaultRole; 3] = [
        DefaultRole::Device,
        DefaultRole::Communication,
        DefaultRole::Both,
    ];

    pub fn name(self) -> &'static str {
        match self {
            DefaultRole::Device => "Device",
            DefaultRole::Communication => "Communication",
            DefaultRole::Both => "Both",
        }
    }

    pub fn from_name(s: &str) -> Option<DefaultRole> {
        Self::ALL.into_iter().find(|r| r.name() == s)
    }

    /// Whether the console/multimedia roles are set.
    pub fn device(self) -> bool {
        self != DefaultRole::Communication
    }

    /// Whether the communications role is set.
    pub fn communication(self) -> bool {
        self != DefaultRole::Device
    }
}

/// One G6 endpoint and which default roles it holds now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EndpointDefaults {
    /// Short name ('Speakers', 'External Mic').
    pub name: String,
    pub flow: Flow,
    /// Default device (console role).
    pub default_device: bool,
    /// Default communication device.
    pub default_communication: bool,
}

/// Windows sound settings read next to the mixer; each part is `None` when it couldn't be read.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct OsSettings {
    pub defaults: Option<Vec<EndpointDefaults>>,
}

/// The rows `--status` adds to its Mixer section.
pub fn format_settings_rows(s: &OsSettings) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    if let Some(defaults) = &s.defaults {
        let pick = |f: fn(&EndpointDefaults) -> bool, flow: Flow| {
            defaults
                .iter()
                .filter(|d| d.flow == flow && f(d))
                .map(|d| d.name.clone())
                .collect::<Vec<_>>()
        };
        for (label, f) in [
            (
                "default device",
                (|d: &EndpointDefaults| d.default_device) as fn(&EndpointDefaults) -> bool,
            ),
            ("default communication", |d: &EndpointDefaults| {
                d.default_communication
            }),
        ] {
            let mut parts = Vec::new();
            for (flow, word) in [(Flow::Playback, "playback"), (Flow::Recording, "recording")] {
                let names = pick(f, flow);
                let text = if names.is_empty() {
                    "not a G6 endpoint".to_string()
                } else {
                    names.join(", ")
                };
                parts.push(format!("{word} {text}"));
            }
            rows.push((label.to_string(), parts.join("; ")));
        }
    }
    rows
}

#[cfg(not(windows))]
const NOT_AVAILABLE: &str = "Windows' sound settings can't be changed on this platform.";

/// Makes the G6 endpoint with this short name ('Speakers', 'External Mic', 'SPDIF In', 'What U Hear', 'Line In') the
/// Windows default device and/or default communication device of its direction (`IPolicyConfig::SetDefaultEndpoint`).
pub fn set_default_endpoint(endpoint: &str, role: DefaultRole) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::win_settings::set_default_endpoint(endpoint, role)
    }
    #[cfg(not(windows))]
    {
        let _ = (endpoint, role);
        Err(NOT_AVAILABLE.into())
    }
}

/// The Windows settings `--status` shows, `None` where there is nothing to read.
pub fn read_settings() -> Option<OsSettings> {
    #[cfg(windows)]
    {
        Some(crate::win_settings::read_settings())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles() {
        assert!(DefaultRole::Both.device() && DefaultRole::Both.communication());
        assert!(!DefaultRole::Device.communication());
        assert!(!DefaultRole::Communication.device());
        assert_eq!(
            DefaultRole::from_name("Communication"),
            Some(DefaultRole::Communication)
        );
    }

    #[test]
    fn rows_name_the_defaults() {
        let d = |name: &str, flow, dev, com| EndpointDefaults {
            name: name.into(),
            flow,
            default_device: dev,
            default_communication: com,
        };
        let s = OsSettings {
            defaults: Some(vec![
                d("Speakers", Flow::Playback, true, false),
                d("External Mic", Flow::Recording, true, true),
                d("Line In", Flow::Recording, false, false),
            ]),
        };
        let rows = format_settings_rows(&s);
        assert_eq!(rows[0].1, "playback Speakers; recording External Mic");
        assert_eq!(
            rows[1].1,
            "playback not a G6 endpoint; recording External Mic"
        );
        assert!(format_settings_rows(&OsSettings::default()).is_empty());
    }
}
