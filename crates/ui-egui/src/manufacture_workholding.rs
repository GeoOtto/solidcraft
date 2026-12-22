//! The setup form's Fixture section: the vises, plates and part fixtures from the shop's fixture
//! library (the folder in Preferences) that hold the setup's stock, each in one of its saved setups
//! or as set here (jaws, turn, opening, parallels, what it stands on). It builds the `workholding`
//! parameter of `cam.setup.create` and `cam.setup.update`; the command places and checks the
//! fixtures around the stock (George, 2026-12-05: fixtures belong to the CAM setup only).
//!
//! A new setup starts with the library's default fixture in its first saved setup (the shop's: a 6"
//! Kurt vise). Parallels are asked each time, height and each thickness (George, 2026-12-06).
//! Lengths are typed and shown in the shop's unit and sent in mm.
//!
//! A fixture too involved for the library is modelled in the design itself (George, 2026-12-06:
//! "when fixtures are more complicated, I like to do them in the model"): the section's "Fixtures
//! in the design" ticks pick those bodies (`fixture_bodies`), which are then never part of the part.

use serde_json::{Value, json};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::{FixtureConfig, FixtureDef, FixtureUse, Frame, JawGrip, Mount, Opening, Parallels, QuarterTurn, Seat, WorkOffset};

use crate::SolveApp;
use crate::length_input;
use crate::ui_kit;

const TURNS: [QuarterTurn; 4] = [QuarterTurn::R0, QuarterTurn::R90, QuarterTurn::R180, QuarterTurn::R270];
const TURN_NAMES: [&str; 4] = ["0°", "90°", "180°", "270°"];

/// One fixture in the setup, as typed.
#[derive(Clone, Debug, PartialEq)]
pub struct UseFields {
    /// The use's own id in the setup, kept as it was made; empty: the fixture's id.
    pub id: String,
    /// The setup's copy of the fixture's definition.
    pub def: FixtureDef,
    /// Where a fixture with no seat stands, kept as it was made.
    pub at: Option<Frame>,
    /// 0: as set here; `i`: the fixture's saved setup `i - 1`, as it was picked.
    pub config: usize,
    /// 0: the jaws the model shows (picked by themselves where the fixture has gripper or
    /// dovetail jaws); `i`: jaw set `i - 1`.
    pub jaw_set: usize,
    /// Square stock held in the gripper jaws.
    pub gripper: bool,
    /// An index into [`TURNS`].
    pub turn: usize,
    /// 0: closed on the stock; 1: the typed opening.
    pub opening: usize,
    pub opening_value: String,
    pub parallels: bool,
    pub parallel_height: String,
    pub parallel_fixed: String,
    pub parallel_moving: String,
    /// Blank: the jaws' width. Left alone, it shows that width and follows it.
    pub parallel_length: String,
    /// Blank: the seat's full jaw height. Left alone, it shows that height and follows it.
    pub grip: String,
    /// The jaw width and jaw height last shown in the boxes above: a box still showing them is
    /// sent blank (the contract's "the jaws' own"), so it keeps following the jaws.
    pub length_shown: String,
    pub grip_shown: String,
    /// The fixture it stands on, by id; `None` for the table.
    pub on: Option<String>,
    pub station: String,
    pub on_turn: usize,
    /// The name to save the fixture's setup under.
    pub save_name: String,
    /// A fixture with a seat that stands idle on the table (another one holds the stock): where,
    /// in the WCS, typed, and which way it is turned from `table_base`.
    pub table: bool,
    pub table_x: String,
    pub table_y: String,
    pub table_z: String,
    /// An index into [`TURNS`].
    pub table_turn: usize,
    /// The way it stands before the turn: the place it was given, or the place worked out
    /// beside another fixture.
    pub table_base: Option<Frame>,
    /// Its place on the table is still to be worked out, beside this fixture (a use id).
    pub place_beside: Option<String>,
    /// The work offset its parts run in, as typed (`G55`, `G154 P3`); blank for none.
    pub offset: String,
}

/// The Fixture section's fields.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkholdingFields {
    /// The library folder the fixtures were read from (Preferences); empty for none.
    pub folder: String,
    /// The library has been read (on the form's first frame, and again when the folder changes).
    pub read: bool,
    /// Puts the library's default fixture in on the first read. New setups leave it off (they start
    /// with no fixture).
    pub start_with_default: bool,
    pub library: Vec<FixtureDef>,
    pub default_fixture: Option<String>,
    /// Why the library could not be read, or what it skipped.
    pub library_note: Option<String>,
    pub uses: Vec<UseFields>,
    /// The library fixture the Add row offers.
    pub add: usize,
    /// The last library write's answer, shown under the fixture it was for.
    pub saved: Option<(usize, Result<(), String>)>,
    /// The parameter the fields made when the form opened (an edit sends it only when changed);
    /// `None` for a new setup.
    pub loaded: Option<Value>,
    /// Bodies of the design that are fixtures, in the design's body order.
    pub design: Vec<String>,
    /// What they were when the form opened, so an edit sends them only when changed.
    pub design_was: Option<Vec<String>>,
    /// Ids fixtures taken out of this form were known by: not given to another fixture.
    pub retired: Vec<String>,
    /// A fixture standing on the table being dragged in the view: which (an index into `uses`)
    /// and where on it the press was, from its place (WCS X and Y, mm).
    pub table_drag: Option<(usize, [f64; 2])>,
    /// The shop's parallels height as shown, filled in when parallels are ticked with no height
    /// yet; empty: left for the person to type.
    pub parallels_height: String,
    /// A fixture standing on the table picked to hold the stock (a use id): the stock moves into
    /// it once the form's setup is worked out, the table staying as it stood.
    pub hold: Option<String>,
    /// Why the stock could not be moved into the fixture picked.
    pub hold_note: Option<(String, String)>,
    /// The fixture holding the stock and its typed offset, when the setup's own offset last
    /// followed it (or as the form opened), so the setup's offset follows a change only.
    pub holder_was: Option<(String, String)>,
    /// The setup's stock height along its Z, mm, from the drawn stock: with no shop height,
    /// ticked parallels start tall enough that the part stands [`PARALLEL_SHOWS`] above the jaws.
    pub stock_height: Option<f64>,
}

/// A fixture as the library saves it untouched: closed on the stock, not turned, on the table.
fn plain_config() -> FixtureConfig {
    FixtureConfig { name: String::new(), jaw_set: None, plain_jaws: false, gripper: false, opening: Opening::ToStock, grip: None, turn: QuarterTurn::R0, on: None, parallels: None }
}

fn turn_index(t: QuarterTurn) -> usize {
    TURNS.iter().position(|x| *x == t).unwrap_or(0)
}

/// The fields showing `config` on fixture `def`.
fn use_fields(doc: &Document, def: FixtureDef, config: &FixtureConfig, at: Option<Frame>) -> UseFields {
    let len = |mm: f64| length_input::shown(doc, mm);
    let saved = def.configs.iter().position(|c| !config.name.is_empty() && c == config).map_or(0, |i| i + 1);
    let jaw_set = config.jaw_set.as_ref().and_then(|n| def.jaw_sets.iter().position(|j| &j.name == n)).map_or(0, |i| i + 1);
    let p = config.parallels;
    UseFields {
        id: String::new(),
        at,
        config: saved,
        jaw_set,
        gripper: config.gripper,
        turn: turn_index(config.turn),
        opening: usize::from(matches!(config.opening, Opening::Value { .. })),
        opening_value: match config.opening {
            Opening::Value { mm } => len(mm),
            Opening::ToStock => String::new(),
        },
        parallels: p.is_some(),
        parallel_height: p.map(|p| len(p.height)).unwrap_or_default(),
        parallel_fixed: p.map(|p| len(p.fixed_thickness)).unwrap_or_default(),
        parallel_moving: p.map(|p| len(p.moving_thickness)).unwrap_or_default(),
        parallel_length: p.and_then(|p| p.length).map(len).unwrap_or_default(),
        grip: config.grip.map(len).unwrap_or_default(),
        length_shown: String::new(),
        grip_shown: String::new(),
        on: config.on.as_ref().map(|m| m.fixture.clone()),
        station: config.on.as_ref().map(|m| m.station.to_string()).unwrap_or_else(|| "1".into()),
        on_turn: config.on.as_ref().map_or(0, |m| turn_index(m.turn)),
        save_name: config.name.clone(),
        table: seated(&def) && at.is_some(),
        table_x: at.map(|a| len(a.origin[0])).unwrap_or_default(),
        table_y: at.map(|a| len(a.origin[1])).unwrap_or_default(),
        table_z: at.map(|a| len(a.origin[2])).unwrap_or_default(),
        table_turn: 0,
        table_base: at,
        place_beside: None,
        offset: String::new(),
        def,
    }
}

/// Whether a fixture holds stock in jaws or on a seat (else it stands on the table, or on
/// another fixture, by its mounts).
pub(crate) fn seated(def: &FixtureDef) -> bool {
    def.seat.is_some() || !def.jaw_sets.is_empty()
}

/// Where a fixture standing idle on the table stands, from its typed place and turn.
fn table_at(doc: &Document, u: &UseFields) -> Result<Frame, String> {
    let mm = |v: &str| length_input::eval(doc, v, Kind::Length).map_err(|e| format!("{}: {e}", tr!("ui.cam.fix_table_place")));
    let origin = [mm(&u.table_x)?, mm(&u.table_y)?, mm(&u.table_z)?];
    let base = u.table_base.unwrap_or(Frame { origin, x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    Ok(base.turned(origin, TURNS.get(u.table_turn).copied().unwrap_or_default()))
}

/// A library fixture as a new setup takes it: in its first saved setup, else plain.
fn fresh_use(doc: &Document, def: &FixtureDef, f: &WorkholdingFields) -> UseFields {
    let config = def.configs.first().cloned().unwrap_or_else(plain_config);
    let taken: Vec<&str> = f.uses.iter().map(UseFields::use_id).chain(f.retired.iter().map(String::as_str)).collect();
    let id = FixtureUse::next_id(&def.id, &taken);
    // The first use of a fixture is known by the fixture's id, as in every file so far. Another
    // of one already here stands on the table beside the last of them, till moved.
    let beside = f.uses.iter().rev().find(|u| u.def.id == def.id && seated(def)).map(|u| u.use_id().to_string());
    let table = beside.is_some();
    UseFields { id: if id == def.id { String::new() } else { id }, table, place_beside: beside, ..use_fields(doc, def.clone(), &config, None) }
}

/// A fixture's work offset as its row shows it: `G55`, `G154 P3`, blank for none.
fn offset_shown(offset: Option<WorkOffset>) -> String {
    offset.and_then(|o| serde_json::to_value(o).ok()).map(|v| crate::manufacture_window::offset_text(&v)).unwrap_or_default()
}

/// A fixture's typed work offset: `None` when blank.
fn typed_offset(u: &UseFields) -> Result<Option<WorkOffset>, String> {
    if u.offset.trim().is_empty() {
        return Ok(None);
    }
    crate::manufacture_window::parse_offset(&u.offset)
        .and_then(|v| serde_json::from_value(v).ok())
        .map(Some)
        .ok_or_else(|| tr!("ui.cam.bad_offset").to_string())
}

/// The fixture holding the stock (one with a seat that is not standing on the table) and its
/// typed offset.
pub(crate) fn holder_of(f: &WorkholdingFields) -> Option<(String, String)> {
    f.uses.iter().find(|u| seated(&u.def) && !u.table && u.place_beside.is_none()).map(|u| (u.use_id().to_string(), u.offset.trim().to_string()))
}

/// The setup's offset as it should now read, when the fixture holding the stock changed, or its
/// offset did, since the setup's offset last followed it: that fixture's offset. `None` leaves
/// the setup's offset as typed.
pub fn followed_offset(f: &mut WorkholdingFields) -> Option<String> {
    let now = holder_of(f);
    if now == f.holder_was {
        return None;
    }
    f.holder_was = now.clone();
    let (_, typed) = now?;
    crate::manufacture_window::parse_offset(&typed).map(|v| crate::manufacture_window::offset_text(&v))
}

impl UseFields {
    /// What the setup knows this fixture by (`FixtureUse::use_id`).
    pub fn use_id(&self) -> &str {
        if self.id.is_empty() { &self.def.id } else { &self.id }
    }
}

/// What a fixture's typed fields make, or why they can't.
fn config_of(doc: &Document, u: &UseFields) -> Result<FixtureConfig, String> {
    let mm = |v: &str| length_input::eval(doc, v, Kind::Length).map_err(|e| e.to_string());
    let opt = |v: &str| if v.trim().is_empty() { Ok(None) } else { mm(v).map(Some) };
    // A box still showing the jaws' own size is the jaws' own: sent blank.
    let own = |v: &str, shown: &str| if v.trim() == shown.trim() { Ok(None) } else { opt(v) };
    let seat = u.def.seat.is_some() || !u.def.jaw_sets.is_empty();
    let parallels = if seat && u.parallels {
        Some(Parallels {
            height: mm(&u.parallel_height)?,
            fixed_thickness: mm(&u.parallel_fixed)?,
            moving_thickness: mm(&u.parallel_moving)?,
            length: own(&u.parallel_length, &u.length_shown)?,
        })
    } else {
        None
    };
    let on = match &u.on {
        Some(fixture) => {
            let station = u.station.trim().parse::<u32>().ok().filter(|s| *s >= 1).ok_or_else(|| tr!("ui.cam.fix_bad_station").to_string())?;
            Some(Mount { fixture: fixture.clone(), station, turn: TURNS.get(u.on_turn).copied().unwrap_or_default(), at: None })
        }
        None => None,
    };
    let mut config = FixtureConfig {
        name: String::new(),
        jaw_set: u.jaw_set.checked_sub(1).and_then(|i| u.def.jaw_sets.get(i)).map(|j| j.name.clone()), plain_jaws: false,
        gripper: u.gripper && u.def.jaw_sets.iter().any(|j| j.grips == JawGrip::Gripper),
        opening: if u.def.slide.is_some() && u.opening == 1 { Opening::Value { mm: mm(&u.opening_value)? } } else { Opening::ToStock },
        grip: if seat && parallels.is_none() { own(&u.grip, &u.grip_shown)? } else { None },
        turn: TURNS.get(u.turn).copied().unwrap_or_default(),
        on,
        parallels,
    };
    // A saved setup left as it was keeps its name.
    if let Some(saved) = u.config.checked_sub(1).and_then(|i| u.def.configs.get(i)) {
        config.name = saved.name.clone();
        if config != *saved {
            config.name.clear();
        }
    }
    Ok(config)
}

/// Read the library in `folder`; an empty folder reads nothing.
fn read_library(app: &mut SolveApp, f: &mut WorkholdingFields, folder: &str) {
    f.folder = folder.to_string();
    f.library.clear();
    f.default_fixture = None;
    f.library_note = None;
    f.add = 0;
    if folder.trim().is_empty() {
        return;
    }
    match app.session.execute("cam.fixtures.library", &json!({ "folder": folder })) {
        Ok(answer) => {
            f.library = answer["fixtures"].as_array().into_iter().flatten().filter_map(|d| serde_json::from_value(d.clone()).ok()).collect();
            f.default_fixture = answer["default_fixture"].as_str().map(str::to_string);
            let skipped = answer["problems"].as_array().map_or(0, Vec::len);
            if skipped > 0 {
                f.library_note = Some(format!("{} {skipped}", tr!("ui.cam.fix_library_skipped")));
            } else if f.library.is_empty() {
                // Model files alone are not a library: each fixture is added to its list first.
                f.library_note = Some(tr!("ui.cam.fix_library_empty").to_string());
            }
        }
        Err(e) => f.library_note = Some(e.to_string()),
    }
    if let Some(i) = f.default_fixture.as_ref().and_then(|d| f.library.iter().position(|x| &x.id == d)) {
        f.add = i;
    }
}

/// Fields for a new setup: no fixture until one is picked (George 2026-12-09: "I don't like the
/// setups having the Kurt vise in there by default"). The library's default fixture is only the
/// one the Add list starts on; a template the user picks brings its own fixtures.
pub fn new_fields() -> WorkholdingFields {
    WorkholdingFields::default()
}

/// Fields showing setup `s` (the program's JSON) as it was made.
pub fn edit_fields(doc: &Document, s: &Value) -> WorkholdingFields {
    let mut f = WorkholdingFields::default();
    let uses: Vec<FixtureUse> = serde_json::from_value(s["workholding"].clone()).unwrap_or_default();
    f.uses = uses.into_iter().map(|u| UseFields { id: u.id, offset: offset_shown(u.offset), ..use_fields(doc, u.def, &u.config, u.at) }).collect();
    f.holder_was = holder_of(&f);
    f.loaded = Some(list_param(doc, &f).unwrap_or(Value::Null));
    f.design = s["fixture_bodies"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(str::to_owned)).collect();
    f.design_was = Some(f.design.clone());
    f
}

/// Fields for a NEW setup holding `uses` (a setup template's fixtures). The library is read on the
/// first frame as for any form; nothing is taken as already sent.
pub fn template_fields(doc: &Document, uses: &[FixtureUse]) -> WorkholdingFields {
    let uses = uses
        .iter()
        .map(|u| {
            let mut config = u.config.clone();
            // Placing refuses a grip with parallels.
            if config.parallels.is_some() {
                config.grip = None;
            }
            UseFields { id: u.id.clone(), offset: offset_shown(u.offset), ..use_fields(doc, u.def.clone(), &config, u.at) }
        })
        .collect();
    WorkholdingFields { uses, ..WorkholdingFields::default() }
}

/// The `fixture_bodies` parameter the ticks make: `None` when an edit leaves them as they were,
/// or a new setup has none.
pub fn design_param(f: &WorkholdingFields) -> Option<Value> {
    match &f.design_was {
        Some(was) if *was == f.design => None,
        None if f.design.is_empty() => None,
        _ => Some(json!(f.design)),
    }
}

/// "Fixtures in the design": one tick per body of the design. A body ticked here stops being part
/// of the part (`part`, the Model section's ticks), and one ticked as the part again stops being a
/// fixture.
pub fn show_design(ui: &mut egui::Ui, f: &mut WorkholdingFields, bodies: &[String], part: &mut Vec<String>) {
    f.design.retain(|b| bodies.contains(b) && !part.contains(b));
    ui_kit::text(ui, tr!("ui.cam.fix_design"), ui_kit::Text::Heading("cam_fix_design"));
    if bodies.len() < 2 {
        ui_kit::text(ui, tr!("ui.cam.fix_design_none"), ui_kit::Text::Note("cam_fix_design_none"));
        return;
    }
    for body in bodies {
        let mut on = f.design.contains(body);
        ui.push_id(("cam_fix_design", body.as_str()), |ui| {
            if ui_kit::checkbox(ui, body, &mut on).changed() {
                if on {
                    f.design.push(body.clone());
                    f.design.sort_by_key(|b| bodies.iter().position(|x| x == b));
                    part.retain(|b| b != body);
                } else {
                    f.design.retain(|b| b != body);
                }
            }
        });
    }
}

/// Read the library on the form's first frame, and again when its folder (Preferences, or Choose)
/// changes. With none in Preferences, the shop's own folder is read when this computer has it
/// (the drive is asked on the form's first frame only; after that its cached answer is used).
/// A new setup takes the default fixture from the first read.
pub fn refresh(app: &mut SolveApp, f: &mut WorkholdingFields) {
    let folder = crate::manufacture_fixture_view::library_folder(app, !f.read);
    if f.read && f.folder == folder {
        return;
    }
    read_library(app, f, &folder);
    f.read = true;
    if std::mem::take(&mut f.start_with_default)
        && f.uses.is_empty()
        && let Some(def) = f.default_fixture.as_ref().and_then(|d| f.library.iter().find(|x| &x.id == d))
    {
        let first = fresh_use(&app.session.doc, def, f);
        f.uses.push(first);
    }
}

pub(crate) fn list_param(doc: &Document, f: &WorkholdingFields) -> Result<Value, String> {
    let mut out = Vec::with_capacity(f.uses.len());
    for u in &f.uses {
        // Its place still being worked out: sent once it has one.
        if u.place_beside.is_some() {
            continue;
        }
        let config = config_of(doc, u).map_err(|e| format!("{}: {e}", u.def.name))?;
        let at = match (seated(&u.def), u.table) {
            (true, true) => Some(table_at(doc, u).map_err(|e| format!("{}: {e}", u.def.name))?),
            (true, false) => None,
            (false, _) => u.at,
        };
        let offset = typed_offset(u).map_err(|e| format!("{}: {e}", u.def.name))?;
        let fixture = FixtureUse { id: u.id.clone(), def: u.def.clone(), config, at, offset, idle: false, group: None };
        out.push(serde_json::to_value(fixture).map_err(|e| e.to_string())?);
    }
    Ok(Value::Array(out))
}

/// The `workholding` parameter the fields make. `None` when an edit leaves the fixtures as they
/// were, or a new setup has none.
pub fn workholding_param(doc: &Document, f: &WorkholdingFields) -> Result<Option<Value>, String> {
    let list = list_param(doc, f)?;
    Ok(match &f.loaded {
        Some(loaded) if *loaded == list => None,
        None if f.uses.is_empty() => None,
        _ => Some(list),
    })
}

/// The definition with its saved setups left out, to tell a changed fixture from a new setup saved.
fn without_configs(def: &FixtureDef) -> FixtureDef {
    FixtureDef { configs: Vec::new(), ..def.clone() }
}

/// Ask for the library folder with the host's dialog; the form reads it on its next frame.
fn choose_folder(app: &mut SolveApp) {
    if app.services.pick_folder.is_none() {
        app.set_status(tr!("ui.cam.fix_no_picker").to_string(), true);
        return;
    }
    let current = app.preferences.cam_fixture_library.clone();
    app.pick_folder(&current, |app, path| {
        if let Some(p) = path {
            app.preferences.cam_fixture_library = p;
        }
    });
}

/// Save fixture `i`'s setup to the library under its typed name.
fn save_config(app: &mut SolveApp, f: &mut WorkholdingFields, i: usize) {
    let Some(u) = f.uses.get(i) else { return };
    let name = u.save_name.trim().to_string();
    let result = if name.is_empty() {
        Err(tr!("ui.cam.fix_save_needs_name").to_string())
    } else {
        config_of(&app.session.doc, u).and_then(|mut config| {
            config.name = name;
            let p = json!({ "folder": f.folder, "fixture": u.def.id, "config": config });
            app.session.execute("cam.fixtures.config.save", &p).map(|_| config).map_err(|e| e.to_string())
        })
    };
    match result {
        Ok(config) => {
            let folder = f.folder.clone();
            read_library(app, f, &folder);
            if let Some(u) = f.uses.get_mut(i) {
                match u.def.configs.iter_mut().find(|c| c.name == config.name) {
                    Some(old) => *old = config.clone(),
                    None => u.def.configs.push(config.clone()),
                }
                u.config = u.def.configs.iter().position(|c| *c == config).map_or(0, |k| k + 1);
            }
            f.saved = Some((i, Ok(())));
        }
        Err(e) => f.saved = Some((i, Err(e))),
    }
}

/// How far the stock stands above the jaws on parallels nobody sized, mm (George, 2026-12-19).
pub(crate) const PARALLEL_SHOWS: f64 = 0.25 * 25.4;
/// A parallel's thickness nobody typed, mm: 1/8 in (George, 2026-12-19).
pub(crate) const PARALLEL_THICKNESS: f64 = 0.125 * 25.4;

/// Parallels ticked on or off. Ticked on, an empty box starts filled (George, 2026-12-17: nothing
/// blank): the height is the shop's (`shop`, as shown), else tall enough that the stock
/// (`stock_height`, mm) stands [`PARALLEL_SHOWS`] above the jaws, kept between 1/8 in and 1/8 in
/// under the jaw tops; each thickness is [`PARALLEL_THICKNESS`].
pub(crate) fn tick_parallels(doc: &Document, u: &mut UseFields, shop: &str, stock_height: Option<f64>) {
    u.parallels = !u.parallels;
    if !u.parallels {
        return;
    }
    let len = |mm: f64| length_input::shown(doc, mm);
    if u.parallel_height.trim().is_empty() {
        u.parallel_height = if shop.trim().is_empty() {
            match (seat_of(u).map(|s| s.jaw_height), stock_height) {
                (Some(jaw), Some(h)) if jaw > 2.0 * PARALLEL_THICKNESS => {
                    len((jaw + PARALLEL_SHOWS - h).clamp(PARALLEL_THICKNESS, jaw - PARALLEL_THICKNESS))
                }
                _ => String::new(),
            }
        } else {
            shop.to_string()
        };
    }
    for t in [&mut u.parallel_fixed, &mut u.parallel_moving] {
        if t.trim().is_empty() {
            *t = len(PARALLEL_THICKNESS);
        }
    }
}

/// The seat the stock stands in: the picked jaw set's, else the fixture's own.
fn seat_of(u: &UseFields) -> Option<&Seat> {
    u.jaw_set.checked_sub(1).and_then(|k| u.def.jaw_sets.get(k)).and_then(|j| j.seat.as_ref()).or(u.def.seat.as_ref())
}

/// A box left to its source shows the source's value and follows it when the source changes;
/// one typed over (or cleared) is the person's (George, 2026-12-17: nothing defaults to blank).
pub(crate) fn follow(text: &mut String, shown: &mut String, now: Option<String>) {
    let now = now.unwrap_or_default();
    if *text == *shown {
        text.clone_from(&now);
    }
    *shown = now;
}

/// The grip and parallels' length boxes show the jaws' own height and width until typed over.
pub(crate) fn follow_jaws(doc: &Document, u: &mut UseFields) {
    let len = |mm: f64| length_input::shown(doc, mm);
    let (height, width) = seat_of(u).map_or((None, None), |s| (Some(len(s.jaw_height)), s.jaw_width.map(len)));
    follow(&mut u.grip, &mut u.grip_shown, height);
    follow(&mut u.parallel_length, &mut u.length_shown, width);
}

/// One fixture's rows. True when it is to be removed.
fn use_rows(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut WorkholdingFields, i: usize) -> bool {
    let doc = &app.session.doc;
    let others: Vec<(String, String)> = f
        .uses
        .iter()
        .enumerate()
        .filter(|(k, o)| *k != i && !o.def.stations.is_empty())
        .map(|(_, o)| (o.use_id().to_string(), o.def.name.clone()))
        .collect();
    let library_def = f.uses.get(i).and_then(|u| f.library.iter().find(|d| d.id == u.def.id)).cloned();
    // The fixture holding the stock, for one switched to stand on the table to start beside.
    let holder = f.uses.iter().enumerate().find(|(k, o)| *k != i && seated(&o.def) && !o.table).map(|(_, o)| o.use_id().to_string());
    let hold_note = f.hold_note.clone();
    let mut hold = None;
    let Some(u) = f.uses.get_mut(i) else { return false };
    follow_jaws(doc, u);
    ui_kit::text(ui, &u.def.name, ui_kit::Text::Heading("cam_fix_name"));
    if let Some(lib) = &library_def
        && without_configs(lib) != without_configs(&u.def)
    {
        ui_kit::text(ui, tr!("ui.cam.fix_changed"), ui_kit::Text::Note("cam_fix_changed"));
        if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_use_library"), "library", true, false).clicked() {
            let configs = std::mem::take(&mut u.def.configs);
            u.def = FixtureDef { configs, ..lib.clone() };
        }
    }
    // A saved setup picked fills the rows; a row changed afterwards makes it "as set here".
    let mut names = vec![tr!("ui.cam.fix_config_typed").to_string()];
    names.extend(u.def.configs.iter().map(|c| c.name.clone()));
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let before = u.config;
    ui_kit::choice_row(ui, tr!("ui.cam.fix_config"), "cam_fix_config", &mut u.config, &names);
    if u.config != before
        && let Some(saved) = u.config.checked_sub(1).and_then(|k| u.def.configs.get(k)).cloned()
    {
        *u = use_fields(doc, u.def.clone(), &saved, u.at);
    }
    if !u.def.jaw_sets.is_empty() {
        // With gripper or dovetail jaws, the first choice picks them by itself for the stock.
        let auto = u.def.jaw_sets.iter().any(|j| !j.grips.is_plain());
        let mut jaws = vec![if auto { tr!("ui.cam.fix_jaws_auto") } else { tr!("ui.cam.fix_jaws_model") }.to_string()];
        jaws.extend(u.def.jaw_sets.iter().map(|j| j.name.clone()));
        let jaws: Vec<&str> = jaws.iter().map(String::as_str).collect();
        ui_kit::choice_row(ui, tr!("ui.cam.fix_jaws"), "cam_fix_jaws", &mut u.jaw_set, &jaws);
        if u.jaw_set == 0 && u.def.jaw_sets.iter().any(|j| j.grips == JawGrip::Gripper) {
            if ui_kit::checkbox_row(ui, "cam_fix_gripper", tr!("ui.cam.fix_gripper"), u.gripper) {
                u.gripper = !u.gripper;
            }
            ui_kit::text(ui, tr!("ui.cam.fix_gripper_tip"), ui_kit::Text::Note("cam_fix_gripper_tip"));
        }
    }
    if seated(&u.def) {
        let kinds = [tr!("ui.cam.fix_holds_stock"), tr!("ui.cam.fix_on_table_idle")];
        let mut idle = usize::from(u.table);
        ui_kit::choice_row(ui, tr!("ui.cam.fix_role"), "cam_fix_role", &mut idle, &kinds);
        if (idle == 1) != u.table {
            if idle == 0 && holder.is_some() && u.place_beside.is_none() {
                // Another vise holds the stock: the stock moves into this one and the vises
                // all stay where they stand (worked out with the rest of the setup).
                hold = Some(u.use_id().to_string());
            } else {
                u.table = idle == 1;
                if u.table && u.table_x.trim().is_empty() {
                    u.place_beside = holder.clone();
                }
            }
        }
        ui_kit::hint_row(ui, tr!("ui.cam.fix_offset"), &mut u.offset, tr!("ui.cam.fix_offset_hint"));
        if typed_offset(u).is_err() {
            ui_kit::text(ui, tr!("ui.cam.bad_offset"), ui_kit::Text::Error("cam_fix_offset_bad"));
        }
        if let Some((_, why)) = hold_note.as_ref().filter(|(id, _)| id == u.use_id()) {
            ui_kit::text(ui, &tr!("ui.cam.fix_hold_failed", why = why), ui_kit::Text::Error("cam_fix_hold_failed"));
        }
        if u.place_beside.is_some() {
            ui_kit::text(ui, tr!("ui.cam.fix_table_placing"), ui_kit::Text::Note("cam_fix_table_placing"));
        } else if u.table {
            ui_kit::text(ui, tr!("ui.cam.fix_table_tip"), ui_kit::Text::Note("cam_fix_table_tip"));
            ui_kit::expr_row(ui, tr!("ui.cam.fix_table_x"), &mut u.table_x);
            ui_kit::expr_row(ui, tr!("ui.cam.fix_table_y"), &mut u.table_y);
            ui_kit::expr_row(ui, tr!("ui.cam.fix_table_z"), &mut u.table_z);
            ui_kit::choice_row(ui, tr!("ui.cam.fix_table_turn"), "cam_fix_table_turn", &mut u.table_turn, &TURN_NAMES);
        }
    }
    ui_kit::choice_row(ui, tr!("ui.cam.fix_turn"), "cam_fix_turn", &mut u.turn, &TURN_NAMES);
    if u.def.slide.is_some() {
        let kinds = [tr!("ui.cam.fix_opening_closed"), tr!("ui.cam.fix_opening_typed")];
        ui_kit::choice_row(ui, tr!("ui.cam.fix_opening"), "cam_fix_opening", &mut u.opening, &kinds);
        if u.opening == 1 {
            ui_kit::expr_row(ui, tr!("ui.cam.fix_opening_value"), &mut u.opening_value);
        }
    }
    if u.def.seat.is_some() || !u.def.jaw_sets.is_empty() {
        if ui_kit::checkbox_row(ui, "cam_fix_parallels", tr!("ui.cam.fix_parallels"), u.parallels) {
            tick_parallels(doc, u, &f.parallels_height, f.stock_height);
        }
        if u.parallels {
            ui_kit::text(ui, tr!("ui.cam.fix_parallels_tip"), ui_kit::Text::Note("cam_fix_parallels_tip"));
            ui_kit::expr_row(ui, tr!("ui.cam.fix_parallel_height"), &mut u.parallel_height);
            ui_kit::expr_row(ui, tr!("ui.cam.fix_parallel_fixed"), &mut u.parallel_fixed);
            ui_kit::expr_row(ui, tr!("ui.cam.fix_parallel_moving"), &mut u.parallel_moving);
            ui_kit::hint_row(ui, tr!("ui.cam.fix_parallel_length"), &mut u.parallel_length, tr!("ui.cam.fix_parallel_length_hint"));
        } else {
            ui_kit::hint_row(ui, tr!("ui.cam.fix_grip"), &mut u.grip, tr!("ui.cam.fix_grip_hint"));
        }
    }
    if !others.is_empty() || u.on.is_some() {
        let mut names = vec![tr!("ui.cam.fix_on_table").to_string()];
        names.extend(others.iter().map(|(_, n)| n.clone()));
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut on = u.on.as_ref().and_then(|id| others.iter().position(|(o, _)| o == id)).map_or(0, |k| k + 1);
        ui_kit::choice_row(ui, tr!("ui.cam.fix_on"), "cam_fix_on", &mut on, &names);
        u.on = on.checked_sub(1).and_then(|k| others.get(k)).map(|(id, _)| id.clone());
        if u.on.is_some() {
            ui_kit::text_row(ui, tr!("ui.cam.fix_station"), &mut u.station, "");
            ui_kit::choice_row(ui, tr!("ui.cam.fix_on_turn"), "cam_fix_on_turn", &mut u.on_turn, &TURN_NAMES);
        }
    }
    // A row changed since a saved setup was picked: it is now set here.
    if let Some(saved) = u.config.checked_sub(1).and_then(|k| u.def.configs.get(k))
        && config_of(doc, u).is_ok_and(|c| c.name != saved.name)
    {
        u.config = 0;
    }
    let mut save = false;
    if library_def.is_some() && !f.folder.is_empty() {
        ui_kit::text_row(ui, tr!("ui.cam.fix_save_name"), &mut u.save_name, tr!("ui.cam.fix_save_name_hint"));
        save = ui_kit::icon_label_button(ui, tr!("ui.cam.fix_save"), "save", true, false).clicked();
    }
    let remove = ui_kit::icon_label_button(ui, tr!("ui.cam.fix_remove"), "delete", true, true).clicked();
    if hold.is_some() {
        f.hold = hold;
        f.hold_note = None;
    }
    if save {
        save_config(app, f, i);
    }
    match &f.saved {
        Some((k, Ok(()))) if *k == i => {
            ui_kit::text(ui, tr!("ui.cam.fix_saved"), ui_kit::Text::Note("cam_fix_saved"));
        }
        Some((k, Err(e))) if *k == i => {
            ui_kit::text(ui, e, ui_kit::Text::Error("cam_fix_save_error"));
        }
        _ => {}
    }
    remove
}

/// Draw the Fixture section.
pub fn show(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut WorkholdingFields) {
    refresh(app, f);
    if f.folder.is_empty() {
        ui_kit::text(ui, tr!("ui.cam.fix_library_none"), ui_kit::Text::Note("cam_fix_library_none"));
    } else {
        ui_kit::value_row(ui, tr!("ui.cam.fix_library"), &f.folder);
    }
    if let Some(note) = &f.library_note {
        ui_kit::text(ui, note, ui_kit::Text::Error("cam_fix_library_note"));
    }
    if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_library_choose"), "library", true, false).clicked() {
        choose_folder(app);
    }
    if f.uses.is_empty() {
        ui_kit::text(ui, tr!("ui.cam.fix_none"), ui_kit::Text::Note("cam_fix_none"));
    }
    let mut remove = None;
    for i in 0..f.uses.len() {
        ui.push_id(("cam_fix_use", i), |ui| {
            if use_rows(app, ui, f, i) {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        let gone = f.uses.remove(i).use_id().to_string();
        f.retired.push(gone.clone());
        // What stood on it now stands on the table.
        for u in &mut f.uses {
            if u.on.as_deref() == Some(gone.as_str()) {
                u.on = None;
            }
        }
        f.saved = None;
    }
    // A fixture may stand in a setup several times (three vises on one table); each is its own.
    let free: Vec<&FixtureDef> = f.library.iter().collect();
    if !free.is_empty() {
        let names: Vec<&str> = free.iter().map(|d| d.name.as_str()).collect();
        f.add = f.add.min(free.len() - 1);
        ui_kit::choice_row(ui, tr!("ui.cam.fix_add_pick"), "cam_fix_add_pick", &mut f.add, &names);
        if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_add"), "cam_fixture", true, false).clicked()
            && let Some(def) = free.get(f.add).map(|d| (*d).clone())
        {
            let added = fresh_use(&app.session.doc, &def, f);
            f.uses.push(added);
            f.add = 0;
        }
    }
}

/// Works out where each fixture waiting for its place on the table stands: beside the fixture
/// named, from the setup the form's other rows make (`params`, without it). The engine's place
/// is written into its rows, to change by typing; one the engine can't place starts at the
/// WCS zero.
pub fn settle_places(app: &SolveApp, f: &mut WorkholdingFields, params: &Value) {
    let folder = (!f.folder.is_empty()).then(|| std::path::PathBuf::from(&f.folder));
    for u in f.uses.iter_mut() {
        let Some(beside) = u.place_beside.take() else { continue };
        let found = solidcraft_engine::cmd::manufacture_fixture_solids::table_place(&app.session, params, &beside, folder.as_deref());
        let len = |mm: f64| length_input::shown(&app.session.doc, mm);
        let at = found.unwrap_or(Frame { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
        (u.table_x, u.table_y, u.table_z) = (len(at.origin[0]), len(at.origin[1]), len(at.origin[2]));
        u.table_base = Some(at);
        u.table_turn = 0;
    }
}

/// Moves the stock into the fixture picked to hold it ([`WorkholdingFields::hold`]), from the
/// setup the form's rows make (`params`, with that fixture still standing on the table): the one
/// that held it stands where it was, and every fixture on the table keeps its place against the
/// others. One that can't be worked out is left as it was, with the reason under it.
pub fn settle_holder(app: &SolveApp, f: &mut WorkholdingFields, params: &Value) {
    let Some(holder) = f.hold.take() else { return };
    let moved = match solidcraft_engine::cmd::manufacture_fixture_solids::hold_stock_in(&app.session, params, &holder) {
        Ok(moved) => moved,
        Err(why) => {
            f.hold_note = Some((holder, why));
            return;
        }
    };
    let len = |mm: f64| length_input::shown(&app.session.doc, mm);
    for u in f.uses.iter_mut() {
        let Some(w) = moved.iter().find(|w| w.use_id() == u.use_id()) else { continue };
        if !seated(&u.def) {
            u.at = w.at;
            continue;
        }
        match w.at {
            None => u.table = false,
            Some(at) => {
                u.table = true;
                (u.table_x, u.table_y, u.table_z) = (len(at.origin[0]), len(at.origin[1]), len(at.origin[2]));
                u.table_base = Some(at);
                u.table_turn = 0;
            }
        }
    }
}

/// Hands the engine the fixture library folder preference before each command, so Generate keeps
/// the tool clear of the setups' library fixtures (blank: none, and they are named unchecked).
pub(crate) fn sync_fixture_folder(session: &mut solidcraft_engine::Session, prefs: &crate::prefs::Prefs) {
    let folder = prefs.cam_fixture_library.trim();
    let folder = (!folder.is_empty()).then(|| folder.to_string());
    if session.cam_fixture_folder != folder {
        session.cam_fixture_folder = folder;
    }
}

#[cfg(test)]
#[path = "manufacture_workholding_tests.rs"]
mod tests;
