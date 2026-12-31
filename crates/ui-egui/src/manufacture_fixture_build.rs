//! Building a fixture during the setup out of the library's pieces (George, 2026-12-22): Add a
//! piece at the top of the Fixture section, on the joint point clicked in the view or the next
//! free one; pieces moved from joint point to joint point; and the whole stack saved as one
//! fixture that is picked like any other.
//!
//! Every fixture has joint points, the places something stands on it. They are drawn while the
//! setup form is open and never numbered on screen. The engine places the pieces and says where
//! the joint points are; nothing here measures the model.

use egui::{Pos2, Stroke};
use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_joint_point::nearest_the_middle;
use solidcraft_engine::cmd::manufacture_new_plate::only_in_design;
use solidcraft_engine::cmd::manufacture_pick::ShownJoint;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::{FixtureDef, FixtureKind, FixtureUse, Frame};
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_fixture_hover::{What, saved_pictures};
use crate::manufacture_fixture_rows::{self as fixture_rows, Asked, Fixture};
use crate::manufacture_page as page;
use crate::manufacture_setup_art as art;
use crate::manufacture_window::Form;
use crate::manufacture_workholding::{UseFields, WorkholdingFields, fields_of, fresh_use, read_library, seated, taken_ids};
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;
use crate::viewport::Proj;

/// How near a joint point (screen points) a press is on it.
const GRAB_RADIUS: f32 = 11.0;

impl Build {
    /// One thing at a time takes the clicks in the view: a fixture's points or the setup's
    /// placement, whichever was asked for last. Puts the other down.
    pub(crate) fn one_waits(&mut self, pick: &mut Option<crate::manufacture_setup::PickFor>) {
        let waits = |b: &Self| b.joining.is_some() || b.joint.is_some() || b.piece.is_some() || b.moving.is_some();
        if waits(self) && pick.is_some() {
            if self.waited {
                (self.joining, self.joint, self.piece, self.moving) = (None, None, None, None);
            } else {
                *pick = None;
            }
        }
        self.waited = waits(self);
    }
}

/// A joint point: the use it is on, and its place in that fixture's list (from 1; never shown).
pub(crate) type At = (String, u32);

/// A fixture built from others, as the library lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub id: String,
    pub name: String,
    /// Its file's hash, for saving over it.
    pub hash: String,
    /// What its picture is kept under ([`saved_pictures`]).
    pub picture: u64,
}

/// The Fixture section's building part.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Build {
    /// The kind of piece whose list is open: an index into [`KINDS`] and 1 more; 0 for none.
    pub kind: usize,
    /// What the open list is searched for.
    pub find: String,
    /// The joint point clicked in the view, where the next piece goes.
    pub target: Option<At>,
    /// A new joint point being made.
    pub joint: Option<crate::manufacture_joint_make::Making>,
    /// A piece being joined by a point of its own.
    pub piece: Option<crate::manufacture_piece_joint::Placing>,
    /// A vise being joined to the part or stock.
    pub joining: Option<crate::manufacture_stock_joint::Joining>,
    /// A vise being slid along the part in the view.
    pub sliding: Option<crate::manufacture_vise_slide::Sliding>,
    /// The pointer is on the handle that slides a vise.
    pub on_handle: bool,
    /// The vises that can be slid, worked out once per preview.
    pub slides: Option<crate::manufacture_vise_slide::Slides>,
    /// Where the bottom piece stands on the machine's table.
    pub on_machine: crate::manufacture_on_machine::OnMachine,
    /// The jaw of a vise whose list is open.
    pub jaw: Option<crate::manufacture_jaw_pick::Open>,
    /// The piece the next joint point clicked is for (a use id).
    pub moving: Option<String>,
    /// Whether the form last saw a click waited for here ([`Build::one_waits`]).
    pub waited: bool,
    /// The library's saved fixtures.
    pub saved: Vec<Saved>,
    /// What a saved fixture came in with that differs from how it was saved, or why it did not.
    pub notes: Vec<String>,
    /// Why the setup as the form stands is not drawn, when it is not.
    pub not_drawn: Option<String>,
    /// A body the setup is drawn round whose size is only read off its picture.
    pub off_picture: Option<String>,
    /// The name to save the pieces as one fixture under.
    pub name: String,
    /// The ProShop number the save asks for, and what came back.
    pub number: crate::manufacture_fixture_number::Number,
    /// Save was pressed: done once the setup the form makes is worked out.
    pub save: bool,
    /// The New plate form, once opened.
    pub plate: Option<NewPlate>,
    pub said: Option<Result<String, String>>,
}

/// What saved fixtures are known by in a setup (`fx`, `fx-2`): short, so their pieces' names fit.
const GROUP: &str = "fx";

/// What Add a piece offers, by its label.
const KINDS: [&str; 5] =
    ["ui.cam.fix_kind_vise", "ui.cam.fix_kind_riser", "ui.cam.fix_kind_other", "ui.cam.fix_kind_new_plate", "ui.cam.fix_kind_saved"];
/// What [`KINDS`] are called on their pictures, all on one line; the whole name is on hover.
const SHORT: [&str; KINDS.len()] =
    ["ui.cam.fix_kind_vise", "ui.cam.fix_short_riser", "ui.cam.fix_short_clamp", "ui.cam.fix_kind_new_plate", "ui.cam.fix_short_saved"];
/// The one of [`KINDS`] that makes a plate, and the one that lists saved fixtures.
const NEW_PLATE: usize = 3;
const SAVED: usize = 4;

/// The New plate form.
#[derive(Clone, Debug, PartialEq)]
pub struct NewPlate {
    pub name: String,
    pub length: String,
    pub width: String,
    pub thickness: String,
    /// How many pull studs along the length and the width, less 2 (its row's choice).
    pub along: usize,
    pub across: usize,
}

impl NewPlate {
    pub(crate) fn new(doc: &Document) -> Self {
        let shown = |mm| length_input::shown(doc, mm);
        // 8 x 8 x 1.5 in: the least round size round four studs.
        Self { name: String::new(), length: shown(203.2), width: shown(203.2), thickness: shown(38.1), along: 0, across: 0 }
    }

    /// The length, width and thickness typed, mm.
    fn sizes(&self, doc: &Document) -> Result<[f64; 3], String> {
        let mm = |text: &str, label: &str| {
            length_input::no_definition(text, label)?;
            length_input::eval(doc, text, Kind::Length).map_err(|e| format!("{label}: {e}"))
        };
        Ok([
            mm(&self.length, tr!("ui.cam.fix_plate_length"))?,
            mm(&self.width, tr!("ui.cam.fix_plate_width"))?,
            mm(&self.thickness, tr!("ui.cam.fix_plate_thickness"))?,
        ])
    }

    /// The name a plate left without one gets: its sizes, numbered when the library has that one.
    pub(crate) fn auto_name(&self, doc: &Document, library: &[FixtureDef]) -> Option<String> {
        let [length, width, thickness] = self.sizes(doc).ok()?.map(|mm| length_input::shown(doc, mm));
        let name = tr!("ui.cam.fix_plate_auto", length = length.as_str(), width = width.as_str(), thickness = thickness.as_str()).to_string();
        let free = |n: &String| !library.iter().any(|d| d.name.trim().eq_ignore_ascii_case(n));
        std::iter::once(name.clone()).chain((2..=library.len() + 2).map(|k| format!("{name} ({k})"))).find(free)
    }

    /// The parameters of `cam.fixtures.new_plate`.
    fn params(&self, doc: &Document, folder: &str, library: &[FixtureDef]) -> Result<Value, String> {
        let [length, width, thickness] = self.sizes(doc)?;
        let typed = self.name.trim();
        let name = if typed.is_empty() { self.auto_name(doc, library).unwrap_or_default() } else { typed.to_string() };
        Ok(json!({
            "folder": folder,
            "name": name,
            "length": length,
            "width": width,
            "thickness": thickness,
            "studs_along": self.along + 2,
            "studs_across": self.across + 2,
            // The library gets it when it is saved there (George, 2026-12-24).
            "in_design": true,
        }))
    }
}

/// Whether `def` is listed under kind `k` of [`KINDS`].
pub(crate) fn listed(def: &FixtureDef, k: usize) -> bool {
    match def.kind {
        FixtureKind::Vise | FixtureKind::Dovetail => k == 0,
        FixtureKind::Plate => k == 1,
        FixtureKind::Custom => k == 2,
    }
}

impl Build {
    /// Lists the library's saved fixtures.
    pub(crate) fn read(&mut self, app: &mut SolveApp, folder: &str, library: &[FixtureDef]) {
        self.saved.clear();
        if folder.trim().is_empty() {
            return;
        }
        let Ok(answer) = app.session.execute("cam.fixtures.built", &json!({ "folder": folder })) else { return };
        let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        let hashes = answer["hashes"].as_array().into_iter().flatten().map(|h| h.as_str().unwrap_or_default().to_string());
        let picture = saved_pictures(library.iter(), &answer);
        self.saved = answer["fixtures"]
            .as_array()
            .into_iter()
            .flatten()
            .zip(hashes)
            .map(|(b, hash)| Saved { id: text(b, "id"), name: text(b, "name"), hash, picture })
            .collect();
    }
}

fn find<'a>(f: &'a WorkholdingFields, id: &str) -> Option<&'a UseFields> {
    f.uses.iter().find(|u| u.use_id() == id)
}

fn find_mut<'a>(f: &'a mut WorkholdingFields, id: &str) -> Option<&'a mut UseFields> {
    f.uses.iter_mut().find(|u| u.use_id() == id)
}

/// `id`, what it stands on, what that stands on, down to the piece on the table.
pub(crate) fn under(f: &WorkholdingFields, id: &str) -> Vec<String> {
    let mut out = vec![id.to_string()];
    while let Some(on) = out.last().and_then(|at| find(f, at)).and_then(|u| u.on.clone()) {
        if out.contains(&on) {
            break;
        }
        out.push(on);
    }
    out
}

/// The bottom piece `id` stands on, or itself.
fn bottom(f: &WorkholdingFields, id: &str) -> String {
    under(f, id).pop().unwrap_or_else(|| id.to_string())
}

/// What a piece put on the table with no joint point starts beside: the bottom piece under the
/// stock's vise, else the last bottom piece. `None` when it would be the first: a fixture with a
/// seat (`seated`) then holds the stock, and one without goes under it.
pub(crate) fn beside(f: &WorkholdingFields, seated: bool) -> Option<String> {
    let holder = f.uses.iter().find(|u| u.holds()).map(|u| bottom(f, u.use_id()));
    if seated || holder.is_some() {
        return holder;
    }
    f.uses.iter().rev().find(|u| u.on.is_none() && !u.on_part()).map(|u| u.use_id().to_string())
}

/// The uses whose place, or that of what they stand on, is still being worked out.
pub(crate) fn waiting(f: &WorkholdingFields) -> Vec<&str> {
    if f.uses.iter().all(|u| u.place_beside.is_none()) {
        return Vec::new();
    }
    let waits = |id: &String| find(f, id).is_some_and(|u| u.place_beside.is_some());
    f.uses.iter().map(UseFields::use_id).filter(|id| under(f, id).iter().any(waits)).collect()
}

/// The plate or riser drawn under the stock only as a guess (`cam_fixture::place`, step 3b): no
/// place typed, on nothing, and nothing on it holds the stock. Its name, for the line that says so.
pub(crate) fn guessed(f: &WorkholdingFields) -> Option<&str> {
    // Only what stands on it can give it a real place: the vise holding the stock, or one with a
    // place of its own on the table.
    let gives = |o: &UseFields| o.holds() || o.table || o.place_beside.is_some();
    let held = |id: &str| f.uses.iter().any(|o| gives(o) && under(f, o.use_id()).iter().any(|u| u == id));
    let guess = f.uses.iter().find(|u| u.on.is_none() && !u.on_part() && !u.table && !u.idle && !seated(&u.def) && !held(u.use_id()))?;
    Some(f.called(guess))
}

/// What use `id` can stand on, id and name: any other with joint points that does not stand on it.
pub(crate) fn parents(f: &WorkholdingFields, id: &str) -> Vec<(String, String)> {
    let me = id.to_string();
    let others = f.uses.iter().filter(|o| !o.def.stations.is_empty() && !under(f, o.use_id()).contains(&me));
    others.map(|o| (o.use_id().to_string(), f.called(o).to_string())).collect()
}

/// `parent` was changed for the library's copy: what stands on a joint point the copy does not have
/// stays where it was, at the place that joint point had (`were`, the ones before).
pub(crate) fn keep_on(f: &mut WorkholdingFields, parent: &str, were: &[Frame]) {
    let Some(now) = find(f, parent).map(|p| p.def.stations.len()) else { return };
    for u in f.uses.iter_mut().filter(|u| u.on.as_deref() == Some(parent) && u.on_at.is_none()) {
        let joint = (u.station as usize).checked_sub(1);
        if let Some(was) = joint.filter(|k| *k >= now).and_then(|k| were.get(k)) {
            u.on_at = Some(*was);
        }
    }
}

/// The joint point of `parent` nothing but `id` stands on that is nearest its middle (George,
/// 2026-12-29: "Risers in setups should default to the center fixture joint").
pub(crate) fn free_joint_on(f: &WorkholdingFields, parent: &str, id: &str) -> Option<u32> {
    let joints = &find(f, parent)?.def.stations;
    let taken = |n: &u32| f.uses.iter().any(|u| u.use_id() != id && u.on_at.is_none() && u.on.as_deref() == Some(parent) && u.station == *n);
    // Joint points are counted from 1.
    let number = |i: usize| u32::try_from(i).ok()?.checked_add(1);
    nearest_the_middle(joints, |i| number(i).is_some_and(|n| !taken(&n))).and_then(number)
}

/// Where a vise or clamp added with no joint point clicked goes: the free one nearest the middle of a
/// plate or riser.
fn next_joint(f: &WorkholdingFields) -> Option<At> {
    let plates = f.uses.iter().filter(|u| !seated(&u.def));
    plates.map(|u| u.use_id().to_string()).find_map(|id| free_joint_on(f, &id, "").map(|n| (id, n)))
}

/// Stands use `id` on joint point `joint` of `parent`. The one holding the stock goes on holding
/// it, and what it now stands on follows it; any other holds nothing there.
pub(crate) fn stand_on(f: &mut WorkholdingFields, id: &str, parent: &str, joint: u32) {
    if under(f, parent).iter().any(|u| u == id) {
        return;
    }
    let holds = find(f, id).is_some_and(UseFields::holds);
    if let Some(u) = find_mut(f, id) {
        (u.on, u.station, u.on_at, u.joint) = (Some(parent.to_string()), joint, None, None);
        (u.table, u.place_beside, u.at) = (false, None, None);
        u.idle = seated(&u.def) && !holds;
    }
    settle_bottoms(f);
}

/// Takes use `id` off what it stands on, onto the table beside the rest.
pub(crate) fn stand_on_table(f: &mut WorkholdingFields, id: &str) {
    let holds = find(f, id).is_some_and(UseFields::holds);
    if let Some(u) = find_mut(f, id) {
        (u.on, u.on_at, u.idle, u.joint) = (None, None, false, None);
    }
    if !holds {
        let next_to = beside(f, true).filter(|b| b != id);
        if let Some(u) = find_mut(f, id) {
            u.table = true;
            u.place_beside = next_to;
        }
    }
    settle_bottoms(f);
}

/// Puts the stock in use `id`, when no other fixture holds it.
pub(crate) fn take_stock(f: &mut WorkholdingFields, id: &str) {
    if let Some(u) = find_mut(f, id) {
        (u.idle, u.table, u.place_beside) = (false, false, None);
        // It can't hang on the stock it holds.
        u.joint.take_if(|j| j.to.is_some());
    }
    settle_bottoms(f);
}

/// The bottom piece under the stock's vise goes where the stock is, so it has no place of its own
/// on the table; every other bottom piece has one.
pub(crate) fn settle_bottoms(f: &mut WorkholdingFields) {
    // Several when vises are joined to one part, each on a riser of its own say.
    let under: Vec<String> = f.uses.iter().filter(|u| u.holds()).map(|u| bottom(f, u.use_id())).collect();
    let Some((holder, _)) = crate::manufacture_workholding::holder_of(f) else { return };
    let under_stock = bottom(f, &holder);
    for u in &mut f.uses {
        if u.on.is_some() {
            continue;
        }
        if under.iter().any(|b| b == u.use_id()) {
            (u.table, u.place_beside, u.at) = (false, None, None);
            u.joint = None;
        } else if !u.table && !u.on_part() {
            u.table = true;
            u.place_beside = u.table_x.trim().is_empty().then(|| under_stock.clone());
        }
    }
}

/// With nothing holding the stock, what holds nothing still needs a place to stand: zero, till
/// typed or dragged. So does any piece on the table whose place never got worked out.
pub(crate) fn give_places(f: &mut WorkholdingFields) {
    if !f.uses.iter().any(UseFields::holds) {
        let idle: Vec<String> = f.uses.iter().filter(|u| u.idle).map(|u| bottom(f, u.use_id())).collect();
        for u in f.uses.iter_mut().filter(|u| !u.on_part() && idle.iter().any(|i| i == u.use_id())) {
            u.table = true;
        }
    }
    for u in f.uses.iter_mut().filter(|u| u.table && u.place_beside.is_none()) {
        for v in [&mut u.table_x, &mut u.table_y, &mut u.table_z] {
            if v.is_empty() {
                *v = "0".into();
            }
        }
    }
}

/// Takes piece `i` out. What stood on it stands on the table; when it held the stock, the next
/// one with a seat does.
pub(crate) fn remove(f: &mut WorkholdingFields, i: usize) {
    if i >= f.uses.len() {
        return;
    }
    let held = crate::manufacture_workholding::holder_of(f).map(|(id, _)| id);
    let gone = f.uses.remove(i);
    let id = gone.use_id().to_string();
    f.retired.push(id.clone());
    if gone.holds()
        && !f.uses.iter().any(UseFields::holds)
        && let Some(next) = f.uses.iter().find(|u| seated(&u.def)).map(|u| u.use_id().to_string())
    {
        take_stock(f, &next);
    } else if held.as_deref() == Some(id.as_str())
        && let Some((next, _)) = crate::manufacture_workholding::holder_of(f)
        && let Some(u) = find_mut(f, &next)
    {
        // One joined to the same part ran in its offset: the setup keeps it.
        u.offset.clone_from(&gone.offset);
    }
    let orphans: Vec<String> = f.uses.iter().filter(|u| u.on.as_deref() == Some(id.as_str())).map(|u| u.use_id().to_string()).collect();
    for o in orphans {
        stand_on_table(f, &o);
    }
    let next_to = beside(f, false);
    for u in &mut f.uses {
        if u.place_beside.as_deref() == Some(id.as_str()) {
            u.place_beside = next_to.clone().filter(|b| b != u.use_id());
        }
    }
    settle_bottoms(f);
    f.build.target.take_if(|(on, _)| *on == id);
    f.build.moving.take_if(|m| *m == id);
    (f.build.joint, f.build.joining, f.build.piece) = (None, None, None);
    f.saved = None;
}

/// Adds library fixture `def`: on the joint point clicked, else a vise or clamp on the next free
/// one, else on the table.
pub(crate) fn add(doc: &Document, f: &mut WorkholdingFields, def: &FixtureDef) {
    let onto =
        f.build.target.take().filter(|(on, _)| find(f, on).is_some()).or_else(|| if def.kind == FixtureKind::Plate { None } else { next_joint(f) });
    let first = !f.uses.iter().any(UseFields::holds);
    let mut new = fresh_use(doc, def, f);
    // A saved setup's own place names a fixture of another setup.
    (new.on, new.on_at) = (None, None);
    let id = new.use_id().to_string();
    if first && seated(def) {
        (new.table, new.place_beside) = (false, None);
    }
    f.uses.push(new);
    match onto {
        Some((parent, joint)) => stand_on(f, &id, &parent, joint),
        None => settle_bottoms(f),
    }
}

/// Adds the pieces of a saved fixture. With no stock held yet, its first vise holds it; else it
/// stands on the joint point clicked, or on the table beside the rest.
pub(crate) fn add_pieces(doc: &Document, f: &mut WorkholdingFields, uses: Vec<FixtureUse>) {
    let onto = f.build.target.take().filter(|(on, _)| find(f, on).is_some());
    let next_to = beside(f, false);
    let first = !f.uses.iter().any(UseFields::holds);
    let pieces: Vec<UseFields> = uses.into_iter().map(|u| fields_of(doc, u)).collect();
    let Some(root) = pieces.first().map(|u| u.use_id().to_string()) else { return };
    let holds = pieces.iter().find(|u| first && seated(&u.def)).map(|u| u.use_id().to_string());
    let ids: Vec<String> = pieces.iter().map(|u| u.use_id().to_string()).collect();
    f.uses.extend(pieces);
    if let Some(u) = find_mut(f, &root)
        && onto.is_none()
    {
        // The bottom one with a seat of its own holds nothing until it is told to.
        u.idle = false;
        u.table = next_to.is_some() || !first;
        u.place_beside = next_to;
    }
    if let Some((parent, joint)) = onto {
        stand_on(f, &root, &parent, joint);
    }
    match holds {
        Some(id) => take_stock(f, &id),
        None => settle_bottoms(f),
    }
    crate::manufacture_workholding::give_offsets(f, &ids);
}

/// Brings saved fixture `k` of the list into the setup.
fn pick_saved(app: &mut SolveApp, f: &mut WorkholdingFields, k: usize) {
    let Some(saved) = f.build.saved.get(k) else { return };
    let group = FixtureUse::next_id(GROUP, &groups(f).iter().map(String::as_str).collect::<Vec<_>>());
    let p = json!({ "folder": f.folder, "id": saved.id, "group": group });
    f.build.notes.clear();
    match app.session.execute("cam.fixtures.built.expand", &p) {
        Ok(answer) => {
            f.build.notes = answer["notes"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(str::to_string)).collect();
            let uses = serde_json::from_value(answer["uses"].clone()).unwrap_or_default();
            add_pieces(&app.session.doc, f, uses);
        }
        Err(e) => f.build.notes.push(e.to_string()),
    }
}

/// The pieces as they stand: each by its place in the list and how deep it stands, followed by
/// all that stands on it before the next one on the table.
pub(crate) fn tree(f: &WorkholdingFields) -> Vec<(usize, usize)> {
    let on = |i: usize| f.uses.get(i).and_then(|u| u.on.as_deref()).and_then(|id| f.uses.iter().position(|o| o.use_id() == id));
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(f.uses.len());
    // Read from the end, so the next one drawn is the last pushed.
    let mut next: Vec<(usize, usize)> = (0..f.uses.len()).rev().filter(|i| on(*i).is_none()).map(|i| (i, 0)).collect();
    while let Some((i, deep)) = next.pop() {
        out.push((i, deep));
        next.extend((0..f.uses.len()).rev().filter(|k| on(*k) == Some(i)).map(|k| (k, deep + 1)));
    }
    // Pieces a damaged file stands on each other are still listed.
    let lost: Vec<_> = (0..f.uses.len()).filter(|i| !out.iter().any(|(k, _)| k == i)).map(|i| (i, 0)).collect();
    out.extend(lost);
    out
}

/// The names saved fixtures in this form are or were known by.
fn groups(f: &WorkholdingFields) -> Vec<String> {
    let here = f.uses.iter().filter_map(|u| u.group.as_ref().map(|g| g.id.clone()));
    let gone = taken_ids(f).into_iter().filter_map(|id| id.split_once('/').map(|(g, _)| g.to_string()));
    here.chain(gone).collect()
}

/// Whether `def` is one the person looks for by `typed`: in its nickname or its part number.
pub(crate) fn found_by(def: &FixtureDef, typed: &str) -> bool {
    let typed = typed.trim().to_lowercase();
    typed.is_empty() || [def.called(), &def.name].iter().any(|n| n.to_lowercase().contains(&typed))
}

/// Add a piece: a kind, then the piece from the shop's list.
pub(crate) fn show_add(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut WorkholdingFields) {
    if f.folder.is_empty() {
        return;
    }
    let draws: [fn(&egui::Painter, egui::Rect); KINDS.len()] = [art::vise, art::riser, art::clamp, art::new_plate, art::saved];
    let labels = SHORT.map(solidcraft_ui_text::tr_by_id);
    // Joint points to click: said on the pictures' hover.
    let joints = f.uses.iter().any(|u| !u.def.stations.is_empty());
    let about = if joints {
        format!("{}\n{}", tr!("ui.cam.fix_piece_add_tip"), tr!("ui.cam.fix_joint_tip"))
    } else {
        tr!("ui.cam.fix_piece_add_tip").to_string()
    };
    let about = KINDS.map(|kind| format!("{}\n{about}", solidcraft_ui_text::tr_by_id(kind)));
    let tiles: Vec<page::Tile<'_>> = draws
        .into_iter()
        .zip(&labels)
        .zip(&about)
        .enumerate()
        .map(|(k, ((draw, label), about))| page::Tile {
            art: page::Art::Drawn(draw),
            label,
            about,
            on: f.build.kind == k + 1,
            target: format!("cam:fix-add:{k}"),
        })
        .collect();
    if let Some(k) = page::tile_line(ui, "cam_fix_kinds", &tiles) {
        f.build.find.clear();
        f.build.kind = if f.build.kind == k + 1 { 0 } else { k + 1 };
    }
    let onto = f.build.target.as_ref().and_then(|(on, _)| find(f, on)).map(|u| f.called(u).to_string());
    if let Some(name) = onto {
        ui_kit::text(ui, &tr!("ui.cam.fix_goes_on", name = name.as_str()), ui_kit::Text::Note("cam_fix_goes_on"));
    }
    crate::manufacture_joint_make::show_rows(app, ui, f);
    // Not over a list being picked from: the vise that ends the guess is the next press there.
    if f.build.kind == 0
        && let Some(name) = guessed(f)
    {
        ui_kit::status_line(ui, &tr!("ui.cam.fix_place_guessed", name = name), ui_kit::StatusTone::Warning);
    }
    if let Some(why) = &f.build.not_drawn {
        ui_kit::text(ui, &tr!("ui.cam.fix_not_drawn", why = why.as_str()), ui_kit::Text::Error("cam_fix_not_drawn"));
    }
    if let Some(name) = &f.build.off_picture {
        ui_kit::text(ui, &tr!("ui.cam.casting_off_picture", name = name.as_str()), ui_kit::Text::Error("cam_fix_off_picture"));
    }
    let Some(kind) = f.build.kind.checked_sub(1) else {
        show_notes(ui, f);
        return;
    };
    if kind == NEW_PLATE {
        show_new_plate(app, ui, f);
        show_notes(ui, f);
        return;
    }
    let picked = pick_list(app, ui, f, kind);
    if let Some(k) = picked {
        // The list folds once a piece is in: what was built shows, and the next one is a press away.
        f.build.kind = 0;
        f.build.notes.clear();
        if kind == SAVED {
            pick_saved(app, f, k);
        } else if let Some(def) = f.library.get(k).cloned() {
            add(&app.session.doc, f, &def);
        }
    }
    show_notes(ui, f);
}

/// The library's fixtures of kind `kind`, or the saved ones, by their pictures; the one pressed, by
/// its place in its list.
fn pick_list(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut WorkholdingFields, kind: usize) -> Option<usize> {
    let none = |ui: &mut egui::Ui, words: &str| ui_kit::text(ui, words, ui_kit::Text::Note("cam_fix_kind_none"));
    if kind == SAVED && f.build.saved.is_empty() {
        none(ui, tr!("ui.cam.fix_saved_none"));
        return None;
    }
    if kind != SAVED && !f.library.iter().any(|d| listed(d, kind)) {
        none(ui, tr!("ui.cam.fix_kind_none"));
        return None;
    }
    fixture_rows::find_row(ui, "cam_fix_find", &mut f.build.find, &mut app.preferences.cam_fixture_pictures);
    let mut places = Vec::new();
    let mut list = Vec::new();
    if kind == SAVED {
        let typed = f.build.find.trim().to_lowercase();
        for (k, s) in f.build.saved.iter().enumerate().filter(|(_, s)| s.name.to_lowercase().contains(&typed)) {
            places.push(k);
            list.push(Fixture {
                what: What::Saved { id: &s.id, picture: s.picture },
                stand_in: art::saved,
                key: &s.id,
                name: &s.name,
                part: "",
                detail: String::new(),
                starred: false,
                menu: Vec::new(),
            });
        }
    } else {
        let mut pieces: Vec<(usize, &FixtureDef)> =
            f.library.iter().enumerate().filter(|(_, d)| listed(d, kind) && found_by(d, &f.build.find)).collect();
        // The one with the star first, then those the shop gave a name: that is what they are
        // looked for by.
        let starred = |d: &FixtureDef| f.default_fixture.as_deref() == Some(d.id.as_str());
        pieces.sort_by_key(|(_, d)| (!starred(d), d.nickname.is_none()));
        for (k, d) in pieces {
            places.push(k);
            list.push(Fixture {
                what: What::Library(d),
                stand_in: crate::manufacture_workholding::kind_art(d),
                key: &d.id,
                name: d.called(),
                part: if d.called() == d.name { "" } else { &d.name },
                detail: String::new(),
                starred: starred(d),
                menu: Vec::new(),
            });
        }
    }
    if list.is_empty() {
        none(ui, tr!("ui.cam.fixlib_not_found"));
        return None;
    }
    let look = if app.preferences.cam_fixture_pictures { fixture_rows::Look::SmallPictures } else { fixture_rows::Look::Lines };
    match fixture_rows::show(ui, (&f.folder, "cam:fix-piece"), look, &list, |_, _| {}) {
        Some(Asked::Open(k)) => places.get(k).copied(),
        _ => None,
    }
}

/// A plate with the shop's pull stud holes in its bottom, by its sizes: made for this design and
/// put in the setup like one picked from the library, which gets it when it is saved there.
fn show_new_plate(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut WorkholdingFields) {
    let taken = names_taken(f);
    let form = f.build.plate.get_or_insert_with(|| NewPlate::new(&app.session.doc));
    let auto = form.auto_name(&app.session.doc, &taken).unwrap_or_default();
    ui_kit::text_row(ui, tr!("ui.cam.fix_plate_name"), &mut form.name, &auto);
    page::pair(
        ui,
        form,
        |ui, form| {
            ui_kit::expr_row(ui, tr!("ui.cam.fix_plate_length"), &mut form.length);
        },
        |ui, form| {
            ui_kit::expr_row(ui, tr!("ui.cam.fix_plate_width"), &mut form.width);
        },
    );
    ui_kit::expr_row(ui, tr!("ui.cam.fix_plate_thickness"), &mut form.thickness);
    let counts = ["2", "3", "4", "5", "6"];
    page::pair(
        ui,
        form,
        |ui, form| {
            ui_kit::choice_row(ui, tr!("ui.cam.fix_plate_along"), "cam_fix_plate_along", &mut form.along, &counts);
        },
        |ui, form| {
            ui_kit::choice_row(ui, tr!("ui.cam.fix_plate_across"), "cam_fix_plate_across", &mut form.across, &counts);
        },
    );
    if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_plate_make"), "plus", true, false).backing_on_hover_text(tr!("ui.cam.fix_plate_tip")).clicked() {
        make_plate(app, f);
    }
}

/// The fixtures whose names a new plate can't have: the library's, and this setup's own.
fn names_taken(f: &WorkholdingFields) -> Vec<FixtureDef> {
    f.library.iter().chain(f.uses.iter().map(|u| &u.def)).cloned().collect()
}

/// Puts the plate on row `i`, only in this design so far, in the library as it is in the design.
pub(crate) fn plate_to_library(app: &mut SolveApp, f: &mut WorkholdingFields, i: usize) -> Result<(), String> {
    let Some(u) = f.uses.get(i) else { return Ok(()) };
    let mut p = json!({ "folder": f.folder, "fixture": u.def });
    if let Some(piece) = &u.piece {
        p["component"] = json!(piece.component);
    }
    let shop_error = |e: String| crate::manufacture_window::shop_error(&e).to_string();
    let answer = app.session.execute("cam.fixtures.plate_to_library", &p).map_err(|e| shop_error(e.to_string()))?;
    let def: FixtureDef = serde_json::from_value(answer["fixture"].clone()).map_err(|e| e.to_string())?;
    if let Some(u) = f.uses.get_mut(i) {
        u.def = def;
        if let (Some(piece), Some(made)) = (u.piece.as_mut(), answer["made"].as_str()) {
            piece.made = made.to_string();
        }
    }
    let folder = f.folder.clone();
    read_library(app, f, &folder);
    Ok(())
}

fn make_plate(app: &mut SolveApp, f: &mut WorkholdingFields) {
    f.build.notes.clear();
    let taken = names_taken(f);
    let Some(form) = &f.build.plate else { return };
    let made = form
        .params(&app.session.doc, &f.folder, &taken)
        .and_then(|p| {
            app.session.execute("cam.fixtures.new_plate", &p).map_err(|e| crate::manufacture_window::shop_error(&e.to_string()).to_string())
        })
        .and_then(|a| serde_json::from_value::<FixtureDef>(a["fixture"].clone()).map_err(|e| e.to_string()));
    match made {
        Ok(def) => {
            (f.build.kind, f.build.plate) = (0, None);
            add(&app.session.doc, f, &def);
        }
        Err(e) => f.build.notes.push(e),
    }
}

fn show_notes(ui: &mut egui::Ui, f: &WorkholdingFields) {
    for note in &f.build.notes {
        ui_kit::text(ui, note, ui_kit::Text::Error("cam_fix_build_note"));
    }
}

/// The saved fixture the typed name is, when there is one: saving then replaces it.
fn named(b: &Build) -> Option<&Saved> {
    let name = b.name.trim().to_lowercase();
    b.saved.iter().find(|s| !name.is_empty() && s.name.trim().to_lowercase() == name)
}

/// Save these pieces as one fixture.
pub(crate) fn show_save(ui: &mut egui::Ui, f: &mut WorkholdingFields) {
    if f.folder.is_empty() || f.uses.len() < 2 {
        return;
    }
    ui_kit::text(ui, tr!("ui.cam.fix_save_all"), ui_kit::Text::Heading("cam_fix_save_all"));
    // A saved fixture changed here is saved again under its own name unless another is typed.
    if f.build.name.is_empty()
        && let Some(g) = f.uses.first().and_then(|u| u.group.as_ref())
        && f.uses.iter().all(|u| u.group.as_ref().is_some_and(|o| o.id == g.id))
    {
        f.build.name.clone_from(&g.name);
    }
    ui_kit::text_row(ui, tr!("ui.cam.fix_save_all_name"), &mut f.build.name, tr!("ui.cam.fix_save_all_hint"));
    let old = named(&f.build).map(|s| s.id.clone());
    crate::manufacture_fixture_number::show(ui, &mut f.build.number, &f.folder, old.as_deref());
    let over = old.is_some();
    let label = if over { tr!("ui.cam.fix_save_all_over") } else { tr!("ui.cam.fix_save_all_new") };
    if ui_kit::icon_label_button(ui, label, "save", !f.build.name.trim().is_empty(), false).clicked() {
        f.build.save = true;
        f.build.said = None;
    }
    match &f.build.said {
        Some(Ok(name)) => {
            ui_kit::text(ui, &tr!("ui.cam.fix_save_all_done", name = name.as_str()), ui_kit::Text::Note("cam_fix_save_all_done"));
        }
        Some(Err(why)) => {
            ui_kit::text(ui, why, ui_kit::Text::Error("cam_fix_save_all_failed"));
        }
        None => {}
    }
}

/// Saves the pieces once Save was pressed, from the setup the form's rows make (`params`).
pub(crate) fn settle_save(app: &mut SolveApp, f: &mut WorkholdingFields, params: Option<&Value>) {
    if !std::mem::take(&mut f.build.save) {
        return;
    }
    let Some(params) = params else {
        f.build.said = Some(Err(tr!("ui.cam.fix_save_all_wait").to_string()));
        return;
    };
    let name = f.build.name.trim().to_string();
    // A saved fixture is made of the library's pieces: a plate only in this design goes there too.
    let mut params = params.clone();
    let not_saved: Vec<usize> = (0..f.uses.len()).filter(|i| f.uses.get(*i).is_some_and(|u| only_in_design(&u.def))).collect();
    for i in &not_saved {
        if let Err(why) = plate_to_library(app, f, *i) {
            f.build.said = Some(Err(why));
            return;
        }
    }
    if !not_saved.is_empty() {
        match crate::manufacture_workholding::list_param(&app.session.doc, f) {
            Ok(list) => params["workholding"] = list,
            Err(why) => {
                f.build.said = Some(Err(why));
                return;
            }
        }
    }
    let uses: Vec<&str> = f.uses.iter().map(UseFields::use_id).collect();
    let mut p = json!({ "folder": f.folder, "setup": params, "uses": uses, "name": name });
    if let Some(old) = named(&f.build) {
        p["id"] = json!(old.id);
        p["was"] = json!(old.hash);
    }
    if let Some(number) = f.build.number.param() {
        p["number"] = number;
    }
    match app.session.execute("cam.fixtures.built.save", &p) {
        Ok(answer) => {
            let folder = f.folder.clone();
            f.build.read(app, &folder, &f.library);
            f.build.number.saved();
            // The fixture is saved either way; only the ask for its number did not go.
            f.build.said =
                Some(answer["ask_problem"].as_str().map_or(Ok(name), |why| Err(tr!("ui.cam.fix_number_not_asked", why = why).to_string())));
        }
        Err(e) => f.build.said = Some(Err(e.to_string())),
    }
}

/// The open setup form's fixtures and joint points. The points may be from before a row that does
/// not read: those of a piece taken out since are left out.
fn form(app: &SolveApp) -> Option<(&WorkholdingFields, Vec<&ShownJoint>)> {
    match app.manufacture.as_ref()?.form.as_ref()? {
        Form::Setup(f) => {
            let joints = &f.preview.as_ref()?.1.as_ref()?.joints;
            Some((&f.workholding, joints.iter().filter(|j| find(&f.workholding, &j.on).is_some()).collect()))
        }
        _ => None,
    }
}

/// The joint point under `p`, nearest first.
fn over(app: &SolveApp, proj: &Proj, p: Pos2) -> Option<At> {
    let (_, joints) = form(app)?;
    joints
        .iter()
        .filter_map(|j| proj.to_screen(j.at.into()).map(|s| (j, s.distance_sq(p))))
        .filter(|(_, d)| *d <= GRAB_RADIUS * GRAB_RADIUS)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(j, _)| (j.on.clone(), j.station))
}

/// Whether a press at `p` is on a joint point: the view then neither orbits nor selects.
pub(crate) fn owns_pointer(app: &SolveApp, proj: &Proj, p: Pos2) -> bool {
    crate::manufacture_stock_joint::joining(app).is_some()
        || crate::manufacture_joint_make::waiting(app)
        || crate::manufacture_vise_slide::owns_pointer(app, proj, p)
        || over(app, proj, p).is_some()
}

/// A joint point clicked: the piece being moved goes there; else the next piece added will. A
/// second click on it takes that back.
pub(crate) fn clicked(f: &mut WorkholdingFields, at: At) {
    if let Some(id) = f.build.moving.take() {
        stand_on(f, &id, &at.0, at.1);
        return;
    }
    f.build.target = if f.build.target.as_ref() == Some(&at) { None } else { Some(at) };
}

/// Draws the joint points while the setup form is open, and takes clicks on them: a ring where
/// something can stand, filled when it is where the next piece goes, small and dim when taken.
pub(crate) fn show(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    // A click for a new joint point is not one on a joint point that is there.
    let making = crate::manufacture_joint_make::waiting(app);
    crate::manufacture_window::in_shop_unit(app, |app| crate::manufacture_joint_make::show(app, ui, painter, proj));
    crate::manufacture_window::in_shop_unit(app, |app| crate::manufacture_piece_joint::show(app, ui, painter, proj));
    crate::manufacture_on_machine::show(app, painter, proj);
    // The jaws' own points are up while a vise is joined, not the joint points things stand on.
    if crate::manufacture_window::in_shop_unit(app, |app| crate::manufacture_stock_joint::show(app, ui, painter, proj)) {
        return;
    }
    if !making {
        crate::manufacture_window::in_shop_unit(app, |app| crate::manufacture_vise_slide::show(app, ui, painter, proj));
    }
    let Some((f, joints)) = form(app) else { return };
    if joints.is_empty() {
        return;
    }
    let tk = Tokens::get();
    let hot = ui.input(|i| i.pointer.hover_pos()).filter(|_| !making).and_then(|p| over(app, proj, p));
    let moving = f.build.moving.is_some();
    let mut spots = Vec::with_capacity(joints.len());
    for (k, j) in joints.iter().enumerate() {
        let Some(at) = proj.to_screen(j.at.into()) else { continue };
        let me = (j.on.clone(), j.station);
        let lit = hot.as_ref() == Some(&me);
        let picked = f.build.target.as_ref() == Some(&me);
        let free = j.holds.is_none();
        let r = if free || picked || lit { 6.5 } else { 4.0 };
        let ink = if free || picked || lit { tk.accent } else { tk.text_dim };
        painter.circle_filled(at, r, if picked || lit { ink } else { tk.dialog_body });
        painter.circle_stroke(at, r, Stroke::new(if lit { 2.5 } else { 1.8 }, ink));
        if free && !picked && !lit {
            for d in [egui::vec2(3.0, 0.0), egui::vec2(0.0, 3.0)] {
                painter.line_segment([at - d, at + d], Stroke::new(1.5, ink));
            }
        }
        crate::scenario::publish_handle(&format!("cam-joint-{}-{}", j.on, j.station), at);
        let name = find(f, &j.on).map(|u| f.called(u).to_string()).unwrap_or_default();
        spots.push((k, at, me, name));
    }
    let mut pressed = None;
    // Only the one under the pointer is a widget, so the rest of the view keeps its clicks.
    if let Some((k, at, me, name)) = spots.into_iter().find(|(_, _, me, _)| hot.as_ref() == Some(me)) {
        let rect = egui::Rect::from_center_size(at, egui::vec2(2.0 * GRAB_RADIUS, 2.0 * GRAB_RADIUS));
        let tip = if moving { tr!("ui.cam.fix_joint_move_here", name = name.as_str()) } else { tr!("ui.cam.fix_joint_here", name = name.as_str()) };
        let spot = ui.interact(rect, ui.scope_id().with(("cam_joint", k)), egui::Sense::click()).on_hover_text(tip);
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        if spot.clicked() {
            pressed = Some(me);
        }
    }
    if let Some(at) = pressed
        && let Some(Form::Setup(f)) = app.manufacture.as_mut().and_then(|w| w.form.as_mut())
    {
        clicked(&mut f.workholding, at);
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
#[path = "manufacture_fixture_build_tests.rs"]
pub(crate) mod tests;
