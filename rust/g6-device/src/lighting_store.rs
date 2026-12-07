//! mdmix's own saved lighting: colour swatches and named lighting profiles. SBC keeps these on the computer too;
//! nothing of it reaches the G6 until a profile is applied. One text file in the per-user data folder
//! ([`crate::data_dir`]), shared by the CLI and the window:
//!
//! ```text
//! swatch <TAB> 255 0 0
//! profile <TAB> Night <TAB> on=1 <TAB> rgb=0,0,80 <TAB> effect=pulsate <TAB> period=4 <TAB> ring=0
//! ```
//!
//! Fields are separated by tabs (shown as <TAB>); a profile leaves out what it doesn't set. Unknown lines and fields are skipped, so an
//! older program reads a newer file.

use std::path::{Path, PathBuf};

/// The lighting store file in the data folder.
pub const LIGHTING_FILE: &str = "lighting.txt";

/// Where the lighting store is kept.
pub fn lighting_store_path() -> Option<PathBuf> {
    crate::data_dir().map(|d| d.join(LIGHTING_FILE))
}

/// A named set of the lighting settings mdmix writes. `None` leaves that setting alone when applied.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct LightingProfile {
    pub name: String,
    /// The RGB light on (with `rgb`) or off.
    pub on: Option<bool>,
    pub rgb: Option<[u8; 3]>,
    /// A host-side effect: "pulsate", "cycle" or "music".
    pub effect: Option<String>,
    /// The effect's period in seconds (its speed).
    pub period: Option<f64>,
    /// The volume ring light.
    pub ring: Option<bool>,
}

/// Every swatch and profile, in file order.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct LightingStore {
    pub swatches: Vec<[u8; 3]>,
    pub profiles: Vec<LightingProfile>,
}

fn rgb_of(s: &str, sep: char) -> Option<[u8; 3]> {
    let v: Vec<u8> = s
        .split(sep)
        .map(|x| x.trim().parse().ok())
        .collect::<Option<_>>()?;
    v.try_into().ok()
}

fn flag(s: &str) -> Option<bool> {
    match s {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// Whether `name` can be stored: not empty, no tab or line break, no surrounding spaces.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.trim() == name && !name.contains(['\t', '\n', '\r'])
}

impl LightingStore {
    pub fn parse(text: &str) -> LightingStore {
        let mut store = LightingStore::default();
        for line in text.lines() {
            let mut fields = line.split('\t');
            match fields.next() {
                Some("swatch") => {
                    if let Some(c) = fields.next().and_then(|f| rgb_of(f, ' ')) {
                        store.swatches.push(c);
                    }
                }
                Some("profile") => {
                    let Some(name) = fields.next().filter(|n| valid_name(n)) else {
                        continue;
                    };
                    let mut p = LightingProfile {
                        name: name.to_string(),
                        ..LightingProfile::default()
                    };
                    for f in fields {
                        let Some((k, v)) = f.split_once('=') else {
                            continue;
                        };
                        match k {
                            "on" => p.on = flag(v),
                            "rgb" => p.rgb = rgb_of(v, ','),
                            "effect" if !v.is_empty() => p.effect = Some(v.to_string()),
                            "period" => p.period = v.parse().ok().filter(|x: &f64| x.is_finite()),
                            "ring" => p.ring = flag(v),
                            _ => {}
                        }
                    }
                    store
                        .profiles
                        .retain(|q| !q.name.eq_ignore_ascii_case(&p.name));
                    store.profiles.push(p);
                }
                _ => {}
            }
        }
        store
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        for [r, g, b] in &self.swatches {
            out += &format!("swatch\t{r} {g} {b}\n");
        }
        let bit = |b: bool| if b { "1" } else { "0" };
        for p in &self.profiles {
            out += &format!("profile\t{}", p.name);
            if let Some(on) = p.on {
                out += &format!("\ton={}", bit(on));
            }
            if let Some([r, g, b]) = p.rgb {
                out += &format!("\trgb={r},{g},{b}");
            }
            if let Some(e) = &p.effect {
                out += &format!("\teffect={e}");
            }
            if let Some(x) = p.period {
                out += &format!("\tperiod={x}");
            }
            if let Some(ring) = p.ring {
                out += &format!("\tring={}", bit(ring));
            }
            out += "\n";
        }
        out
    }

    /// Adds a swatch at the end, unless that colour is there already.
    pub fn add_swatch(&mut self, rgb: [u8; 3]) {
        if !self.swatches.contains(&rgb) {
            self.swatches.push(rgb);
        }
    }

    /// Removes a swatch; whether it was there.
    pub fn remove_swatch(&mut self, rgb: [u8; 3]) -> bool {
        let n = self.swatches.len();
        self.swatches.retain(|c| *c != rgb);
        n != self.swatches.len()
    }

    /// The profile with this name, matched without regard to case.
    pub fn profile(&self, name: &str) -> Option<&LightingProfile> {
        self.profiles
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    /// Stores `p`, replacing a profile of the same name (any case). Refuses a name [`valid_name`] doesn't take.
    pub fn save_profile(&mut self, p: LightingProfile) -> Result<(), String> {
        if !valid_name(&p.name) {
            return Err(format!(
                "a lighting profile name must not be empty, start or end with a space or hold a tab: '{}'",
                p.name
            ));
        }
        match self
            .profiles
            .iter_mut()
            .find(|q| q.name.eq_ignore_ascii_case(&p.name))
        {
            Some(q) => *q = p,
            None => self.profiles.push(p),
        }
        Ok(())
    }

    /// Deletes a profile (any case); whether it was there.
    pub fn delete_profile(&mut self, name: &str) -> bool {
        let n = self.profiles.len();
        self.profiles.retain(|p| !p.name.eq_ignore_ascii_case(name));
        n != self.profiles.len()
    }

    /// Reads the store at `path`; a missing file is an empty store.
    pub fn load(path: &Path) -> Result<LightingStore, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(LightingStore::parse(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(LightingStore::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Writes the store to `path` (through a temporary file, so a failed write leaves the old one).
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        crate::write_atomic(path, &self.to_text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let mut s = LightingStore::default();
        s.add_swatch([255, 0, 0]);
        s.add_swatch([0, 0, 80]);
        s.add_swatch([255, 0, 0]);
        s.save_profile(LightingProfile {
            name: "Night Blue".into(),
            on: Some(true),
            rgb: Some([0, 0, 80]),
            effect: Some("pulsate".into()),
            period: Some(4.5),
            ring: Some(false),
        })
        .unwrap();
        s.save_profile(LightingProfile {
            name: "Off".into(),
            on: Some(false),
            ..LightingProfile::default()
        })
        .unwrap();
        let text = s.to_text();
        assert_eq!(
            text,
            "swatch\t255 0 0\nswatch\t0 0 80\nprofile\tNight Blue\ton=1\trgb=0,0,80\teffect=pulsate\tperiod=4.5\tring=0\nprofile\tOff\ton=0\n"
        );
        assert_eq!(LightingStore::parse(&text), s);
    }

    #[test]
    fn edits() {
        let mut s =
            LightingStore::parse("swatch\t1 2 3\nnonsense\nprofile\tA\trgb=1,2\tfuture=x\n");
        assert_eq!(s.swatches, [[1, 2, 3]]);
        assert_eq!(s.profiles[0].rgb, None);
        // a name met twice, in any case, keeps the later one
        let twice = LightingStore::parse(
            "profile	Night	on=1
profile	NIGHT	on=0
",
        );
        assert_eq!(twice.profiles.len(), 1);
        assert_eq!(twice.profiles[0].on, Some(false));
        assert!(s.remove_swatch([1, 2, 3]) && !s.remove_swatch([1, 2, 3]));
        s.save_profile(LightingProfile {
            name: "a".into(),
            ring: Some(true),
            ..LightingProfile::default()
        })
        .unwrap();
        assert_eq!(s.profiles.len(), 1, "same name, any case, replaces");
        assert_eq!(s.profile("A").unwrap().ring, Some(true));
        assert!(s.save_profile(LightingProfile::default()).is_err());
        assert!(s.delete_profile("A") && s.profiles.is_empty());
    }

    #[test]
    fn missing_file_is_empty() {
        let p =
            std::env::temp_dir().join(format!("g6-lighting-missing-{}.txt", std::process::id()));
        assert_eq!(LightingStore::load(&p).unwrap(), LightingStore::default());
    }
}
