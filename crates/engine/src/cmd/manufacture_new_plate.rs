//! A new fixture plate with the shop's pull stud holes in its bottom, made into the library ready
//! to pick (George, 2026-12-22: "to create a new fixture plate with the pull stud template in the
//! bottom").
//!
//! The holes are those of the shop's own FX 16 plate, measured 2026-12-23: on a 96 mm (3.780 in)
//! grid, the spacing of the studs on its risers and vises, each counterbored 0.630 in by 0.250 in
//! deep with a 0.3357 in hole to 0.750 in for the stud's thread. The plate is a STEP file like any
//! other fixture's, so it opens and is changed in Design.

use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use solidcraft_cam_fixture::{self as fixture};
use solidcraft_doc::manufacture::model::{FixtureDef, FixtureKind, FixturePart, FixtureUse, Frame, ModelRef, PartRole};
use solidcraft_kernel::{Body, BoolOp, ExportBody, ExportProduct, StepHeader, StepImport};
use solidcraft_math::Vec3;

use super::CommandSpec;
use super::manufacture_fixture_edit::{add_new, keep_model, safe_file_name};
use super::manufacture_fixture_solids::sha256_hex;
use super::manufacture_fixtures::read_library;
use crate::params::bad;
use crate::schema::manufacture_fixtures::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

/// Between two pull studs, mm.
pub const STUD_PITCH: f64 = 96.0;
/// The counterbore a stud's collar sits in: diameter and depth, mm.
const COLLAR: (f64, f64) = (16.0, 6.35);
/// The hole its thread is cut in: diameter and depth from the plate's bottom, mm.
const THREAD: (f64, f64) = (8.526, 19.05);
/// The most pull studs along one side of a plate.
const MOST: u32 = 12;
/// The largest plate, mm.
const LARGEST: f64 = 5000.0;
/// What the library says of where a plate made here came from: the start of its `source`.
pub(crate) const MADE_HERE: &str = "Made in Millmold: ";
/// The folder a plate that is only in the design names its model in: the library has none by that
/// name, and the file's name is the plate's sizes ([`recipe`]).
const IN_DESIGN_ONLY: &str = "new-plate/";
/// How many plates' models are kept between calls ([`made_from`]).
const MODELS_KEPT: usize = 16;
/// The plate's one body.
const BODY: &str = "Plate";

const NEW_PLATE: TypedContract<FixtureNewPlateParams> = TypedContract::new();
const TO_LIBRARY: TypedContract<FixturePlateToLibraryParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.fixtures.new_plate", "New Fixture Plate", crate::checked!("cam.fixtures.new_plate", new_plate))
        .icon("cam_fixture")
        .contract(&NEW_PLATE)
        .output(output_schema_for::<FixtureNewPlateMade>)
        .noundo()
        .doc_only()
        .params("folder; name; length, width, thickness (mm); studs_along?, studs_across? (2 each); in_design? (true: nothing is written to the library) → fixture: the plate"),
    CommandSpec::new(
        "cam.fixtures.plate_to_library",
        "Save Plate to the Library",
        crate::checked!("cam.fixtures.plate_to_library", plate_to_library),
    )
    .icon("cam_fixture")
    .contract(&TO_LIBRARY)
    .output(output_schema_for::<FixturePlateInLibrary>)
    .noundo()
    .doc_only()
    .params("folder; fixture: a plate made with in_design; component?: its component in the design, saved as it is there now → fixture: the library's, made?: its shapes' digest"),
];

/// The sizes and pull studs of a plate that is only in the design, as its model's path: the plate
/// is made again from them wherever it is read, so it needs no file.
fn recipe([length, width, thickness]: [f64; 3], along: u32, across: u32) -> String {
    format!("{IN_DESIGN_ONLY}{length}x{width}x{thickness} {along}x{across}.step")
}

/// Whether `def` is a plate made here that is not in the library.
#[must_use]
pub fn only_in_design(def: &FixtureDef) -> bool {
    def.kind == FixtureKind::Plate && is_recipe(&def.model)
}

pub(super) fn is_recipe(model: &ModelRef) -> bool {
    model.path.starts_with(IN_DESIGN_ONLY)
}

/// Whether `model` is a file of the library's folder: not a component of the design, nor a plate made
/// from its sizes.
pub(super) fn is_a_file(model: &ModelRef) -> bool {
    !is_recipe(model) && !super::manufacture_fixture_piece::is_in_design(model)
}

/// The STEP text of a plate that is only in the design, from its model's path ([`recipe`]).
pub(super) fn text_from(model: &ModelRef) -> std::result::Result<String, String> {
    let words = || format!("{:?} is not a new plate's sizes", model.path);
    let read = || {
        let (sizes, studs) = model.path.strip_prefix(IN_DESIGN_ONLY)?.strip_suffix(".step")?.split_once(' ')?;
        let sizes: Vec<f64> = sizes.split('x').map(|v| v.parse().ok()).collect::<Option<_>>()?;
        let (along, across) = studs.split_once('x')?;
        Some((<[f64; 3]>::try_from(sizes).ok()?, along.parse::<u32>().ok()?, across.parse::<u32>().ok()?))
    };
    let ([length, width, thickness], along, across) = read().ok_or_else(words)?;
    step_of(BODY, &[plate(length, width, thickness, along, across)?])
}

/// The model of a plate that is only in the design; `None` when `model` is a file's.
pub(super) fn made_from(model: &ModelRef) -> Option<std::result::Result<Arc<StepImport>, String>> {
    static MADE: Mutex<Vec<(String, Arc<StepImport>)>> = Mutex::new(Vec::new());
    if !is_recipe(model) {
        return None;
    }
    let kept = MADE.lock().ok().and_then(|k| k.iter().find(|(path, _)| *path == model.path).map(|(_, i)| i.clone()));
    if let Some(i) = kept {
        return Some(Ok(i));
    }
    let made = text_from(model).and_then(|text| solidcraft_kernel::step_import_shared(&text).map_err(|e| e.to_string()));
    if let (Ok(i), Ok(mut kept)) = (&made, MADE.lock()) {
        kept.push((model.path.clone(), i.clone()));
        let over = kept.len().saturating_sub(MODELS_KEPT);
        kept.drain(..over);
    }
    Some(made)
}

/// `bodies` as the text of a STEP file named `name`.
fn step_of(name: &str, bodies: &[Body]) -> std::result::Result<String, String> {
    step_named(name, bodies.iter().zip(body_names(bodies.len())))
}

/// Bodies with their names as the text of a STEP file named `name`.
pub(super) fn step_named<'a>(name: &str, bodies: impl Iterator<Item = (&'a Body, String)>) -> std::result::Result<String, String> {
    let bodies = bodies.map(|(body, name)| ExportBody { name, body, color: None }).collect();
    let product = ExportProduct { name: name.to_string(), bodies, children: Vec::new() };
    solidcraft_kernel::step_export_products(&[product], 0, &StepHeader { file_name: name.to_string(), ..StepHeader::default() })
        .map_err(|e| e.to_string())
}

/// What a plate's `count` bodies are called in its file.
fn body_names(count: usize) -> Vec<String> {
    if count == 1 { vec![BODY.into()] } else { (1..=count).map(|n| format!("{BODY} {n}")).collect() }
}

/// The middle of the bottom of each pull stud hole, on the plate's bottom, its middle at 0.
fn studs(along: u32, across: u32) -> Vec<Vec3> {
    let at = |i: u32, n: u32| (f64::from(i) - f64::from(n - 1) / 2.0) * STUD_PITCH;
    (0..along).flat_map(|i| (0..across).map(move |j| Vec3::new(at(i, along), at(j, across), 0.0))).collect()
}

/// Where the plate goes on a joint point, which is the middle of four studs: the middle of each
/// four of its own, the nearest to the plate's middle first.
fn mounts(along: u32, across: u32) -> Vec<Frame> {
    let at = |i: u32, n: u32| (f64::from(i) - f64::from(n) / 2.0 + 1.0) * STUD_PITCH;
    let mut out: Vec<[f64; 3]> = (0..along - 1).flat_map(|i| (0..across - 1).map(move |j| [at(i, along), at(j, across), 0.0])).collect();
    // The sort keeps the order of equals, so two PCs make the same plate.
    out.sort_by(|a, b| (a[0] * a[0] + a[1] * a[1]).total_cmp(&(b[0] * b[0] + b[1] * b[1])));
    out.into_iter().map(|origin| Frame { origin, x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }).collect()
}

/// The plate: its bottom on Z 0, its middle on X 0 Y 0.
///
/// # Errors
/// A plate the studs don't fit in, or the kernel's refusal, in words.
pub fn plate(length: f64, width: f64, thickness: f64, along: u32, across: u32) -> std::result::Result<Body, String> {
    if ![length, width, thickness].iter().all(|v| v.is_finite() && *v > 0.0 && *v <= LARGEST) {
        return Err("length, width and thickness must be more than 0".into());
    }
    if !(2..=MOST).contains(&along) || !(2..=MOST).contains(&across) {
        return Err(format!("a plate has 2 to {MOST} pull studs each way"));
    }
    for (size, n, side) in [(length, along, "length"), (width, across, "width")] {
        if f64::from(n - 1) * STUD_PITCH + COLLAR.0 >= size {
            return Err(format!("{n} pull studs don't fit in the {side}: they are 3.780 in (96 mm) apart"));
        }
    }
    if thickness <= COLLAR.1 {
        return Err("the plate must be thicker than the pull stud counterbores, 0.250 in (6.35 mm)".into());
    }
    let words = |e: solidcraft_kernel::KernelError| format!("the plate can't be made: {e}");
    let mut body =
        solidcraft_kernel::box_solid(Vec3::new(-length / 2.0, -width / 2.0, 0.0), Vec3::new(length / 2.0, width / 2.0, thickness)).map_err(words)?;
    let up = Vec3::new(0.0, 0.0, 1.0);
    for at in studs(along, across) {
        for (diameter, depth) in [COLLAR, THREAD] {
            // Starts under the plate, and goes out of its top when the plate is thinner than the hole.
            let deep = if depth < thickness { depth } else { thickness + 1.0 };
            let tool = solidcraft_kernel::cylinder(at - up, up, diameter / 2.0, deep + 1.0).map_err(words)?;
            body = solidcraft_kernel::boolean(&body, &tool, BoolOp::Cut).map_err(words)?.ok_or("the cut leaves nothing of the plate")?;
        }
    }
    Ok(body)
}

/// A library id made of `name`, not one of `taken`.
pub(super) fn id_for(name: &str, taken: &[&str]) -> String {
    let words: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { ' ' }).collect();
    let id = words.split_whitespace().collect::<Vec<_>>().join("-");
    let id: String = id.chars().take(40).collect();
    let id = id.trim_end_matches('-');
    FixtureUse::next_id(if id.is_empty() { "plate" } else { id }, taken)
}

fn new_plate(_s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.new_plate";
    let r: FixtureNewPlateParams = crate::schema::read(CMD, p)?;
    let name = r.name.trim();
    if name.is_empty() {
        return Err(bad(CMD, "give the plate a name"));
    }
    let library = match read_library(CMD, &r.folder, false) {
        Ok(read) => read.imported.library.fixtures,
        // One for this design only needs no library.
        Err(_) if r.in_design => Vec::new(),
        Err(e) => return Err(e),
    };
    if library.iter().any(|f| f.name.trim().eq_ignore_ascii_case(name)) {
        return Err(bad(CMD, format!("the library already has a fixture named {name:?}; give this one another name")));
    }
    let (along, across) = (r.studs_along.unwrap_or(2), r.studs_across.unwrap_or(2));
    let body = plate(r.length, r.width, r.thickness, along, across).map_err(|e| bad(CMD, e))?;
    let text = step_of(if r.in_design { BODY } else { name }, &[body]).map_err(|e| bad(CMD, e))?;
    let file = file_for(name).ok_or_else(|| bad(CMD, "give the plate a name with letters or digits"))?;
    let taken: Vec<&str> = library.iter().map(|f| f.id.as_str()).collect();
    let mut def = FixtureDef {
        id: id_for(name, &taken),
        name: name.to_string(),
        kind: FixtureKind::Plate,
        source: format!("{MADE_HERE}pull stud holes as on the shop's FX 16 plate"),
        model: ModelRef {
            path: if r.in_design { recipe([r.length, r.width, r.thickness], along, across) } else { format!("plates/{file}") },
            sha256: sha256_hex(text.as_bytes()),
        },
        parts: vec![FixturePart { name: "plate".into(), bodies: vec![BODY.into()], role: PartRole::Base }],
        slide: None,
        jaw_sets: Vec::new(),
        seat: None,
        mounts: mounts(along, across),
        stations: vec![Frame { origin: [0.0, 0.0, r.thickness], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }],
        min_grip: None,
        dovetail: None,
        configs: Vec::new(),
        proshop: None,
        datums: Vec::new(),
        nickname: None,
    };
    // Before the file is written: a refused plate leaves nothing behind.
    fixture::check_fixture(&def).map_err(|e| bad(CMD, e.to_string()))?;
    if !r.in_design {
        def.model.path = keep_model(CMD, Path::new(&r.folder), FixtureKind::Plate, &file, text.as_bytes())?.0;
        add_new(CMD, &r.folder, &def)?;
    }
    Ok(json!({ "fixture": def }))
}

/// The STEP file's name of the plate called `name`.
pub(super) fn file_for(name: &str) -> Option<String> {
    safe_file_name(Path::new(&format!("{}.step", name.replace(['/', '\\'], "_"))))
}

/// Puts a plate that was only in the design in the library, as it is in the design now (George,
/// 2026-12-24: "Only when I save it to the library").
fn plate_to_library(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.fixtures.plate_to_library";
    let r: FixturePlateToLibraryParams = crate::schema::read(CMD, p)?;
    let mut def: FixtureDef = serde_json::from_value(r.fixture).map_err(|e| bad(CMD, format!("`fixture`: {e}")))?;
    fixture::check_fixture(&def).map_err(|e| bad(CMD, format!("`fixture`: {e}")))?;
    if !only_in_design(&def) {
        return Err(bad(CMD, "`fixture`: this is not a plate that is only in the design"));
    }
    let library = read_library(CMD, &r.folder, false)?.imported.library.fixtures;
    // A name taken since the plate was made is numbered, never refused.
    let own = def.name.trim().to_string();
    let free = |n: &String| !library.iter().any(|f| f.name.trim().eq_ignore_ascii_case(n));
    def.name = std::iter::once(own.clone())
        .chain((2..=library.len() + 2).map(|k| format!("{own} ({k})")))
        .find(free)
        .ok_or_else(|| bad(CMD, format!("the library already has a fixture named {own:?}")))?;
    let taken: Vec<&str> = library.iter().map(|f| f.id.as_str()).collect();
    if taken.contains(&def.id.as_str()) {
        def.id = id_for(&def.name, &taken);
    }
    let (text, made) = match r.component {
        Some(component) => {
            let bodies = super::manufacture_fixture_piece::bodies_of(s, component).map_err(|e| bad(CMD, e))?;
            let (digest, _) = super::manufacture_fixture_piece::keep(bodies.clone()).map_err(|e| bad(CMD, e))?;
            def.parts = vec![FixturePart { name: "plate".into(), bodies: body_names(bodies.len()), role: PartRole::Base }];
            (step_of(&def.name, &bodies), Some(digest))
        }
        None => (text_from(&def.model), None),
    };
    let text = text.map_err(|e| bad(CMD, e))?;
    let file = file_for(&def.name).ok_or_else(|| bad(CMD, "give the plate a name with letters or digits"))?;
    def.model = ModelRef { path: format!("plates/{file}"), sha256: sha256_hex(text.as_bytes()) };
    fixture::check_fixture(&def).map_err(|e| bad(CMD, e.to_string()))?;
    def.model.path = keep_model(CMD, Path::new(&r.folder), FixtureKind::Plate, &file, text.as_bytes())?.0;
    add_new(CMD, &r.folder, &def)?;
    let mut out = json!({ "fixture": def });
    if let Some(made) = made {
        out["made"] = json!(made);
    }
    Ok(out)
}

#[cfg(test)]
#[path = "manufacture_new_plate_tests.rs"]
mod tests;
