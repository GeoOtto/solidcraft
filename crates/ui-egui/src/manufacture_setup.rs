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
    pub origin: Origin,
}

impl Placement {
    /// A new setup: the visible bodies, the design's axes, zero at [`NEW_ORIGIN`].
    pub fn new(bodies: Vec<String>, visible: impl Fn(&str) -> bool) -> Self {
        let part = bodies.iter().filter(|b| visible(b)).cloned().collect();
        Self { bodies, part, part_was: None, z: Some(PLUS_Z), x: Some(PLUS_X), axes_were: None, origin: NEW_ORIGIN }
    }

    /// An existing setup, as the program has it.
    pub fn edit(bodies: Vec<String>, setup: &Value) -> Self {
        let part: Vec<String> = setup["part_bodies"].as_array().into_iter().flatten().filter_map(|b| b.as_str().map(str::to_owned)).collect();
        let z = direction(&setup["wcs"]["z_axis"]);
        let x = direction(&setup["wcs"]["x_axis"]);
        Self { bodies, part: part.clone(), part_was: Some(part), z, x, axes_were: Some((z, x)), origin: Origin::AsSet }
    }

    /// The command fields these choices set: `part_bodies`, and `wcs`'s axes and `origin_at`.
    pub fn params(&self, wcs: &mut Map<String, Value>, p: &mut Map<String, Value>) -> Result<(), String> {
        if self.part.is_empty() {
            return Err(tr!("ui.cam.no_part_bodies").to_string());
        }
        if self.part_was.as_ref().is_none_or(|was| *was != self.part) {
            p.insert("part_bodies".into(), json!(self.part));
        }
        if self.axes_were.is_none_or(|was| was != (self.z, self.x))
            && let (Some(z), Some(x)) = (self.z, self.x)
        {
            wcs.insert("z_axis".into(), json!(DIRECTIONS[z].1));
            wcs.insert("x_axis".into(), json!(DIRECTIONS[x].1));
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

/// Which of [`DIRECTIONS`] a stored axis is, if any.
fn direction(v: &Value) -> Option<usize> {
    let a: Vec<f64> = v.as_array()?.iter().filter_map(Value::as_f64).collect();
    DIRECTIONS.iter().position(|(_, d)| a.len() == 3 && a.iter().zip(d).all(|(p, q)| (p - q).abs() < 1e-9))
}

/// The X directions square to tool axis `z`.
pub fn x_choices(z: usize) -> Vec<usize> {
    (0..DIRECTIONS.len()).filter(|i| i / 2 != z / 2).collect()
}

/// The first edge picked in `selection`, as an origin pick: its reference and where it was
/// clicked.
pub fn picked_edge(st: &solidcraft_engine::doc::ModelState, selection: &[Sel]) -> Option<(String, [f64; 3])> {
    selection.iter().find_map(|item| match item {
        Sel::Edge { body, index, point } => {
            let name = solidcraft_engine::doc::naming::edge_names(st.body(body)?).get(*index)?.clone();
            Some((crate::manufacture_operation_form::format_geometry_ref(body, &name), [point.x, point.y, point.z]))
        }
        _ => None,
    })
}

/// The Model section: one tick per body.
pub fn show_model(ui: &mut egui::Ui, f: &mut Placement) {
    heading(ui, "ui.cam.section_model", "cam_setup_model");
    let bodies = f.bodies.clone();
    for body in &bodies {
        let mut on = f.part.contains(body);
        if ui_kit::checkbox(ui, body, &mut on).changed() {
            if on {
                f.part.push(body.clone());
                f.part.sort_by_key(|b| bodies.iter().position(|x| x == b));
            } else {
                f.part.retain(|b| b != body);
            }
        }
    }
}

/// The Orientation section: the tool axis, then X among the directions square to it.
pub fn show_orientation(ui: &mut egui::Ui, f: &mut Placement) {
    heading(ui, "ui.cam.section_orientation", "cam_setup_orientation");
    let labels: Vec<String> = DIRECTIONS.iter().map(|(key, _)| solidcraft_ui_text::tr_by_id(key).to_string()).collect();
    let as_set = tr!("ui.cam.as_set").to_string();
    // A setup whose axes are not one of the six shows "As set" first until one is picked.
    let mut z_options: Vec<&str> = labels.iter().map(String::as_str).collect();
    let custom = f.z.is_none() || f.x.is_none();
    if custom {
        z_options.insert(0, &as_set);
    }
    let mut z_index = f.z.map_or(0, |z| z + usize::from(custom));
    if ui_kit::choice_row(ui, tr!("ui.cam.tool_axis"), "cam_setup_z", &mut z_index, &z_options).changed() {
        let z = z_index.checked_sub(usize::from(custom));
        if let Some(z) = z {
            f.z = Some(z);
            if f.x.is_none_or(|x| !x_choices(z).contains(&x)) {
                f.x = x_choices(z).first().copied();
            }
        }
    }
    let Some(z) = f.z else { return };
    let xs = x_choices(z);
    // An X that is not one of the four square to Z shows "As set" until one is picked (Bench Ben).
    let x_custom = f.x.is_none_or(|x| !xs.contains(&x));
    let mut x_options: Vec<&str> = xs.iter().map(|i| labels[*i].as_str()).collect();
    if x_custom {
        x_options.insert(0, &as_set);
    }
    let mut x_index = f.x.and_then(|x| xs.iter().position(|i| *i == x)).map_or(0, |i| i + usize::from(x_custom));
    if ui_kit::choice_row(ui, tr!("ui.cam.x_axis"), "cam_setup_x", &mut x_index, &x_options).changed()
        && let Some(i) = x_index.checked_sub(usize::from(x_custom))
    {
        f.x = xs.get(i).copied();
    }
}

/// The Origin section. Returns true when "Use selected edge" was pressed, for the caller to read
/// the selection.
pub fn show_origin(ui: &mut egui::Ui, f: &mut Placement, editing: bool) -> bool {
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
            3 => Origin::Picked(None),
            4 => Origin::Design,
            _ => Origin::AsSet,
        };
    }
    let mut pressed = false;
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
            pressed = ui_kit::action_row(ui, "cam_setup_origin_use", tr!("ui.cam.origin_use_selection"));
        }
        Origin::AsSet | Origin::Design => {}
    }
    pressed
}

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
}
