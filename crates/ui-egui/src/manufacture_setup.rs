//! The setup form's model, orientation and origin sections, in the order George sets a job up
//! (2026-12-06): the model, then the stock, then the fixture, then which way the part sits, then
//! where zero is, then the work offset. The engine works every point out from exact geometry
//! (`wcs.origin_at`); this file only gathers the choices.

use serde_json::{Map, Value, json};
use solidcraft_engine::Sel;

use crate::ui_kit;

/// The six directions an axis can point along, in design coordinates, with their labels.
pub const DIRECTIONS: [(&str, [f64; 3]); 6] = [
    ("ui.cam.dir_px", [1.0, 0.0, 0.0]),
    ("ui.cam.dir_nx", [-1.0, 0.0, 0.0]),
    ("ui.cam.dir_py", [0.0, 1.0, 0.0]),
    ("ui.cam.dir_ny", [0.0, -1.0, 0.0]),
    ("ui.cam.dir_pz", [0.0, 0.0, 1.0]),
    ("ui.cam.dir_nz", [0.0, 0.0, -1.0]),
];

const PLUS_Z: usize = 4;
const PLUS_X: usize = 0;

/// Where zero goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Origin {
    /// Left as the setup has it (an edit that does not touch it).
    #[default]
    AsSet,
    /// A point of the stock box: each axis 0 low, 1 middle, 2 high, in the WCS.
    Stock([usize; 3]),
    /// A point of the part's box.
    Model([usize; 3]),
    /// A picked corner or round edge: its reference and where it was clicked.
    Picked(Option<(String, [f64; 3])>),
    /// The design's own 0,0,0.
    Design,
}

/// What a new setup starts with: top of stock, front-left corner, until George picks the default.
pub const NEW_ORIGIN: Origin = Origin::Stock([0, 0, 2]);

/// What the next click in the view sets (George, 2026-12-07: "It should just let me select a
/// face"). The dropdowns stay as the fallback.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PickFor {
    /// A flat face's outward normal, or a straight edge, becomes the tool axis.
    #[default]
    ToolAxis,
    /// A flat face's normal or a straight edge, laid square to the tool axis, becomes X.
    X,
    /// A corner (an edge clicked near its end), a round edge's centre, or a flat face's height.
    Origin,
    /// A body clicked anywhere is added to the part to machine, or taken out when it is in
    /// (George, 2026-12-07: picked for him, but his to change). Stays armed for the next body.
    Part,
    /// A body or component clicked in the view or the Browser joins the stock, or is taken out
    /// when it is in (George, 2026-12-22). Stays armed for the next one.
    Stock,
}

/// The form's model, orientation and origin choices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placement {
    /// Every body of the design, and the ones ticked as the part.
    pub bodies: Vec<String>,
    pub part: Vec<String>,
    /// What the part bodies were when the form opened, so an edit sends them only when changed.
    pub part_was: Option<Vec<String>>,
    /// The tool axis and X directions (indices into [`DIRECTIONS`]); `None` keeps a setup's own
    /// axes when they are not one of the six.
    pub z: Option<usize>,
    pub x: Option<usize>,
    /// The axes the form opened with, so an edit sends them only when changed.
    pub axes_were: Option<(Option<usize>, Option<usize>)>,
    /// A picked tool axis or X that is not one of the six directions (design coordinates); it
    /// stands in for `z` / `x` while they are `None`.
    pub z_free: Option<[f64; 3]>,
    pub x_free: Option<[f64; 3]>,
    pub origin: Origin,
    /// What the next click in the view sets; `None` leaves clicks alone.
    pub pick: Option<PickFor>,
}

impl Placement {
    /// A new setup: the visible bodies, the design's axes, zero at [`NEW_ORIGIN`].
    pub fn new(bodies: Vec<String>, visible: impl Fn(&str) -> bool) -> Self {
        let part = bodies.iter().filter(|b| visible(b)).cloned().collect();
        let (z, x) = (Some(PLUS_Z), Some(PLUS_X));
        // A new setup takes its tool axis from the first face clicked.
        Self { bodies, part, part_was: None, z, x, axes_were: None, z_free: None, x_free: None, origin: NEW_ORIGIN, pick: Some(PickFor::ToolAxis) }
    }

    /// An existing setup, as the program has it.
    pub fn edit(bodies: Vec<String>, setup: &Value) -> Self {
        let part: Vec<String> = setup["part_bodies"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(str::to_owned)).collect();
        let z = direction(&setup["wcs"]["z_axis"]);
        let x = direction(&setup["wcs"]["x_axis"]);
        Self {
            bodies,
            part: part.clone(),
            part_was: Some(part),
            z,
            x,
            axes_were: Some((z, x)),
            z_free: None,
            x_free: None,
            origin: Origin::AsSet,
            pick: None,
        }
    }

    /// The command fields these choices set: `part_bodies`, and `wcs`'s axes and `origin_at`.
    pub fn params(&self, wcs: &mut Map<String, Value>, p: &mut Map<String, Value>) -> Result<(), String> {
        if self.part.is_empty() {
            return Err(tr!("ui.cam.no_part_bodies").to_string());
        }
        if self.part_was.as_ref().is_none_or(|was| *was != self.part) {
            p.insert("part_bodies".into(), json!(self.part));
        }
        let picked = self.z_free.is_some() || self.x_free.is_some();
        if (picked || self.axes_were.is_none_or(|was| was != (self.z, self.x)))
            && let (Some(z), Some(x)) = (self.z_dir(), self.x_dir())
        {
            wcs.insert("z_axis".into(), json!(z));
            wcs.insert("x_axis".into(), json!(x));
        }
        let sides = |s: &[usize; 3]| s.map(|i| ["min", "mid", "max"][i.min(2)]);
        let at = match &self.origin {
            Origin::AsSet => None,
            Origin::Stock(s) => Some(json!({"at": "stock", "x": sides(s)[0], "y": sides(s)[1], "z": sides(s)[2]})),
            Origin::Model(s) => Some(json!({"at": "model", "x": sides(s)[0], "y": sides(s)[1], "z": sides(s)[2]})),
            Origin::Picked(Some((geometry, near))) => Some(json!({"at": "point", "geometry": geometry, "near": near})),
            Origin::Picked(None) => return Err(tr!("ui.cam.origin_pick_first").to_string()),
            Origin::Design => Some(json!({"at": "design"})),
        };
        if let Some(at) = at {
            wcs.insert("origin_at".into(), at);
        }
        Ok(())
    }
}

impl Placement {
    /// [`Placement::toggle_part`] for a component's bodies: all of them join, or all are taken
    /// out when every one is in.
    pub fn toggle_parts(&mut self, bodies: &[String]) {
        let all_in = bodies.iter().all(|b| self.part.contains(b));
        for b in bodies {
            if self.part.contains(b) == all_in {
                self.toggle_part(b);
            }
        }
    }

    /// Ticks `body` as part of the part to machine, or unticks it when it is; the list keeps the
    /// design's body order.
    pub fn toggle_part(&mut self, body: &str) {
        if self.part.iter().any(|b| b == body) {
            self.part.retain(|b| b != body);
        } else if self.bodies.iter().any(|b| b == body) {
            self.part.push(body.to_owned());
            let bodies = &self.bodies;
            self.part.sort_by_key(|b| bodies.iter().position(|x| x == b));
        }
    }

    /// The tool axis as a direction, when known.
    pub fn z_dir(&self) -> Option<[f64; 3]> {
        self.z_free.or(self.z.map(|z| DIRECTIONS[z].1))
    }

    /// X as a direction, when known.
    pub fn x_dir(&self) -> Option<[f64; 3]> {
        self.x_free.or(self.x.map(|x| DIRECTIONS[x].1))
    }

    fn set_z(&mut self, d: [f64; 3]) {
        self.z = index_of(d);
        self.z_free = if self.z.is_some() { None } else { Some(d) };
    }

    fn set_x(&mut self, d: [f64; 3]) {
        self.x = index_of(d);
        self.x_free = if self.x.is_some() { None } else { Some(d) };
    }

    /// Turn the tool axis round; X stays square to it.
    pub fn flip_z(&mut self) {
        if let Some(z) = self.z_dir() {
            self.set_z(z.map(|c| -c));
        }
    }

    /// Turn X round.
    pub fn flip_x(&mut self) {
        if let Some(x) = self.x_dir() {
            self.set_x(x.map(|c| -c));
        }
    }

    /// Take one click in the view for what [`Placement::pick`] is waiting for, then wait for the
    /// next thing in George's order (tool axis, X, zero). The engine reads every direction and
    /// point from exact geometry.
    pub fn take_click(&mut self, st: &solidcraft_engine::doc::ModelState, item: &Sel) -> Result<(), String> {
        use solidcraft_engine::cmd::manufacture_pick::{Clicked, direction, x_for, x_square_to};
        let Some(want) = self.pick else { return Ok(()) };
        // Bodies are taken by the form, which can read a component's.
        if matches!(want, PickFor::Part | PickFor::Stock) {
            return Ok(());
        }
        let clicked = match item {
            Sel::Face { body, index, .. } => Clicked::Face { body, index: *index },
            Sel::Edge { body, index, point } => Clicked::Edge { body, index: *index, near: [point.x, point.y, point.z] },
            _ => return Err(tr!("ui.cam.pick_face_or_edge").to_string()),
        };
        match want {
            PickFor::ToolAxis => {
                let z = direction(st, clicked)?;
                self.set_z(z);
                if self.x_dir().and_then(|x| x_square_to(z, x)).is_none_or(|x| Some(x) != self.x_dir()) {
                    let x = x_for(z, self.x_dir()).ok_or_else(|| tr!("ui.cam.pick_no_x").to_string())?;
                    self.set_x(x);
                }
                self.pick = Some(PickFor::X);
            }
            PickFor::X => {
                let z = self.z_dir().ok_or_else(|| tr!("ui.cam.pick_tool_axis_first").to_string())?;
                let x = x_square_to(z, direction(st, clicked)?).ok_or_else(|| tr!("ui.cam.pick_x_along_z").to_string())?;
                self.set_x(x);
                self.pick = Some(PickFor::Origin);
            }
            PickFor::Part | PickFor::Stock => {}
            PickFor::Origin => {
                let (body, name) = match item {
                    Sel::Face { body, index, .. } => {
                        (body, solidcraft_engine::doc::naming::face_names(st.body(body).ok_or("no body")?).get(*index).cloned())
                    }
                    Sel::Edge { body, index, .. } => {
                        (body, solidcraft_engine::doc::naming::edge_names(st.body(body).ok_or("no body")?).get(*index).cloned())
                    }
                    _ => return Ok(()),
                };
                let name = name.ok_or_else(|| tr!("ui.cam.pick_face_or_edge").to_string())?;
                // A face takes zero's height only when flat and square to the tool axis: said at
                // the click, not at Save (Bench Ben).
                if let (Sel::Face { body, index, .. }, Some(z)) = (item, self.z_dir()) {
                    solidcraft_engine::cmd::manufacture_pick::zero_face(st, body, *index, z)?;
                }
                let at = match item {
                    Sel::Face { point, .. } | Sel::Edge { point, .. } => [point.x, point.y, point.z],
                    _ => [0.0; 3],
                };
                self.origin = Origin::Picked(Some((crate::manufacture_operation_form::format_geometry_ref(body, &name), at)));
                self.pick = None;
            }
        }
        Ok(())
    }
}

/// Which of [`DIRECTIONS`] direction `d` is, if any.
fn index_of(d: [f64; 3]) -> Option<usize> {
    DIRECTIONS.iter().position(|(_, e)| d.iter().zip(e).all(|(p, q)| (p - q).abs() < 1e-9))
}

/// Which of [`DIRECTIONS`] a stored axis is, if any.
fn direction(v: &Value) -> Option<usize> {
    let a: Vec<f64> = v.as_array()?.iter().filter_map(Value::as_f64).collect();
    DIRECTIONS.iter().position(|(_, d)| a.len() == 3 && a.iter().zip(d).all(|(p, q)| (p - q).abs() < 1e-9))
}

/// The X directions square to tool axis `z`.
pub fn x_choices(z: usize) -> Vec<usize> {
    (0..DIRECTIONS.len()).filter(|i| i / 2 != z / 2).collect()
}

/// The Part to machine section: the bodies picked for the setup (a new setup starts with every
/// body showing), one tick each, and Click in view to add or take out a body by clicking it.
pub fn show_model(ui: &mut egui::Ui, f: &mut Placement) {
    heading(ui, "ui.cam.section_part", "cam_setup_model");
    ui_kit::text(ui, tr!("ui.cam.part_note"), ui_kit::Text::Note("cam_setup_part_note"));
    let bodies = f.bodies.clone();
    for body in &bodies {
        let mut on = f.part.contains(body);
        ui.push_id(("cam_setup_part", body.as_str()), |ui| {
            if ui_kit::checkbox(ui, body, &mut on).changed() {
                f.toggle_part(body);
            }
        });
    }
    pick_row(ui, f, PickFor::Part);
}

/// The Orientation section: the tool axis, then X among the directions square to it.
pub fn show_orientation(ui: &mut egui::Ui, f: &mut Placement) {
    heading(ui, "ui.cam.section_orientation", "cam_setup_orientation");
    let labels: Vec<String> = DIRECTIONS.iter().map(|(key, _)| solidcraft_ui_text::tr_by_id(key).to_string()).collect();
    let as_set = tr!("ui.cam.as_set").to_string();
    // A setup whose axes are not one of the six shows "As set" first until one is picked.
    let mut z_options: Vec<&str> = labels.iter().map(String::as_str).collect();
    let as_picked = tr!("ui.cam.as_picked").to_string();
    let custom = f.z.is_none() || f.x.is_none();
    if custom {
        z_options.insert(0, if f.z_free.is_some() || f.x_free.is_some() { &as_picked } else { &as_set });
    }
    let mut z_index = f.z.map_or(0, |z| z + usize::from(custom));
    if ui_kit::choice_row(ui, tr!("ui.cam.tool_axis"), "cam_setup_z", &mut z_index, &z_options).changed() {
        let z = z_index.checked_sub(usize::from(custom));
        if let Some(z) = z {
            f.z = Some(z);
            f.z_free = None;
            if f.x.is_none_or(|x| !x_choices(z).contains(&x)) {
                f.x = x_choices(z).first().copied();
                f.x_free = None;
            }
        }
    }
    pick_row(ui, f, PickFor::ToolAxis);
    let Some(z) = f.z else {
        pick_row(ui, f, PickFor::X);
        return;
    };
    let xs = x_choices(z);
    // An X that is not one of the four square to Z shows "As set" until one is picked (Bench Ben).
    let x_custom = f.x.is_none_or(|x| !xs.contains(&x));
    let mut x_options: Vec<&str> = xs.iter().map(|i| labels[*i].as_str()).collect();
    if x_custom {
        x_options.insert(0, if f.x_free.is_some() { &as_picked } else { &as_set });
    }
    let mut x_index = f.x.and_then(|x| xs.iter().position(|i| *i == x)).map_or(0, |i| i + usize::from(x_custom));
    if ui_kit::choice_row(ui, tr!("ui.cam.x_axis"), "cam_setup_x", &mut x_index, &x_options).changed()
        && let Some(i) = x_index.checked_sub(usize::from(x_custom))
    {
        f.x = xs.get(i).copied();
        f.x_free = None;
    }
    pick_row(ui, f, PickFor::X);
}

/// "Click in view" (armed: the next click sets this) and, for an axis, "Flip".
pub(crate) fn pick_row(ui: &mut egui::Ui, f: &mut Placement, what: PickFor) {
    let (note, tip) = match what {
        PickFor::ToolAxis => (tr!("ui.cam.pick_tool_axis"), tr!("ui.cam.pick_tool_axis_tip")),
        PickFor::X => (tr!("ui.cam.pick_x"), tr!("ui.cam.pick_x_tip")),
        PickFor::Origin => (tr!("ui.cam.pick_origin"), tr!("ui.cam.pick_origin_tip")),
        PickFor::Part => (tr!("ui.cam.pick_part"), tr!("ui.cam.pick_part_tip")),
        PickFor::Stock => (tr!("ui.cam.pick_stock"), tr!("ui.cam.pick_stock_tip")),
    };
    let armed = f.pick == Some(what);
    ui.horizontal(|ui| {
        let look = if armed { ui_kit::Button::SmallSelected } else { ui_kit::Button::Small };
        if ui_kit::button(ui, tr!("ui.cam.click_in_view"), look).on_hover_text(tip).clicked() {
            f.pick = if armed { None } else { Some(what) };
        }
        let flip = match what {
            PickFor::ToolAxis => f.z_dir().is_some(),
            PickFor::X => f.x_dir().is_some(),
            PickFor::Origin | PickFor::Part | PickFor::Stock => false,
        };
        if flip && ui_kit::button(ui, tr!("ui.cam.flip"), ui_kit::Button::Small).on_hover_text(tr!("ui.cam.flip_tip")).clicked() {
            if what == PickFor::ToolAxis { f.flip_z() } else { f.flip_x() }
        }
    });
    if armed {
        ui_kit::text(ui, note, ui_kit::Text::Note("cam_setup_pick_note"));
    }
}

/// The Origin section.
pub fn show_origin(ui: &mut egui::Ui, f: &mut Placement, editing: bool) {
    heading(ui, "ui.cam.section_origin", "cam_setup_origin");
    ui_kit::text(ui, tr!("ui.cam.origin_fixed_note"), ui_kit::Text::Note("cam_origin_fixed_note"));
    let kinds = ["ui.cam.as_set", "ui.cam.origin_stock", "ui.cam.origin_model", "ui.cam.origin_picked", "ui.cam.origin_design"];
    let first = usize::from(!editing);
    let names: Vec<String> = kinds[first..].iter().map(|k| solidcraft_ui_text::tr_by_id(k).to_string()).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut kind: usize = match f.origin {
        Origin::AsSet => 0usize,
        Origin::Stock(_) => 1,
        Origin::Model(_) => 2,
        Origin::Picked(_) => 3,
        Origin::Design => 4,
    }
    .saturating_sub(first);
    if ui_kit::choice_row(ui, tr!("ui.cam.origin"), "cam_setup_origin_kind", &mut kind, &names).changed() {
        let sides = match &f.origin {
            Origin::Stock(s) | Origin::Model(s) => *s,
            _ => [0, 0, 2],
        };
        f.origin = match kind + first {
            1 => Origin::Stock(sides),
            2 => Origin::Model(sides),
            3 => {
                f.pick = Some(PickFor::Origin);
                Origin::Picked(None)
            }
            4 => Origin::Design,
            _ => Origin::AsSet,
        };
    }
    match &mut f.origin {
        Origin::Stock(sides) | Origin::Model(sides) => {
            let rows = [
                ("ui.cam.origin_x", "cam_setup_origin_x", ["ui.cam.side_left", "ui.cam.side_centre", "ui.cam.side_right"]),
                ("ui.cam.origin_y", "cam_setup_origin_y", ["ui.cam.side_front", "ui.cam.side_centre", "ui.cam.side_back"]),
                ("ui.cam.origin_z", "cam_setup_origin_z", ["ui.cam.side_bottom", "ui.cam.side_middle", "ui.cam.side_top"]),
            ];
            for (i, (label, id, options)) in rows.into_iter().enumerate() {
                let names: Vec<String> = options.iter().map(|k| solidcraft_ui_text::tr_by_id(k).to_string()).collect();
                let names: Vec<&str> = names.iter().map(String::as_str).collect();
                ui_kit::choice_row(ui, solidcraft_ui_text::tr_by_id(label), id, &mut sides[i], &names);
            }
        }
        Origin::Picked(pick) => {
            let shown = pick.as_ref().map_or_else(|| tr!("ui.cam.origin_none_picked").to_string(), |(r, _)| r.clone());
            ui_kit::value_row(ui, tr!("ui.cam.origin_point"), &shown);
        }
        Origin::AsSet | Origin::Design => {}
    }
    pick_row(ui, f, PickFor::Origin);
}

/// The "Zero is at" line: where zero goes, in words, as the view shows it.
pub fn show_origin_words(ui: &mut egui::Ui, words: Option<&str>) {
    if let Some(words) = words {
        ui_kit::value_row(ui, tr!("ui.cam.zero_is_at"), words);
    }
}

/// Where zero is, in words: "Stock: Top, Back, Left", "A corner of the part", ... (George,
/// 2026-12-07: the picker must say what point it is). `None` while it is left as set.
pub fn origin_words(f: &Placement, st: Option<&solidcraft_engine::doc::ModelState>) -> Option<String> {
    use solidcraft_engine::cmd::manufacture_pick::{Zero, zero_kind};
    let side = |key: &str| solidcraft_ui_text::tr_by_id(key).to_string();
    let boxed = |what: &str, s: &[usize; 3]| {
        let x = side(["ui.cam.side_left", "ui.cam.side_centre", "ui.cam.side_right"][s[0].min(2)]);
        let y = side(["ui.cam.side_front", "ui.cam.side_centre", "ui.cam.side_back"][s[1].min(2)]);
        let z = side(["ui.cam.side_bottom", "ui.cam.side_middle", "ui.cam.side_top"][s[2].min(2)]);
        tr!("ui.cam.origin_words", what = &side(what), z = &z, y = &y, x = &x).to_string()
    };
    match &f.origin {
        Origin::AsSet => None,
        Origin::Stock(s) => Some(boxed("ui.cam.origin_word_stock", s)),
        Origin::Model(s) => Some(boxed("ui.cam.origin_word_part", s)),
        Origin::Design => Some(tr!("ui.cam.origin_design").to_string()),
        Origin::Picked(None) => Some(tr!("ui.cam.origin_none_picked").to_string()),
        Origin::Picked(Some((r, _))) => Some(match st.and_then(|st| zero_kind(st, r)) {
            Some(Zero::Corner) => tr!("ui.cam.zero_corner").to_string(),
            Some(Zero::RoundCentre) => tr!("ui.cam.zero_round_centre").to_string(),
            Some(Zero::FaceHeight) => tr!("ui.cam.zero_face_height").to_string(),
            None => r.clone(),
        }),
    }
}

/// The setup the open form would make, drawn in the view: the stock as a see-through box (or
/// round bar) and zero as an X/Y/Z triad, updated as the form is typed in or a pick is hovered
/// (George, 2026-12-07). Display only; the engine works every point out.
pub(crate) fn paint(app: &crate::SolveApp, painter: &egui::Painter, proj: &crate::viewport::Proj) {
    use solidcraft_kernel::api::Vec3;
    let Some(crate::manufacture_window::Form::Setup(f)) = app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { return };
    let Some((_, Some(p))) = &f.preview else { return };
    let t = solidcraft_theme::Tokens::get();
    let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    let fill = t.accent.gamma_multiply(0.12);
    for face in &p.stock_faces {
        let pts: Option<Vec<egui::Pos2>> = face.iter().map(|q| proj.to_screen(v(*q))).collect();
        if let Some(pts) = pts
            && pts.len() >= 3
        {
            painter.add(egui::Shape::convex_polygon(pts, fill, egui::Stroke::NONE));
        }
    }
    let edge = egui::Stroke::new(1.5, t.accent);
    for [a, b] in &p.stock_edges {
        if let (Some(a), Some(b)) = (proj.to_screen(v(*a)), proj.to_screen(v(*b))) {
            painter.line_segment([a, b], edge);
        }
    }
    let Some(at) = proj.to_screen(v(p.origin)) else { return };
    for (dir, colour) in [(p.x, t.figure_axis_x), (p.y, t.figure_axis_y), (p.z, t.figure_axis_z)] {
        let tip = [p.origin[0] + dir[0], p.origin[1] + dir[1], p.origin[2] + dir[2]];
        let Some(b) = proj.to_screen(v(tip)) else { continue };
        let d = b - at;
        let l = d.length();
        if l.is_finite() && l > 0.5 {
            painter.arrow(at, d * (TRIAD / l), egui::Stroke::new(2.5, colour));
        }
    }
    painter.circle_filled(at, 4.0, t.sel_edge);
}

/// Length of the zero triad's arrows on screen, points.
const TRIAD: f32 = 48.0;

fn heading(ui: &mut egui::Ui, key: &str, id: &str) {
    ui.add_space(4.0);
    ui_kit::text(ui, solidcraft_ui_text::tr_by_id(key), ui_kit::Text::Heading(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn x_never_lies_along_the_tool_axis() {
        for (z, (_, zd)) in DIRECTIONS.iter().enumerate() {
            let xs = x_choices(z);
            assert_eq!(xs.len(), 4);
            for x in xs {
                let dot: f64 = zd.iter().zip(DIRECTIONS[x].1).map(|(a, b)| a * b).sum();
                assert_eq!(dot, 0.0, "{z} {x}");
            }
        }
    }

    #[test]
    fn a_clicked_body_joins_the_part_in_design_order_and_a_second_click_takes_it_out() {
        let mut f = Placement::new(vec!["Part".into(), "Insert".into(), "Vise".into()], |b| b == "Vise");
        assert_eq!(f.part, ["Vise"], "a new setup starts with the bodies showing");
        f.toggle_part("Insert");
        f.toggle_part("Part");
        assert_eq!(f.part, ["Part", "Insert", "Vise"]);
        f.toggle_part("Vise");
        assert_eq!(f.part, ["Part", "Insert"]);
        f.toggle_part("Gone");
        assert_eq!(f.part, ["Part", "Insert"], "a name the design doesn't have is never added");
        let (mut wcs, mut p) = (Map::new(), Map::new());
        f.params(&mut wcs, &mut p).unwrap();
        assert_eq!(p["part_bodies"], json!(["Part", "Insert"]));
    }

    #[test]
    fn a_new_setup_sends_its_part_axes_and_origin_and_an_edit_only_what_changed() {
        let mut f = Placement::new(vec!["Part".into(), "Vise".into()], |b| b == "Part");
        let (mut wcs, mut p) = (Map::new(), Map::new());
        f.params(&mut wcs, &mut p).unwrap();
        assert_eq!(p["part_bodies"], json!(["Part"]));
        assert_eq!(wcs["z_axis"], json!([0.0, 0.0, 1.0]));
        assert_eq!(wcs["origin_at"], json!({"at": "stock", "x": "min", "y": "min", "z": "max"}));

        let setup = json!({"part_bodies": ["Part"], "wcs": {"z_axis": [0.0, 0.0, 1.0], "x_axis": [1.0, 0.0, 0.0]}});
        f = Placement::edit(vec!["Part".into(), "Vise".into()], &setup);
        let (mut wcs, mut p) = (Map::new(), Map::new());
        f.params(&mut wcs, &mut p).unwrap();
        assert!(wcs.is_empty() && p.is_empty(), "{wcs:?} {p:?}");

        f.z = Some(5);
        f.x = Some(2);
        f.origin = Origin::Picked(None);
        assert!(f.params(&mut Map::new(), &mut Map::new()).is_err(), "a picked origin needs a pick");
        f.origin = Origin::Picked(Some(("Part::edge".into(), [1.0, 2.0, 3.0])));
        f.part.clear();
        assert!(f.params(&mut Map::new(), &mut Map::new()).is_err(), "a setup needs a part body");
        f.part = vec!["Part".into()];
        let (mut wcs, mut p) = (Map::new(), Map::new());
        f.params(&mut wcs, &mut p).unwrap();
        assert_eq!(wcs["z_axis"], json!([0.0, 0.0, -1.0]));
        assert_eq!(wcs["x_axis"], json!([0.0, 1.0, 0.0]));
        assert_eq!(wcs["origin_at"], json!({"at": "point", "geometry": "Part::edge", "near": [1.0, 2.0, 3.0]}));
    }

    #[test]
    fn a_setup_turned_some_other_way_keeps_its_axes() {
        let setup = json!({"part_bodies": ["Part"], "wcs": {"z_axis": [0.0, 0.6, 0.8], "x_axis": [1.0, 0.0, 0.0]}});
        let f = Placement::edit(vec!["Part".into()], &setup);
        assert_eq!((f.z, f.x), (None, Some(PLUS_X)));
        let mut wcs = Map::new();
        f.params(&mut wcs, &mut Map::new()).unwrap();
        assert!(!wcs.contains_key("z_axis"));
    }

    /// Clicks in the view set the tool axis, then X, then zero (George, 2026-12-07).
    #[test]
    fn clicks_set_the_tool_axis_then_x_then_zero() {
        use solidcraft_kernel::api::Vec3;
        let mut s = solidcraft_engine::Session::default();
        s.execute("solid.box", &json!({"length": 40, "width": 30, "height": 20, "body_name": "Part"})).unwrap();
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let normal = |i: usize| match solidcraft_kernel::face_surface(&b.body, i) {
            Some(solidcraft_kernel::FaceSurface::Plane { normal, .. }) => [normal.vec().x, normal.vec().y, normal.vec().z],
            _ => [0.0; 3],
        };
        let face_along = |d: [f64; 3]| (0..b.body.face_count()).find(|i| normal(*i) == d).unwrap();
        let face = |i: usize| Sel::Face { body: "Part".into(), index: i, point: Vec3::new(0.0, 0.0, 0.0) };
        let mut f = Placement::new(vec!["Part".into()], |_| true);
        assert_eq!(f.pick, Some(PickFor::ToolAxis), "a new setup waits for the tool axis");
        // The part stood on its end: the +X face up. X follows to a direction square to it.
        f.take_click(&st, &face(face_along([1.0, 0.0, 0.0]))).unwrap();
        assert_eq!((f.z, f.pick), (Some(0), Some(PickFor::X)));
        assert!(f.x.is_some_and(|x| x_choices(0).contains(&x)));
        // X out of the -Y face.
        f.take_click(&st, &face(face_along([0.0, -1.0, 0.0]))).unwrap();
        assert_eq!((f.x, f.pick), (Some(3), Some(PickFor::Origin)));
        f.flip_x();
        assert_eq!(f.x, Some(2));
        f.flip_z();
        assert_eq!((f.z, f.x), (Some(1), Some(2)), "X stays square to a flipped tool axis");
        // Zero on a face's height.
        let top = face_along([-1.0, 0.0, 0.0]);
        f.take_click(&st, &face(top)).unwrap();
        let name = solidcraft_engine::doc::naming::face_names(b)[top].clone();
        assert!(matches!(&f.origin, Origin::Picked(Some((r, _))) if *r == format!("Part::{name}")), "{:?}", f.origin);
        assert_eq!(f.pick, None);
        assert!(origin_words(&f, Some(&st)).is_some());
        let (mut wcs, mut p) = (Map::new(), Map::new());
        f.params(&mut wcs, &mut p).unwrap();
        assert_eq!(wcs["z_axis"], json!([-1.0, 0.0, 0.0]));
        assert_eq!(wcs["x_axis"], json!([0.0, 1.0, 0.0]));
        // X along the tool axis is refused, and nothing changes.
        f.pick = Some(PickFor::X);
        assert!(f.take_click(&st, &face(face_along([1.0, 0.0, 0.0]))).is_err());
        assert_eq!((f.x, f.pick), (Some(2), Some(PickFor::X)));
        assert!(f.take_click(&st, &Sel::Body { name: "Part".into() }).is_err());
    }
}
