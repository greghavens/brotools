//! Edit and mix groups: how the controls of a track move their group, the
//! Groups List, and the Group dialog.
use super::*;
use board::Do;
use brotools_engine::{Attribute, Control, Group, Kind, Send, Track, plugins::Insert};
use skin::*;
use std::{borrow::Cow, collections::BTreeSet};

/// A track with its fader where the VCA masters above it put it.
pub(super) fn shown(doc: &Session, i: usize) -> Cow<'_, Track> {
    let (track, gain) = (&doc.tracks[i], doc.fader(i));
    let still = track.props.automation.still;
    if gain == track.gain && still.is_none() {
        return Cow::Borrowed(track);
    }
    let mut track = track.clone();
    track.gain = gain;
    if let Some(still) = still {
        track.pan = still.pan;
    }
    Cow::Owned(track)
}
/// The strips as they play: under their VCA masters, folders and solos.
pub(super) fn levels(doc: &Session, solo: &solo::Solo) -> Result<Vec<Track>> {
    let mut heard = doc.heard()?.into_owned().tracks;
    // Behind them come outputs, which no solo hides.
    for (i, (track, own)) in heard.iter_mut().zip(&doc.tracks).enumerate() {
        track.mute |= solo.hides(i, own);
    }
    Ok(heard)
}
/// Take over what changed on the controls of a track, and move its group.
pub(super) fn set(doc: &mut Session, i: usize, next: &Track) -> Result<()> {
    let now = shown(doc, i).into_owned();
    if next.gain != now.gain {
        doc.turn(i, Control::Volume, next.gain, false)?;
    }
    match (now.pan, next.pan) {
        (Some(a), Some(b)) if a.right.is_some() == b.right.is_some() && a.center == b.center => {
            if a.left != b.left {
                doc.turn(i, Control::Left, b.left, false)?;
            }
            if let Some(right) = b.right.filter(|_| a.right != b.right) {
                doc.turn(i, Control::Right, right, false)?;
            }
        }
        (None, None) if now.balance != next.balance => {
            doc.turn(i, Control::Left, next.balance, false)?;
        }
        (None, None) => {}
        _ => {
            let track = &mut doc.tracks[i];
            (track.pan, track.balance) = (next.pan, next.balance);
            if let Some(still) = &mut track.props.automation.still {
                still.pan = next.pan;
            }
        }
    }
    if next.mute != now.mute {
        doc.set_mute(i, next.mute)?;
    }
    if next.inserts != now.inserts {
        let mut same = now.inserts.clone();
        let count = same.len() == next.inserts.len();
        let rows = same.iter_mut().zip(&next.inserts).enumerate();
        let turned = rows.filter(|(_, (a, b))| a.bypass != b.bypass);
        let turned = turned.map(|(n, (a, b))| {
            a.bypass = b.bypass;
            (n, b.bypass)
        });
        let turned = turned.collect::<Vec<_>>();
        if count && same == next.inserts {
            for (slot, on) in turned {
                doc.set_bypass(i, slot, on)?;
            }
        } else {
            doc.tracks[i].inserts.clone_from(&next.inserts);
        }
    }
    Ok(())
}

/// Take over the settings of a plug-in, and what changed for the same one in
/// its group, by which of those on the track it is.
pub(super) fn set_insert(doc: &mut Session, track: usize, slot: usize, next: Insert) {
    let old = std::mem::replace(&mut doc.tracks[track].inserts[slot], next.clone());
    let Ok(n) = u8::try_from(slot) else { return };
    if old.bypass != next.bypass {
        for i in doc.followers(track, Attribute::Bypass(n)) {
            if doc.tracks[i].holds_insert(slot) {
                continue;
            }
            if let Some(insert) = doc.tracks[i].inserts.get_mut(slot) {
                insert.bypass = next.bypass;
            }
        }
    }
    if let (Some(from), Some(to)) = (&old.foreign, &next.foreign) {
        let moved = to.values.all().iter();
        let moved = moved.filter(|v| from.values.get(v.0) != Some(v.1));
        let gone = from.values.all().iter().map(|v| v.0);
        let gone = gone.filter(|id| to.values.get(*id).is_none());
        let changed = moved.map(|v| v.0).chain(gone).collect::<Vec<_>>();
        if changed.is_empty() || from.id != to.id {
            return;
        }
        for i in doc.followers(track, Attribute::Plugin(n)) {
            let slot = riding::What::slot_on(slot, &doc.tracks[track], &doc.tracks[i]);
            let slot = slot.filter(|&slot| i != track && !doc.tracks[i].holds_insert(slot));
            let Some(slot) = slot else { continue };
            let insert = doc.tracks[i].inserts.get_mut(slot);
            let kept = insert.and_then(|i| i.foreign.as_mut());
            let Some(kept) = kept.filter(|k| (&k.format, &k.id) == (&to.format, &to.id)) else {
                continue;
            };
            for &id in &changed {
                match to.values.get(id) {
                    Some(value) => kept.values.insert(id, value),
                    None => kept.values.remove(id),
                }
            }
        }
        return;
    }
    let known = old.params.keys().chain(next.params.keys());
    let changed = known.filter(|k| old.params.get(*k) != next.params.get(*k));
    let changed = changed.collect::<BTreeSet<_>>();
    if changed.is_empty() || old.plugin != next.plugin {
        return;
    }
    for i in doc.followers(track, Attribute::Plugin(n)) {
        let slot = riding::What::slot_on(slot, &doc.tracks[track], &doc.tracks[i]);
        let slot = slot.filter(|&slot| !doc.tracks[i].holds_insert(slot));
        let Some(slot) = slot else { continue };
        let insert = doc.tracks[i].inserts.get_mut(slot);
        let Some(insert) = insert.filter(|i| i.plugin == next.plugin) else {
            continue;
        };
        for &id in &changed {
            match next.params.get(id) {
                Some(value) => insert.params.insert(id.clone(), *value),
                // It went back to its default.
                None => insert.params.remove(id),
            };
        }
        // What tells old ones apart goes along with the controls it is for.
        if let Some(mark) = changed.iter().find_map(|id| next.mark(id)) {
            match next.params.get(mark) {
                Some(on) => insert.params.insert(mark.into(), *on),
                None => insert.params.remove(mark),
            };
        }
    }
}
/// A send with its controls where they rest while automation is off.
pub(super) fn resting(send: &Send) -> Send {
    let mut send = send.clone();
    if let Some(still) = send.still {
        (send.gain, send.pan) = (still.gain, still.pan);
    }
    send
}
/// The controls of a send in this slot that differ in the other one.
pub(super) fn turned(now: &Send, next: &Send, slot: u8) -> BTreeSet<Control> {
    let now = resting(now);
    let sides = |s: &Send| (s.pan.map(|p| p.left), s.pan.and_then(|p| p.right));
    let ((left, right), (to_left, to_right)) = (sides(&now), sides(next));
    let all = [
        (now.gain != next.gain, Control::SendLevel(slot)),
        (left != to_left, Control::SendLeft(slot)),
        (right != to_right, Control::SendRight(slot)),
    ];
    all.into_iter().filter(|c| c.0).map(|c| c.1).collect()
}
/// Puts one control of a send where another one has it. Returns false if they
/// are of another kind by now.
pub(super) fn put_back(control: Control, from: &Send, to: &mut Send) -> bool {
    let (was_gain, was_pan) = match (from.still, to.still) {
        (Some(still), Some(_)) => (still.gain, still.pan),
        (None, None) => (from.gain, from.pan),
        _ => return false,
    };
    let (gain, pan) = match &mut to.still {
        Some(still) => (&mut still.gain, &mut still.pan),
        None => (&mut to.gain, &mut to.pan),
    };
    match (control, pan, was_pan) {
        (Control::SendLevel(_), ..) => *gain = was_gain,
        (Control::SendLeft(_), Some(pan), Some(was)) => pan.left = was.left,
        (Control::SendRight(_), Some(pan), Some(was))
            if pan.right.is_some() == was.right.is_some() =>
        {
            pan.right = was.right;
        }
        _ => return false,
    }
    true
}
/// The pan of a send moves by itself. While automation is off it rests.
pub(super) fn is_panned(send: &Send) -> bool {
    send.still.is_none() && !send.pan_points.is_empty()
}
/// The same for a send.
pub(super) fn set_send(doc: &mut Session, i: usize, n: usize, next: Send) -> Result<()> {
    let slot = u8::try_from(n)?;
    let own = doc.tracks[i].routing.sends[n].clone();
    doc.tracks[i].routing.sends[n] = Send {
        gain: own.gain,
        pan: own.pan,
        still: own.still,
        ..next.clone()
    };
    let now = resting(&own);
    if next.gain != now.gain {
        doc.turn(i, Control::SendLevel(slot), next.gain, false)?;
    }
    match (now.pan, next.pan) {
        (Some(a), Some(b)) if a.right.is_some() == b.right.is_some() && a.center == b.center => {
            if a.left != b.left {
                doc.turn(i, Control::SendLeft(slot), b.left, false)?;
            }
            if let Some(right) = b.right.filter(|_| a.right != b.right) {
                doc.turn(i, Control::SendRight(slot), right, false)?;
            }
        }
        _ => {
            let send = &mut doc.tracks[i].routing.sends[n];
            send.pan = next.pan;
            if let Some(still) = &mut send.still {
                still.pan = next.pan;
            }
        }
    }
    Ok(())
}

/// Which groups the list holds.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Kept {
    #[default]
    All,
    Edit,
    Mix,
}
#[derive(Clone, Copy, PartialEq)]
enum Page {
    Tracks,
    Attributes,
    Globals,
}
/// The Group dialog.
pub(super) struct Draft {
    /// None for a new group.
    old: Option<u8>,
    group: Group,
    page: Page,
    members: BTreeSet<usize>,
    vca: Option<usize>,
    globals: BTreeSet<Attribute>,
    /// Lines picked in the two lists.
    out: BTreeSet<usize>,
    inside: BTreeSet<usize>,
    /// What Add and Replace take in when no line is picked.
    chosen: BTreeSet<usize>,
}
fn master(doc: &Session, id: u8) -> Option<usize> {
    let mut all = doc.tracks.iter();
    all.position(|t| t.props.vca.is_some_and(|v| v.group == Some(id)))
}
impl Draft {
    fn of(doc: &Session, old: Option<u8>, group: Group, chosen: BTreeSet<usize>) -> Self {
        Self {
            page: Page::Tracks,
            members: old.map_or(chosen.clone(), |id| doc.group_members(id)),
            vca: old.and_then(|id| master(doc, id)),
            globals: doc.grouping.globals.clone(),
            out: BTreeSet::new(),
            inside: BTreeSet::new(),
            old,
            group,
            chosen,
        }
    }
    fn new(doc: &Session, chosen: BTreeSet<usize>) -> Result<Self> {
        let id = doc.free_group().ok_or("all 104 groups are in use")?;
        let group = Group::new(id, &format!("Group {id}"));
        Ok(Self::of(doc, None, group, chosen))
    }
    /// The group as the dialog left it.
    fn finish(&self, doc: &Session) -> Group {
        let mut group = self.group.clone();
        group.name = group.name.trim().into();
        let old = self.old.and_then(|id| doc.group(id));
        // What a group is newly used for starts switched on.
        let on = |used: bool, was: Option<(bool, bool)>| match was {
            Some((true, on)) => used && on,
            _ => used,
        };
        group.edit_on = on(group.edit, old.as_ref().map(|g| (g.edit, g.edit_on)));
        group.mix_on = on(group.mix, old.as_ref().map(|g| (g.mix, g.mix_on)));
        if self.old == Some(0) && old.is_some_and(|g| !g.edit_on && !g.mix_on) {
            (group.edit_on, group.mix_on) = (false, false);
        }
        group
    }
    /// Returns whether to apply it.
    pub fn show(&mut self, ui: &mut egui::Ui, doc: &Session, ok: &mut bool, done: &mut bool) {
        ui.set_width(520.);
        ui.heading(match self.old {
            Some(_) => "Modify Groups",
            None => "Create Group",
        });
        let mut turn = None;
        ui.horizontal(|ui| {
            ui.label("Name:");
            let name = egui::TextEdit::singleline(&mut self.group.name).desired_width(200.);
            let name = ui.add_enabled(self.group.id != 0, name);
            if ui.memory(|m| m.focused().is_none()) && !*ok {
                name.request_focus();
            }
            ui.label("ID:");
            let shown = self.group.letter();
            egui::ComboBox::from_id_salt("group id")
                .width(120.)
                .selected_text(shown)
                .show_ui(ui, |ui| match self.old {
                    // A new group takes a free letter, others are picked by it.
                    None => {
                        for id in (1..=LAST).filter(|&id| doc.group(id).is_none()) {
                            let letter = Group::new(id, "").letter();
                            ui.selectable_value(&mut self.group.id, id, letter);
                        }
                    }
                    Some(now) => {
                        for g in all(doc) {
                            let name = format!("{} {}", g.letter(), g.name);
                            if ui.selectable_label(g.id == now, name).clicked() {
                                turn = Some(g);
                            }
                        }
                    }
                });
        });
        if let Some(group) = turn {
            *self = Self::of(doc, Some(group.id), group, self.chosen.clone());
        }
        ui.horizontal(|ui| {
            ui.label("Type:");
            let mut kind = (self.group.edit, self.group.mix);
            for (value, name) in [
                ((true, false), "Edit"),
                ((false, true), "Mix"),
                ((true, true), "Mix/Edit"),
            ] {
                skin::radio_value(ui, &mut kind, value, name);
            }
            (self.group.edit, self.group.mix) = kind;
            ui.separator();
            ui.label("VCA:");
            let name = |i: usize| doc.tracks.get(i).map_or("none", |t| t.name.as_str());
            let shown = self.vca.map_or("none", name);
            let can = self.group.mix && self.group.id != 0;
            ui.add_enabled_ui(can, |ui| {
                egui::ComboBox::from_id_salt("group vca")
                    .width(130.)
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.vca, None, "none");
                        for i in masters(doc) {
                            ui.selectable_value(&mut self.vca, Some(i), name(i));
                        }
                    });
            });
        });
        ui.horizontal(|ui| {
            for (page, name) in [
                (Page::Tracks, "Tracks"),
                (Page::Attributes, "Attributes"),
                (Page::Globals, "Globals"),
            ] {
                ui.selectable_value(&mut self.page, page, name);
            }
        });
        ui.separator();
        match self.page {
            Page::Tracks if self.group.id == 0 => {
                ui.label("Holds every track of the session.");
            }
            Page::Tracks => self.lists(ui, doc),
            Page::Attributes => {
                ui.add_enabled_ui(self.group.mix, |ui| {
                    let mut follow = self.group.attributes.is_none();
                    if ui.checkbox(&mut follow, "Follow Globals").changed() {
                        self.group.attributes = (!follow).then(|| self.globals.clone());
                    }
                    let led = self.vca.is_some() && !doc.grouping.led_follow;
                    match &mut self.group.attributes {
                        Some(own) => matrix(ui, own, led),
                        None => {
                            let mut globals = self.globals.clone();
                            ui.add_enabled_ui(false, |ui| matrix(ui, &mut globals, led));
                        }
                    }
                })
                .inner
            }
            Page::Globals => matrix(ui, &mut self.globals, false),
        }
        dialogs::buttons(ui, "OK", ok, done);
    }
    fn lists(&mut self, ui: &mut egui::Ui, doc: &Session) {
        let (mut add, mut remove) = (false, false);
        let mut moved = None;
        let list = |ui: &mut egui::Ui, title: &str, rows: Vec<usize>, on: &mut BTreeSet<usize>| {
            let mut twice = None;
            ui.vertical(|ui| {
                ui.label(title);
                egui::ScrollArea::vertical()
                    .id_salt(title)
                    .max_height(190.)
                    .min_scrolled_height(190.)
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.set_width(200.);
                        for i in rows {
                            let row = ui.selectable_label(on.contains(&i), &doc.tracks[i].name);
                            if row.clicked() && !on.remove(&i) {
                                on.insert(i);
                            }
                            if row.double_clicked() {
                                twice = Some(i);
                            }
                        }
                    });
            });
            twice
        };
        let split = |inside: bool| {
            doc.rows()
                .filter(|i| self.members.contains(i) == inside)
                .collect::<Vec<_>>()
        };
        let (free, used) = (split(false), split(true));
        ui.horizontal_top(|ui| {
            ui.allocate_ui(vec2(205., 215.), |ui| {
                moved = list(ui, "Available:", free, &mut self.out);
            });
            ui.vertical(|ui| {
                ui.add_space(80.);
                add = ui.button("Add »").clicked();
                remove = ui.button("« Remove").clicked();
            });
            ui.allocate_ui(vec2(205., 215.), |ui| {
                moved = list(ui, "Currently in Group:", used, &mut self.inside).or(moved);
            });
        });
        let on = !self.chosen.is_empty();
        ui.horizontal(|ui| {
            ui.label("Tracks selected in session:");
            if ui.add_enabled(on, egui::Button::new("Add")).clicked() {
                self.members.extend(&self.chosen);
            }
            if ui.add_enabled(on, egui::Button::new("Replace")).clicked() {
                self.members.clone_from(&self.chosen);
            }
        });
        if add {
            self.members.append(&mut self.out);
        }
        if remove {
            let gone = std::mem::take(&mut self.inside);
            self.members.retain(|i| !gone.contains(i));
        }
        if let Some(i) = moved {
            if !self.members.remove(&i) {
                self.members.insert(i);
            }
            self.out.clear();
            self.inside.clear();
        }
    }
}
const LAST: u8 = 104;
fn all(doc: &Session) -> Vec<Group> {
    let own = doc.grouping.groups.iter().filter(|g| g.id != 0).cloned();
    doc.group(0).into_iter().chain(own).collect()
}
fn masters(doc: &Session) -> impl Iterator<Item = usize> {
    let all = 0..doc.tracks.len();
    all.filter(|&i| doc.tracks[i].kind() == Kind::Vca)
}
/// What the tracks share. A VCA master looks after some of it by itself.
fn set_attribute(own: &mut BTreeSet<Attribute>, what: Attribute, on: bool, held: egui::Modifiers) {
    use Attribute::*;
    let mut set = |item| {
        if on {
            own.insert(item);
        } else {
            own.remove(&item);
        }
    };
    if start::exact(held, start::START) {
        match what {
            Plugin(n) | Bypass(n) => [Plugin(n), Bypass(n)].into_iter().for_each(set),
            SendLevel(n) | SendPan(n) | SendMute(n) => [SendLevel(n), SendPan(n), SendMute(n)]
                .into_iter()
                .for_each(set),
            _ => set(what),
        }
    } else {
        set(what);
    }
}
#[test]
fn start_click_changes_just_one_insert_or_send_row() {
    use Attribute::*;
    let mut own = BTreeSet::from([Mute, Plugin(2)]);
    set_attribute(&mut own, Bypass(1), true, start::START);
    assert_eq!(own, BTreeSet::from([Mute, Plugin(2), Plugin(1), Bypass(1)]));
    set_attribute(&mut own, SendPan(1), true, start::START);
    set_attribute(&mut own, Plugin(1), false, start::START);
    assert_eq!(
        own,
        BTreeSet::from([Mute, Plugin(2), SendLevel(1), SendPan(1), SendMute(1)])
    );
    set_attribute(&mut own, SendMute(1), false, egui::Modifiers::NONE);
    assert!(own.contains(&SendPan(1)));
    set_attribute(&mut own, SendLevel(1), false, start::START);
    assert_eq!(own, BTreeSet::from([Mute, Plugin(2)]));
}

fn matrix(ui: &mut egui::Ui, own: &mut BTreeSet<Attribute>, led: bool) {
    let mut tick = |ui: &mut egui::Ui, what: Attribute, name: &str| {
        let mut on = own.contains(&what);
        let press = ui.checkbox(&mut on, name);
        if press.changed() {
            set_attribute(own, what, on, window::click_keys(&press));
        }
    };
    use Attribute::*;
    ui.horizontal(|ui| {
        ui.add_enabled_ui(!led, |ui| {
            for (what, name) in [
                (Volume, "Main Volume"),
                (Mute, "Main Mute"),
                (Solo, "Solos"),
                (Record, "Record Enable"),
                (Input, "Input Monitoring"),
            ] {
                tick(ui, what, name);
            }
        });
    });
    ui.horizontal(|ui| {
        tick(ui, Pan, "Main Pan");
        tick(ui, AutomationMode, "Automation Mode");
    });
    egui::Grid::new("group attributes")
        .striped(true)
        .show(ui, |ui| {
            for name in [
                "",
                "Plug-in Controls",
                "Insert Bypass",
                "Send Level",
                "Send Pan",
                "Send Mute",
            ] {
                ui.label(name);
            }
            ui.end_row();
            for n in 0..10 {
                ui.label(tracks::letter(usize::from(n)));
                for (col, what) in [Plugin(n), Bypass(n), SendLevel(n), SendPan(n), SendMute(n)]
                    .into_iter()
                    .enumerate()
                {
                    ui.push_id((n, col), |ui| tick(ui, what, ""));
                }
                ui.end_row();
            }
        });
}
fn attribute(what: Attribute) -> String {
    let slot = |name: &str, n: u8| format!("{name} {}", tracks::letter(n.into()));
    match what {
        Attribute::Volume => "Main Volume".into(),
        Attribute::Mute => "Main Mute".into(),
        Attribute::Pan => "Main Pan".into(),
        Attribute::Solo => "Solos".into(),
        Attribute::Record => "Record Enable".into(),
        Attribute::Input => "Input Monitoring".into(),
        Attribute::AutomationMode => "Automation Mode".into(),
        Attribute::Plugin(n) => slot("Plug-in Controls, Insert", n),
        Attribute::Bypass(n) => slot("Bypass, Insert", n),
        Attribute::SendLevel(n) => slot("Level, Send", n),
        Attribute::SendPan(n) => slot("Pan, Send", n),
        Attribute::SendMute(n) => slot("Mute, Send", n),
    }
}

/// What the menus and lines of the Groups List do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Act {
    New,
    Modify(u8),
    Copy(u8),
    Delete(u8),
    DeleteActive,
    Suspend,
    Toggle(u8),
    Select(u8),
    Hide(u8, bool),
    Only(u8),
    /// The group that a VCA master controls.
    Assign(usize, Option<u8>),
}
/// The menu behind the name of a group.
fn menu(ui: &mut egui::Ui, doc: &Session, group: &Group) -> Option<Do> {
    let mut act = None;
    let id = group.id;
    let members = doc.group_members(id);
    ui.menu_button("Tracks", |ui| {
        egui::ScrollArea::vertical()
            .max_height(400.)
            .show(ui, |ui| {
                for &i in &members {
                    ui.label(&doc.tracks[i].name);
                }
            });
    });
    ui.menu_button("Attributes", |ui| {
        let own = group.attributes.as_ref().unwrap_or(&doc.grouping.globals);
        own.iter().for_each(|&a| {
            ui.label(attribute(a));
        });
    });
    ui.separator();
    let hidden = !members.is_empty() && members.iter().all(|&i| doc.tracks[i].props.hidden);
    let shows = if hidden {
        "Show Tracks in Group"
    } else {
        "Hide Tracks in Group"
    };
    let own = id != 0;
    for (on, name, what) in [
        (true, "Modify…", Do::Group(Act::Modify(id))),
        (own, "Duplicate…", Do::Group(Act::Copy(id))),
        (own, "Delete", Do::Group(Act::Delete(id))),
        (true, "Select Tracks in Group", Do::Group(Act::Select(id))),
        (true, shows, Do::Group(Act::Hide(id, !hidden))),
        (true, "Show Only Tracks in Group", Do::Group(Act::Only(id))),
        (true, "Show All Tracks", Do::ShowAll),
    ] {
        if ui.add_enabled(on, egui::Button::new(name)).clicked() {
            act = Some(what);
            ui.close();
        }
    }
    act
}
/// The groups of a track, on its channel strip.
pub(super) fn indicator(ui: &mut egui::Ui, place: Rect, doc: &Session, i: usize) -> Option<Do> {
    let own = doc.tracks[i].props.groups.iter();
    let own = own.filter_map(|&id| doc.group(id)).collect::<Vec<_>>();
    let name = match own.as_slice() {
        [] => "no group".into(),
        [one] => format!("{} {}", one.letter(), one.name),
        all => all.iter().map(Group::letter).collect::<Vec<_>>().join(" "),
    };
    let on = !doc.grouping.suspended && own.iter().any(|g| g.mix_on);
    let press = tracks::field(ui, place, "Group", &name, on);
    let mut act = None;
    egui::Popup::menu(&press).show(|ui| match own.as_slice() {
        [] => {
            if ui.button("New Group…").clicked() {
                act = Some(Do::Group(Act::New));
            }
        }
        [one] => act = menu(ui, doc, one),
        all => {
            for g in all {
                ui.menu_button(format!("{} {}", g.letter(), g.name), |ui| {
                    act = menu(ui, doc, g).or(act);
                });
            }
        }
    });
    act
}
/// The group that a VCA master controls.
pub(super) fn assignment(ui: &mut egui::Ui, place: Rect, doc: &Session, i: usize) -> Option<Do> {
    let now = doc.tracks[i].props.vca.and_then(|v| v.group);
    let name = now.and_then(|id| doc.group(id));
    let name = name.map_or("no group".into(), |g| format!("{} {}", g.letter(), g.name));
    let press = tracks::field(ui, place, "VCA Assignment", &name, now.is_some());
    let mut act = None;
    egui::Popup::menu(&press).show(|ui| {
        let mut row = |ui: &mut egui::Ui, id: Option<u8>, name: &str| {
            if ui.selectable_label(now == id, name).clicked() && now != id {
                act = Some(Do::Group(Act::Assign(i, id)));
            }
        };
        row(ui, None, "no group");
        for g in all(doc).iter().filter(|g| g.mix && g.id != 0) {
            row(ui, Some(g.id), &format!("{} {}", g.letter(), g.name));
        }
    });
    act
}

impl Studio {
    pub(super) fn group_act(&mut self, act: Act) -> Result<()> {
        let chosen = self.chosen();
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let ask = |draft| Some(board::Dialog::Group(Box::new(draft)));
        match act {
            Act::New => self.board.dialog = ask(Draft::new(doc, chosen)?),
            Act::Modify(id) => {
                let group = doc.group(id).ok_or("unknown group")?;
                self.board.dialog = ask(Draft::of(doc, Some(id), group, chosen));
            }
            Act::Copy(id) => {
                let group = doc.group(id).ok_or("unknown group")?;
                let mut draft = Draft::new(doc, doc.group_members(id))?;
                draft.group = Group {
                    id: draft.group.id,
                    name: format!("{} copy", group.name),
                    ..group
                };
                draft.chosen = chosen;
                self.board.dialog = ask(draft);
            }
            Act::Delete(id) => {
                let ids = BTreeSet::from([id]);
                self.either("Deleted the group", move |d, keep| {
                    d.delete_groups(&ids, keep)
                })?;
            }
            Act::DeleteActive => {
                let on = doc.grouping.groups.iter().filter(|g| g.id != 0);
                let ids = on.filter(|g| g.edit_on || g.mix_on).map(|g| g.id);
                let ids = ids.collect::<BTreeSet<_>>();
                if ids.is_empty() {
                    return Err("no group is switched on".into());
                }
                self.either("Deleted the active groups", move |d, keep| {
                    d.delete_groups(&ids, keep)
                })?;
            }
            Act::Suspend => {
                let on = !doc.grouping.suspended;
                let done = if on {
                    "Suspended all groups"
                } else {
                    "Groups are back"
                };
                self.arrange(done, |d| {
                    d.grouping.suspended = on;
                    Ok(())
                })?;
            }
            Act::Toggle(id) => {
                let group = doc.group(id).ok_or("unknown group")?;
                let on = !self.is_on(&group);
                let done = if on {
                    "Group switched on"
                } else {
                    "Group switched off"
                };
                self.arrange(done, |d| d.switch_group(id, Some(on), Some(on)))?;
            }
            Act::Select(id) => {
                let all = doc.group_members(id);
                self.picked();
                self.choose(all);
            }
            Act::Hide(id, on) => {
                let all = doc.group_members(id);
                self.hide(|d| d.set_hidden(&all, on))?;
            }
            Act::Only(id) => {
                let all = doc.group_members(id);
                self.hide(|d| d.show_only(&all))?;
            }
            Act::Assign(vca, group) => {
                self.either("Assigned the VCA master", move |d, keep| {
                    d.assign_vca(vca, group, keep)
                })?;
            }
        }
        Ok(())
    }
    pub(super) fn put_draft(&mut self, draft: &Draft) -> Result<()> {
        let doc = self.doc.as_ref().ok_or("open a session")?;
        let group = draft.finish(doc);
        let (members, globals) = (draft.members.clone(), draft.globals.clone());
        let vca = draft.vca.filter(|_| group.mix);
        let done = match draft.old {
            Some(_) => "Changed the group",
            None => "Created the group",
        };
        self.either(done, move |d, keep| {
            d.grouping.globals.clone_from(&globals);
            d.put_group(group.clone(), &members, vca, keep)
        })
    }
    /// Lit in the window that shows. One switch serves both uses of a group.
    fn is_on(&self, group: &Group) -> bool {
        match self.view {
            mix::View::Edit if group.edit => group.edit_on,
            mix::View::Mix if group.mix => group.mix_on,
            _ => group.edit_on || group.mix_on,
        }
    }
    pub(super) fn group_list(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.doc else { return };
        let mut act = None;
        let head = tracks::list_head(ui, "GROUPS");
        let place = Rect::from_min_max(pos2(head.right() - 18., head.top()), head.max);
        let press = ui.interact(place, ui.id().with("groups menu"), egui::Sense::click());
        press.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Groups List menu")
        });
        icons::mark(ui, place, "menu-round", LABEL);
        let place = Rect::from_center_size(place.center() - vec2(28., 0.), vec2(32., 12.));
        let focus = tracks::field(
            ui,
            place,
            "Groups List Keyboard Focus",
            "a–z",
            self.board.focus == focus::Focus::Groups,
        );
        if focus.clicked() {
            self.board.press_focus(focus::Focus::Groups);
        }
        egui::Popup::menu(&press).show(|ui| {
            if ui.button("New Group…").clicked() {
                act = Some(Do::Group(Act::New));
            }
            ui.menu_button("Display", |ui| {
                for (kept, name) in [
                    (Kept::Edit, "Edit Groups"),
                    (Kept::Mix, "Mix Groups"),
                    (Kept::All, "All Groups"),
                ] {
                    skin::radio_value(ui, &mut self.board.kept, kept, name);
                }
            });
            let mut off = doc.grouping.suspended;
            if ui.checkbox(&mut off, "Suspend All Groups").changed() {
                act = Some(Do::Group(Act::Suspend));
            }
            let first = doc.grouping.groups.iter().map(|g| g.id).max().unwrap_or(0);
            if ui.button("Modify Groups…").clicked() {
                act = Some(Do::Group(Act::Modify(first)));
            }
            if ui.button("Delete Active Groups").clicked() {
                act = Some(Do::Group(Act::DeleteActive));
            }
        });
        let chosen = self.chosen();
        let rows = all(doc).into_iter().filter(|g| match self.board.kept {
            Kept::All => true,
            Kept::Edit => g.edit,
            Kept::Mix => g.mix,
        });
        egui::ScrollArea::vertical()
            .id_salt("groups")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                for g in rows {
                    let on = self.is_on(&g) && !doc.grouping.suspended;
                    let (r, press) = tracks::row(ui, ("group", g.id), on);
                    let members = doc.group_members(g.id);
                    let dot = pos2(r.left() + 8., r.center().y);
                    let (some, all) = (!chosen.is_disjoint(&members), members.is_subset(&chosen));
                    if some && members == chosen {
                        ui.painter().circle_filled(dot, 4., LABEL);
                    } else if some {
                        ui.painter()
                            .circle_stroke(dot, 4., Stroke::new(1_f32, LABEL));
                        if all {
                            ui.painter().circle_filled(dot, 1.5, LABEL);
                        }
                    }
                    let place = Rect::from_min_max(r.min + vec2(18., 0.), r.max);
                    let name = format!("{}  {}", g.letter(), g.name);
                    tracks::fitted(ui, place, 11., C::WHITE, &name);
                    press.widget_info(|| {
                        egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, &name)
                    });
                    if press.clicked() {
                        let only = start::is_held(window::click_keys(&press));
                        let act_ = if only { Act::Only } else { Act::Toggle };
                        act = Some(Do::Group(act_(g.id)));
                    }
                    egui::Popup::context_menu(&press).show(|ui| {
                        act = menu(ui, doc, &g).or(act);
                    });
                }
            });
        if let Some(act) = act {
            self.track_do(act);
        }
    }
}
