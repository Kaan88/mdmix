use mdshared_ui::gfx::{Painter, Rect};
use mdshared_ui::infobar::{self, ActionKind, InfoBar, Severity};
use mdshared_ui::settings::Row;
use mdshared_ui::settings::pages::{Item, Page};

use super::{Action, Phase, State, VERSION};
use crate::kit::{Env, Hit, Job};
use crate::prefs::Prefs;

pub const CHECK_UPDATES: u32 = 31;
pub const CHECK_NOW: u32 = 32;
pub(crate) const VERSION_ROW: u32 = 33;
pub const INSTALL: u32 = 34;
pub(crate) const DETAILS_ROW: u32 = 35;
pub(crate) const CHECKS_UNAVAILABLE: &str =
    "Settings could not be read. Automatic checks are off for this session.";

pub fn settings(prefs: &Prefs, last: &str) -> Page {
    settings_with_update(prefs, last, None)
}

pub fn settings_with_update(prefs: &Prefs, last: &str, action: Option<(&str, &str)>) -> Page {
    let automatic = Row::toggle(
        CHECK_UPDATES,
        "Check automatically",
        prefs.automatic_updates(),
    );
    let automatic = if prefs.read_failed {
        Item::new(automatic.help(CHECKS_UNAVAILABLE)).disabled(CHECKS_UNAVAILABLE)
    } else {
        Item::new(automatic)
    };
    Page::new(
        "Updates",
        vec![
            crate::dialog::fact(VERSION_ROW, format!("mdmix {VERSION}")),
            automatic,
            Item::new(Row::action(CHECK_NOW, last, "Check now")),
        ]
        .into_iter()
        .chain(
            action.map(|(_, button)| Item::new(Row::action(INSTALL, "Available release", button))),
        )
        .chain(
            action
                .filter(|(reason, _)| !reason.is_empty())
                .map(|(reason, _)| {
                    Item::new(Row::text(DETAILS_ROW, "Update details", "").help(reason))
                        .disabled(reason)
                }),
        )
        .collect(),
    )
}

#[cfg(test)]
#[test]
fn unreadable_settings_disable_only_the_automatic_check() {
    let prefs = Prefs {
        read_failed: true,
        ..Prefs::default()
    };
    for action in [None, Some(("", "Update"))] {
        let page = settings_with_update(&prefs, super::UNCHECKED, action);
        let automatic = &page.items[1];
        assert!(
            matches!(automatic.row(), Row::Toggle { id: CHECK_UPDATES, value: false, help, .. }
            if help == CHECKS_UNAVAILABLE)
        );
        assert!(automatic.is_disabled());
        assert!(!page.items[2].is_disabled());
    }
}

pub fn bar(state: &State, blocker: Option<&str>) -> Option<InfoBar> {
    let offer = state.visible_offer()?;
    let version = &offer.version;
    let bar = match state.phase {
        Phase::Downloading => InfoBar::new(
            Severity::Info,
            format!("Downloading mdmix {version}…"),
            "You can keep using mdmix while the download is checked. It will restart when the update is ready.",
        ),
        Phase::Preparing => InfoBar::new(
            Severity::Info,
            "Preparing update…",
            "Waiting for the G6 to finish.",
        ),
        Phase::Installing => InfoBar::new(
            Severity::Info,
            format!("Updating to mdmix {version}…"),
            "mdmix will restart when the update is ready.",
        ),
        Phase::Ready => {
            let title = format!("mdmix {version} is available.");
            let mut bar = InfoBar::new(
                if state.error.is_some() {
                    Severity::Warning
                } else {
                    Severity::Info
                },
                title,
                state.error.or(blocker).unwrap_or_default(),
            );
            if blocker.is_some() {
                bar = bar.action_with(2, "Open the download page", ActionKind::Accent);
            } else {
                bar = bar
                    .action_with(0, "Update", ActionKind::Accent)
                    .action_with(2, "Release notes", ActionKind::Secondary);
                bar.set_action_enabled(0, !state.checking);
            }
            bar.action_with(1, "Later", ActionKind::Secondary)
        }
    };
    Some(bar.inline_actions(true).side_actions(true).closable(false))
}

pub fn preview(name: &str) -> Option<InfoBar> {
    let mut state = State::new(std::time::Instant::now());
    let offer = mdshared_app::updater::Offer {
        version: mdshared_app::update::Version::parse("0.8.0").expect("preview version"),
        notes: None,
        app: mdshared_app::update::Download::new("", ""),
        engine: None,
        extras: Vec::new(),
    };
    state.checked(Ok(Some(offer)), std::time::Instant::now(), true);
    let blocker = match name {
        "available" => None,
        "download" => Some(super::SETUP_REQUIRED),
        "installing" => {
            state.phase = Phase::Installing;
            None
        }
        "downloading" => {
            state.phase = Phase::Downloading;
            None
        }
        "preparing" => {
            state.phase = Phase::Preparing;
            None
        }
        "error" => {
            state.error = Some(super::DRAIN_TIMEOUT);
            None
        }
        _ => return None,
    };
    bar(&state, blocker)
}

pub fn draw(p: &mut Painter, env: &mut Env, bar: &InfoBar, width: f32, top: f32) -> f32 {
    let width = (width - 24.0).max(0.0);
    let rect = Rect::new(12.0, top + 8.0, width, bar.height(p, width));
    env.hits
        .access_section(crate::access::Section::Update, rect);
    env.hits.access_live(rect, || {
        if bar.message().is_empty() {
            bar.title().into()
        } else {
            format!("{} {}", bar.title(), bar.message())
        }
    });
    let mut look = infobar::Look::default();
    for (id, r) in bar.parts(p, rect).actions {
        let action = match id {
            0 => Action::Install,
            1 => Action::Later,
            _ => Action::Releases,
        };
        let job = Job::Update(action);
        let hit = Hit::Run(job);
        let button = Some(infobar::Hit::Action(id));
        if env.over(hit, r) {
            look.hover = button;
        }
        if env.pressed == Some(hit) {
            look.pressed = button;
        }
        if env.focused(hit) {
            look.focused = button;
        }
        env.hits.add(hit, r);
        env.hits.describe(|| {
            let label = bar
                .actions()
                .iter()
                .find(|button| button.id == id)
                .map_or("Update", |button| button.label.as_str());
            (label.into(), crate::access::Kind::Button)
        });
    }
    if env.hits.access.is_some()
        && !bar.action_enabled(0)
        && let Some(r) = bar.action_rect(p, rect, 0)
    {
        env.hits
            .access_note(r, Hit::Inert(crate::kit::Why::CheckingUpdate), || {
                ("Update".into(), crate::access::Kind::Button)
            });
    }
    infobar::draw_infobar_with(p, &env.pal, rect, bar, look);
    rect.bottom() + 4.0
}
