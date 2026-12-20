//! Accessibility semantics from the regions and models that drew the frame.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use mdshared_ui::a11y::accesskit::{Action, Live, Node, NodeId, Role, Toggled, TreeUpdate};
use mdshared_ui::a11y::{self, Request, Tree};
use mdshared_ui::gfx::Rect;

use crate::fx::Fx;
use crate::intent::{Nudge, Setting, Val};
use crate::kit::{Focus, Hit, Hits};
use crate::model::{Model, Page};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    Title,
    Sidebar,
    Update,
    Page,
}

impl Section {
    fn key(self, page: Page) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Sidebar => "sidebar",
            Self::Update => "updates",
            Self::Page => page.key(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Kind {
    Button,
    Switch(Option<bool>),
    Choice(bool),
    Slider(String),
    Popup(String),
    Expander(bool),
    Text,
    Heading(usize),
    Live,
}

impl Kind {
    pub(crate) fn slider(setting: Setting, value: Option<Val>) -> Self {
        Self::Slider(value.map_or_else(|| crate::facts::DASH.into(), |v| setting.text(v)))
    }
}

#[derive(Clone, Debug)]
struct Region {
    hit: Hit,
    focus: Option<Focus>,
    help: String,
    rect: Rect,
    visible: Option<Rect>,
    hit_index: usize,
    description: Option<(String, Kind)>,
}

#[derive(Clone, Debug)]
struct Group {
    section: Section,
    label: String,
    bounds: Rect,
    rows: Vec<Region>,
}

/// Opt-in sidecar for Hits. The whole rectangle survives scrolling, and only its visible part is exposed for hit testing.
#[derive(Clone, Debug, Default)]
pub(crate) struct Regions(Vec<Group>);

impl Regions {
    pub(crate) fn record(&mut self, hit: Hit, rect: Rect, hit_index: usize, focus: Option<Focus>) {
        if !matches!(hit, Hit::Drag | Hit::Blocked | Hit::Label)
            && let Some(group) = self.0.last_mut()
        {
            group.rows.push(Region {
                hit,
                focus,
                help: String::new(),
                rect,
                visible: Some(rect),
                hit_index,
                description: None,
            });
        }
    }

    pub(crate) fn help_at(&mut self, rect: Rect, help: &str) {
        if let Some(region) = self
            .0
            .last_mut()
            .and_then(|g| g.rows.iter_mut().rev().find(|r| r.rect == rect))
        {
            region.help = help.into();
        }
    }

    pub(crate) fn clip_from(&mut self, start: usize, view: Rect) {
        for r in self
            .0
            .iter_mut()
            // Only the page scrolls. A note adds no region, so one that ends the update bar has the page's first index.
            .filter(|g| g.section == Section::Page)
            .flat_map(|g| &mut g.rows)
            .filter(|r| r.hit_index >= start)
        {
            r.visible = r.visible.and_then(|r| a11y::clip(r, view));
        }
    }
}

impl Hits {
    pub(crate) fn describe_segments(
        &mut self,
        count: usize,
        describe: impl Fn(usize) -> (String, Kind),
    ) {
        if let Some(group) = self.access.as_mut().and_then(|rs| rs.0.last_mut()) {
            let start = group.rows.len().saturating_sub(count);
            for (i, row) in group.rows[start..].iter_mut().enumerate() {
                row.description = Some(describe(i));
            }
        }
    }

    pub(crate) fn access_help_from(&mut self, from: usize, help: &str) {
        if !help.is_empty()
            && let Some(group) = self.access.as_mut().and_then(|rs| rs.0.last_mut())
        {
            for row in group
                .rows
                .iter_mut()
                .rev()
                .take_while(|r| r.hit_index >= from)
            {
                row.help = help.into();
            }
        }
    }

    pub(crate) fn access_help(&mut self, help: &str) {
        if let Some(row) = self
            .access
            .as_mut()
            .and_then(|rs| rs.0.last_mut())
            .and_then(|g| g.rows.last_mut())
        {
            row.help = help.into();
        }
    }

    pub(crate) fn access_section(&mut self, section: Section, bounds: Rect) {
        if let Some(regions) = &mut self.access {
            regions.0.push(Group {
                section,
                label: String::new(),
                bounds,
                rows: Vec::new(),
            });
        }
    }

    pub(crate) fn access_card(&mut self, label: &str, bounds: Rect) {
        if let Some(regions) = &mut self.access {
            regions.0.push(Group {
                section: Section::Page,
                label: label.into(),
                bounds,
                rows: Vec::new(),
            });
        }
    }

    /// Attach the label and state where the drawing model knows them, including when the hit only carries a Why.
    pub(crate) fn describe(&mut self, description: impl FnOnce() -> (String, Kind)) {
        if let Some(r) = self
            .access
            .as_mut()
            .and_then(|rs| rs.0.last_mut())
            .and_then(|g| g.rows.last_mut())
        {
            r.description = Some(description());
        }
    }

    pub(crate) fn describe_choices(
        &mut self,
        name: &str,
        labels: &[String],
        selected: Option<usize>,
        rects: &[Rect],
    ) {
        if let Some(group) = self.access.as_mut().and_then(|rs| rs.0.last_mut())
            && let Some(row) = group.rows.pop()
        {
            group.rows.extend(
                labels
                    .iter()
                    .zip(rects)
                    .enumerate()
                    .map(|(i, (label, &rect))| Region {
                        rect,
                        visible: Some(rect),
                        description: Some((
                            format!("{name}: {label}"),
                            if name == "Speed" {
                                Kind::Button
                            } else {
                                Kind::Choice(selected == Some(i))
                            },
                        )),
                        help: row.help.clone(),
                        ..row
                    }),
            );
        }
    }

    pub(crate) fn access_text(&mut self, rect: Rect, text: impl FnOnce() -> String) {
        self.access_note(rect, Hit::Label, || (text(), Kind::Text));
    }

    pub(crate) fn access_live(&mut self, rect: Rect, text: impl FnOnce() -> String) {
        self.access_note(rect, Hit::Label, || (text(), Kind::Live));
    }

    pub(crate) fn access_heading(&mut self, rect: Rect, text: &str, level: usize) {
        self.access_note(rect, Hit::Label, || (text.into(), Kind::Heading(level)));
    }

    pub(crate) fn omit_access_region(&mut self) {
        if let Some(group) = self.access.as_mut().and_then(|rs| rs.0.last_mut()) {
            group.rows.pop();
        }
    }

    pub(crate) fn access_bounds(&mut self, rect: Rect) {
        if let Some(row) = self
            .access
            .as_mut()
            .and_then(|rs| rs.0.last_mut())
            .and_then(|g| g.rows.last_mut())
        {
            row.visible = Some(rect);
        }
    }

    pub(crate) fn access_note(
        &mut self,
        rect: Rect,
        hit: Hit,
        description: impl FnOnce() -> (String, Kind),
    ) {
        let hit_index = self.len();
        if let Some(group) = self.access.as_mut().and_then(|rs| rs.0.last_mut()) {
            group.rows.push(Region {
                hit,
                focus: None,
                help: String::new(),
                rect,
                visible: Some(rect),
                hit_index,
                description: Some(description()),
            });
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Target {
    Region {
        hit: Hit,
        focus: Option<Focus>,
        rect: Rect,
        expanded: Option<bool>,
    },
    Reveal(Rect),
    Menu(usize),
    SettingsPage(usize),
    SettingsRow {
        id: u32,
        rect: Rect,
    },
    SettingsChoice {
        id: u32,
        index: usize,
    },
    SettingsClose,
    Picker(PickerControl),
    PickerClose(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickerControl {
    Hex,
    Hue,
    Saturation,
    Brightness,
}

pub(crate) struct Access {
    pub tree: Tree,
    pub targets: HashMap<NodeId, Target>,
    pub focus: NodeId,
    output_authors: HashMap<String, String>,
}

impl Default for Access {
    fn default() -> Self {
        let root = a11y::id("mdmix");
        Self {
            tree: Tree::new(root),
            targets: HashMap::new(),
            focus: root,
            output_authors: HashMap::new(),
        }
    }
}

pub(crate) struct Frame<'a> {
    pub hits: &'a Hits,
    pub model: &'a Model,
    pub gear: Option<u8>,
    pub page: Page,
    pub scale: f32,
    pub maximized: bool,
    pub focus: Option<Focus>,
    pub lost: bool,
    pub connection_live: bool,
    pub settings: Option<&'a mdshared_ui::settings::pages::Form>,
    pub fx: &'a Fx,
}

impl Access {
    /// Tree::end supplies changed nodes only. Focus-only changes still need an update.
    pub(crate) fn build(&mut self, frame: &Frame<'_>) -> Option<TreeUpdate> {
        self.tree.begin();
        self.targets.clear();
        let root = self.tree.root();
        let mut focus = root;
        let popup_setting = if frame.settings.is_some() {
            None
        } else if frame.fx.pick.is_some() {
            Some(Setting::Colour)
        } else {
            frame
                .fx
                .menu
                .as_ref()
                .and_then(|menu| match menu.items.first()?.id {
                    Hit::Set(s, _) => Some(s),
                    _ => None,
                })
        };
        let mut children = self.window_contents(frame, &mut focus, popup_setting);
        let overlay =
            frame.settings.is_some() || frame.fx.pick.is_some() || frame.fx.menu.is_some();
        let front = if let Some(form) = frame.settings {
            let (dialog, selected) = self.settings(form);
            focus = selected;
            vec![dialog]
        } else if let Some(picker) = &frame.fx.pick {
            let (dialog, selected) = self.picker(picker);
            focus = selected;
            let mut children = vec![dialog];
            if let Some((group, row)) = opener(frame.hits, Setting::Colour)
                && let Some(owner) = self.region(frame, group, row, true)
            {
                a11y::set_controls(&mut self.tree, owner, dialog);
                children.insert(0, owner);
            }
            children
        } else if let Some(menu) = &frame.fx.menu {
            // Keep the owner reachable so that Collapse works. All other input belongs to the open menu.
            let mut children = Vec::new();
            if let Some((group, row)) = popup_setting.and_then(|s| opener(frame.hits, s))
                && let Some(owner) = self.region(frame, group, row, true)
            {
                let name = row
                    .description
                    .as_ref()
                    .map_or("Choices", |(name, _)| name.as_str());
                // A queued selection from an older list must never select the item that took its place.
                let mut hash = DefaultHasher::new();
                owner.hash(&mut hash);
                for item in &menu.items {
                    item.id.hash(&mut hash);
                }
                let author = format!(
                    "{}/choices/{}",
                    region_author(frame.page, group, name),
                    hash.finish()
                );
                let popup = a11y::menu(&mut self.tree, menu, name, &author);
                a11y::set_controls(&mut self.tree, owner, popup.popup);
                a11y::set_active_descendant(&mut self.tree, owner, popup.active);
                for (i, item) in menu
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.enabled)
                {
                    if matches!(item.id, Hit::Set(_, _)) {
                        let id = a11y::item_id(popup.popup, i);
                        if let Some(node) = self.tree.get_mut(id) {
                            node.set_role(Role::MenuItemRadio);
                            node.set_toggled(toggled(item.checked));
                        }
                        self.targets.insert(id, Target::Menu(i));
                    }
                }
                focus = popup.active.unwrap_or(owner);
                children.extend([owner, popup.popup]);
            }
            children
        } else {
            Vec::new()
        };
        if overlay {
            for id in &children {
                if let Some(node) = self.tree.get_mut(*id) {
                    node.set_hidden();
                }
            }
        }
        if let Some((text, bounds)) = frame
            .hits
            .access
            .iter()
            .flat_map(|groups| &groups.0)
            .filter(|group| group.section == Section::Update)
            .flat_map(|group| &group.rows)
            .find_map(|row| match &row.description {
                Some((text, Kind::Live)) => Some((text, row.rect)),
                _ => None,
            })
        {
            let author = UPDATE_LIVE_AUTHOR;
            let id = a11y::id(author);
            self.tree.add(id, a11y::live_text(text, author, bounds));
            children.push(id);
        }
        let connection = match &frame.model.conn {
            crate::model::Conn::Away(_) => "G6 not connected",
            crate::model::Conn::Reading | crate::model::Conn::Cached => "Reading the G6",
            crate::model::Conn::Connected => "G6 connected",
        };
        let author = "window/connection";
        let id = a11y::id(author);
        let mut node = a11y::live_text(connection, author, Rect::default());
        if !frame.connection_live {
            node.set_live(Live::Off);
        }
        node.clear_bounds();
        self.tree.add(id, node);
        children.push(id);
        // Keep live regions reachable in the current scope and keep their IDs while the toast is current. Their
        // animated position and fade have no semantic effect.
        for (key, toast) in frame.fx.toasts.current() {
            let author = format!("toast/{key}");
            let id = a11y::id(&author);
            let mut node = a11y::live_text(&toast.text, &author, Rect::default());
            node.clear_bounds();
            self.tree.add(id, node);
            children.push(id);
        }
        if overlay {
            let author = "window-overlay";
            let id = a11y::id(author);
            let mut group = a11y::group("", author, Rect::default(), front);
            group.clear_bounds();
            self.tree.add(id, group);

            children.push(id);
        }
        self.tree
            .add(root, a11y::window(crate::APP_NAME, frame.scale, children));
        let update = self.tree.end(focus);
        let focus_changed = std::mem::replace(&mut self.focus, focus) != focus;
        (update.tree.is_some() || !update.nodes.is_empty() || focus_changed).then_some(update)
    }

    fn radio_group(&mut self, parent: NodeId, options: Vec<NodeId>) {
        let mut bounds: Option<mdshared_ui::a11y::accesskit::Rect> = None;
        for (i, id) in options.iter().enumerate() {
            if let Some(node) = self.tree.get_mut(*id) {
                node.set_position_in_set(i);
                node.set_size_of_set(options.len());
                if let Some(rect) = node.bounds() {
                    bounds = Some(bounds.map_or(rect, |b| b.union(rect)));
                }
            }
        }
        if let Some(node) = self.tree.get_mut(parent) {
            node.set_orientation(mdshared_ui::a11y::accesskit::Orientation::Horizontal);
            node.set_size_of_set(options.len());
            node.set_children(options);
            if let Some(bounds) = bounds {
                node.set_bounds(bounds);
            }
        }
    }

    fn window_contents(
        &mut self,
        frame: &Frame<'_>,
        focus: &mut NodeId,
        popup_setting: Option<Setting>,
    ) -> Vec<NodeId> {
        let mut children = Vec::new();
        let Some(regions) = &frame.hits.access else {
            return children;
        };
        for section in [
            Section::Sidebar,
            Section::Update,
            Section::Page,
            Section::Title,
        ] {
            let mut section_children = Vec::new();
            let mut tabs = Vec::new();
            let mut section_bounds = Rect::default();
            for group in regions.0.iter().filter(|g| g.section == section) {
                let mut rows = Vec::new();
                let mut choices = HashMap::<NodeId, Vec<NodeId>>::new();
                for row in &group.rows {
                    if popup_setting.map(Hit::Open) == Some(row.hit)
                        || section == Section::Update
                            && matches!(row.description, Some((_, Kind::Live)))
                    {
                        continue;
                    }
                    if let Some(id) = self.region(frame, group, row, false) {
                        if *focus == self.tree.root()
                            && frame.focus.is_some()
                            && matches_focus(frame, row, id, self.focus)
                        {
                            *focus = id;
                        }
                        if matches!(row.hit, Hit::Nav(_)) {
                            tabs.push(id);
                        } else if let Some((name, Kind::Choice(_))) = &row.description
                            && let Some((label, _)) = name.split_once(": ")
                        {
                            let author =
                                format!("{}/choices", region_author(frame.page, group, label));
                            let parent = a11y::id(&author);
                            let options = choices.entry(parent).or_insert_with(|| {
                                let mut node = Node::new(Role::RadioGroup);
                                node.set_label(label);
                                node.set_author_id(author.as_str());
                                self.tree.add(parent, node);
                                rows.push(parent);
                                Vec::new()
                            });
                            options.push(id);
                        } else {
                            rows.push(id);
                        }
                    }
                }
                for (parent, options) in choices {
                    self.radio_group(parent, options);
                }
                if group.label.is_empty() {
                    if section_children.is_empty() {
                        section_bounds = group.bounds;
                    }
                    section_children.extend(rows);
                } else if !rows.is_empty() {
                    let author = format!("{}/card/{}", section.key(frame.page), group.label);
                    let id = a11y::id(&author);
                    let mut node = a11y::group(&group.label, &author, group.bounds, rows);
                    if let Some(bounds) = a11y::clip(group.bounds, section_bounds) {
                        node.set_bounds(a11y::bounds(bounds));
                    } else {
                        node.clear_bounds();
                    }
                    self.tree.add(id, node);
                    section_children.push(id);
                }
            }
            if !tabs.is_empty() {
                let id = a11y::id("sidebar/pages");
                self.tree.add(
                    id,
                    a11y::tab_list("Pages", "sidebar/pages", section_bounds, tabs),
                );
                section_children.push(id);
            }
            if !section_children.is_empty() || section == Section::Update && section_bounds.w > 0.0
            {
                let author = section.key(frame.page);
                let id = a11y::id(author);
                let name = match section {
                    Section::Title => "Window controls",
                    Section::Update => "Updates",
                    Section::Sidebar => "SoundBlaster X G6 sidebar",
                    Section::Page => "",
                };
                self.tree.add(
                    id,
                    a11y::group(name, author, section_bounds, section_children),
                );
                children.push(id);
            }
        }
        children
    }

    fn region(
        &mut self,
        frame: &Frame<'_>,
        group: &Group,
        row: &Region,
        popup_open: bool,
    ) -> Option<NodeId> {
        let default;
        let (name, kind) = match &row.description {
            Some(description) => description,
            None => {
                default = default_description(row.hit, frame.maximized)?;
                &default
            }
        };
        let key = control_author(frame.page, group, row, name, kind);
        let setting = match row.hit {
            Hit::Open(s) | Hit::Set(s, _) => Some(s),
            hit => hit.slider_setting(),
        };
        let endpoint = match setting {
            Some(Setting::Balance(i) | Setting::DefaultDevice(i) | Setting::DefaultComm(i)) => {
                Some(i)
            }
            Some(Setting::RecordingQuality(i)) => Some(i + 1),
            Some(Setting::PlaybackQuality) => Some(0),
            // Inert rows have lost their binding. Only these rows in the open gear are endpoint settings.
            None if matches!(row.hit, Hit::Inert(_))
                && matches!(
                    name.as_str(),
                    "Balance"
                        | "Set as Default Device"
                        | "Set as Default Communication Device"
                        | "Audio Quality"
                ) =>
            {
                frame.gear
            }
            _ => None,
        };
        let suffix = if let Some(endpoint) = endpoint {
            Some(format!("endpoint/{endpoint}"))
        } else if setting.is_some_and(crate::desk::per_output) {
            let output = frame.model.status.output.as_deref().unwrap_or("unknown");
            Some(format!("output/{output}"))
        } else {
            None
        };
        let author = if let Some(suffix) = suffix {
            let author = format!("{key}/{suffix}");
            self.output_authors.insert(key, author.clone());
            author
        } else if matches!(row.hit, Hit::Inert(_)) {
            self.output_authors.get(&key).cloned().unwrap_or(key)
        } else {
            key
        };
        let id = a11y::id(&author);
        let rect = row.rect;
        let disabled = matches!(row.hit, Hit::Inert(_));
        let mut expanded = None;
        let mut node = match kind {
            Kind::Button => a11y::button(name, &author, rect, disabled),
            Kind::Switch(on) => {
                let mut node = a11y::switch(name, &author, rect, on.unwrap_or(false), disabled);
                if on.is_none() {
                    node.clear_toggled();
                    node.set_value("Unknown");
                }
                node
            }
            Kind::Choice(selected) => choice(name, &author, rect, *selected, disabled),
            Kind::Slider(text) => {
                let range = row.hit.slider_setting().and_then(|s| {
                    let (lo, hi, step) = s.range_in(frame.model)?;
                    let val = s.current(frame.model)?;
                    let step = tone_step(row.hit).unwrap_or(step);
                    let mut text = s.text(val);
                    if matches!(s, Setting::Balance(_)) {
                        text = if s.unit_of(val) == 0.0 {
                            "Centre (0 %)".into()
                        } else {
                            format!("{text} %")
                        };
                    }
                    Some((s.unit_of(val), lo, hi, step, text))
                });
                if let Some((value, lo, hi, step, formatted)) = range {
                    slider(name, &author, rect, &formatted, Some((value, lo, hi, step)))
                } else {
                    slider(name, &author, rect, text, None)
                }
            }
            Kind::Popup(value) => {
                expanded = Some(popup_open);
                let mut node = if row.hit == Hit::Open(Setting::Colour) || name == "Colour" {
                    a11y::expander(name, &author, rect, popup_open)
                } else {
                    let mut node = a11y::combo_box(name, &author, rect, value, popup_open);
                    node.add_action(Action::Click);
                    node
                };
                node.set_value(value.as_str());
                node
            }
            Kind::Expander(open) => {
                expanded = Some(*open);
                a11y::expander(name, &author, rect, *open)
            }
            Kind::Live => a11y::text(name, &author, rect),
            Kind::Heading(level) => {
                let mut node = a11y::text(name, &author, rect);
                node.clear_value();
                node.set_role(Role::Heading);
                node.set_label(name.as_str());
                node.set_level(*level);
                node
            }
            Kind::Text => a11y::text(name, &author, rect),
        };
        if let Hit::Nav(page) = row.hit {
            let position = Page::ALL
                .iter()
                .position(|&p| p == page)
                .unwrap_or_default();
            node = a11y::tab(name, &author, rect, frame.page == page, position);
            node.set_size_of_set(Page::ALL.len());
        }
        let focus = row.focus.filter(|_| choice_takes_focus(frame, row));
        if focus.is_none() {
            node.remove_action(Action::Focus);
        }
        if let Hit::Inert(why) = row.hit {
            disable(
                &mut node,
                &if row.help.is_empty() {
                    why.text().into()
                } else {
                    format!("{} {}", why.text(), row.help)
                },
            );
        } else if !row.help.is_empty() {
            node.set_description(row.help.as_str());
        }
        if row.hit.acts() {
            if group.section == Section::Page {
                node.add_action(Action::ScrollIntoView);
            }
            self.targets.insert(
                id,
                Target::Region {
                    hit: row.hit,
                    focus,
                    rect,
                    expanded,
                },
            );
        }
        if !row.hit.acts() && group.section == Section::Page && row.visible.is_none() {
            node.add_action(Action::ScrollIntoView);
            self.targets.insert(id, Target::Reveal(row.rect));
        }
        if let Some(bounds) = row.visible {
            node.set_bounds(a11y::bounds(bounds));
        } else {
            node.clear_bounds();
        }
        self.tree.add(id, node);
        Some(id)
    }
}

const UPDATE_LIVE_AUTHOR: &str = "window/update";

fn control_author(page: Page, group: &Group, row: &Region, name: &str, kind: &Kind) -> String {
    if group.section == Section::Update && matches!(kind, Kind::Live) {
        return UPDATE_LIVE_AUTHOR.into();
    }
    if let Hit::Stage(_, i) = row.hit {
        return format!("{}/stage/{i}", page.key());
    }
    let key = match (row.hit, kind) {
        (_, Kind::Live) => "connection",
        (Hit::Max, _) => "maximise-restore",
        (_, Kind::Slider(_)) if page == Page::Mixer && group.label == "Playback" => "level",
        (_, Kind::Switch(_))
            if page == Page::Mixer && group.label == "Playback" && name != "Mute mix" =>
        {
            "mute"
        }
        _ => name,
    };
    region_author(page, group, key)
}

fn region_author(page: Page, group: &Group, name: &str) -> String {
    format!("{}/{}/{}", group.section.key(page), group.label, name)
}

fn opener(hits: &Hits, setting: Setting) -> Option<(&Group, &Region)> {
    hits.access.iter().flat_map(|rs| &rs.0).find_map(|g| {
        g.rows
            .iter()
            .find(|r| r.hit == Hit::Open(setting))
            .map(|r| (g, r))
    })
}

/// Extend Focus::of when the keyboard learns a new kind of region. The fallback is kept in the same focus model.
fn matches_focus(frame: &Frame<'_>, row: &Region, id: NodeId, previous: NodeId) -> bool {
    if frame.lost {
        return id == previous && matches!(row.hit, Hit::Inert(_));
    }
    if frame.focus != row.focus {
        return false;
    }
    choice_takes_focus(frame, row)
}

fn choice_takes_focus(frame: &Frame<'_>, row: &Region) -> bool {
    if let Some(f) = row.focus
        && let Some(setting) = f.choice()
        && let Some(segments) = frame.hits.choice(f)
    {
        let selected = setting.current(frame.model).map(|v| Hit::Set(setting, v));
        return segments
            .iter()
            .copied()
            .find(|hit| Some(*hit) == selected)
            .or_else(|| segments.iter().copied().find(|hit| hit.acts()))
            == Some(row.hit);
    }
    true
}

/// These names already exist in the frame's title or navigation, or are labels for the chrome icons.
fn default_description(hit: Hit, maximized: bool) -> Option<(String, Kind)> {
    let label = match hit {
        Hit::Nav(page) => page.title(),
        Hit::Back => "Back to Signal chain",
        Hit::Settings => "Settings",
        Hit::Retry => "Retry",
        Hit::Refresh => "Read again",
        Hit::Min => "Minimise",
        Hit::Max if maximized => "Restore",
        Hit::Max => "Maximise",
        Hit::Close => "Close",
        _ => return None,
    };
    Some((label.into(), Kind::Button))
}

fn choice(name: &str, author: &str, rect: Rect, selected: bool, disabled: bool) -> Node {
    let mut node = a11y::button(name, author, rect, disabled);
    node.set_role(Role::RadioButton);
    node.set_toggled(toggled(selected));
    node
}

fn toggled(selected: bool) -> Toggled {
    if selected {
        Toggled::True
    } else {
        Toggled::False
    }
}

fn disable(node: &mut Node, reason: &str) {
    node.set_disabled();
    node.set_description(reason);
    node.clear_actions();
}

fn slider(
    name: &str,
    author: &str,
    rect: Rect,
    text: &str,
    range: Option<(f32, f32, f32, f32)>,
) -> Node {
    let mut node = a11y::button(name, author, rect, false);
    node.set_role(Role::Slider);
    node.set_value(if text == crate::facts::DASH {
        "Unknown"
    } else {
        text
    });
    node.remove_action(Action::Click);
    if let Some((value, lo, hi, step)) = range {
        node.set_numeric_value(value.into());
        node.set_min_numeric_value(lo.into());
        node.set_max_numeric_value(hi.into());
        node.set_numeric_value_step(step.into());
        node.add_action(Action::SetValue);
        node.add_action(Action::Increment);
        node.add_action(Action::Decrement);
    }
    node
}

fn tone_step(hit: Hit) -> Option<f32> {
    matches!(hit, Hit::Tone(_)).then_some(crate::app::TONE_STEP_DB)
}

pub(crate) fn number(text: &str, units: &[&str]) -> Option<f64> {
    let text = text.trim();
    let value: f64 = units
        .iter()
        .find_map(|unit| text.strip_suffix(unit))
        .unwrap_or(text)
        .trim()
        .parse()
        .ok()?;
    value.is_finite().then_some(value)
}

pub(crate) fn range_action(hit: Hit, model: &Model, request: &Request) -> Option<(Setting, Val)> {
    let setting = hit.slider_setting()?;
    let current = setting.current(model)?;
    let (lo, hi, own_step) = setting.range_in(model)?;
    if !(lo.is_finite() && hi.is_finite() && lo <= hi && own_step.is_finite() && own_step > 0.0) {
        return None;
    }
    if let Request::SetValue(id, text) = request {
        let units = if matches!(
            setting,
            Setting::EqPreamp | Setting::EqBand(_) | Setting::MonitoringLevel(_)
        ) {
            &["dB"]
        } else {
            &["%"]
        };
        return range_action(hit, model, &Request::SetNumber(*id, number(text, units)?));
    }
    let result = match request {
        Request::SetNumber(_, number) if number.is_finite() => {
            let step = tone_step(hit).unwrap_or(own_step);
            let number = (*number as f32).clamp(lo, hi);
            let base = if matches!(setting, Setting::MonitoringLevel(_)) {
                lo
            } else {
                0.0
            };
            let snapped = if number == lo || number == hi {
                number
            } else {
                (base + ((number - base) / step).round() * step).clamp(lo, hi)
            };
            setting.val_of(snapped)
        }
        Request::Other(r) if r.action == Action::Increment || r.action == Action::Decrement => {
            let by = if r.action == Action::Increment {
                Nudge::Up
            } else {
                Nudge::Down
            };
            setting.nudged_by(model, current, by, tone_step(hit))?
        }
        _ => return None,
    };
    (result != current).then_some((setting, result))
}
impl Access {
    fn settings(&mut self, form: &mdshared_ui::settings::pages::Form) -> (NodeId, NodeId) {
        use mdshared_ui::settings::Row;
        let author = "settings-dialog";
        let dialog = a11y::id(author);
        let mut focus = dialog;
        let mut tabs = Vec::new();
        let tab_list = a11y::id("settings-pages");
        for (i, page) in form.pages().iter().enumerate() {
            let id = a11y::item_id(tab_list, i);
            let author = format!("settings-pages/{}", page.name);
            let chosen = i == form.page();
            self.tree.add(
                id,
                a11y::tab(&page.name, &author, form.list_item_rect(i), chosen, i),
            );
            if !chosen {
                self.tree.get_mut(id).unwrap().remove_action(Action::Focus);
            }
            self.targets.insert(id, Target::SettingsPage(i));
            if chosen && form.focus_in_list() {
                focus = id;
            }
            tabs.push(id);
        }
        self.tree.add(
            tab_list,
            a11y::tab_list("Settings pages", "settings-pages", form.rect(), tabs),
        );
        let Some(page) = form.pages().get(form.page()) else {
            return (dialog, dialog);
        };
        let mut children = vec![tab_list];
        for item in &page.items {
            let row = item.row();
            let reason = crate::dialog::access_disabled_reason(item, &page.name);
            let help = match row {
                Row::Choice { help, .. }
                | Row::Toggle { help, .. }
                | Row::Text { help, .. }
                | Row::Number { help, .. } => help.as_str(),
                _ => "",
            };
            let children_before_row = children.len();
            let mut add = |row_id,
                           author: &str,
                           mut node: Node,
                           rect,
                           selected: bool,
                           target: Option<Target>| {
                let id = a11y::id(author);
                if let Some(reason) = reason {
                    disable(
                        &mut node,
                        &if help.is_empty() {
                            reason.into()
                        } else {
                            format!("{reason} {help}")
                        },
                    );
                } else {
                    if !selected {
                        node.remove_action(Action::Focus);
                    }
                    if !help.is_empty() {
                        node.set_description(help);
                    }
                    self.targets.insert(
                        id,
                        target.unwrap_or(Target::SettingsRow { id: row_id, rect }),
                    );
                    if selected && form.focus_id() == Some(row_id) {
                        focus = id;
                    }
                }
                self.tree.add(id, node);
                children.push(id);
            };
            match row {
                Row::Choice {
                    id,
                    label,
                    options,
                    value,
                    ..
                } => {
                    for (i, option) in options.iter().enumerate() {
                        let author = format!("settings/{id}/{i}");
                        let name = format!("{label}: {option}");
                        let rect = form.segment_rect(*id, i);
                        let mut node = choice(&name, &author, rect, i == *value, reason.is_some());
                        let target =
                            (rect.w <= 0.0).then_some(Target::SettingsChoice { id: *id, index: i });
                        if target.is_some() {
                            node.clear_bounds();
                        }
                        add(*id, &author, node, rect, i == *value, target);
                    }
                }
                Row::Action { id, label, button } => {
                    let author = format!("settings/{id}");
                    let name = format!("{label}: {button}");
                    let rect = form.control_rect(*id);
                    add(
                        *id,
                        &author,
                        a11y::button(&name, &author, rect, reason.is_some()),
                        rect,
                        true,
                        None,
                    );
                }
                Row::Text {
                    id,
                    label,
                    value,
                    secret,
                    ..
                } => {
                    let author = format!("settings/{id}");
                    let rect = form.control_rect(*id);
                    // The label goes into the text: a reader is given a text node's value as its name, never its label.
                    let text = if *secret || value.is_empty() {
                        label.clone()
                    } else {
                        format!("{label}: {value}")
                    };
                    let mut node = a11y::text(&text, &author, rect);
                    if let Some(text) = reason
                        .filter(|_| reason != Some("Unavailable"))
                        .or_else(|| (!help.is_empty()).then_some(help))
                    {
                        node.set_description(text);
                    }
                    let id = a11y::id(&author);
                    self.tree.add(id, node);
                    children.push(id);
                }
                Row::Toggle {
                    id, label, value, ..
                } => {
                    let author = format!("settings/{id}");
                    let rect = form.control_rect(*id);
                    add(
                        *id,
                        &author,
                        a11y::switch(label, &author, rect, *value, reason.is_some()),
                        rect,
                        true,
                        None,
                    );
                }
                Row::Number {
                    id,
                    label,
                    value,
                    unit,
                    ..
                } => {
                    let (minus, reading, plus) = form.stepper_parts(*id);
                    let author = format!("settings/{id}");
                    let node = a11y::text(&format!("{label}: {value} {unit}"), &author, reading);
                    add(*id, &author, node, reading, false, None);
                    for (rect, direction) in [(minus, "Decrease"), (plus, "Increase")] {
                        let author = format!("settings/{id}/{direction}");
                        add(
                            *id,
                            &author,
                            a11y::button(
                                &format!("{direction} {label}"),
                                &author,
                                rect,
                                reason.is_some(),
                            ),
                            rect,
                            false,
                            None,
                        );
                    }
                }
                Row::Header(text) if !text.is_empty() => {
                    let author = format!("settings/header/{text}");
                    let id = a11y::id(&author);
                    self.tree.add(id, a11y::text(text, &author, form.rect()));
                    children.push(id);
                }
                other => {
                    if let Some(id) = other.id() {
                        let author = format!("settings/{id}");
                        let node_id = a11y::id(&author);
                        let rect = form.row_rect(id);
                        let mut node = a11y::text(&format!("Setting {id}"), &author, rect);
                        if let Some(reason) = reason {
                            disable(&mut node, reason);
                        }
                        self.tree.add(node_id, node);
                        children.push(node_id);
                    }
                }
            }
            if let Row::Choice { id, label, .. } = row {
                let options = children.split_off(children_before_row);
                let author = format!("settings/{id}/choices");
                let parent = a11y::id(&author);
                let mut node = Node::new(Role::RadioGroup);
                node.set_label(label.as_str());
                node.set_author_id(author);
                self.tree.add(parent, node);
                self.radio_group(parent, options);
                children.push(parent);
            }
        }
        let close = a11y::id("settings-close");
        self.tree.add(
            close,
            a11y::button("Close Settings", "settings-close", form.close_rect(), false),
        );
        self.targets.insert(close, Target::SettingsClose);
        children.push(close);
        if form.focus_on_close() {
            focus = close;
        }
        self.tree.add(
            dialog,
            a11y::dialog("Settings", author, form.rect(), true, children),
        );
        (dialog, focus)
    }

    fn picker(&mut self, pick: &crate::pick::ColourPick) -> (NodeId, NodeId) {
        use mdshared_ui::colour_picker::Part;
        let author = "colour-picker";
        let dialog = a11y::id(author);
        let (rect, layout, picker) = pick.access_model();
        let hex = a11y::id("colour-picker/hex");
        self.tree.add(
            hex,
            a11y::text_input(
                "Hex colour",
                "colour-picker/hex",
                layout.hex,
                picker.field().text(),
                false,
            ),
        );
        self.targets.insert(hex, Target::Picker(PickerControl::Hex));
        let hsv = picker.hsv();
        let mut children = Vec::new();
        for (control, name, value, max, step, unit, rect) in [
            (
                PickerControl::Hue,
                "Hue",
                hsv.h,
                360.0,
                1.0,
                "degrees",
                layout.hue,
            ),
            (
                PickerControl::Saturation,
                "Saturation",
                hsv.s * 100.0,
                100.0,
                1.0,
                "%",
                layout.square,
            ),
            (
                PickerControl::Brightness,
                "Brightness",
                hsv.v * 100.0,
                100.0,
                1.0,
                "%",
                layout.square,
            ),
        ] {
            let author = format!("colour-picker/{name}");
            let id = a11y::id(&author);
            self.tree.add(
                id,
                slider(
                    name,
                    &author,
                    rect,
                    &format!("{value:.0} {unit}"),
                    Some((value, 0.0, max, step)),
                ),
            );
            self.targets.insert(id, Target::Picker(control));
            children.push(id);
        }
        let focus = match picker.focus() {
            Part::Hue => children[0],
            Part::Square => children[if pick.access_brightness() { 2 } else { 1 }],
            Part::Hex => hex,
        };
        children.push(hex);
        for (name, colour, rect) in [
            ("Original colour", picker.opened(), layout.old),
            ("New colour", picker.rgb(), layout.new),
        ] {
            let author = format!("colour-picker/{name}");
            let id = a11y::id(&author);
            self.tree.add(
                id,
                a11y::text(
                    &format!("{name}: {}", crate::intent::hex_of(colour)),
                    &author,
                    rect,
                ),
            );
            children.push(id);
        }
        for (accept, label) in [(true, "Apply colour"), (false, "Cancel colour picker")] {
            let author = format!("colour-picker/{label}");
            let id = a11y::id(&author);
            let mut node = a11y::button(label, &author, rect, false);
            node.clear_bounds();
            node.remove_action(Action::Focus);
            self.tree.add(id, node);
            self.targets.insert(id, Target::PickerClose(accept));
            children.push(id);
        }
        self.tree.add(
            dialog,
            a11y::dialog("Colour picker", author, rect, true, children),
        );
        (dialog, focus)
    }
}

#[cfg(test)]
#[path = "access_tests.rs"]
mod tests;
