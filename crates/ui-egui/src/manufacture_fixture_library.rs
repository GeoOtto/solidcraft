//! The fixture library editor: the shop adds, changes and removes the vises, risers and plates in
//! its fixture library folder without writing the library file by hand (George, 2026-12-07:
//! "there should be a way for us to add fixtures and edit them without changing the code").
//!
//! The docked panel lists the library. Editing a fixture shows its model alone in the view (the
//! design is hidden, never changed); a click in the view picks a body or a face of the model, by
//! the row that was pressed last: which bodies are the fixed jaw, the moving jaw and the base,
//! the jaw face and floor the stock sits on, the holes of a spot another fixture mounts on.
//! Every measurement and every pick is the engine's (`cam.fixtures.pick`, `seat_from_faces`,
//! `station_from_holes`, on the model's exact faces); nothing here measures geometry.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use solidcraft_engine::cmd::manufacture_fixture_view::{ModelMeshes, model_meshes};
use solidcraft_engine::doc::manufacture::model::{FixtureDef, FixtureKind, FixturePart, Frame, ModelRef, PartRole, Seat, Slide};
use solidcraft_engine::geom::MeshGeom;
use solidcraft_theme::Tokens;

use crate::SolveApp;
use crate::gpu::GpuScene;
use crate::manufacture_fixture_hover::What;
use crate::manufacture_fixture_jaw_edit::{self as jaw_edit, Dims, JawEdit};
use crate::manufacture_fixture_rows::{self as fixture_rows, Asked, Fixture};
use crate::manufacture_rows as rows;
use crate::manufacture_setup_art as art;
use crate::manufacture_window::Form;
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;
use crate::viewport::Proj;

/// The kinds a fixture can be, in the Kind row's order.
const KINDS: [FixtureKind; 4] = [FixtureKind::Vise, FixtureKind::Plate, FixtureKind::Dovetail, FixtureKind::Custom];

fn kind_names() -> [&'static str; 4] {
    [tr!("ui.cam.fixlib_kind_vise"), tr!("ui.cam.fixlib_kind_plate"), tr!("ui.cam.fixlib_kind_dovetail"), tr!("ui.cam.fixlib_kind_custom")]
}

/// A picked face of the model: the body's name and the face's number in it.
pub type Face = (String, usize);

/// What a click in the view does while a fixture is edited.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    Nothing,
    /// Put the clicked body in a group (click it again to take it out, back to the base).
    Bodies(PartRole),
    JawFace,
    Floor,
    MovingFace,
    TopFace,
    Holes,
}

/// A fixture being edited.
#[derive(Clone, Debug)]
pub struct Edit {
    /// The fixture as it will be saved, but for the rows below.
    pub def: FixtureDef,
    /// Its entry's hash when editing began; `None` for a new fixture.
    pub was: Option<String>,
    pub name: String,
    /// What the shop calls it; empty for none.
    pub nickname: String,
    pub kind: usize,
    pub link: String,
    pub open_max: String,
    pub default: bool,
    /// The model's bodies and the group each is in.
    pub bodies: Vec<(String, PartRole)>,
    pub target: Target,
    pub jaw: Option<Face>,
    pub floor: Option<Face>,
    pub moving: Option<Face>,
    /// The fixed jaw is at the back of the machine (a Kurt), not toward the operator (a Chick).
    pub back: bool,
    pub top: Option<Face>,
    pub holes: Vec<Face>,
    /// What the last measurement or pick said: its answer in words, or why not.
    pub note: Option<Result<String, String>>,
    /// The view has been fitted to the model.
    fitted: bool,
    /// The jaw size as typed.
    pub dims: Dims,
    /// The jaw versions as typed.
    pub jaws: Vec<JawEdit>,
}

/// The Fixture library panel.
#[derive(Clone, Debug, Default)]
pub struct LibraryForm {
    pub folder: String,
    read: bool,
    /// Each fixture with its entry's hash and whether its fixed jaw is at the back.
    pub fixtures: Vec<(FixtureDef, String, Option<bool>)>,
    pub default_fixture: Option<String>,
    /// What the last read, save or removal said.
    pub note: Option<Result<String, String>>,
    /// The fixture Remove was pressed on once: pressed again, it is removed.
    pub remove_ask: Option<String>,
    pub new_kind: usize,
    pub edit: Option<Box<Edit>>,
    /// The fixtures saved from several pieces.
    pub saved: Vec<Saved>,
    /// What the list is searched for.
    pub find: String,
    /// The fixture whose nickname is being typed, by its id, and what is typed.
    pub renaming: Option<(String, String)>,
}

/// A fixture saved from several pieces, as the list shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub id: String,
    pub name: String,
    /// Its file's hash.
    pub hash: String,
    /// How many pieces it is built of.
    pub pieces: usize,
}

/// An engine refusal in the person's words: the command's name and parameter names taken off.
pub(crate) fn words(e: &str) -> String {
    let mut s = e.trim();
    while let Some((head, rest)) = s.split_once(": ") {
        let head = head.trim();
        // "invalid parameters for cam.x.y", a command id, a quoted name, or a bare parameter name.
        let name = !head.is_empty() && head.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '.');
        let code = head.starts_with('`') || name || head.starts_with("invalid parameters for ");
        if !code {
            break;
        }
        s = rest;
    }
    s.replace('`', "")
}

fn run(app: &mut SolveApp, id: &str, p: Value) -> Result<Value, String> {
    app.session.execute(id, &p).map_err(|e| words(&e.to_string()))
}

/// The open library form of this design's Manufacture panel.
fn form(app: &SolveApp) -> Option<&LibraryForm> {
    match app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id))?.form.as_ref()? {
        Form::Fixtures(f) => Some(f),
        _ => None,
    }
}

fn form_mut(app: &mut SolveApp) -> Option<&mut LibraryForm> {
    let on = app.session.document_id.clone();
    match app.manufacture.as_mut().filter(|w| w.is_on(&on))?.form.as_mut()? {
        Form::Fixtures(f) => Some(f),
        _ => None,
    }
}

/// The fixture being edited, when one is.
pub(crate) fn editing(app: &SolveApp) -> Option<&Edit> {
    form(app)?.edit.as_deref()
}

pub(crate) fn editing_mut(app: &mut SolveApp) -> Option<&mut Edit> {
    form_mut(app)?.edit.as_deref_mut()
}

/// The library folder the open panel shows.
pub(crate) fn folder(app: &SolveApp) -> String {
    form(app).map(|f| f.folder.clone()).unwrap_or_default()
}

/// Whether the view shows a fixture's model alone: the design's bodies are then not drawn.
pub(crate) fn model_alone(app: &SolveApp) -> bool {
    editing(app).is_some()
}

impl LibraryForm {
    /// Read the library again from `folder`.
    pub fn reload(&mut self, app: &mut SolveApp, folder: &str) {
        self.folder = folder.to_string();
        self.read = true;
        self.fixtures.clear();
        self.saved.clear();
        self.default_fixture = None;
        if folder.trim().is_empty() {
            return;
        }
        match run(app, "cam.fixtures.library", json!({ "folder": folder })) {
            Ok(a) => {
                let defs = a["fixtures"].as_array().cloned().unwrap_or_default();
                self.fixtures = defs
                    .into_iter()
                    .enumerate()
                    .filter_map(|(i, d)| {
                        let def: FixtureDef = serde_json::from_value(d).ok()?;
                        Some((def, a["hashes"][i].as_str()?.to_string(), a["fixed_jaw_back"][i].as_bool()))
                    })
                    .collect();
                self.default_fixture = a["default_fixture"].as_str().map(str::to_string);
                let skipped = a["problems"].as_array().map_or(0, Vec::len);
                if skipped > 0 {
                    self.note = Some(Err(format!("{} {skipped}", tr!("ui.cam.fix_library_skipped"))));
                }
            }
            Err(e) => self.note = Some(Err(e)),
        }
        // A library with none has no such folder: nothing to say.
        let Ok(built) = run(app, "cam.fixtures.built", json!({ "folder": folder })) else { return };
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        let fixtures = built["fixtures"].as_array().into_iter().flatten().enumerate();
        self.saved = fixtures
            .map(|(i, b)| Saved {
                id: text(&b["id"]),
                name: text(&b["name"]),
                hash: text(&built["hashes"][i]),
                pieces: b["pieces"].as_array().map_or(0, Vec::len),
            })
            .collect();
    }
}

/// A short id from a name: lower-case letters and digits, the rest dashes; never one `taken`.
pub(crate) fn id_from(name: &str, taken: &[&str]) -> String {
    let mut id = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            id.push(c.to_ascii_lowercase());
        } else if !id.ends_with('-') && !id.is_empty() {
            id.push('-');
        }
    }
    let id = id.trim_matches('-').to_string();
    let id = if id.is_empty() { "fixture".to_string() } else { id };
    if !taken.contains(&id.as_str()) {
        return id;
    }
    (2..).map(|n| format!("{id}-{n}")).find(|c| !taken.contains(&c.as_str())).unwrap_or(id)
}

impl Edit {
    /// Edit a fixture of the library; `bodies` are its model's.
    pub fn of(app: &SolveApp, def: &FixtureDef, was: Option<String>, back: Option<bool>, default: bool, bodies: &[String]) -> Edit {
        let role = |b: &String| {
            let in_part = def.parts.iter().find(|p| p.bodies.contains(b)).map(|p| p.role);
            let in_jaws = def.jaw_sets.iter().filter(|j| j.model.is_none()).find_map(|j| {
                if j.fixed_bodies.contains(b) {
                    Some(PartRole::FixedJaw)
                } else if j.moving_bodies.contains(b) {
                    Some(PartRole::MovingJaw)
                } else {
                    None
                }
            });
            in_part.or(in_jaws).unwrap_or(PartRole::Base)
        };
        Edit {
            def: def.clone(),
            was,
            name: def.name.clone(),
            nickname: def.nickname.clone().unwrap_or_default(),
            kind: KINDS.iter().position(|k| *k == def.kind).unwrap_or(0),
            link: def.proshop.clone().unwrap_or_default(),
            open_max: def.slide.map(|s| crate::length_input::shown(&app.session.doc, s.open_max)).unwrap_or_default(),
            default,
            bodies: bodies.iter().map(|b| (b.clone(), role(b))).collect(),
            target: Target::Nothing,
            jaw: None,
            floor: None,
            moving: None,
            back: back.unwrap_or(false),
            top: None,
            holes: Vec::new(),
            note: None,
            fitted: false,
            dims: Dims::of(&app.session.doc, def),
            jaws: def.jaw_sets.iter().map(|j| JawEdit::of(&app.session.doc, def, j)).collect(),
        }
    }

    /// The vise's own jaw parts: what a jaw version from its own file can take the place of.
    pub fn vise_jaws(&self) -> Vec<String> {
        self.bodies.iter().filter(|(_, r)| matches!(r, PartRole::FixedJaw | PartRole::MovingJaw)).map(|(b, _)| b.clone()).collect()
    }

    /// The fixture the rows make, ready to save.
    ///
    /// # Errors
    /// What is still missing, in the person's words.
    pub fn fixture(&self, app: &SolveApp) -> Result<FixtureDef, String> {
        let mut def = self.def.clone();
        def.name = self.name.trim().to_string();
        if def.name.is_empty() {
            return Err(tr!("ui.cam.fixlib_need_name").to_string());
        }
        let nickname = self.nickname.trim();
        def.nickname = (!nickname.is_empty()).then(|| nickname.to_string());
        def.kind = KINDS.get(self.kind).copied().unwrap_or(FixtureKind::Custom);
        let link = self.link.trim();
        def.proshop = (!link.is_empty()).then(|| link.to_string());
        // Bodies in a jaw set stay there; the rest are grouped into parts by what they are.
        let in_jaws =
            |b: &String| def.jaw_sets.iter().filter(|j| j.model.is_none()).any(|j| j.fixed_bodies.contains(b) || j.moving_bodies.contains(b));
        let group =
            |role: PartRole| -> Vec<String> { self.bodies.iter().filter(|(b, r)| *r == role && !in_jaws(b)).map(|(b, _)| b.clone()).collect() };
        let mut parts = Vec::new();
        for (name, role) in [("base", PartRole::Base), ("fixed jaw", PartRole::FixedJaw), ("moving jaw", PartRole::MovingJaw)] {
            let bodies = group(role);
            if !bodies.is_empty() {
                parts.push(FixturePart { name: name.to_string(), bodies, role });
            }
        }
        def.parts = parts;
        if def.kind == FixtureKind::Vise {
            let Some(slide) = def.slide else { return Err(tr!("ui.cam.fixlib_need_seat").to_string()) };
            let open_max = crate::length_input::eval(&app.session.doc, &self.open_max, solidcraft_engine::doc::expr::Kind::Length)
                .map_err(|_| tr!("ui.cam.fixlib_need_opening").to_string())?;
            def.slide = Some(Slide { open_max, ..slide });
            if !self.bodies.iter().any(|(_, r)| *r == PartRole::MovingJaw) {
                return Err(tr!("ui.cam.fixlib_need_moving").to_string());
            }
        } else if def.slide.is_some() && !self.bodies.iter().any(|(_, r)| *r == PartRole::MovingJaw) {
            def.slide = None;
        }
        let doc = &app.session.doc;
        self.dims.apply(doc, &mut def)?;
        def.jaw_sets = jaw_edit::jaw_sets(doc, &def, &self.jaws)?;
        if def.kind == FixtureKind::Plate && def.stations.is_empty() {
            return Err(tr!("ui.cam.fixlib_need_station").to_string());
        }
        Ok(def)
    }
}

/// The seat with the fixed jaw on the other side: its X the other way (half a turn about its Z).
fn turned(seat: Seat) -> Seat {
    let x = seat.frame.x_axis;
    Seat { frame: Frame { x_axis: [-x[0], -x[1], -x[2]], ..seat.frame }, ..seat }
}

fn face_json(f: &Face) -> Value {
    json!({"body": f.0, "face": f.1})
}

/// Measure the seat again from the picked faces, once the jaw face and the floor are picked.
fn measure_seat(app: &mut SolveApp, folder: &str, e: &mut Edit) {
    let (Some(jaw), Some(floor)) = (&e.jaw, &e.floor) else { return };
    let mut p = json!({"folder": folder, "path": e.def.model.path, "jaw": face_json(jaw), "floor": face_json(floor)});
    if let Some(m) = &e.moving {
        p["moving"] = face_json(m);
    }
    match run(app, "cam.fixtures.seat_from_faces", p) {
        Ok(a) => {
            let (Ok(seat), Ok(axis)) =
                (serde_json::from_value::<Seat>(a["seat"].clone()), serde_json::from_value::<[f64; 3]>(a["slide_axis"].clone()))
            else {
                e.note = Some(Err(tr!("ui.cam.fixlib_seat_failed").to_string()));
                return;
            };
            let doc = &app.session.doc;
            let len = |mm: f64| crate::length_input::shown(doc, mm);
            let mut said = format!("{} {}", tr!("ui.cam.fixlib_seat_found"), len(seat.jaw_height));
            if let Some(w) = seat.jaw_width {
                said.push_str(&format!(", {} {}", tr!("ui.cam.fixlib_seat_wide"), len(w)));
            }
            let opening = a["model_opening"].as_f64();
            if let Some(o) = opening {
                said.push_str(&format!(", {} {}", tr!("ui.cam.fixlib_seat_drawn_open"), len(o)));
            }
            e.def.seat = Some(if e.back { turned(seat) } else { seat });
            e.dims.measured(doc, &seat);
            let old = e.def.slide;
            let model_opening = opening.or(old.map(|s| s.model_opening)).unwrap_or(0.0);
            let open_max = old.map_or(model_opening, |s| s.open_max.max(model_opening));
            // The seat found is on the jaw's face: the self-centering row moves it to the middle.
            e.def.slide = Some(Slide { axis, model_opening, open_max, centering: false });
            // The most opening is never less than the model is drawn open; a typed one that is
            // (or none yet) starts again from what the model shows.
            let typed = crate::length_input::eval(doc, &e.open_max, solidcraft_engine::doc::expr::Kind::Length).ok();
            if open_max > 0.0 && typed.is_none_or(|t| t < open_max) {
                e.open_max = len(open_max);
            }
            e.note = Some(Ok(said));
        }
        Err(why) => e.note = Some(Err(why)),
    }
}

/// Work out a station from the picked top face and holes, and add it to the fixture's.
fn add_station(app: &mut SolveApp, folder: &str, e: &mut Edit) {
    let Some(top) = &e.top else { return };
    let holes: Vec<Value> = e.holes.iter().map(face_json).collect();
    match run(app, "cam.fixtures.station_from_holes", json!({"folder": folder, "path": e.def.model.path, "top": face_json(top), "holes": holes})) {
        Ok(a) => match serde_json::from_value::<Frame>(a["frame"].clone()) {
            Ok(frame) => {
                e.def.stations.push(frame);
                e.holes.clear();
                let warnings: Vec<&str> = a["warnings"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let said = format!("{} {}", tr!("ui.cam.fixlib_station_added"), e.def.stations.len());
                e.note = Some(if warnings.is_empty() { Ok(said) } else { Err(format!("{said}. {}", warnings.join(" "))) });
            }
            Err(_) => e.note = Some(Err(tr!("ui.cam.fixlib_station_failed").to_string())),
        },
        Err(why) => e.note = Some(Err(why)),
    }
}

/// What a click that met `body`'s face `face` (a `surface`: plane, round, other) does.
pub(crate) fn picked(app: &mut SolveApp, folder: &str, e: &mut Edit, body: &str, face: usize, surface: &str) {
    let flat = surface == "plane";
    let need_flat = || Some(Err(tr!("ui.cam.fixlib_need_flat").to_string()));
    match e.target {
        Target::Nothing => {}
        Target::Bodies(role) => {
            if let Some((_, r)) = e.bodies.iter_mut().find(|(b, _)| b == body) {
                *r = if *r == role { PartRole::Base } else { role };
            }
        }
        Target::JawFace | Target::Floor | Target::MovingFace if !flat => e.note = need_flat(),
        Target::JawFace => {
            e.jaw = Some((body.to_string(), face));
            e.target = if e.floor.is_none() { Target::Floor } else { Target::Nothing };
            measure_seat(app, folder, e);
        }
        Target::Floor => {
            e.floor = Some((body.to_string(), face));
            e.target = Target::Nothing;
            measure_seat(app, folder, e);
        }
        Target::MovingFace => {
            e.moving = Some((body.to_string(), face));
            e.target = Target::Nothing;
            measure_seat(app, folder, e);
        }
        Target::TopFace if !flat => e.note = need_flat(),
        Target::TopFace => {
            e.top = Some((body.to_string(), face));
            e.target = Target::Holes;
        }
        Target::Holes if surface != "round" => e.note = Some(Err(tr!("ui.cam.fixlib_need_round").to_string())),
        Target::Holes => {
            let hole = (body.to_string(), face);
            if let Some(i) = e.holes.iter().position(|h| *h == hole) {
                e.holes.remove(i);
            } else if e.holes.len() < 4 {
                e.holes.push(hole);
            }
        }
    }
}

/// Start a new fixture from a STEP file: copy it into the library folder and open it for editing.
fn new_from_model(app: &mut SolveApp, from: &str) {
    let Some((folder, kind, taken)) =
        form(app).map(|f| (f.folder.clone(), f.new_kind, f.fixtures.iter().map(|(d, _, _)| d.id.clone()).collect::<Vec<_>>()))
    else {
        return;
    };
    let kind = KINDS.get(kind).copied().unwrap_or(FixtureKind::Custom);
    let kind_word = serde_json::to_value(kind).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default();
    let copied = run(app, "cam.fixtures.import_model", json!({"folder": folder, "from": from, "kind": kind_word}));
    let edit = copied.map(|a| {
        let path = a["path"].as_str().unwrap_or_default().to_string();
        let bodies: Vec<String> = a["bodies"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(str::to_string)).collect();
        let file = path.rsplit('/').next().unwrap_or(&path);
        let name = file.rsplit_once('.').map_or(file, |(stem, _)| stem).to_string();
        let taken: Vec<&str> = taken.iter().map(String::as_str).collect();
        let def = FixtureDef {
            id: id_from(&name, &taken),
            name,
            kind,
            source: tr!("ui.cam.fixlib_source").to_string(),
            model: ModelRef { path, sha256: a["sha256"].as_str().unwrap_or_default().to_string() },
            parts: Vec::new(),
            slide: None,
            jaw_sets: Vec::new(),
            seat: None,
            mounts: Vec::new(),
            stations: Vec::new(),
            min_grip: None,
            dovetail: None,
            configs: Vec::new(),
            proshop: None,
            datums: Vec::new(),
            nickname: None,
        };
        Edit::of(app, &def, None, None, false, &bodies)
    });
    if let Some(f) = form_mut(app) {
        match edit {
            Ok(e) => {
                f.edit = Some(Box::new(e));
                f.note = None;
            }
            Err(why) => f.note = Some(Err(why)),
        }
    }
}

/// Open a library fixture for editing: its model's bodies are read first.
fn start_edit(app: &mut SolveApp, f: &mut LibraryForm, i: usize) {
    let Some((def, hash, back)) = f.fixtures.get(i).cloned() else { return };
    match run(app, "cam.fixtures.model_bodies", json!({"folder": f.folder, "path": def.model.path})) {
        Ok(a) => {
            let bodies: Vec<String> = a["bodies"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(str::to_string)).collect();
            let default = f.default_fixture.as_deref() == Some(def.id.as_str());
            f.edit = Some(Box::new(Edit::of(app, &def, Some(hash), back, default, &bodies)));
            f.note = None;
        }
        Err(why) => f.note = Some(Err(why)),
    }
}

/// The edit rows. True while the fixture stays open.
fn edit_rows(app: &mut SolveApp, ui: &mut egui::Ui, folder: &str, e: &mut Edit, saved: &mut Option<Result<String, String>>) -> bool {
    ui_kit::text(ui, &e.def.model.path, ui_kit::Text::Note("cam_fixlib_model"));
    ui_kit::text_row(ui, tr!("ui.cam.fixlib_nickname"), &mut e.nickname, tr!("ui.cam.fixlib_nickname_hint"));
    ui_kit::text_row(ui, tr!("ui.cam.fixlib_name"), &mut e.name, "");
    ui_kit::choice_row(ui, tr!("ui.cam.fixlib_kind"), "cam_fixlib_kind", &mut e.kind, &kind_names());
    let kind = KINDS.get(e.kind).copied().unwrap_or(FixtureKind::Custom);
    let arm = |ui: &mut egui::Ui, e: &mut Edit, label: &str, icon: &str, target: Target, done: bool| {
        let on = e.target == target;
        let text = if on {
            format!("{label}: {}", tr!("ui.cam.fixlib_click_now"))
        } else if done {
            format!("{label}: {}", tr!("ui.cam.fixlib_done"))
        } else {
            label.to_string()
        };
        if ui_kit::icon_label_button(ui, &text, icon, true, false).clicked() {
            e.target = if on { Target::Nothing } else { target };
        }
    };
    let count = |e: &Edit, role: PartRole| e.bodies.iter().filter(|(_, r)| *r == role).count();

    // Which bodies are what.
    ui_kit::text(ui, tr!("ui.cam.fixlib_jaws_heading"), ui_kit::Text::Heading("cam_fixlib_jaws_heading"));
    ui_kit::text(ui, tr!("ui.cam.fixlib_jaws_tip"), ui_kit::Text::Note("cam_fixlib_jaws_tip"));
    for (label, role) in [(tr!("ui.cam.fixlib_fixed"), PartRole::FixedJaw), (tr!("ui.cam.fixlib_moving"), PartRole::MovingJaw)] {
        let label = format!("{label} ({})", count(e, role));
        arm(ui, e, &label, "select", Target::Bodies(role), false);
    }
    ui_kit::value_row(ui, tr!("ui.cam.fixlib_base"), &count(e, PartRole::Base).to_string());

    // Where the stock sits.
    if kind != FixtureKind::Plate {
        ui_kit::text(ui, tr!("ui.cam.fixlib_seat_heading"), ui_kit::Text::Heading("cam_fixlib_seat_heading"));
        ui_kit::text(ui, tr!("ui.cam.fixlib_seat_tip"), ui_kit::Text::Note("cam_fixlib_seat_tip"));
        arm(ui, e, tr!("ui.cam.fixlib_jaw_face"), "select", Target::JawFace, e.jaw.is_some());
        arm(ui, e, tr!("ui.cam.fixlib_floor"), "select", Target::Floor, e.floor.is_some());
        if kind == FixtureKind::Vise {
            arm(ui, e, tr!("ui.cam.fixlib_moving_face"), "select", Target::MovingFace, e.moving.is_some());
        }
        if e.def.seat.is_some() {
            let sides = [tr!("ui.cam.fixlib_fixed_front"), tr!("ui.cam.fixlib_fixed_back")];
            let mut side = usize::from(e.back);
            ui_kit::choice_row(ui, tr!("ui.cam.fixlib_fixed_side"), "cam_fixlib_fixed_side", &mut side, &sides);
            if (side == 1) != e.back {
                e.back = side == 1;
                e.def.seat = e.def.seat.map(turned);
            }
            ui_kit::text(ui, tr!("ui.cam.fixlib_fixed_side_tip"), ui_kit::Text::Note("cam_fixlib_fixed_side_tip"));
        }
        if kind == FixtureKind::Vise {
            ui_kit::expr_row(ui, tr!("ui.cam.fixlib_open_max"), &mut e.open_max);
        }
        jaw_edit::dims_rows(ui, &mut e.dims, e.def.seat.is_some(), kind == FixtureKind::Vise && e.def.slide.is_some());
    }

    // Other jaws the vise takes.
    if kind == FixtureKind::Vise {
        let vise_jaws = e.vise_jaws();
        if let jaw_edit::Ask::AddFromFile = jaw_edit::version_rows(ui, &mut e.jaws, &vise_jaws) {
            app.pick_file(tr!("ui.cam.fixlib_version_add"), &["step", "stp"], |app, path| {
                if let Some(path) = path {
                    jaw_edit::add_from_file(app, &path);
                }
            });
        }
    }

    // Where other fixtures mount on it.
    if kind != FixtureKind::Vise || !e.def.stations.is_empty() {
        ui_kit::text(ui, tr!("ui.cam.fixlib_station_heading"), ui_kit::Text::Heading("cam_fixlib_station_heading"));
        ui_kit::text(ui, tr!("ui.cam.fixlib_station_tip"), ui_kit::Text::Note("cam_fixlib_station_tip"));
        ui_kit::value_row(ui, tr!("ui.cam.fixlib_stations"), &e.def.stations.len().to_string());
        arm(ui, e, tr!("ui.cam.fixlib_top_face"), "select", Target::TopFace, e.top.is_some());
        let holes = format!("{} ({})", tr!("ui.cam.fixlib_holes"), e.holes.len());
        arm(ui, e, &holes, "select", Target::Holes, false);
        if ui_kit::icon_label_button(ui, tr!("ui.cam.fixlib_station_add"), "plus", e.top.is_some() && !e.holes.is_empty(), false).clicked() {
            add_station(app, folder, e);
        }
        if !e.def.stations.is_empty() && ui_kit::icon_label_button(ui, tr!("ui.cam.fixlib_station_remove"), "delete", true, true).clicked() {
            e.def.stations.pop();
        }
    }

    // The ProShop record and the default.
    ui_kit::text(ui, tr!("ui.cam.fixlib_more_heading"), ui_kit::Text::Heading("cam_fixlib_more_heading"));
    ui_kit::text_row(ui, tr!("ui.cam.fixlib_link"), &mut e.link, "https://");
    if e.link.trim().starts_with("https://") && ui_kit::icon_label_button(ui, tr!("ui.cam.fixlib_link_open"), "", true, false).clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(e.link.trim()));
    }
    if ui_kit::checkbox_row(ui, "cam_fixlib_default", tr!("ui.cam.fixlib_default"), e.default) {
        e.default = !e.default;
    }
    match &e.note {
        Some(Ok(said)) => {
            ui_kit::text(ui, said, ui_kit::Text::Note("cam_fixlib_note"));
        }
        Some(Err(why)) => {
            ui_kit::text(ui, why, ui_kit::Text::Error("cam_fixlib_note_error"));
        }
        None => {}
    }
    let mut open = true;
    if ui_kit::icon_label_button(ui, tr!("ui.cam.fixlib_save"), "save", true, false).clicked() {
        let result = e.fixture(app).and_then(|def| {
            let name = def.name.clone();
            let p =
                json!({"folder": folder, "fixture": serde_json::to_value(&def).map_err(|x| x.to_string())?, "was": e.was, "make_default": e.default});
            run(app, "cam.fixtures.save", p).map(|_| format!("{} {name}", tr!("ui.cam.fixlib_saved")))
        });
        match result {
            Ok(said) => {
                *saved = Some(Ok(said));
                open = false;
            }
            Err(why) => e.note = Some(Err(why)),
        }
    }
    if ui_kit::icon_label_button(ui, tr!("ui.cam.fixlib_cancel"), "close", true, false).clicked() {
        open = false;
    }
    open
}

/// The list's groups, in its order: a word for the control channel and the kinds in it. The last
/// has the fixtures saved from several pieces.
const GROUPS: [(&str, &[FixtureKind]); 4] =
    [("vises", &[FixtureKind::Vise, FixtureKind::Dovetail]), ("risers", &[FixtureKind::Plate]), ("other", &[FixtureKind::Custom]), ("saved", &[])];

fn group_names() -> [&'static str; 4] {
    [tr!("ui.cam.fixlib_group_vises"), tr!("ui.cam.fixlib_group_risers"), tr!("ui.cam.fixlib_group_other"), tr!("ui.cam.fixlib_group_saved")]
}

/// The kind's own drawing, for a fixture whose picture isn't there.
fn stand_in(kind: FixtureKind) -> fn(&egui::Painter, egui::Rect) {
    match kind {
        FixtureKind::Vise | FixtureKind::Dovetail => art::vise,
        FixtureKind::Plate => art::riser,
        FixtureKind::Custom => art::clamp,
    }
}

/// What a line has room for beside a fixture's number: how far a vise opens, a riser's joint points.
fn detail(app: &SolveApp, def: &FixtureDef) -> String {
    match (def.slide, def.stations.len()) {
        (Some(s), _) if s.open_max > 0.0 => tr!("ui.cam.fixlib_opens", size = crate::length_input::shown(&app.session.doc, s.open_max).as_str()),
        (_, 0) => String::new(),
        (_, n) => tr!("ui.cam.fixlib_joints", count = n.to_string().as_str()),
    }
}

/// The search box, and the two buttons that say whether the list is pictures or lines.
fn find_row(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut LibraryForm) {
    let t = Tokens::get();
    let (row, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), ui_kit::row_height().max(t.control_height)), egui::Sense::hover());
    let switch = egui::Rect::from_min_max(egui::pos2(row.right() - 2.0 * row.height(), row.top()), row.max);
    let find = egui::Rect::from_min_max(row.min, egui::pos2(switch.left() - t.space_8, row.bottom()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(find), |ui| {
        ui_kit::search_field(ui, egui::Id::unique("cam_fixlib_find"), &mut f.find, tr!("ui.cam.fix_find_hint"));
    });
    ui.scope_builder(egui::UiBuilder::new().max_rect(switch), |ui| {
        let looks = [
            ui_kit::IconSegment { key: "pictures", icon: "grid", tip: tr!("ui.cam.fixlib_as_pictures").to_string() },
            ui_kit::IconSegment { key: "list", icon: "list", tip: tr!("ui.cam.fixlib_as_list").to_string() },
        ];
        let mut look = usize::from(!app.preferences.cam_fixture_pictures);
        if ui_kit::segmented_icons(ui, &mut look, &looks, &[]) {
            app.preferences.cam_fixture_pictures = look == 0;
        }
    });
}

/// What a fixture's menu offers.
fn menu(def: &FixtureDef, is_default: bool) -> Vec<ui_kit::Item> {
    let mut items = vec![
        ui_kit::Item::action("nickname", tr!("ui.cam.fixlib_rename"), "rename"),
        ui_kit::Item::action("edit", tr!("ui.cam.fixlib_edit"), "edit"),
    ];
    if !is_default {
        items.push(ui_kit::Item::action("default", tr!("ui.cam.fixlib_start_with"), "star"));
    }
    if link(def).is_some() {
        items.push(ui_kit::Item::action("proshop", tr!("ui.cam.fixlib_link_open"), "web"));
    }
    items.push(ui_kit::Item::action("remove", tr!("ui.cam.fixlib_remove"), "delete"));
    items
}

/// The fixture's ProShop page, when it has one a browser may open.
fn link(def: &FixtureDef) -> Option<&str> {
    def.proshop.as_deref().map(str::trim).filter(|l| l.starts_with("https://"))
}

/// What the rows under a fixture were answered with.
enum Answer {
    Nickname(String),
    Remove,
    Cancel,
}

/// Under a fixture's row: the nickname being typed, or whether to really remove it.
fn answer_rows(ui: &mut egui::Ui, def: &FixtureDef, renaming: &mut Option<(String, String)>, removing: bool) -> Option<Answer> {
    let mut answer = None;
    if let Some((_, typed)) = renaming.as_mut().filter(|(id, _)| *id == def.id) {
        let entered = ui_kit::focused_text_field(ui, typed, tr!("ui.cam.fixlib_nickname_hint"));
        ui.horizontal(|ui| {
            if ui_kit::icon_label_action(ui, tr!("ui.cam.fixlib_save"), Some("save"), true, true).clicked() || entered {
                answer = Some(Answer::Nickname(typed.trim().to_string()));
            }
            if ui_kit::icon_label_action(ui, tr!("ui.cam.fixlib_cancel"), None, true, false).clicked() {
                answer = Some(Answer::Cancel);
            }
        });
    } else if removing {
        ui_kit::text(ui, &tr!("ui.cam.fixlib_remove_ask", name = def.called()), ui_kit::Text::Note("cam_fixlib_remove_ask"));
        ui.horizontal(|ui| {
            if ui_kit::icon_label_button(ui, tr!("ui.cam.fixlib_remove"), "delete", true, true).clicked() {
                answer = Some(Answer::Remove);
            }
            if ui_kit::icon_label_action(ui, tr!("ui.cam.fixlib_cancel"), None, true, false).clicked() {
                answer = Some(Answer::Cancel);
            }
        });
    }
    answer
}

/// The list: its search box, a band for each group, and a new fixture's button.
fn list_rows(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut LibraryForm) {
    if f.folder.is_empty() {
        ui_kit::text(ui, tr!("ui.cam.fix_library_none"), ui_kit::Text::Note("cam_fixlib_none"));
        if ui_kit::icon_label_button(ui, tr!("ui.cam.fix_library_choose"), "folder", true, false).clicked() {
            crate::manufacture_workholding::choose_folder(app);
        }
        return;
    }
    find_row(app, ui, f);
    let big = app.preferences.cam_fixture_pictures;
    let finding = !f.find.trim().is_empty();
    let mut asked = None;
    let mut answered = None;
    let mut any = false;
    let mut renaming = f.renaming.take();
    for ((key, kinds), title) in GROUPS.into_iter().zip(group_names()) {
        let defs: Vec<(usize, &FixtureDef)> = f
            .fixtures
            .iter()
            .enumerate()
            .map(|(i, (def, _, _))| (i, def))
            .filter(|(_, def)| kinds.contains(&def.kind) && crate::manufacture_fixture_build::found_by(def, &f.find))
            .collect();
        let typed = f.find.trim().to_lowercase();
        let saved: Vec<&Saved> =
            if kinds.is_empty() { f.saved.iter().filter(|s| s.name.to_lowercase().contains(&typed)).collect() } else { Vec::new() };
        let count = defs.len() + saved.len();
        if count == 0 {
            continue;
        }
        any = true;
        // Found ones always show, whatever was folded.
        let id = egui::Id::unique("cam_fixlib_open").with(key);
        let open = ui.data_mut(|d| *d.get_persisted_mut_or_insert_with(id, || true));
        let name = format!("cam_fixlib_{key}");
        let count = count.to_string();
        let band = rows::Band {
            key: &name,
            title,
            detail: &count,
            open: (!finding).then_some(open),
            fold_help: tr!("ui.cam.fixlib_fold"),
            picked: false,
            end: 0.0,
        };
        let drawn = rows::band(ui, &band);
        if !finding && (drawn.folded || drawn.row.clicked()) {
            ui.data_mut(|d| d.insert_persisted(id, !open));
        }
        if !finding && !open {
            continue;
        }
        let library = defs.iter().map(|(_, def)| {
            let is_default = f.default_fixture.as_deref() == Some(def.id.as_str());
            Fixture {
                what: What::Library(def),
                stand_in: stand_in(def.kind),
                key: &def.id,
                name: def.called(),
                part: if def.called() == def.name { "" } else { &def.name },
                detail: detail(app, def),
                starred: is_default,
                menu: menu(def, is_default),
            }
        });
        let built = saved.iter().map(|s| Fixture {
            what: What::Saved { id: &s.id, hash: &s.hash },
            stand_in: art::saved,
            key: &s.id,
            name: &s.name,
            part: "",
            detail: tr!("ui.cam.fixlib_pieces", count = s.pieces.to_string().as_str()),
            starred: false,
            menu: Vec::new(),
        });
        let list: Vec<Fixture<'_>> = library.chain(built).collect();
        let pressed = fixture_rows::show(ui, &f.folder, big, &list, |ui, k| {
            let Some((i, def)) = defs.get(k) else { return };
            let removing = f.remove_ask.as_deref() == Some(def.id.as_str());
            if let Some(a) = answer_rows(ui, def, &mut renaming, removing) {
                answered = Some((*i, a));
            }
        });
        match pressed {
            Some(Asked::Open(k)) => asked = defs.get(k).map(|(i, _)| (*i, "edit".to_string())),
            Some(Asked::Menu(k, item)) => asked = defs.get(k).map(|(i, _)| (*i, item)),
            None => {}
        }
    }
    f.renaming = renaming;
    if !any {
        let why = if finding { tr!("ui.cam.fixlib_not_found") } else { tr!("ui.cam.fix_library_empty") };
        ui_kit::text(ui, why, ui_kit::Text::Note("cam_fixlib_empty"));
    }
    foot_row(app, ui, f);
    if let Some((i, item)) = asked {
        picked_in_menu(app, ui.ctx(), f, i, &item);
    }
    if let Some((i, answer)) = answered {
        answer_given(app, f, i, answer);
    }
}

/// Under the list: a new fixture from a STEP file, of the kind picked in the button's menu, and the
/// library's folder.
fn foot_row(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut LibraryForm) {
    ui.add_space(Tokens::get().space_8);
    let new = ui_kit::icon_label_button(ui, tr!("ui.cam.fixlib_new"), "plus", true, false);
    let kinds: Vec<ui_kit::Item> =
        kind_names().into_iter().enumerate().map(|(k, name)| ui_kit::Item::action(&k.to_string(), name, "import")).collect();
    if let Some(kind) = ui_kit::Menu::button_items(&new, &kinds).and_then(|item| item.id.parse().ok()) {
        f.new_kind = kind;
        app.pick_file(tr!("ui.cam.fixlib_new"), &["step", "stp"], |app, path| {
            if let Some(path) = path {
                new_from_model(app, &path);
            }
        });
    }
    let folder = ui_kit::icon_label_button(ui, tr!("ui.cam.fix_library_choose"), "folder", true, false);
    if folder.backing_on_hover_text(&f.folder).clicked() {
        crate::manufacture_workholding::choose_folder(app);
    }
}

/// Does what a fixture's menu, or a press on it, asked for.
fn picked_in_menu(app: &mut SolveApp, ctx: &egui::Context, f: &mut LibraryForm, i: usize, item: &str) {
    let Some((def, _, _)) = f.fixtures.get(i) else { return };
    f.remove_ask = None;
    f.renaming = None;
    match item {
        "edit" => start_edit(app, f, i),
        "nickname" => f.renaming = Some((def.id.clone(), def.nickname.clone().unwrap_or_default())),
        "default" => {
            let def = def.clone();
            save(app, f, i, &def, true);
        }
        "proshop" => {
            if let Some(link) = link(def) {
                ctx.open_url(egui::OpenUrl::new_tab(link));
            }
        }
        "remove" => f.remove_ask = Some(def.id.clone()),
        _ => {}
    }
}

/// Does what the rows under fixture `i` were answered with.
fn answer_given(app: &mut SolveApp, f: &mut LibraryForm, i: usize, answer: Answer) {
    f.renaming = None;
    f.remove_ask = None;
    let Some((mut def, hash, _)) = f.fixtures.get(i).cloned() else { return };
    match answer {
        Answer::Cancel => {}
        Answer::Nickname(typed) => {
            def.nickname = (!typed.is_empty()).then_some(typed);
            let is_default = f.default_fixture.as_deref() == Some(def.id.as_str());
            save(app, f, i, &def, is_default);
        }
        Answer::Remove => {
            f.note = Some(
                run(app, "cam.fixtures.remove", json!({"folder": f.folder, "id": def.id, "was": hash}))
                    .map(|_| format!("{} {}", tr!("ui.cam.fixlib_removed"), def.called())),
            );
            let folder = f.folder.clone();
            f.reload(app, &folder);
        }
    }
}

/// Saves `def` over fixture `i` of the library, and reads the library again.
fn save(app: &mut SolveApp, f: &mut LibraryForm, i: usize, def: &FixtureDef, make_default: bool) {
    let Some(was) = f.fixtures.get(i).map(|(_, hash, _)| hash.clone()) else { return };
    f.note = Some(serde_json::to_value(def).map_err(|e| e.to_string()).and_then(|fixture| {
        run(app, "cam.fixtures.save", json!({"folder": f.folder, "fixture": fixture, "was": was, "make_default": make_default}))
            .map(|_| format!("{} {}", tr!("ui.cam.fixlib_saved"), def.called()))
    }));
    let folder = f.folder.clone();
    f.reload(app, &folder);
}

/// Draw the panel. True while it stays open.
pub fn show(app: &mut SolveApp, ui: &mut egui::Ui, f: &mut LibraryForm) -> bool {
    let folder = crate::manufacture_fixture_view::library_folder(app, !f.read);
    let folder = if !f.read || f.folder != folder {
        let folder = crate::manufacture_fixture_view::settle_folder(app).map_or(folder, |(_, now)| now);
        f.reload(app, &folder);
        folder
    } else {
        folder
    };
    let mut open = true;
    if let Some(mut e) = f.edit.take() {
        let mut saved = None;
        if edit_rows(app, ui, &folder, &mut e, &mut saved) {
            f.edit = Some(e);
        } else {
            if saved.is_some() {
                f.note = saved;
            }
            f.reload(app, &folder);
        }
        return open;
    }
    ui_kit::text(ui, tr!("ui.cam.fixlib_heading"), ui_kit::Text::Heading("cam_fixlib_heading"));
    match &f.note {
        Some(Ok(said)) => {
            ui_kit::text(ui, said, ui_kit::Text::Note("cam_fixlib_said"));
        }
        Some(Err(why)) => {
            ui_kit::text(ui, why, ui_kit::Text::Error("cam_fixlib_error"));
        }
        None => {}
    }
    list_rows(app, ui, f);
    if ui_kit::icon_label_button(ui, tr!("ui.cam.fixlib_close"), "close", true, false).clicked() {
        open = false;
    }
    open
}

// ---- The model in the view ----

/// A model's meshes by its folder and path, worked out on a thread.
type Kept = (String, Option<Arc<Result<ModelMeshes, String>>>);

static MODEL: Mutex<Option<Kept>> = Mutex::new(None);
static BUSY: AtomicBool = AtomicBool::new(false);

fn model_key(folder: &str, path: &str) -> String {
    format!("{folder}\n{path}")
}

/// The edited fixture's model meshes, when they are in.
fn meshes(app: &SolveApp) -> Option<Arc<Result<ModelMeshes, String>>> {
    let e = editing(app)?;
    let key = model_key(&form(app)?.folder, &e.def.model.path);
    match MODEL.lock().ok()?.as_ref() {
        Some((k, done)) if *k == key => done.clone(),
        _ => None,
    }
}

/// Have the edited fixture's model meshed, on a thread, when it is not yet.
fn keep_meshes(app: &SolveApp, ctx: &egui::Context) {
    let Some((folder, path)) = editing(app).and_then(|e| Some((form(app)?.folder.clone(), e.def.model.path.clone()))) else { return };
    let key = model_key(&folder, &path);
    let Ok(mut kept) = MODEL.lock() else { return };
    if kept.as_ref().is_some_and(|(k, _)| *k == key) || BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    *kept = Some((key.clone(), None));
    drop(kept);
    let work = move || {
        let r = Arc::new(model_meshes(&PathBuf::from(&folder), &path, &|| false));
        if let Ok(mut kept) = MODEL.lock()
            && kept.as_ref().is_some_and(|(k, _)| *k == key)
        {
            *kept = Some((key, Some(r)));
        }
        BUSY.store(false, Ordering::Release);
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new().name("fixture model".into()).spawn(move || {
            work();
            ctx.request_repaint();
        });
        if spawned.is_err() {
            if let Ok(mut kept) = MODEL.lock() {
                *kept = None;
            }
            BUSY.store(false, Ordering::Release);
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ctx;
        work();
    }
}

/// What the model scene depends on while a fixture is edited, for its cache key.
pub(crate) fn scene_key(app: &SolveApp) -> Option<(usize, String)> {
    let e = editing(app)?;
    let at = meshes(app).map_or(0, |m| Arc::as_ptr(&m) as usize);
    Some((at, format!("{:?}{:?}{:?}{:?}{:?}{:?}", e.bodies, e.jaw, e.floor, e.moving, e.top, e.holes)))
}

/// The edited fixture's model into the scene: each body in its group's color (fixed jaw blue,
/// moving jaw orange, base grey), the picked faces green.
pub(crate) fn add_to_scene(app: &SolveApp, sc: &mut GpuScene) {
    let Some(e) = editing(app) else { return };
    let Some(answer) = meshes(app) else { return };
    let Ok(model) = answer.as_ref() else { return };
    let tk = Tokens::get();
    let rgb = |c: egui::Color32| [c.r(), c.g(), c.b(), 255];
    let base = sc.color(rgb(tk.body));
    // The labels' blue, orange and green: fixed jaw, moving jaw, picked faces.
    let fixed = sc.color(rgb(tk.library_highlights[3]));
    let moving = sc.color(rgb(tk.library_highlights[1]));
    let pick = sc.color(rgb(tk.library_highlights[2]));
    let edge = sc.color(rgb(tk.body_edge));
    let picks: Vec<&Face> = e.jaw.iter().chain(&e.floor).chain(&e.moving).chain(&e.top).chain(&e.holes).collect();
    for (name, m) in &model.bodies {
        let fill = match e.bodies.iter().find(|(b, _)| b == name).map(|(_, r)| *r) {
            Some(PartRole::FixedJaw) => fixed,
            Some(PartRole::MovingJaw) => moving,
            _ => base,
        };
        let mine: Vec<u32> = picks.iter().filter(|(b, _)| b == name).filter_map(|(_, f)| u32::try_from(*f).ok()).collect();
        for (t, face) in m.triangle_indices().iter().zip(&m.tri_face) {
            let color = if mine.contains(face) { pick } else { fill };
            for k in t {
                let i = *k as usize;
                if let (Some(p), Some(n)) = (m.positions.get(i), m.normals.get(i)) {
                    sc.tri(p.to_f32(), n.to_f32(), color);
                }
            }
        }
        for (ei, edge_points) in m.edges.iter().enumerate() {
            if m.shaded_edge_visible(ei) {
                for w in edge_points.windows(2) {
                    sc.line(w[0].to_f32(), w[1].to_f32(), edge, 1.3, false);
                }
            }
        }
    }
}

/// While a fixture is edited: keep its model meshed, fit the view to it once, say in the view's
/// corner what a click does now, and take a click in the view as a pick on the model.
pub(crate) fn view(app: &mut SolveApp, ui: &mut egui::Ui, painter: &egui::Painter, proj: &Proj) {
    if editing(app).is_none() {
        return;
    }
    keep_meshes(app, painter.ctx());
    let answer = meshes(app);
    let tokens = Tokens::get();
    let area = painter.clip_rect();
    let font = egui::TextStyle::Body.resolve(&painter.ctx().global_style());
    let at = area.left_top() + egui::vec2(12.0, 12.0);
    let (say, color) = match answer.as_deref() {
        None => (tr!("ui.cam.fixlib_reading").to_string(), tokens.text_dim),
        Some(Err(why)) => (words(why), tokens.error),
        Some(Ok(_)) => (target_words(editing(app).map_or(Target::Nothing, |e| e.target)).to_string(), tokens.text),
    };
    painter.text(at, egui::Align2::LEFT_TOP, say, font, color);
    let Some(Ok(model)) = answer.as_deref() else { return };
    let bounds = model.bodies.iter().fold(solidcraft_engine::geom::Aabb3::EMPTY, |all, (_, m)| all.union(&m.bounds()));
    if !bounds.is_empty()
        && let Some(e) = form_mut(app).and_then(|f| f.edit.as_mut())
        && !std::mem::replace(&mut e.fitted, true)
    {
        app.fit_bounds(bounds);
    }
    let clicked = ui.input(|i| i.pointer.primary_clicked().then(|| i.pointer.interact_pos()).flatten());
    let Some(p) = clicked.filter(|p| area.contains(*p) && !crate::shell::covered(app, *p)) else { return };
    let (origin, direction) = proj.ray(p);
    let Some((folder, path)) = editing(app).and_then(|e| Some((form(app)?.folder.clone(), e.def.model.path.clone()))) else { return };
    let ray = json!({"folder": folder, "path": path, "origin": [origin.x, origin.y, origin.z], "direction": [direction.x, direction.y, direction.z]});
    let hit = run(app, "cam.fixtures.pick", ray);
    let Some(mut e) = form_mut(app).and_then(|f| f.edit.take()) else { return };
    match hit {
        Ok(a) => {
            if let (Some(body), Some(face), Some(surface)) = (a["hit"]["body"].as_str(), a["hit"]["face"].as_u64(), a["hit"]["surface"].as_str()) {
                e.note = None;
                picked(app, &folder, &mut e, body, face as usize, surface);
            }
        }
        Err(why) => e.note = Some(Err(why)),
    }
    if let Some(f) = form_mut(app) {
        f.edit = Some(e);
    }
    ui.ctx().request_repaint();
}

/// What a click does now, in words.
fn target_words(t: Target) -> &'static str {
    match t {
        Target::Nothing => tr!("ui.cam.fixlib_view_idle"),
        Target::Bodies(PartRole::FixedJaw) => tr!("ui.cam.fixlib_view_fixed"),
        Target::Bodies(PartRole::MovingJaw) => tr!("ui.cam.fixlib_view_moving"),
        Target::Bodies(PartRole::Base) => tr!("ui.cam.fixlib_view_idle"),
        Target::JawFace => tr!("ui.cam.fixlib_view_jaw_face"),
        Target::Floor => tr!("ui.cam.fixlib_view_floor"),
        Target::MovingFace => tr!("ui.cam.fixlib_view_moving_face"),
        Target::TopFace => tr!("ui.cam.fixlib_view_top"),
        Target::Holes => tr!("ui.cam.fixlib_view_holes"),
    }
}

#[cfg(test)]
#[path = "manufacture_fixture_library_tests.rs"]
mod tests;
