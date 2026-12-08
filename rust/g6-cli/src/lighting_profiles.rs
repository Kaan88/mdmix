//! `--lighting-profile*`: named lighting settings kept in the per-user data folder (`g6_device::lighting_store`).
//! A profile is stored as values and applied as the lighting options it stands for, ahead of the command line's own.

use crate::args::Cli;
use crate::env::Env;
use crate::{CliError, Io};
use g6_device::lighting_store::{LightingProfile, LightingStore, valid_name};

/// The lighting options a profile stands for.
pub fn profile_argv(p: &LightingProfile) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    match (p.on, p.rgb) {
        (Some(false), _) => v.push("--lighting-disable".into()),
        (_, Some([r, g, b])) => {
            v.push("--lighting-rgb".into());
            v.extend([r, g, b].map(|x| x.to_string()));
        }
        _ => {}
    }
    if let Some(e) = &p.effect {
        v.extend(["--lighting-effect".into(), e.clone()]);
    }
    if let Some(x) = p.period {
        v.extend(["--lighting-effect-period".into(), x.to_string()]);
    }
    if let Some(ring) = p.ring {
        let word = if ring { "Enabled" } else { "Disabled" };
        v.extend(["--lighting-volume-ring".into(), word.into()]);
    }
    v
}

/// The profile the lighting options of `cli` make, or `None` when it has none.
pub fn profile_of(cli: &Cli, name: &str) -> Option<LightingProfile> {
    let rgb = cli.lighting_rgb.as_ref().and_then(|v| {
        let c: Vec<u8> = v
            .iter()
            .map(|x| u8::try_from(*x).ok())
            .collect::<Option<_>>()?;
        c.try_into().ok()
    });
    let p = LightingProfile {
        name: name.to_string(),
        on: if cli.lighting_disable {
            Some(false)
        } else {
            rgb.map(|_| true)
        },
        rgb: rgb.filter(|_| !cli.lighting_disable),
        effect: cli.lighting_effect.clone(),
        period: cli.lighting_effect_period,
        ring: cli.lighting_volume_ring.as_deref().map(|s| s == "Enabled"),
    };
    let empty = LightingProfile {
        name: p.name.clone(),
        ..LightingProfile::default()
    };
    (p != empty).then_some(p)
}

/// Why `--lighting-profile-save` is refused without lighting options.
pub const SAVE_NEEDS_OPTIONS: &str = "--lighting-profile-save needs lighting options to save (--lighting-rgb,      --lighting-disable, --lighting-effect, --lighting-effect-period or --lighting-volume-ring)";

fn store_path(env: &dyn Env) -> Result<std::path::PathBuf, CliError> {
    env.lighting_store_path().ok_or_else(|| {
        CliError::msg("no per-user data folder is known, so lighting profiles can't be kept")
    })
}

/// `argv` with `--lighting-profile NAME` replaced by the options of that profile, put first so the command line's
/// own lighting options win. `None` when the command line names no profile.
pub fn expand_profile(
    cli: &Cli,
    argv: &[String],
    env: &dyn Env,
) -> Result<Option<Vec<String>>, CliError> {
    let Some(name) = &cli.lighting_profile else {
        return Ok(None);
    };
    let store = LightingStore::load(&store_path(env)?).map_err(CliError::Msg)?;
    let Some(p) = store.profile(name) else {
        let names: Vec<&str> = store.profiles.iter().map(|p| p.name.as_str()).collect();
        return Err(CliError::msg(if names.is_empty() {
            format!("unknown lighting profile '{name}': none is saved yet")
        } else {
            format!(
                "unknown lighting profile '{name}', expected one of {}",
                names.join(", ")
            )
        }));
    };
    let mut p = p.clone();
    // the command line's own light wins: its --lighting-disable over the profile's colour and effect, its colour
    // over the profile's off
    if cli.lighting_disable {
        p.rgb = None;
        p.on = None;
        p.effect = None;
        p.period = None;
    } else if cli.lighting_rgb.is_some() {
        p.on = None;
        p.rgb = None;
    }
    let mut full = profile_argv(&p);
    full.extend(crate::run::without_option(argv, "--lighting-profile"));
    Ok(Some(full))
}

/// Refuses, before anything is written, a lighting profile name that can't be saved and a delete of a profile that
/// isn't there (nor saved by the same command line).
pub fn check_store_changes(cli: &Cli, env: &dyn Env) -> Result<(), CliError> {
    if let Some(name) = &cli.lighting_profile_save
        && !valid_name(name)
    {
        return Err(CliError::msg(format!(
            "a lighting profile name must not be empty, start or end with a space or hold a tab: '{name}'"
        )));
    }
    if let Some(name) = &cli.lighting_profile_delete {
        let saved_now = cli
            .lighting_profile_save
            .as_ref()
            .is_some_and(|s| s.eq_ignore_ascii_case(name));
        if !saved_now {
            let store = LightingStore::load(&store_path(env)?).map_err(CliError::Msg)?;
            if store.profile(name).is_none() {
                return Err(CliError::msg(format!("no lighting profile named '{name}'")));
            }
        }
    }
    Ok(())
}

/// Saves, deletes and lists, in that order.
pub fn apply_store_changes(cli: &Cli, env: &mut dyn Env, io: &mut Io) -> Result<(), CliError> {
    if cli.lighting_profile_save.is_none()
        && cli.lighting_profile_delete.is_none()
        && !cli.lighting_profile_list
    {
        return Ok(());
    }
    let path = store_path(env)?;
    let mut store = LightingStore::load(&path).map_err(CliError::Msg)?;
    let mut changed = false;
    if let Some(name) = &cli.lighting_profile_save {
        let Some(p) = profile_of(cli, name) else {
            return Err(CliError::msg(SAVE_NEEDS_OPTIONS));
        };
        let shown = profile_argv(&p).join(" ");
        if cli.dry_run {
            writeln!(
                io.out,
                "dry run: would save lighting profile {name}: {shown}"
            )?;
        } else {
            store.save_profile(p).map_err(CliError::Msg)?;
            changed = true;
            writeln!(io.out, "saved lighting profile {name}: {shown}")?;
        }
    }
    if let Some(name) = &cli.lighting_profile_delete {
        if store.profile(name).is_none() {
            return Err(CliError::msg(format!("no lighting profile named '{name}'")));
        }
        if cli.dry_run {
            writeln!(io.out, "dry run: would delete lighting profile {name}")?;
        } else {
            store.delete_profile(name);
            changed = true;
            writeln!(io.out, "deleted lighting profile {name}")?;
        }
    }
    if changed {
        store.save(&path).map_err(CliError::Msg)?;
    }
    if cli.lighting_profile_list {
        if store.profiles.is_empty() {
            writeln!(io.out, "no lighting profiles saved")?;
        }
        for p in &store.profiles {
            writeln!(
                io.out,
                "lighting profile {}: {}",
                p.name,
                profile_argv(p).join(" ")
            )?;
        }
        for [r, g, b] in &store.swatches {
            writeln!(io.out, "colour swatch: {r} {g} {b}")?;
        }
    }
    Ok(())
}
