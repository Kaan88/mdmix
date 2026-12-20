//! Drive the real frame and toolkit nodes with in-memory samples and a bitmap.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use mdshared_text::Bitmap;
use mdshared_ui::a11y::accesskit::{ActionRequest, Live};
use mdshared_ui::gfx::{Gfx, Painter};
use mdshared_ui::menu::{Item, Menu};
use mdshared_ui::settings::pages::Form;

use crate::frame::{FrameIn, FrameOut, draw_frame_with_hits};
use crate::levels::{MeterEvent, Meters};
use crate::os::Os;
use crate::sample::Sample;

use super::*;

fn inputs<'a>(page: Page, model: &'a Model, meters: &'a Meters) -> FrameIn<'a> {
    FrameIn {
        update: None,
        model,
        gear: None,
        pal: mdshared_ui::theme::LIGHT,
        page,
        size: (1100.0, 720.0),
        scroll: 0.0,
        maximized: false,
        hover: None,
        pointer: None,
        now: Instant::now(),
        pressed: None,
        dragging: None,
        focus: None,
        back: false,
        frosted: false,
        meters,
    }
}

fn draw(input: &FrameIn<'_>, form: Option<&mut Form>, fx: &mut Fx) -> FrameOut {
    let mut bmp = Bitmap::new(input.size.0 as u32, input.size.1 as u32);
    let mut gfx = Gfx::new();
    let mut p = Painter::new(&mut bmp, &mut gfx, 1.0);
    let mut hits = Hits::default();
    hits.access = Some(Default::default());
    fx.anim.begin_frame(input.now);
    let out = draw_frame_with_hits(&mut p, input, form, fx, hits);
    fx.wake();
    out
}

fn frame<'a>(
    out: &'a FrameOut,
    input: &FrameIn<'a>,
    fx: &'a Fx,
    settings: Option<&'a Form>,
) -> Frame<'a> {
    Frame {
        hits: &out.hits,
        model: input.model,
        gear: input.gear,
        page: input.page,
        scale: 1.0,
        maximized: input.maximized,
        focus: input.focus,
        lost: false,
        connection_live: true,
        fx,
        settings,
    }
}

fn node_map(update: TreeUpdate) -> HashMap<NodeId, Node> {
    update.nodes.into_iter().collect()
}

#[test]
fn every_acting_region_on_every_page_has_a_named_actionable_node() {
    let meters = Meters::none();
    let bar = crate::update::view::preview("available").unwrap();
    for os in [Os::WINDOWS, Os::MACOS, Os::LINUX] {
        for sample in [
            Sample::Busy,
            Sample::Live,
            Sample::Away,
            Sample::Reading,
            Sample::Cached,
        ] {
            let mut model = sample.model();
            model.os = os;
            model.colour = Some([1, 2, 3]);
            model.saved.add_swatch([1, 2, 3]);
            // The store also accepts duplicate swatches from older or hand-edited files.
            model.saved.swatches.push([1, 2, 3]);
            for name in ["Day", "Night"] {
                model
                    .saved
                    .save_profile(g6_device::lighting_store::LightingProfile {
                        name: name.into(),
                        rgb: Some([1, 2, 3]),
                        ..Default::default()
                    })
                    .unwrap();
            }
            for page in Page::ALL {
                let mut fx = Fx::still();
                let mut input = inputs(page, &model, &meters);
                input.update = (page == Page::Mixer).then_some(&bar);
                input.gear = Some(if page == Page::Microphone { 2 } else { 0 });
                input.back = page != Page::Chain;
                let out = draw(&input, None, &mut fx);
                let mut access = Access::default();
                let nodes = node_map(access.build(&frame(&out, &input, &fx, None)).unwrap());

                // Independently walk the actual pointer hits. A new control whose drawing forgets
                // to expose its semantics fails here, even if it works with the pointer.
                for (hit, rect) in out
                    .hits
                    .iter()
                    .filter(|(h, _)| h.acts() && !matches!(h, Hit::Handle(_)))
                {
                    assert!(
                        access.targets.values().any(|target| matches!(target,
                            Target::Region { hit: h, rect: r, .. }
                                if *h == hit && (*r == rect || a11y::clip(*r, out.view) == Some(rect)))),
                        "{} {sample:?} {page:?}: missing node for {hit:?} at {rect:?}", os.name,
                    );
                }
                // Includes controls below the viewport, including disabled controls that have no action target.
                let mut ids = HashSet::new();
                for group in &out.hits.access.as_ref().unwrap().0 {
                    for row in &group.rows {
                        let description = row
                            .description
                            .clone()
                            .or_else(|| default_description(row.hit, false))
                            .unwrap_or_else(|| {
                                panic!("{sample:?} {page:?}: missing metadata for {row:?}")
                            });
                        let (name, kind) = description;
                        let author = control_author(page, group, row, &name, &kind);
                        let id = access
                            .output_authors
                            .get(&author)
                            .map_or_else(|| a11y::id(&author), |a| a11y::id(a));
                        let node = &nodes[&id];
                        assert!(
                            !name.trim().is_empty() && !["On", "Off"].contains(&name.as_str()),
                            "{page:?}: {row:?}"
                        );
                        assert!(ids.insert(id), "{page:?}: duplicate region name {name}");
                        if let Hit::Inert(why) = row.hit {
                            assert!(node.is_disabled());
                            assert!(
                                node.description()
                                    .is_some_and(|text| text.starts_with(why.text()))
                            );
                            assert!(!matches!(
                                access.targets.get(&id),
                                Some(Target::Region { .. })
                            ));
                            for action in [
                                Action::Click,
                                Action::Focus,
                                Action::Expand,
                                Action::SetValue,
                            ] {
                                assert!(!node.supports_action(action));
                            }
                        } else if row.hit.acts() {
                            assert!(access.tree.accepts(id));
                            assert!(access.targets.contains_key(&id));
                            assert_eq!(
                                node.supports_action(Action::Focus),
                                row.focus.is_some()
                                    && choice_takes_focus(&frame(&out, &input, &fx, None), row)
                            );
                        }
                        match kind {
                            Kind::Switch(on) => {
                                assert_eq!(node.role(), Role::Switch);
                                assert_eq!(node.toggled(), on.map(toggled));
                            }
                            Kind::Choice(selected) => {
                                assert_eq!(node.role(), Role::RadioButton);
                                assert_eq!(node.toggled(), Some(toggled(selected)));
                            }
                            Kind::Slider(_) => {
                                assert_eq!(node.role(), Role::Slider);
                                if row.hit.acts() {
                                    assert!(node.numeric_value().is_some(), "{page:?}: {name}");
                                    assert!(node.supports_action(Action::SetValue));
                                    assert!(
                                        node.value()
                                            .is_some_and(|s| s.contains('%') || s.contains("dB")),
                                        "{name}: {node:?}"
                                    );
                                }
                            }
                            Kind::Popup(_) | Kind::Expander(_) => {
                                assert!(node.is_expanded().is_some())
                            }
                            Kind::Button if matches!(row.hit, Hit::Nav(_)) => {
                                assert_eq!(node.role(), Role::Tab);
                                assert_eq!(node.is_selected(), Some(row.hit == Hit::Nav(page)));
                            }
                            Kind::Button => assert_eq!(node.role(), Role::Button),
                            Kind::Text | Kind::Live => assert_eq!(node.role(), Role::Label),
                            Kind::Heading(level) => {
                                assert_eq!(node.role(), Role::Heading);
                                assert_eq!(node.level(), Some(level));
                                assert!(node.value().is_none());
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn focus_and_ids_survive_scrolling_and_meter_values_do_not_change_the_tree() {
    let mut model = Sample::Busy.model();
    model.os = Os::WINDOWS;
    let mut meters = Meters::none();
    let mut fx = Fx::still();
    let mut access = Access::default();
    let setting = Setting::MasterVolume;
    let mut input = inputs(Page::Mixer, &model, &meters);
    input.focus = Some(Focus::Slide(setting));
    input.size = (1100.0, 400.0);
    let out = draw(&input, None, &mut fx);
    let first = access.build(&frame(&out, &input, &fx, None)).unwrap();
    assert_eq!(first.focus, a11y::id("mixer/Playback/level"));
    let all_ids: HashSet<_> = first.nodes.into_iter().map(|(id, _)| id).collect();

    assert!(out.max_scroll > 0.0);
    input.scroll = out.max_scroll;
    let out = draw(&input, None, &mut fx);
    let after_scroll = access.build(&frame(&out, &input, &fx, None)).unwrap();
    assert_eq!(after_scroll.focus, first.focus);
    assert_eq!(
        all_ids,
        access
            .tree
            .full(first.focus)
            .nodes
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    );

    let scroll = input.scroll;
    let now = input.now;
    meters.apply(
        MeterEvent::Peaks {
            left: 0.7,
            right: 0.2,
        },
        now,
    );
    let mut input = inputs(Page::Mixer, &model, &meters);
    input.scroll = scroll;
    input.focus = Some(Focus::Slide(setting));
    input.size = (1100.0, 400.0);
    let out = draw(&input, None, &mut fx);
    assert!(access.build(&frame(&out, &input, &fx, None)).is_none());
}

#[test]
fn slider_requests_use_setting_units_and_steps_and_reject_disabled_or_invalid_input() {
    let model = Sample::Busy.model();
    let id = NodeId(1);
    let slider = Hit::Slide(Setting::MasterVolume);
    assert_eq!(
        range_action(slider, &model, &Request::SetNumber(id, 72.8)),
        Some((Setting::MasterVolume, Val::Int(73)))
    );
    assert_eq!(
        range_action(slider, &model, &Request::SetNumber(id, -500.0)),
        Some((Setting::MasterVolume, Val::Int(0)))
    );
    assert_eq!(
        range_action(slider, &model, &Request::SetNumber(id, f64::NAN)),
        None
    );
    let down = Request::Other(ActionRequest {
        target_node: id,
        action: Action::Decrement,
        data: None,
        target_tree: mdshared_ui::a11y::accesskit::TreeId::ROOT,
    });
    let setting = Setting::MasterVolume;
    assert_eq!(
        range_action(slider, &model, &down),
        setting
            .nudged(&model, setting.current(&model).unwrap(), Nudge::Down)
            .map(|v| (setting, v))
    );
    assert_eq!(
        range_action(Hit::Inert(crate::kit::Why::Away), &model, &down),
        None
    );
    let band = Setting::EqBand(1);
    assert_eq!(
        range_action(Hit::Tone(band), &model, &Request::SetNumber(id, 8.4)),
        Some((band, Val::Int(80)))
    );
    assert_eq!(
        range_action(slider, &model, &Request::SetValue(id, "41 %".into())),
        Some((Setting::MasterVolume, Val::Int(41)))
    );
}

#[test]
fn open_menu_picker_settings_and_polite_toasts_have_their_own_nodes() {
    let mut model = Sample::Busy.model();
    model.os = Os::WINDOWS;
    let meters = Meters::none();
    let mut fx = Fx::still();
    let mut access = Access::default();
    let mut input = inputs(Page::Playback, &model, &meters);
    let setting = Setting::DacFilter;
    let out = draw(&input, None, &mut fx);
    let anchor = out.hits.rect_of(Hit::Open(setting)).unwrap();
    let items = setting
        .options_in(&model)
        .into_iter()
        .map(|(label, v)| {
            Item::new(Hit::Set(setting, v), label).checked(setting.current(&model) == Some(v))
        })
        .collect();
    fx.menu = Some(Menu::new(items, anchor.x, anchor.bottom(), false));
    fx.announce(
        crate::desk::Toast::plain("Read complete."),
        input.now + Duration::from_secs(3),
    );
    let out = draw(&input, None, &mut fx);
    let nodes = node_map(access.build(&frame(&out, &input, &fx, None)).unwrap());
    assert!(
        nodes
            .values()
            .any(|node| node.label() == Some("Filters") && node.is_expanded() == Some(true))
    );
    assert!(nodes.values().any(|n| n.role() == Role::MenuItemRadio));
    assert_eq!(
        nodes
            .values()
            .filter(|n| n.live() == Some(Live::Polite) && n.value() == Some("Read complete."))
            .count(),
        1
    );
    assert!(!access.tree.accepts(a11y::id("sidebar//Volume")));
    assert!(access.build(&frame(&out, &input, &fx, None)).is_none());

    fx.menu = None;
    fx.pick = Some(crate::pick::ColourPick::open(anchor, [1, 2, 3], None));
    input.page = Page::Lighting;
    let out = draw(&input, None, &mut fx);
    access.build(&frame(&out, &input, &fx, None));
    let nodes = node_map(access.tree.full(access.focus));
    let hex = a11y::id("colour-picker/hex");
    assert_eq!(nodes[&hex].role(), Role::TextInput);
    assert!(nodes[&hex].supports_action(Action::SetValue));
    assert_eq!(access.targets[&hex], Target::Picker(PickerControl::Hex));
    assert_eq!(
        nodes[&a11y::id("lighting/Lighting/Colour")].is_expanded(),
        Some(true)
    );

    fx.pick = None;
    let mut form = crate::dialog::form_at(&Default::default(), &model, 1, crate::update::UNCHECKED);
    let out = draw(&input, Some(&mut form), &mut fx);
    access.build(&frame(&out, &input, &fx, Some(&form)));
    let nodes = node_map(access.tree.full(access.focus));
    assert_eq!(nodes[&a11y::id("settings-dialog")].role(), Role::Dialog);
    let firmware = a11y::id(&format!("settings/{}", crate::dialog::FIRMWARE));
    assert!(!nodes[&firmware].is_disabled());
    assert_eq!(nodes[&firmware].role(), Role::Label);
    let said = nodes[&firmware].value().expect("what a reader says");
    assert!(
        said.starts_with("Firmware: ") && said.len() > "Firmware: ".len(),
        "{said}"
    );
    assert_eq!(nodes[&firmware].description(), Some("Read from the G6."));
    assert!(!access.tree.accepts(hex));
}

#[test]
fn signal_chain_exposes_the_lane_and_stage_details() {
    let model = Sample::Busy.model();
    let meters = Meters::none();
    let input = inputs(Page::Chain, &model, &meters);
    let mut fx = Fx::still();
    let out = draw(&input, None, &mut fx);
    let mut access = Access::default();
    let nodes = node_map(access.build(&frame(&out, &input, &fx, None)).unwrap());
    assert!(
        nodes
            .values()
            .any(|n| n.role() == Role::Heading && n.label() == Some("Microphone and inputs"))
    );
    assert!(
        nodes
            .values()
            .any(|n| n.value().is_some_and(|s| s.starts_with("PC audio:")))
    );
    assert!(
        nodes.values().any(
            |n| n.label() == Some("Open DAC") && n.description().is_some_and(|s| !s.is_empty())
        )
    );
}

#[test]
fn a_disabled_control_keeps_its_accessibility_focus_during_a_read() {
    let mut model = Sample::Busy.model();
    let meters = Meters::none();
    let mut fx = Fx::still();
    let mut access = Access::default();
    let focus = Focus::Slide(Setting::MasterVolume);
    let mut input = inputs(Page::Playback, &model, &meters);
    input.focus = Some(focus);
    let out = draw(&input, None, &mut fx);
    let before = access.build(&frame(&out, &input, &fx, None)).unwrap().focus;
    assert_eq!(before, a11y::id("playback/Output/Volume"));
    model.conn = crate::model::Conn::Cached;
    let mut input = inputs(Page::Playback, &model, &meters);
    input.focus = Some(focus);
    let out = draw(&input, None, &mut fx);
    let mut frame = frame(&out, &input, &fx, None);
    frame.lost = true;
    let update = access.build(&frame).unwrap();
    assert_eq!(update.focus, before);
    assert!(node_map(update)[&before].is_disabled());
}

#[test]
fn settings_pages_from_all_platform_models_and_new_toggle_rows_are_readable() {
    use mdshared_ui::settings::{
        Row,
        pages::{Item, Page as SettingsPage},
    };
    let meters = Meters::none();
    for os in [Os::WINDOWS, Os::MACOS, Os::LINUX] {
        let mut model = Sample::Busy.model();
        model.os = os;
        let input = inputs(Page::Playback, &model, &meters);
        let mut pages = crate::dialog::pages(&Default::default(), &model, crate::update::UNCHECKED);
        pages.push(SettingsPage::new(
            "Test controls",
            vec![
                Item::new(
                    Row::toggle(777, "Check for updates", true).help("Look for new versions."),
                ),
                Item::new(Row::choice(
                    778,
                    "Channel",
                    &["One", "Two", "Three", "Four"],
                    1,
                )),
            ],
        ));
        let mut form = Form::new("Settings", pages);
        let notifications = crate::dialog::NOTIFICATIONS;
        let mut found_notifications = false;
        for i in 0..form.pages().len() {
            form.show_page(i);
            let mut fx = Fx::still();
            let out = draw(&input, Some(&mut form), &mut fx);
            let mut access = Access::default();
            let nodes = node_map(
                access
                    .build(&frame(&out, &input, &fx, Some(&form)))
                    .unwrap(),
            );
            assert!(
                nodes
                    .values()
                    .any(|n| n.role() == Role::Tab && n.is_selected() == Some(true))
            );
            if form.pages()[i].name == "Device" {
                let mute = &nodes[&a11y::id(&format!("settings/{}/0", crate::dialog::MUTE_SWITCH))];
                assert_eq!(mute.label(), Some("Mute while switching output: Off"));
                assert!(mute.supports_action(Action::Click));
            }
            if let Some(off) = nodes.get(&a11y::id(&format!("settings/{notifications}/0"))) {
                found_notifications = true;
                let on = &nodes[&a11y::id(&format!("settings/{notifications}/1"))];
                assert_eq!(off.label(), Some("Desktop notifications: Off"));
                assert_eq!(on.label(), Some("Desktop notifications: On"));
                assert_eq!(off.toggled(), Some(Toggled::True));
                assert_eq!(on.toggled(), Some(Toggled::False));
                for choice in [off, on] {
                    assert!(choice.supports_action(Action::Click));
                    assert!(!choice.is_disabled());
                }
            }
            if form.pages()[i].name == "Updates" {
                let version =
                    &nodes[&a11y::id(&format!("settings/{}", crate::update::view::VERSION_ROW))];
                assert_eq!(version.role(), Role::Label);
                assert!(
                    version
                        .description()
                        .is_some_and(|s| s.contains("installed version"))
                );
            }
            if form.pages()[i].name == "Test controls" {
                let toggle = &nodes[&a11y::id("settings/777")];
                assert_eq!(toggle.toggled(), Some(Toggled::True));
                assert_eq!(toggle.description(), Some("Look for new versions."));
                assert!(matches!(
                    access.targets[&a11y::id("settings/778/3")],
                    Target::SettingsChoice { id: 778, index: 3 }
                ));
            }
        }
        assert_eq!(found_notifications, os.name != Os::MACOS.name);
    }
}

#[test]
fn a_queued_action_for_the_previous_output_has_no_target() {
    let meters = Meters::none();
    let mut fx = Fx::still();
    let mut access = Access::default();
    let mut model = Sample::Busy.model();
    let input = inputs(Page::Equalizer, &model, &meters);
    let out = draw(&input, None, &mut fx);
    access.build(&frame(&out, &input, &fx, None));
    let target = Hit::Slide(Setting::EqPreamp);
    let old = *access
        .targets
        .iter()
        .find(|(_, t)| matches!(t, Target::Region {hit, ..} if *hit == target))
        .unwrap()
        .0;

    model.status.output = Some("Speakers".into());
    let input = inputs(Page::Equalizer, &model, &meters);
    let out = draw(&input, None, &mut fx);
    access.build(&frame(&out, &input, &fx, None));
    assert!(!access.tree.accepts(old));
    assert!(
        access
            .targets
            .iter()
            .any(|(id, t)| *id != old && matches!(t, Target::Region {hit, ..} if *hit == target))
    );
}

#[test]
fn connection_and_toast_live_nodes_stay_put_while_the_view_changes() {
    let mut model = Sample::Away.model();
    let meters = Meters::none();
    let mut fx = Fx::still();
    let mut access = Access::default();
    let mut input = inputs(Page::Playback, &model, &meters);
    let now = input.now;
    fx.announce(
        crate::desk::Toast::plain("Keep this toast"),
        now + Duration::from_secs(30),
    );
    let out = draw(&input, None, &mut fx);
    let nodes = node_map(access.build(&frame(&out, &input, &fx, None)).unwrap());
    let connection = a11y::id("window/connection");
    assert_eq!(nodes[&connection].value(), Some("G6 not connected"));
    let toast = *nodes
        .iter()
        .find(|(_, n)| n.value() == Some("Keep this toast"))
        .unwrap()
        .0;
    input.page = Page::Lighting;
    let mut dialog =
        crate::dialog::form_at(&Default::default(), &model, 1, crate::update::UNCHECKED);
    let out = draw(&input, Some(&mut dialog), &mut fx);
    let changed = node_map(
        access
            .build(&frame(&out, &input, &fx, Some(&dialog)))
            .unwrap(),
    );
    assert!(!changed.contains_key(&toast) && !changed.contains_key(&connection));
    assert!(access.tree.accepts(toast) && access.tree.accepts(connection));
    model.conn = crate::model::Conn::Connected;
    let mut input = inputs(Page::Lighting, &model, &meters);
    input.now = now;
    let out = draw(&input, Some(&mut dialog), &mut fx);
    let changed = node_map(
        access
            .build(&frame(&out, &input, &fx, Some(&dialog)))
            .unwrap(),
    );
    assert_eq!(changed[&connection].value(), Some("G6 connected"));
}

#[test]
fn a_visible_page_description_has_bounds() {
    let meters = Meters::none();
    let model = Sample::Busy.model();
    let input = inputs(Page::Playback, &model, &meters);
    let mut fx = Fx::still();
    let out = draw(&input, None, &mut fx);
    let mut access = Access::default();
    let nodes = node_map(access.build(&frame(&out, &input, &fx, None)).unwrap());
    assert!(
        nodes
            .values()
            .any(|n| n.value() == Some(input.page.about())
                && n.bounds().is_some_and(|r| r.y1 > r.y0))
    );
}

#[test]
fn a_list_closes_when_its_owner_becomes_inert_without_a_reader() {
    let mut model = Sample::Busy.model();
    let meters = Meters::none();
    let setting = Setting::SmartMode;
    // Smart Volume's dropdown is disabled when its effect has been turned off.
    model.status.smart_volume_mode = Some("Normal".into());
    let mut fx = Fx::still();
    fx.menu = Some(crate::fx::choices(
        setting,
        &model,
        Rect::new(500.0, 200.0, 100.0, 24.0),
        false,
    ));
    model.status.sbx.as_mut().unwrap()[3].enabled = Some(false);
    let input = inputs(Page::Sbx, &model, &meters);
    let mut bmp = Bitmap::new(1100, 720);
    let mut gfx = Gfx::new();
    let mut painter = Painter::new(&mut bmp, &mut gfx, 1.0);
    let out = draw_frame_with_hits(&mut painter, &input, None, &mut fx, Hits::default());
    assert!(out.menu_closed && fx.menu.is_none());
}

#[test]
fn changing_the_open_gear_invalidates_old_endpoint_controls() {
    let mut model = Sample::Busy.model();
    model.os = Os::WINDOWS;
    let mixer = model.mixer.as_mut().unwrap();
    mixer.balance[3] = Some(0);
    mixer.balance[1] = Some(0);
    let meters = Meters::none();
    let mut input = inputs(Page::Microphone, &model, &meters);
    input.size.1 = 1500.0;
    let mut fx = Fx::still();
    let mut access = Access::default();
    input.gear = Some(3);
    let out = draw(&input, None, &mut fx);
    let nodes = node_map(access.build(&frame(&out, &input, &fx, None)).unwrap());
    let (&spdif, node) = nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Balance"))
        .unwrap();
    assert!(node.description().unwrap().contains("SPDIF In"));
    assert!(access.tree.accepts(spdif));

    input.gear = Some(1);
    let out = draw(&input, None, &mut fx);
    let nodes = node_map(access.build(&frame(&out, &input, &fx, None)).unwrap());
    let (&line, node) = nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Balance"))
        .unwrap();
    assert!(node.description().unwrap().contains("Line In"));
    assert!(access.tree.accepts(line));
    assert!(!access.tree.accepts(spdif));
}

#[test]
fn checking_again_keeps_the_update_button_readable_and_disabled() {
    let model = Sample::Busy.model();
    let meters = Meters::none();
    let mut bar = crate::update::view::preview("available").unwrap();
    bar.set_action_enabled(0, false);
    let mut input = inputs(Page::Playback, &model, &meters);
    input.update = Some(&bar);
    let mut fx = Fx::still();
    let mut access = Access::default();
    let out = draw(&input, None, &mut fx);
    let nodes = node_map(access.build(&frame(&out, &input, &fx, None)).unwrap());
    let (id, node) = nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Update"))
        .unwrap();
    assert_eq!(node.role(), Role::Button);
    assert!(node.is_disabled());
    assert!(node.bounds().is_some_and(|r| r.x1 > r.x0 && r.y1 > r.y0));
    assert!(!access.targets.contains_key(id));
}

#[test]
fn the_update_live_region_keeps_its_identity_and_announces_only_changes() {
    let model = Sample::Busy.model();
    let meters = Meters::none();
    let mut input = inputs(Page::Mixer, &model, &meters);
    let mut access = Access::default();
    let mut fx = Fx::still();
    let available = crate::update::view::preview("available").unwrap();
    let downloading = crate::update::view::preview("downloading").unwrap();
    let id = a11y::id("window/update");
    input.update = Some(&available);
    let out = draw(&input, None, &mut fx);
    let nodes = node_map(access.build(&frame(&out, &input, &fx, None)).unwrap());
    assert_eq!(nodes[&id].live(), Some(Live::Polite));
    assert_eq!(nodes[&id].value(), Some(available.title()));
    let again = access.build(&frame(&out, &input, &fx, None));
    assert!(again.is_none_or(|update| !update.nodes.iter().any(|(node, _)| *node == id)));
    input.update = Some(&downloading);
    let out = draw(&input, None, &mut fx);
    let nodes = node_map(access.build(&frame(&out, &input, &fx, None)).unwrap());
    assert!(
        nodes[&id]
            .value()
            .is_some_and(|text| text.contains("Downloading"))
    );
}
