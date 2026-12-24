//! The jaw rows of the fixture library editor: the vise's jaw size (height, width, self-centering)
//! typed, and its jaw versions (soft jaws, gripper jaws, dovetail jaws) added from their own STEP
//! files, named, told what they grip, where their floor is, and which of the vise's jaw plates
//! they take the place of (George, 2026-12-09: "an easy way to choose between one vise's
//! configurations, like the version with the soft jaws or with the DT jaws").
//!
//! Every value is typed in the document's units and kept as the person typed it; a value left as
//! it was keeps the saved one exactly (a seat measured from faces is never rounded by being shown
//! and read back). The engine checks the files and their bodies when the fixture is saved.

use serde_json::json;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind;
use solidcraft_engine::doc::manufacture::model::{DovetailRule, FixtureDef, Frame, JawGrip, JawSet, ModelRef, Seat};

use crate::SolveApp;
use crate::length_input;
use crate::ui_kit;

fn grip_names() -> [&'static str; 3] {
    [tr!("ui.cam.fixlib_grip_plain"), tr!("ui.cam.fixlib_grip_gripper"), tr!("ui.cam.fixlib_grip_dovetail")]
}

fn len(doc: &Document, mm: f64) -> String {
    length_input::shown(doc, mm)
}

fn deg(rad: f64) -> String {
    let text = format!("{:.4}", rad.to_degrees());
    let text = text.trim_end_matches('0').trim_end_matches('.');
    format!("{text} deg")
}

/// A typed length in mm, or why not with the row's name.
fn mm(doc: &Document, label: &str, text: &str) -> Result<f64, String> {
    length_input::eval(doc, text, Kind::Length).map_err(|e| format!("{label}: {e}"))
}

/// The vise's own jaw size, as typed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dims {
    pub jaw_height: String,
    pub jaw_width: String,
    pub centering: bool,
    /// The texts as they were shown first: unchanged, the saved values stay exactly.
    was: (String, String),
}

impl Dims {
    pub fn of(doc: &Document, def: &FixtureDef) -> Dims {
        let jaw_height = def.seat.map(|s| len(doc, s.jaw_height)).unwrap_or_default();
        let jaw_width = def.seat.and_then(|s| s.jaw_width).map(|w| len(doc, w)).unwrap_or_default();
        Dims { was: (jaw_height.clone(), jaw_width.clone()), jaw_height, jaw_width, centering: def.slide.is_some_and(|s| s.centering) }
    }

    /// Show a newly measured seat.
    pub fn measured(&mut self, doc: &Document, seat: &Seat) {
        *self = Dims { centering: self.centering, ..Dims::of(doc, &FixtureDef { seat: Some(*seat), ..empty_def() }) };
    }

    /// Put the typed size on the fixture's seat and slide.
    ///
    /// # Errors
    /// A row that does not read as a length, in the person's words.
    pub fn apply(&self, doc: &Document, def: &mut FixtureDef) -> Result<(), String> {
        if let Some(seat) = &mut def.seat {
            if self.jaw_height != self.was.0 {
                let h = mm(doc, tr!("ui.cam.fixlib_jaw_height"), &self.jaw_height)?;
                if h <= 0.0 {
                    return Err(format!("{}: {}", tr!("ui.cam.fixlib_jaw_height"), tr!("ui.cam.fixlib_more_than_zero")));
                }
                seat.jaw_height = h;
            }
            if self.jaw_width != self.was.1 {
                seat.jaw_width = if self.jaw_width.trim().is_empty() {
                    None
                } else {
                    let w = mm(doc, tr!("ui.cam.fixlib_jaw_width"), &self.jaw_width)?;
                    if w <= 0.0 {
                        return Err(format!("{}: {}", tr!("ui.cam.fixlib_jaw_width"), tr!("ui.cam.fixlib_more_than_zero")));
                    }
                    Some(w)
                };
            }
        }
        if let Some(slide) = &mut def.slide {
            if slide.centering != self.centering {
                def.seat = def.seat.map(|s| solidcraft_engine::cmd::manufacture_fixture_edit::seat_centered(s, slide, self.centering));
                slide.centering = self.centering;
            }
        }
        Ok(())
    }
}

/// One jaw version as typed.
#[derive(Clone, Debug, PartialEq)]
pub struct JawEdit {
    /// The set as saved (or as added): what the rows don't show is kept from it.
    pub set: JawSet,
    pub name: String,
    pub grip: usize,
    pub angle: String,
    pub height: String,
    pub width_min: String,
    pub width_max: String,
    /// The version has a floor and grip height of its own (a step jaw; always for gripper and
    /// dovetail jaws, whose bite is never guessed).
    pub own_seat: bool,
    /// How far its floor sits above the vise's floor.
    pub raise: String,
    pub seat_height: String,
    /// How far a gripper version's lips stand back from the jaw faces (blank: none).
    pub inset: String,
    /// Bodies of its own file and whether each rides the moving jaw. Empty for a version drawn in
    /// the vise's model (its parts stay as saved).
    pub bodies: Vec<(String, bool)>,
    /// Where its own file sits in the vise model's frame.
    pub at: [String; 3],
    /// The texts as first shown, to keep saved values exactly when unchanged.
    was: Vec<String>,
    /// The vise's seat when the version was opened: when the vise's seat is measured again or
    /// turned, a version whose rows were left alone follows it.
    base_was: Option<Seat>,
}

fn grip_index(g: &JawGrip) -> usize {
    match g {
        JawGrip::Plain => 0,
        JawGrip::Gripper => 1,
        JawGrip::Dovetail { .. } => 2,
    }
}

/// The vise's seat moved straight up `raise` with a grip height of `h`.
fn raised(base: &Seat, raise: f64, h: f64) -> Seat {
    let z = base.frame.z_axis;
    let o = base.frame.origin;
    Seat {
        frame: Frame { origin: [o[0] + z[0] * raise, o[1] + z[1] * raise, o[2] + z[2] * raise], ..base.frame },
        jaw_height: h,
        jaw_width: base.jaw_width,
    }
}

impl JawEdit {
    pub fn of(doc: &Document, def: &FixtureDef, set: &JawSet) -> JawEdit {
        let rule = match set.grips {
            JawGrip::Dovetail { rule } => Some(rule),
            _ => def.dovetail,
        };
        let raise = match (set.seat, def.seat) {
            (Some(s), Some(b)) => {
                let d = [s.frame.origin[0] - b.frame.origin[0], s.frame.origin[1] - b.frame.origin[1], s.frame.origin[2] - b.frame.origin[2]];
                len(doc, d[0] * b.frame.z_axis[0] + d[1] * b.frame.z_axis[1] + d[2] * b.frame.z_axis[2])
            }
            _ => len(doc, 0.0),
        };
        let seat_height = set.seat.or(def.seat).map(|s| len(doc, s.jaw_height)).unwrap_or_default();
        let at = set.frame.map_or([0.0; 3], |f| f.origin);
        let mut bodies: Vec<(String, bool)> = Vec::new();
        if set.model.is_some() {
            bodies.extend(set.fixed_bodies.iter().map(|b| (b.clone(), false)));
            bodies.extend(set.moving_bodies.iter().map(|b| (b.clone(), true)));
        }
        let mut e = JawEdit {
            set: set.clone(),
            name: set.name.clone(),
            grip: grip_index(&set.grips),
            angle: rule.map(|r| deg(r.angle)).unwrap_or_else(|| "45 deg".to_string()),
            height: rule.map(|r| len(doc, r.height)).unwrap_or_default(),
            width_min: rule.map(|r| len(doc, r.width_min)).unwrap_or_default(),
            width_max: rule.map(|r| len(doc, r.width_max)).unwrap_or_default(),
            own_seat: set.seat.is_some(),
            raise,
            seat_height,
            inset: set.grip_inset.map(|d| len(doc, d)).unwrap_or_default(),
            bodies,
            at: at.map(|v| len(doc, v)),
            was: Vec::new(),
            base_was: def.seat,
        };
        e.was = e.texts();
        e
    }

    /// A new version from its own file, with `bodies` read from it. Bodies named like a moving
    /// jaw start on the moving jaw, the rest on the fixed jaw; it takes the place of every jaw part
    /// of the vise until told otherwise.
    pub fn from_file(doc: &Document, def: &FixtureDef, model: ModelRef, bodies: &[String], vise_jaws: &[String]) -> JawEdit {
        let moving = |b: &str| {
            let b = b.to_lowercase();
            b.contains("mov") || b.ends_with('2')
        };
        let file = model.path.rsplit('/').next().unwrap_or(&model.path);
        let name = file.rsplit_once('.').map_or(file, |(stem, _)| stem).to_string();
        let set = JawSet {
            name,
            fixed_bodies: bodies.iter().filter(|b| !moving(b)).cloned().collect(),
            moving_bodies: bodies.iter().filter(|b| moving(b)).cloned().collect(),
            seat: None,
            grips: JawGrip::Plain,
            model: Some(model),
            frame: None,
            replaces: vise_jaws.to_vec(),
            grip_inset: None,
        };
        let mut e = JawEdit::of(doc, def, &set);
        // A new version has nothing saved to keep: every row is read.
        e.was.clear();
        e
    }

    fn texts(&self) -> Vec<String> {
        let mut t = vec![
            self.angle.clone(),
            self.height.clone(),
            self.width_min.clone(),
            self.width_max.clone(),
            self.raise.clone(),
            self.seat_height.clone(),
        ];
        t.extend(self.at.iter().cloned());
        t.push(self.grip.to_string());
        t.push(self.own_seat.to_string());
        t.push(self.inset.clone());
        t
    }

    fn changed(&self, i: usize, now: &[String]) -> bool {
        self.was.get(i) != now.get(i)
    }

    /// The set the rows make, on fixture `def`.
    ///
    /// # Errors
    /// What is missing or does not read, in the person's words.
    pub fn set(&self, doc: &Document, def: &FixtureDef) -> Result<JawSet, String> {
        let mut set = self.set.clone();
        set.name = self.name.trim().to_string();
        if set.name.is_empty() {
            return Err(tr!("ui.cam.fixlib_version_need_name").to_string());
        }
        let now = self.texts();
        let dt_changed = (0..4).any(|i| self.changed(i, &now)) || self.changed(9, &now);
        set.grips = match self.grip {
            1 => JawGrip::Gripper,
            2 if !dt_changed && matches!(self.set.grips, JawGrip::Dovetail { .. }) => self.set.grips,
            2 => {
                let angle = length_input::eval(doc, &self.angle, Kind::Angle).map_err(|e| format!("{}: {e}", tr!("ui.cam.fixlib_dt_angle")))?;
                let rule = DovetailRule {
                    angle,
                    height: mm(doc, tr!("ui.cam.fixlib_dt_height"), &self.height)?,
                    width_min: mm(doc, tr!("ui.cam.fixlib_dt_width_min"), &self.width_min)?,
                    width_max: mm(doc, tr!("ui.cam.fixlib_dt_width_max"), &self.width_max)?,
                };
                JawGrip::Dovetail { rule }
            }
            _ => JawGrip::Plain,
        };
        let own = self.own_seat || self.grip != 0;
        let seat_changed = (4..6).any(|i| self.changed(i, &now)) || self.changed(10, &now) || self.set.seat.is_none();
        let base_moved = def.seat.map(|b| b.frame) != self.base_was.map(|b| b.frame);
        set.seat = if !own {
            None
        } else if !seat_changed && !base_moved {
            self.set.seat
        } else if let (false, Some(saved), Some(was), Some(base)) = (seat_changed, self.set.seat, self.base_was, def.seat) {
            // The rows were left alone but the vise's seat moved: the same height above the new
            // floor, with the saved values exactly.
            let d = [
                saved.frame.origin[0] - was.frame.origin[0],
                saved.frame.origin[1] - was.frame.origin[1],
                saved.frame.origin[2] - was.frame.origin[2],
            ];
            let raise = d[0] * was.frame.z_axis[0] + d[1] * was.frame.z_axis[1] + d[2] * was.frame.z_axis[2];
            Some(raised(&base, raise, saved.jaw_height))
        } else {
            let Some(base) = def.seat else { return Err(tr!("ui.cam.fixlib_need_vise_seat").to_string()) };
            let raise = mm(doc, tr!("ui.cam.fixlib_version_raise"), &self.raise)?;
            let h = mm(doc, tr!("ui.cam.fixlib_version_height"), &self.seat_height)?;
            if h <= 0.0 {
                return Err(format!("{}: {}", tr!("ui.cam.fixlib_version_height"), tr!("ui.cam.fixlib_more_than_zero")));
            }
            Some(raised(&base, raise, h))
        };
        // The lips' set-back: kept exactly when its row is left alone; blank or 0 is none.
        if self.changed(11, &now) {
            set.grip_inset = if self.inset.trim().is_empty() {
                None
            } else {
                let d = mm(doc, tr!("ui.cam.fixlib_version_inset"), &self.inset)?;
                if d < 0.0 {
                    return Err(format!("{}: {}", tr!("ui.cam.fixlib_version_inset"), tr!("ui.cam.fixlib_zero_or_more")));
                }
                (d > 0.0).then_some(d)
            };
        }
        if set.model.is_some() {
            set.fixed_bodies = self.bodies.iter().filter(|(_, m)| !m).map(|(b, _)| b.clone()).collect();
            set.moving_bodies = self.bodies.iter().filter(|(_, m)| *m).map(|(b, _)| b.clone()).collect();
            if (6..9).any(|i| self.changed(i, &now)) {
                let mut o = [0.0; 3];
                for (v, text) in o.iter_mut().zip(&self.at) {
                    *v = mm(doc, tr!("ui.cam.fixlib_version_at"), text)?;
                }
                let frame = Frame { origin: o, ..self.set.frame.unwrap_or(Frame::IDENTITY) };
                set.frame = (frame != Frame::IDENTITY).then_some(frame);
            }
        }
        Ok(set)
    }
}

/// Every version's set, on fixture `def`.
///
/// # Errors
/// The first version's rows that don't make a set.
pub fn jaw_sets(doc: &Document, def: &FixtureDef, jaws: &[JawEdit]) -> Result<Vec<JawSet>, String> {
    jaws.iter().map(|j| j.set(doc, def)).collect()
}

fn empty_def() -> FixtureDef {
    FixtureDef {
        id: String::new(),
        name: String::new(),
        kind: solidcraft_engine::doc::manufacture::model::FixtureKind::Vise,
        source: String::new(),
        model: ModelRef { path: String::new(), sha256: String::new() },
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
    }
}

/// The jaw size rows, under the seat.
pub fn dims_rows(ui: &mut egui::Ui, dims: &mut Dims, has_seat: bool, vise: bool) {
    if has_seat {
        ui_kit::expr_row_as(ui, tr!("ui.cam.fixlib_jaw_height"), "cam_fixlib_jaw_height", &mut dims.jaw_height);
        ui_kit::expr_row_as(ui, tr!("ui.cam.fixlib_jaw_width"), "cam_fixlib_jaw_width", &mut dims.jaw_width);
    }
    if vise && ui_kit::checkbox_row(ui, "cam_fixlib_centering", tr!("ui.cam.fixlib_centering"), dims.centering) {
        dims.centering = !dims.centering;
    }
}

/// What the version rows ask of the editor.
pub enum Ask {
    Nothing,
    /// Pick a STEP file and add a version from it.
    AddFromFile,
}

/// The jaw version rows. `vise_jaws` are the vise's own jaw parts a version can take the place of.
pub fn version_rows(ui: &mut egui::Ui, jaws: &mut Vec<JawEdit>, vise_jaws: &[String]) -> Ask {
    ui_kit::text(ui, tr!("ui.cam.fixlib_versions_heading"), ui_kit::Text::Heading("cam_fixlib_versions_heading"));
    ui_kit::text(ui, tr!("ui.cam.fixlib_versions_tip"), ui_kit::Text::Note("cam_fixlib_versions_tip"));
    if jaws.is_empty() {
        ui_kit::text(ui, tr!("ui.cam.fixlib_versions_none"), ui_kit::Text::Note("cam_fixlib_versions_none"));
    }
    let sides = [tr!("ui.cam.fixlib_version_on_fixed"), tr!("ui.cam.fixlib_version_on_moving")];
    let mut remove = None;
    for (i, j) in jaws.iter_mut().enumerate() {
        ui.separator();
        ui_kit::text_row(ui, tr!("ui.cam.fixlib_version_name"), &mut j.name, "");
        if let Some(m) = &j.set.model {
            ui_kit::value_row(ui, tr!("ui.cam.fixlib_version_file"), &m.path);
        }
        ui_kit::choice_row(ui, tr!("ui.cam.fixlib_version_grips"), &format!("cam_fixlib_grips_{i}"), &mut j.grip, &grip_names());
        if j.grip == 2 {
            ui_kit::expr_row_as(ui, tr!("ui.cam.fixlib_dt_angle"), &format!("cam_fixlib_dt_angle_{i}"), &mut j.angle);
            ui_kit::expr_row_as(ui, tr!("ui.cam.fixlib_dt_height"), &format!("cam_fixlib_dt_height_{i}"), &mut j.height);
            ui_kit::expr_row_as(ui, tr!("ui.cam.fixlib_dt_width_min"), &format!("cam_fixlib_dt_wmin_{i}"), &mut j.width_min);
            ui_kit::expr_row_as(ui, tr!("ui.cam.fixlib_dt_width_max"), &format!("cam_fixlib_dt_wmax_{i}"), &mut j.width_max);
        }
        if j.grip == 0 {
            if ui_kit::checkbox_row(ui, &format!("cam_fixlib_own_seat_{i}"), tr!("ui.cam.fixlib_version_own_seat"), j.own_seat) {
                j.own_seat = !j.own_seat;
            }
        } else {
            ui_kit::text(ui, tr!("ui.cam.fixlib_version_seat_needed"), ui_kit::Text::Note("cam_fixlib_version_seat_needed"));
        }
        if j.own_seat || j.grip != 0 {
            ui_kit::expr_row_as(ui, tr!("ui.cam.fixlib_version_raise"), &format!("cam_fixlib_raise_{i}"), &mut j.raise);
            ui_kit::expr_row_as(ui, tr!("ui.cam.fixlib_version_height"), &format!("cam_fixlib_vheight_{i}"), &mut j.seat_height);
        }
        if j.grip == 1 {
            ui_kit::expr_row_as(ui, tr!("ui.cam.fixlib_version_inset"), &format!("cam_fixlib_inset_{i}"), &mut j.inset);
        }
        if j.set.model.is_some() {
            ui_kit::text(ui, tr!("ui.cam.fixlib_version_parts"), ui_kit::Text::Note("cam_fixlib_version_parts"));
            for (k, (body, moving)) in j.bodies.iter_mut().enumerate() {
                let mut side = usize::from(*moving);
                ui_kit::choice_row(ui, body, &format!("cam_fixlib_vbody_{i}_{k}"), &mut side, &sides);
                *moving = side == 1;
            }
            if !vise_jaws.is_empty() {
                ui_kit::text(ui, tr!("ui.cam.fixlib_version_replaces"), ui_kit::Text::Note("cam_fixlib_version_replaces"));
                for body in vise_jaws {
                    let on = j.set.replaces.contains(body);
                    if ui_kit::checkbox_row(ui, &format!("cam_fixlib_replaces_{i}_{body}"), body, on) {
                        if on {
                            j.set.replaces.retain(|b| b != body);
                        } else {
                            j.set.replaces.push(body.clone());
                        }
                    }
                }
            }
            ui_kit::text(ui, tr!("ui.cam.fixlib_version_at_tip"), ui_kit::Text::Note("cam_fixlib_version_at_tip"));
            for (axis, text) in ["X", "Y", "Z"].iter().zip(j.at.iter_mut()) {
                ui_kit::expr_row_as(ui, &format!("{} {axis}", tr!("ui.cam.fixlib_version_at")), &format!("cam_fixlib_at_{i}_{axis}"), text);
            }
        }
        if ui_kit::icon_label_button(ui, tr!("ui.cam.fixlib_version_remove"), "delete", true, true).clicked() {
            remove = Some(i);
        }
    }
    if let Some(i) = remove {
        jaws.remove(i);
    }
    ui.separator();
    if ui_kit::icon_label_button(ui, tr!("ui.cam.fixlib_version_add"), "import", true, false).clicked() {
        return Ask::AddFromFile;
    }
    Ask::Nothing
}

/// Add a version from the STEP file at `from` to the fixture being edited: the file is copied
/// into the library folder (or used where it is when already inside it) and its bodies read.
pub fn add_from_file(app: &mut SolveApp, from: &str) {
    let Some(folder) = crate::manufacture_fixture_library::editing(app).map(|_| crate::manufacture_fixture_library::folder(app)) else { return };
    let copied = app
        .session
        .execute("cam.fixtures.import_model", &json!({"folder": folder, "from": from, "kind": "vise"}))
        .map_err(|e| crate::manufacture_fixture_library::words(&e.to_string()));
    let added = copied.and_then(|a| {
        let model =
            ModelRef { path: a["path"].as_str().unwrap_or_default().to_string(), sha256: a["sha256"].as_str().unwrap_or_default().to_string() };
        let bodies: Vec<String> = a["bodies"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(str::to_string)).collect();
        let e = crate::manufacture_fixture_library::editing(app).ok_or_else(String::new)?;
        Ok(JawEdit::from_file(&app.session.doc, &e.def, model, &bodies, &e.vise_jaws()))
    });
    let Some(e) = crate::manufacture_fixture_library::editing_mut(app) else { return };
    match added {
        Ok(j) => {
            e.jaws.push(j);
            e.note = None;
        }
        Err(why) => e.note = Some(Err(why)),
    }
}
