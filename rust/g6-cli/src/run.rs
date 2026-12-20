//! The run itself: parse, save or load a profile, print the status, apply the changes, run a lighting effect.

use std::io::{self, Write};
use std::path::PathBuf;

use crate::args::{self, Cli, PROG, ParseError};
use crate::env::Env;
use crate::profile::{
    load_profile_argv, profile_to_argv, profile_to_save, settings_len, write_profile,
};
use crate::pyval::decode_text_file;
use crate::status_fmt::format_status_clock;
use crate::transport::Transport;
use crate::{CliError, Io, os_error_text};
use g6_device::PendingMemory;
use g6_proto::commands::{colour_frame, static_colour};
use g6_proto::effects::{
    Effect, FRAME_INTERVAL_S, LevelFollower, MUSIC_FLOOR_DB, effect_frame, level_to_brightness,
};
use g6_proto::eq_presets::find_eq_preset;
use g6_proto::memory::OutputSettings;
use g6_proto::model::Output;
use g6_proto::numtext::float_text;
use g6_proto::plan::{Action, Host};
use g6_proto::sbx_profiles::find_sbx_profile;
use g6_proto::status::DeviceStatus;
use g6_proto::wire::{Batch, ProtoError};

/// Why `--status` fails when the G6 answered none of its queries.
pub const STATUS_UNANSWERED: &str = "the G6 was found but answered none of the status queries";

/// Reads the command line. Help and version go to stdout, a usage error to stderr.
pub fn parse_cli_args(argv: &[String], io: &mut Io) -> Result<Cli, CliError> {
    let mut cli = match args::parse(argv) {
        Ok(cli) => cli,
        Err(ParseError::Usage(m)) => return usage_error(&m, io),
        Err(ParseError::Clap(e)) => {
            // only help and version get this far; the argument reader has dealt with every other problem
            let text = e.render().to_string();
            if e.use_stderr() {
                write!(io.err, "{text}")?;
            } else {
                write!(io.out, "{text}")?;
            }
            return Err(CliError::Exit(e.exit_code()));
        }
    };
    let refuse = |message: &str, io: &mut Io| -> Result<Cli, CliError> {
        writeln!(io.out, "{message}")?;
        write!(io.out, "{}", args::render_help())?;
        Err(CliError::msg(message))
    };
    if !cli.has_action() {
        return refuse("nothing to do: give at least one option", io);
    } else if cli.toggle_output && cli.set_output.is_some() {
        return refuse(
            "--toggle-output and --set-output cannot be used together",
            io,
        );
    }
    if let Some(name) = &cli.eq_preset {
        match find_eq_preset(name) {
            Ok(id) => cli.eq_preset = Some(id.to_string()),
            Err(e) => return usage_error(&e.to_string(), io),
        }
    }
    if let Some(name) = &cli.sbx_profile {
        match find_sbx_profile(name) {
            Ok(id) => cli.sbx_profile = Some(id.to_string()),
            Err(e) => return usage_error(&e.to_string(), io),
        }
    }
    Ok(cli)
}

/// A usage error: the message and a pointer to the help on stderr, exit code 2.
fn usage_error<T>(message: &str, io: &mut Io) -> Result<T, CliError> {
    writeln!(
        io.err,
        "error: {message}\nRun '{PROG} --help' to list the options."
    )?;
    Err(CliError::Exit(2))
}

/// `argv` without `option VALUE` and `option=VALUE` (the exact spelling only).
pub fn without_option(argv: &[String], option: &str) -> Vec<String> {
    let prefix = format!("{option}=");
    let mut out = Vec::new();
    let mut skip = false;
    for a in argv {
        if skip {
            skip = false;
        } else if a == option {
            skip = true;
        } else if !a.starts_with(&prefix) {
            out.push(a.clone());
        }
    }
    out
}

impl Cli {
    /// `--profile-save` and nothing else to do.
    pub fn only_profile_save(&self) -> bool {
        let mut c = self.clone();
        c.profile_save = None;
        !c.has_action()
    }

    /// Whether anything is left for the G6 once the status, a profile save and the Windows settings (the speaker
    /// layouts among them: they send the G6 nothing) are taken out.
    pub fn needs_device(&self) -> bool {
        let mut c = self.clone();
        c.status = false;
        c.profile_save = None;
        c.clear_os_settings();
        c.playback_speakers_to_stereo = false;
        c.playback_speakers_to_5_1 = false;
        c.playback_speakers_to_7_1 = false;
        c.playback_headphones_to_stereo = false;
        c.playback_headphones_to_5_1 = false;
        c.playback_headphones_to_7_1 = false;
        c.has_action()
    }

    /// `--status` and nothing else to do.
    pub fn only_status_requested(&self) -> bool {
        let mut c = self.clone();
        c.status = false;
        !c.has_action()
    }
}

/// Runs the command line `argv` (without the program name).
pub fn main_with(argv: &[String], env: &mut dyn Env, io: &mut Io) -> Result<(), CliError> {
    let mut cli = parse_cli_args(argv, io)?;
    // the clash between the two Direct modes is judged on what the user typed: a profile saves both switches
    if let Some(why) = cli.to_request().conflict() {
        return Err(CliError::msg(why));
    }
    let typed = (
        cli.playback_direct_mode.clone(),
        cli.playback_spdif_out_direct_mode.clone(),
    );

    // the profile to save is read first, so "--profile-save old.json --profile-load new.json" keeps a backup, but it
    // is written only once the whole command line has been checked: a refused run leaves the file as it was
    let saved = match &cli.profile_save {
        Some(path) => Some((path.clone(), profile_to_save(&env.read_status()?)?)),
        None => None,
    };
    // a lighting profile becomes its options, and a saved-settings profile below is loaded ahead of those
    let mut argv: Vec<String> = argv.to_vec();
    if let Some(full) = crate::lighting_profiles::expand_profile(&cli, &argv, env)? {
        cli = parse_cli_args(&full, io)?;
        argv = full;
    }
    let mut only_save = false;
    if let Some(path) = &cli.profile_load {
        let rest = without_option(&without_option(&argv, "--profile-load"), "--profile-save");
        // loading the file being saved loads what is about to be written to it
        let mut full = match &saved {
            Some((save_path, profile)) if same_file(save_path, path) => {
                profile_to_argv(profile).map_err(CliError::Msg)?
            }
            _ => load_profile_argv(path)?,
        };
        full.extend(rest);
        cli = parse_cli_args(&full, io)?;
        // a Direct switch typed on the command line wins over the other one from the profile, which is left alone
        if cli.to_request().conflict().is_some() {
            match typed {
                (Some(_), _) => cli.playback_spdif_out_direct_mode = None,
                (_, Some(_)) => cli.playback_direct_mode = None,
                // both from the profile: the G6 can't have had both on; keep the S/PDIF one, which turns Direct off
                _ => crate::profile::settle_direct_modes(&mut cli),
            }
        }
    } else if cli.profile_save.is_some() && cli.only_profile_save() {
        only_save = true;
    }

    // every value is checked before the first write, the profile file's among them
    let planned = if only_save {
        Planned::default()
    } else {
        preflight(&cli, env)?
    };
    if let Some((path, profile)) = &saved {
        write_profile(path, profile)?;
        writeln!(io.out, "wrote {} settings to {path}", settings_len(profile))?;
    }
    if only_save {
        return Ok(());
    }

    // a status with some answers is shown as it is; one with none is a failure, not an all-unknown status. The
    // other options given with it are still applied, and the run fails at the end
    let mut unanswered = false;
    let mut read_failed: Option<String> = None;
    if cli.status {
        let (status, error) = env.read_status_checked()?;
        unanswered = status.is_unanswered();
        if !unanswered {
            let mixer = env.read_mixer();
            let os = env.read_os_settings();
            let clock = env.read_clock_source();
            writeln!(
                io.out,
                "{}",
                format_status_clock(
                    &status,
                    mixer.as_ref(),
                    os.as_ref(),
                    clock.as_ref(),
                    cli.json
                )
            )?;
        }
        // a read that failed part way leaves gaps: the status is still shown, but the run says so and fails
        if let Some(e) = error.filter(|_| !unanswered) {
            writeln!(
                io.err,
                "warning: the status is incomplete: reading the G6 failed part way ({e})"
            )?;
            read_failed = Some(e);
        }
        if cli.only_status_requested() {
            return status_result(unanswered, read_failed);
        }
    }
    apply_changes(&cli, planned, env, io)?;
    status_result(unanswered, read_failed)
}

/// Why `--status` fails when reading the G6 failed part way; the warning before it says how.
pub const STATUS_INCOMPLETE: &str = "the status shown is incomplete";

/// How a run with `--status` ends: a status the G6 answered none of, or one whose read failed part way, fails it.
fn status_result(unanswered: bool, read_failed: Option<String>) -> Result<(), CliError> {
    if unanswered {
        return Err(CliError::msg(STATUS_UNANSWERED));
    }
    match read_failed {
        Some(_) => Err(CliError::msg(STATUS_INCOMPLETE)),
        None => Ok(()),
    }
}

/// Everything but the status: the changes the command line asks for, in order.
fn apply_changes(
    cli: &Cli,
    planned: Planned,
    env: &mut dyn Env,
    io: &mut Io,
) -> Result<(), CliError> {
    // the Windows settings and speaker layouts need no G6 over HID: a command line with nothing else opens no device
    if !cli.needs_device() {
        for action in cli.to_request().actions() {
            crate::os_settings::apply_speaker_layout(&action, cli.dry_run, env, io)?;
        }
        return crate::os_settings::apply_os_settings(cli, env, io);
    }
    let mut device = env.open_device(cli.dry_run, cli.debug, io.out)?;
    apply_requested_changes(device.as_mut(), cli, planned, env, io)?;
    crate::os_settings::apply_os_settings(cli, env, io)?;

    if let Some(name) = &cli.lighting_effect {
        let effect = Effect::from_name(name)?;
        let default_rgb = if effect == Effect::Music {
            None
        } else {
            Some([255, 0, 0])
        };
        let rgb = cli
            .lighting_rgb
            .as_ref()
            .map(|v| [v[0], v[1], v[2]])
            .or(default_rgb);
        run_lighting_effect(
            device.as_mut(),
            env,
            effect,
            rgb,
            cli.lighting_effect_period,
            cli.lighting_effect_duration,
            cli.dry_run,
            !cli.debug,
            io,
        )?;
    }
    Ok(())
}

/// Whether two paths name the same file: both resolved when they exist, otherwise made absolute; case is ignored on
/// Windows.
pub fn same_file(a: &str, b: &str) -> bool {
    let resolve = |p: &str| {
        let p = std::path::Path::new(p);
        std::fs::canonicalize(p)
            .or_else(|_| std::path::absolute(p))
            .unwrap_or_else(|_| p.to_path_buf())
    };
    let (a, b) = (resolve(a), resolve(b));
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// Checks everything that can be refused before the first write (the profile file, the G6, Windows, the lighting
/// store): the command line's own values, every action's values, the lighting profile names, and the output every EQ
/// preset and SBX profile will be written for. Gives the actions to apply, those outputs pinned. Only reads.
fn preflight(cli: &Cli, env: &mut dyn Env) -> Result<Planned, CliError> {
    check_before_writing(cli)?;
    crate::lighting_profiles::check_store_changes(cli, &*env)?;
    // every volume and mute is mapped to its Windows write, and every other action's values are checked
    let mut actions = cli.to_request().actions();
    for action in &actions {
        if crate::os_volume::os_volume_of(action)
            .map_err(CliError::Msg)?
            .is_none()
        {
            action.check()?;
        }
    }
    let toggles = if !cli.dry_run && cli.needs_device() {
        pin_preset_outputs(&mut actions, env)?
    } else {
        Vec::new()
    };
    Ok(Planned { actions, toggles })
}

/// The changes to apply, as the preflight checked them.
#[derive(Default)]
pub struct Planned {
    /// Every action in order, the outputs of EQ presets and SBX profiles pinned.
    actions: Vec<Action>,
    /// One entry per `--toggle-output`, in order: its target when the preflight worked it out.
    toggles: Vec<Option<PlannedToggle>>,
}

/// What can be refused from the command line alone, checked before anything is written. The effect period's sign is
/// checked by its parser.
fn check_before_writing(cli: &Cli) -> Result<(), CliError> {
    if let Some(name) = &cli.lighting_effect {
        let effect = Effect::from_name(name)?;
        if effect == Effect::Music && !cli.dry_run && !cfg!(windows) {
            return Err(CliError::msg(MUSIC_NEEDS_WINDOWS));
        }
    }
    if let Some(name) = &cli.lighting_profile_save
        && crate::lighting_profiles::profile_of(cli, name).is_none()
    {
        return Err(CliError::msg(crate::lighting_profiles::SAVE_NEEDS_OPTIONS));
    }
    Ok(())
}

/// Why the music effect can't run.
const MUSIC_NEEDS_WINDOWS: &str =
    "the music effect needs the G6's output level, which can only be read on Windows";

/// What applying needs from outside the request: the output in use, the toggle state file and the output memory.
struct CliHost<'a> {
    out: &'a mut dyn Write,
    env: &'a mut dyn Env,
    dry_run: bool,
    /// The output memory to write once the switch it was made for is sent.
    pending: Option<PendingMemory>,
    /// The output a toggle switches to, recorded in the state file once the switch is sent.
    toggled: Option<Output>,
    /// The toggle's target as the preflight worked it out, and what to say about it: used instead of reading again,
    /// so the switch goes where the presets after it were pinned.
    toggle_to: Option<PlannedToggle>,
}

/// A toggle's target worked out by the preflight, and the line [`CliHost::toggle`] says for it.
type PlannedToggle = (Output, String);

impl CliHost<'_> {
    fn say(&mut self, line: &str) -> Result<(), String> {
        writeln!(self.out, "{line}").map_err(|e| e.to_string())
    }

    /// The output to toggle to: away from the one the G6 says it uses. The state file is only a fallback for a G6
    /// that can't be read (a dry run without one, say); without either the toggle goes to Speakers.
    fn toggle(&mut self) -> Result<Output, String> {
        if let Some((next, line)) = self.toggle_to.take() {
            self.say(&line)?;
            self.toggled = Some(next);
            return Ok(next);
        }
        let other = other_output;
        let next = match self.env.read_output() {
            Ok(Some(current)) => {
                let next = other(current);
                self.say(&format!(
                    "toggling the output: {} -> {}",
                    current.name(),
                    next.name()
                ))?;
                next
            }
            _ => match self.last_toggled()? {
                Some(current) => {
                    let next = if current == "Headphones" {
                        Output::Speakers
                    } else {
                        Output::Headphones
                    };
                    self.say(&format!(
                        "toggling the output: {current} -> {} (the G6's output could not be read; going by the last toggle)",
                        next.name()
                    ))?;
                    next
                }
                None => {
                    self.say("toggling the output: no earlier state, using Speakers")?;
                    Output::Speakers
                }
            },
        };
        self.toggled = Some(next);
        Ok(next)
    }

    /// What the state file says the last toggle chose, `None` without a file.
    fn last_toggled(&mut self) -> Result<Option<String>, String> {
        let path: PathBuf = self.env.toggle_state_path();
        if !path.exists() {
            return Ok(None);
        }
        let shown = path.to_string_lossy().into_owned();
        let bytes = std::fs::read(&path).map_err(|e| os_error_text(&e, &shown))?;
        Ok(Some(decode_text_file(&bytes)?))
    }
}

/// Records a sent toggle in the state file; never in a dry run.
fn record_toggle(env: &mut dyn Env, next: Output) -> Result<(), CliError> {
    let path = env.toggle_state_path();
    std::fs::write(&path, next.name())
        .map_err(|e| CliError::Msg(os_error_text(&e, &path.to_string_lossy())))
}

impl CliHost<'_> {
    /// Reads the G6, keeps the settings of the output in use, and gives what was kept for `target`. A dry run reads
    /// nothing and puts nothing back.
    fn output_memory(&mut self, target: Output) -> Result<Option<OutputSettings>, String> {
        if self.dry_run {
            self.say(
                "dry run: the G6 is not read, so the output's SBX switches and EQ are not put back after the switch",
            )?;
            return Ok(None);
        }
        let Some(path) = self.env.output_memory_path() else {
            self.say(
                "warning: no per-user data folder is known, so no output settings are kept or put back; switching anyway",
            )?;
            return Ok(None);
        };
        // the memory keeps every setting of the output being left, so this one needs the whole status
        let mut status = DeviceStatus::default();
        for attempt in 0..3 {
            let read = match self.env.read_status() {
                Ok(read) => read,
                Err(e) if attempt == 0 => return Err(e.to_string()),
                Err(_) => break,
            };
            if read.output.as_deref().is_none_or(|output| {
                self.env
                    .read_output()
                    .ok()
                    .flatten()
                    .is_none_or(|at| at.name() == output)
            }) {
                status = read;
                break;
            }
        }
        // one held from an earlier switch lets go of the memory's lock first (asking again while holding it waits)
        self.pending = None;
        let (restore, pending) = g6_device::switch_output_memory(&path, &status, target);
        // written only once the switch has gone out
        self.pending = Some(pending);
        if restore.is_none() && status.output.as_deref() != Some(target.name()) {
            self.say(&format!(
                "no SBX and EQ settings kept for {} yet; they are kept from the next switch away from it",
                target.name()
            ))?;
        }
        Ok(restore)
    }
}

impl Host for CliHost<'_> {
    fn toggle_target(&mut self) -> Result<Output, ProtoError> {
        self.toggle().map_err(ProtoError)
    }

    fn output_restore(&mut self, target: Output) -> Result<Option<OutputSettings>, ProtoError> {
        self.output_memory(target).map_err(ProtoError)
    }

    fn direct_mode_on(&mut self) -> Result<Option<bool>, ProtoError> {
        if self.dry_run {
            self.say(
                "dry run: the G6 is not read; a real run checks whether Direct mode is on and switches it off as well",
            )
            .map_err(ProtoError)?;
            return Ok(None);
        }
        // a read that fails says nothing about Direct mode: S/PDIF Direct goes alone, as in the window
        Ok(self.env.read_direct_mode().ok().flatten())
    }

    fn current_output(&mut self) -> Output {
        self.known_output().unwrap_or(Output::Headphones)
    }

    /// A dry run shows the Headphones settings (and says so); a real run that can't read the output refuses.
    fn known_output(&mut self) -> Result<Output, ProtoError> {
        if self.dry_run {
            return Ok(Output::Headphones);
        }
        match self.env.read_output() {
            Ok(Some(o)) => Ok(o),
            Ok(None) => Err(ProtoError(
                "the G6 did not say which output it uses; give the output with --eq-preset-output or --sbx-profile-output".into(),
            )),
            // no G6 at all: say that, not how to name the output
            Err(e) if e.to_string() == g6_device::STATUS_NOT_FOUND => Err(ProtoError(e.to_string())),
            Err(e) => Err(ProtoError(format!(
                "the G6's output could not be read ({e}); give the output with --eq-preset-output or --sbx-profile-output"
            ))),
        }
    }
}

fn send(device: &mut dyn Transport, batch: &Batch, out: &mut dyn Write) -> Result<(), CliError> {
    match batch {
        Batch::Hid(reports) => device.send_hid(reports, out),
        // volumes and mutes go through Windows (`os_volume`) and never get here
        Batch::Usb(_) => Err(CliError::msg(
            "USB Audio Control requests are not sent by the Rust port",
        )),
    }
}

/// Gives every EQ preset and SBX profile without an output the output it will be written for, so a G6 that can't
/// say which output it uses stops the run before the first write. After `--set-output` that is the output selected;
/// after `--toggle-output` it is the output the toggle will pick. That toggle target is worked out here once, only
/// when a preset after it needs it, and given back (one entry per toggle, in order) for the apply to use as it is.
fn pin_preset_outputs(
    actions: &mut [Action],
    env: &mut dyn Env,
) -> Result<Vec<Option<PlannedToggle>>, CliError> {
    let mut output: Option<Output> = None;
    let mut toggles = Vec::new();
    for i in 0..actions.len() {
        let needs_output =
            |a: &Action| matches!(a, Action::EqPreset(_, None) | Action::SbxProfile(_, None));
        let later_needs = actions[i + 1..].iter().any(needs_output);
        match &mut actions[i] {
            Action::ToggleOutput => {
                if !later_needs {
                    // nothing after it depends on where it goes: it is worked out when it is applied
                    toggles.push(None);
                    output = None;
                    continue;
                }
                let planned = match output {
                    Some(o) => {
                        let next = other_output(o);
                        (
                            next,
                            format!("toggling the output: {} -> {}", o.name(), next.name()),
                        )
                    }
                    None => planned_toggle(env)?,
                };
                output = Some(planned.0);
                toggles.push(Some(planned));
            }
            Action::SetOutput(o) => output = Some(*o),
            Action::EqPreset(_, slot @ None) | Action::SbxProfile(_, slot @ None) => {
                let o = match output {
                    Some(o) => o,
                    None => {
                        let mut host = CliHost {
                            out: &mut std::io::sink(),
                            env: &mut *env,
                            dry_run: false,
                            pending: None,
                            toggled: None,
                            toggle_to: None,
                        };
                        let o = host.known_output()?;
                        output = Some(o);
                        o
                    }
                };
                *slot = Some(o);
            }
            _ => {}
        }
    }
    Ok(toggles)
}

/// The output `--toggle-output` will switch to ([`CliHost::toggle`]) and the line it says, with nothing said or
/// recorded yet.
fn planned_toggle(env: &mut dyn Env) -> Result<PlannedToggle, CliError> {
    let mut said = Vec::new();
    let mut host = CliHost {
        out: &mut said,
        env,
        dry_run: false,
        pending: None,
        toggled: None,
        toggle_to: None,
    };
    let next = host.toggle().map_err(CliError::Msg)?;
    let line = String::from_utf8_lossy(&said).trim_end().to_string();
    Ok((next, line))
}

fn other_output(o: Output) -> Output {
    if o == Output::Headphones {
        Output::Speakers
    } else {
        Output::Headphones
    }
}

/// Every requested change in order, as the preflight checked and planned them.
pub fn apply_requested_changes(
    device: &mut dyn Transport,
    cli: &Cli,
    planned: Planned,
    env: &mut dyn Env,
    io: &mut Io,
) -> Result<(), CliError> {
    let Planned { actions, toggles } = planned;
    let mut toggles = toggles.into_iter();
    if !device.is_hid_available_to(io.out, io.err)? {
        return Err(CliError::msg("the G6's HID interface is not available"));
    }
    let mut actions = actions.into_iter();
    while let Some(action) = actions.next() {
        if let Some(write) = crate::os_volume::os_volume_of(&action).map_err(CliError::Msg)? {
            if cli.dry_run {
                writeln!(io.out, "dry run: would set {}", write.describe())?;
            } else {
                env.os_volume(&write).map_err(CliError::Msg)?;
                writeln!(io.out, "{}: set {}", g6_osaudio::OS_NAME, write.describe())?;
            }
            continue;
        }
        if cli.dry_run && matches!(action, Action::SbxProfile(_, None)) {
            writeln!(
                io.out,
                "dry run: the G6 is not read, so the profile's Headphones settings are shown (--sbx-profile-output picks)"
            )?;
        }
        let (batches, pending, toggled) = {
            let mut host = CliHost {
                out: &mut *io.out,
                env: &mut *env,
                dry_run: cli.dry_run,
                pending: None,
                toggled: None,
                toggle_to: if matches!(action, Action::ToggleOutput) {
                    toggles.next().flatten()
                } else {
                    None
                },
            };
            let batches = action.batches(&mut host)?;
            (batches, host.pending.take(), host.toggled.take())
        };
        if batches.is_empty() && action.is_speaker_layout() {
            crate::os_settings::apply_speaker_layout(&action, cli.dry_run, env, io)?;
        }
        let output = match action {
            Action::SetOutput(to) => Some(to),
            Action::ToggleOutput => toggled,
            _ => None,
        };
        let mut uncertain = false;
        let mut restore_error = None;
        if let (Some(to), Some((switch, rest))) = (output, batches.split_first())
            && !cli.dry_run
        {
            send(device, switch, io.out)?;
            let restore = rest.first();
            let later = later_options(cli, actions.as_slice());
            let mut settle = restore.is_some() || !later.is_empty();
            let skipped_restore = if restore.is_some() {
                " Saved EQ and SBX were not sent."
            } else {
                ""
            };
            let until = env.monotonic() + 1.5;
            let mut seen = None;
            loop {
                seen = env.read_output().ok().flatten().or(seen);
                if seen == Some(to) {
                    if !settle {
                        break;
                    }
                    settle = false;
                    seen = None;
                    env.sleep(0.15);
                    continue;
                }
                let left = until - env.monotonic();
                if left <= 0.0 {
                    break;
                }
                env.sleep(left.min(0.05));
            }
            match seen {
                Some(at) if at == to => {
                    if let Some(restore) = restore {
                        restore_error = send(device, restore, io.out).err();
                    }
                    uncertain = restore_error.is_some();
                }
                Some(at) => {
                    if let Some(Err(e)) = pending.map(PendingMemory::commit_unsure) {
                        writeln!(
                            io.out,
                            "warning: the output settings could not be saved ({e})"
                        )?;
                    }
                    return Err(CliError::Msg(format!(
                        "The G6 reports {}.{skipped_restore} {}",
                        at.name(),
                        not_sent(&later)
                    )));
                }
                None => {
                    uncertain = true;
                    writeln!(
                        io.out,
                        "warning: the G6 did not report its output.{skipped_restore}"
                    )?;
                }
            }
        } else {
            for batch in &batches {
                send(device, batch, io.out)?;
            }
        }
        // Linux: the ALSA clock source follows the Direct mode just sent
        // (a failure ends the run like any failed write, and says what of the command line was not sent)
        if let Some(direct) = action.direct_mode_after(&batches) {
            follow_clock(direct, cli.dry_run, env, io).map_err(|e| match e {
                CliError::Msg(m) => CliError::Msg(format!(
                    "{m} {}",
                    not_sent(&later_options(cli, actions.as_slice()))
                )),
                other => other,
            })?;
        }
        // the switch went out: only now is it recorded
        if let Some(Err(e)) = toggled
            .filter(|_| !cli.dry_run)
            .map(|next| record_toggle(env, next))
        {
            writeln!(
                io.out,
                "warning: the toggle state could not be saved ({e}); the switch was sent"
            )?;
        }
        if let Some(Err(e)) = pending.map(|memory| {
            if uncertain {
                memory.commit_unsure()
            } else {
                memory.commit()
            }
        }) {
            // the switch went; only the memory for next time is lost
            writeln!(
                io.out,
                "warning: the output settings could not be saved ({e}); the switch was sent"
            )?;
        }
        if let Some(e) = restore_error {
            return Err(CliError::Msg(format!(
                "The output switched, but the saved EQ and SBX were not fully sent: {e}. {}",
                not_sent(&later_options(cli, actions.as_slice()))
            )));
        }
    }
    Ok(())
}

/// The sentence that ends an error which stopped the run part way: which options were not sent.
pub fn not_sent(later: &[String]) -> String {
    if later.is_empty() {
        "Nothing after it was left to send.".into()
    } else {
        format!("Not sent: {}.", later.join(", "))
    }
}

/// The options still to come after a stop: those of the actions not yet applied, then the computer's settings and
/// the lighting effect, which run after them. Each once, in order.
pub fn later_options(cli: &Cli, rest: &[Action]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut add = |o: String| {
        if !out.contains(&o) {
            out.push(o);
        }
    };
    for a in rest {
        add(option_of(a));
    }
    // then what `os_settings::apply_os_settings` does, in its order: the lighting store, the defaults, ...
    for (given, flag) in [
        (
            cli.lighting_profile_save.is_some(),
            "--lighting-profile-save",
        ),
        (
            cli.lighting_profile_delete.is_some(),
            "--lighting-profile-delete",
        ),
        (cli.lighting_profile_list, "--lighting-profile-list"),
        (cli.set_default_endpoint.is_some(), "--set-default-endpoint"),
    ] {
        if given {
            add(flag.into());
        }
    }
    for (given, flag) in [
        (cli.playback_balance.is_some(), "--playback-balance"),
        (
            cli.mixer_recording_line_in_balance.is_some(),
            "--mixer-recording-line-in-balance",
        ),
        (
            cli.mixer_recording_external_mic_balance.is_some(),
            "--mixer-recording-external-mic-balance",
        ),
        (
            cli.mixer_recording_spdif_in_balance.is_some(),
            "--mixer-recording-spdif-in-balance",
        ),
        (
            cli.mixer_recording_what_u_hear_balance.is_some(),
            "--mixer-recording-what-u-hear-balance",
        ),
        (
            cli.playback_speaker_test.is_some(),
            "--playback-speaker-test",
        ),
        (
            cli.recording_voice_morph_test,
            "--recording-voice-morph-test",
        ),
        (cli.lighting_effect.is_some(), "--lighting-effect"),
    ] {
        if given {
            add(flag.into());
        }
    }
    out
}

/// The option an action comes from (a profile's setting counts as the option it stands for).
pub fn option_of(a: &Action) -> String {
    use g6_proto::model::{AudioUnit as U, ModeSwitch};
    let unit = |u: &U| match u {
        U::MonitorLineIn => "monitoring-line-in",
        U::MonitorMic => "monitoring-external-mic",
        U::MonitorSpdifIn => "monitoring-spdif-in",
        U::RecordLineIn => "recording-line-in",
        U::RecordMic => "recording-external-mic",
        U::RecordSpdifIn => "recording-spdif-in",
        U::RecordWhatUHear => "recording-what-u-hear",
        U::Playback => "playback",
    };
    let sbx = |c: &g6_proto::model::SbxControl| c.key().replace('_', "-");
    let flag = match a {
        Action::ToggleOutput => "toggle-output".into(),
        Action::SetOutput(_) => "set-output".into(),
        Action::PlaybackMute(_) => "playback-mute".into(),
        Action::PlaybackVolume(_) => "playback-volume".into(),
        Action::SpeakersToStereo => "playback-speakers-to-stereo".into(),
        Action::SpeakersTo5_1 => "playback-speakers-to-5-1".into(),
        Action::SpeakersTo7_1 => "playback-speakers-to-7-1".into(),
        Action::HeadphonesToStereo => "playback-headphones-to-stereo".into(),
        Action::HeadphonesTo5_1 => "playback-headphones-to-5-1".into(),
        Action::HeadphonesTo7_1 => "playback-headphones-to-7-1".into(),
        Action::DirectMode(_) => "playback-direct-mode".into(),
        Action::SpdifOutDirectMode(_) => "playback-spdif-out-direct-mode".into(),
        Action::DacFilter(_) => "playback-filter".into(),
        Action::DecoderMode(_) => "decoder-mode".into(),
        Action::LightingDisable => "lighting-disable".into(),
        Action::LightingRgb(_) => "lighting-rgb".into(),
        Action::LightingVolumeRing(_) => "lighting-volume-ring".into(),
        Action::MixerPlaybackMute(_) => "mixer-playback-mute".into(),
        Action::MixerMute(u, _) => format!("mixer-{}-mute", unit(u)),
        Action::MixerVolume(u, _) => format!("mixer-{}-volume", unit(u)),
        Action::RecordingMute(_) => "recording-mute".into(),
        Action::MicRecordingVolume(_) => "recording-mic-recording-volume".into(),
        Action::MicBoost(_) => "recording-mic-boost-db".into(),
        Action::MicMonitoringMute(_) => "recording-mic-monitoring-mute".into(),
        Action::MicMonitoringVolume(_) => "recording-mic-monitoring-volume".into(),
        Action::NoiseReduction(_) => "recording-voice-clarity".into(),
        Action::NoiseReductionLevel(_) => "recording-voice-clarity-noise-reduction".into(),
        Action::Aec(_) => "recording-voice-clarity-aec".into(),
        Action::MicSmartVolume(_) => "recording-voice-clarity-smart-volume".into(),
        Action::MicEq(_) => "recording-voice-clarity-mic-eq".into(),
        Action::MicEqPreset(_) => "recording-voice-clarity-mic-eq-preset".into(),
        Action::SbxProfile(..) => "sbx-profile".into(),
        Action::VoiceMorph(_) => "recording-voice-morph".into(),
        Action::VoiceMorphVoice(_) => "recording-voice-morph-voice".into(),
        Action::SbxSwitch(c, _) => format!("sbx-{}", sbx(c)),
        Action::SbxLevel(c, _) => format!("sbx-{}-value", sbx(c)),
        Action::SmartVolumeMode(_) => "sbx-smart-volume-special-value".into(),
        Action::ModeSwitch(ModeSwitch::Sbx, _) => "sbx".into(),
        Action::ModeSwitch(ModeSwitch::ScoutMode, _) => "scout-mode".into(),
        Action::Eq(_) => "eq".into(),
        Action::EqPreset(..) => "eq-preset".into(),
        Action::EqPreamp(_) => "eq-preamp".into(),
        Action::EqBand(..) => "eq-band".into(),
        Action::LineOutHeadphoneVirtualization(_) => {
            "playback-line-out-headphone-virtualization".into()
        }
    };
    format!("--{flag}")
}

/// After Direct mode went to `direct` on the G6: sets the G6's ALSA clock source to the item that goes with it
/// (Linux; elsewhere there is none and nothing is said). A dry run prints the `amixer` command it would run. A
/// clock source that can't be read or set fails the run with an error saying Direct mode was set but the clock
/// source was not.
pub fn follow_clock(
    direct: bool,
    dry_run: bool,
    env: &mut dyn Env,
    io: &mut Io,
) -> Result<(), CliError> {
    use g6_osaudio::clock;
    let want = clock::item_for(direct);
    let Some(now) = env.read_clock_source() else {
        return Ok(());
    };
    let os = g6_osaudio::OS_NAME;
    if dry_run {
        match now {
            Ok(c) if c.item == want => writeln!(
                io.out,
                "dry run: the clock source ({}) is already '{want}'",
                clock::CONTROL
            )?,
            Ok(c) => writeln!(
                io.out,
                "dry run: would run {}",
                clock::command(c.card, want)
            )?,
            Err(e) => writeln!(
                io.out,
                "dry run: would set the clock source ({}) to '{want}', but it can't be read: {e}",
                clock::CONTROL
            )?,
        }
        return Ok(());
    }
    // Fail closed (`clock::guard`): the clock source follows only one G6 that reads back what was sent. A G6 right
    // after the write can answer the old value, or nothing, for a moment, so it is asked again a few times.
    let checked = match &now {
        Ok(current) => {
            let g6s = env.hid_g6_count();
            let mut reads = env.read_direct_mode().ok().flatten();
            for _ in 1..clock::POLL_TRIES {
                if reads == Some(direct) {
                    break;
                }
                env.sleep(clock::POLL_GAP.as_secs_f64());
                reads = env.read_direct_mode().ok().flatten();
            }
            clock::guard(direct, g6s, reads, Some(&current.item))
        }
        Err(e) => Err(clock::ClockError::not_set(e.clone())),
    };
    match checked.and_then(|()| env.follow_clock_source(direct)) {
        Ok(Some(card)) => writeln!(
            io.out,
            "{os}: clock source set to '{want}' ({})",
            clock::command(card, want)
        )?,
        Ok(None) => writeln!(io.out, "{os}: clock source already '{want}'")?,
        Err(e) if e.unconfirmed.is_some() => {
            return Err(CliError::Msg(format!(
                "{} Send `g6 --playback-direct-mode {}` again once the G6 answers, or check with `g6 --status`.",
                clock::failure(direct, &e),
                if direct { "Enabled" } else { "Disabled" }
            )));
        }
        Err(e) => return Err(CliError::Msg(clock::failure(direct, &e))),
    }
    Ok(())
}

/// Streams frames until the duration runs out or Ctrl+C, then sets the static colour (red without one). A dry run
/// sends one period's frames without waiting. Returns the number of frames sent.
#[allow(clippy::too_many_arguments)] // each one is a separate setting of the run
pub fn run_lighting_effect(
    device: &mut dyn Transport,
    env: &mut dyn Env,
    effect: Effect,
    rgb: Option<[i64; 3]>,
    period: Option<f64>,
    duration: Option<f64>,
    dry_run: bool,
    quiet: bool,
    io: &mut Io,
) -> Result<u64, CliError> {
    // a period of 0 means the default too; NaN is not replaced
    let period = period
        .filter(|p| *p != 0.0)
        .unwrap_or(effect.default_period());
    if period <= 0.0 {
        return Err(CliError::msg(format!(
            "--lighting-effect-period must be greater than 0 (got {})",
            float_text(period)
        )));
    }
    let mut meter: Option<Box<dyn FnMut() -> f64>> = None;
    let mut follower = None;
    if effect == Effect::Music {
        meter = if dry_run {
            Some(Box::new(|| 0.0))
        } else {
            env.output_meter()
        };
        if meter.is_none() {
            return Err(CliError::msg(MUSIC_NEEDS_WINDOWS));
        }
        follower = Some(LevelFollower::default());
    }
    let duration = if dry_run {
        // the options are finite (`seconds`), so this ends
        Some(duration.map_or(period, |d| if period < d { period } else { d }))
    } else {
        if duration.is_none() {
            writeln!(
                io.err,
                "{} effect running; press Ctrl+C to stop",
                effect.name()
            )?;
        }
        // Ctrl+C ends the stream; the colour below is still restored
        env.watch_interrupt()?;
        duration
    };
    // the colour has been sent already by apply_requested_changes, so it is in range here
    let frame_rgb = match rgb {
        Some([r, g, b]) => Some((byte(r)?, byte(g)?, byte(b)?)),
        None => None,
    };

    let mut frames: u64 = 0;
    let start = env.monotonic();
    let streamed = (|| -> Result<(), CliError> {
        device.hold_hid_open()?;
        let result = (|| -> Result<(), CliError> {
            loop {
                let t = if dry_run {
                    frames as f64 * FRAME_INTERVAL_S
                } else {
                    env.monotonic() - start
                };
                if duration.is_some_and(|d| t >= d) || (!dry_run && env.interrupted()) {
                    return Ok(());
                }
                let level = match (&mut follower, &mut meter) {
                    (Some(f), Some(m)) => {
                        Some(f.update(level_to_brightness(m(), MUSIC_FLOOR_DB), FRAME_INTERVAL_S))
                    }
                    _ => None,
                };
                let (r, g, b, brightness) = effect_frame(effect, t, period, frame_rgb, level)?;
                let reports = colour_frame(r.into(), g.into(), b.into(), brightness.into())?;
                if quiet {
                    device.send_hid(&reports, &mut io::sink())?;
                } else {
                    device.send_hid(&reports, io.out)?;
                }
                frames += 1;
                if !dry_run {
                    let wait = start + frames as f64 * FRAME_INTERVAL_S - env.monotonic();
                    env.sleep(wait.max(0.0));
                }
            }
        })();
        device.end_hid_hold();
        result
    })();

    let [r, g, b] = rgb.unwrap_or([255, 0, 0]);
    device.send_hid(&static_colour(r, g, b)?, io.out)?;
    streamed?;
    Ok(frames)
}

fn byte(v: i64) -> Result<u8, CliError> {
    u8::try_from(v).map_err(|_| CliError::msg(format!("colour value {v} is outside 0..255")))
}
