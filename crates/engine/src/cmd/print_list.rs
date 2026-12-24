//! The numbered feature list saved from the model (cam-plan "Feature list from the model for
//! ProShop", 2026-12-21; Vera OK on #600): `print.features.save` writes the print's
//! `solidcraft-feature-list` v1 file with what a person decided on the print card, the model's
//! measured value and the op that checks each row; `print.check_op` stores a person's pick of
//! that op. The ProShop side (proshop-project #43) reads the file and makes its inspection rows.
//!
//! Which op checks a row, in order: the op a person picked on the card; else the last setup
//! whose operations name any face the row was measured on or its note was pointed at (an edge named by an operation counts
//! only for an edge row: a chamfer or a radius); else the one setup that holds the part; else
//! none. Op 30 (stock prep) is never suggested. A picked setup that is gone reads as no pick,
//! with a warning naming it.

use std::path::{Path, PathBuf};

use serde_json::Value;
use solidcraft_cam_sheet::features::{
    self as fl, Feature, FeatureKind, FeatureList, FeatureOp, FeaturePlace, FeatureStatus, PartId, PrintFile, PrintUnits,
};
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{Operation, Setup};
use solidcraft_doc::manufacture_print::{CheckOp, PrintAnnotation, PrintCandidate, PrintPlace, PrintRecord, PrintRow};

use super::CommandSpec;
use super::manufacture_toolpath::{RefKind, locate};
use super::print_accept::{limits_hold, standing};
use super::print_features::tidy;
use super::print_match::MM_PER_INCH;
use crate::params::bad;
use crate::schema::print_features::{PrintCheckOpParams, PrintCheckOpSet, PrintFeaturesSaveParams, PrintFeaturesSaved, PrintOpListed};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const SAVE: &str = "print.features.save";
const CHECK_OP: &str = "print.check_op";
const SAVE_CONTRACT: TypedContract<PrintFeaturesSaveParams> = TypedContract::new();
const CHECK_OP_CONTRACT: TypedContract<PrintCheckOpParams> = TypedContract::new();
/// Longest folder path taken.
const MAX_PATH_BYTES: usize = 1024;
/// The op `print.check_op` takes for final inspection.
const FINAL: &str = "final";
/// ProShop's stock-prep op, never suggested (proshop #20: its raw stock rows are left alone).
const STOCK_PREP_OP: u32 = 30;

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new(SAVE, "Save Print Feature List", crate::checked!("print.features.save", save))
        .icon("save")
        .noundo()
        .contract(&SAVE_CONTRACT)
        .output(output_schema_for::<PrintFeaturesSaved>)
        .params(
            "plane (the print's), folder? (default: the job's sheet folder, else the design's folder), overwrite? (false) → path, \
             saved_at (UTC), rows, written, left_off, without_op, warnings, design?, design_saved_at?. Writes \
             <part>_REV<rev>.features.json (solidcraft-feature-list v1): each balloon the print card keeps, accepted or not, \
             the model's value and the op that checks it. Never replaces a file unless overwrite. Not an edit: no undo step.",
        ),
    CommandSpec::new(CHECK_OP, "Pick Op to Check Print Callout", crate::checked!("print.check_op", check_op))
        .begins_edit()
        .icon("measure")
        .contract(&CHECK_OP_CONTRACT)
        .output(output_schema_for::<PrintCheckOpSet>)
        .params(
            "plane (the print's), row (balloon number), op: a setup id, \"final\" (final inspection) or null (back to the \
             suggestion) → row, check_op, op?. The op a person picks always wins on the feature list. One undo step.",
        ),
];

/// The op that checks a row, as the list writes it, and how it was found.
pub(super) struct OpFor {
    pub(super) op: Option<FeatureOp>,
    pub(super) final_inspection: bool,
    /// `picked`, `cut` (the last setup cutting its faces), `holds` (the one setup holding the
    /// part) or `none`.
    pub(super) how: &'static str,
    /// The setup's name, when there is one.
    pub(super) name: Option<String>,
    /// A picked setup that is gone, by id.
    pub(super) gone: Option<String>,
}

/// The op a person picked on the card, else the suggestion.
pub(super) fn op_for(s: &Session, row: &PrintRow) -> OpFor {
    let setups = &s.doc.manufacture.setups;
    match &row.check_op {
        Some(CheckOp::FinalInspection) => OpFor { op: None, final_inspection: true, how: "picked", name: None, gone: None },
        Some(CheckOp::Setup { id }) => match setups.iter().find(|x| &x.id == id) {
            Some(setup) => {
                OpFor { op: Some(FeatureOp::of(setup)), final_inspection: false, how: "picked", name: Some(setup.name.clone()), gone: None }
            }
            None => OpFor { gone: Some(id.clone()), ..suggested(s, row) },
        },
        Some(CheckOp::Unknown) | None => suggested(s, row),
    }
}

/// The op the rule suggests: the last setup cutting the row's faces, else the one holding the part.
pub(super) fn suggested(s: &Session, row: &PrintRow) -> OpFor {
    let none = OpFor { op: None, final_inspection: false, how: "none", name: None, gone: None };
    let Ok(st) = s.world_state() else {
        return none;
    };
    // The faces it was measured on, and the face a person pointed its note at.
    let mut faces = row.size.as_ref().and_then(|z| z.candidates.first()).map(|c| faces_of(&st, c)).unwrap_or_default();
    if let Some(f) = &row.pointed {
        let face = (f.body.clone(), f.index);
        if !faces.contains(&face) {
            faces.push(face);
        }
    }
    if faces.is_empty() {
        return none;
    }
    let edge_row = row.size.as_ref().is_some_and(|z| matches!(z.kind.as_str(), "chamfer" | "radius"));
    let fixtures = super::manufacture_fixture_piece::fixture_piece_bodies(s);
    let names: Vec<String> = st.bodies.iter().map(|b| b.name.clone()).filter(|n| !fixtures.contains(n)).collect();
    let candidates: Vec<&Setup> = s.doc.manufacture.setups.iter().filter(|x| FeatureOp::of(x).op_number != Some(STOCK_PREP_OP)).collect();
    let last_cut = candidates.iter().rev().find(|setup| {
        let bodies = part_bodies(setup, &names);
        setup.operations.iter().filter(|op| !op.suppressed).any(|op| cuts(&st, &bodies, op, &faces, edge_row))
    });
    if let Some(setup) = last_cut {
        return OpFor { op: Some(FeatureOp::of(setup)), final_inspection: false, how: "cut", name: Some(setup.name.clone()), gone: None };
    }
    let holding: Vec<&&Setup> =
        candidates.iter().filter(|setup| part_bodies(setup, &names).iter().any(|b| faces.iter().any(|(fb, _)| fb == b))).collect();
    match holding.as_slice() {
        [setup] => OpFor { op: Some(FeatureOp::of(setup)), final_inspection: false, how: "holds", name: Some(setup.name.clone()), gone: None },
        _ => none,
    }
}

/// A setup's part bodies: those it names, else every body but its fixtures.
fn part_bodies(setup: &Setup, names: &[String]) -> Vec<String> {
    if setup.part_bodies.is_empty() {
        names.iter().filter(|n| !setup.fixture_bodies.contains(n)).cloned().collect()
    } else {
        setup.part_bodies.clone()
    }
}

/// The model faces (body, index) a size was measured on, the ones a stored face name still finds
/// first (a renumbered model), else by index.
fn faces_of(st: &ModelState, cand: &PrintCandidate) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    for f in &cand.faces {
        let Some(b) = st.body(&f.body) else { continue };
        let by_name = f.name.as_deref().and_then(|n| solidcraft_doc::naming::face_names(b).iter().position(|m| m == n));
        let face = (f.body.clone(), by_name.unwrap_or(f.index));
        if !out.contains(&face) {
            out.push(face);
        }
    }
    // A hole found by its centre has no face kept: its round faces through that centre.
    if out.is_empty()
        && matches!(cand.what.as_str(), "hole" | "diameter")
        && let Some(at) = cand.at.first()
    {
        out = super::print_accept::round_faces_at(st, cand.size / 2.0, *at);
    }
    out
}

/// Whether an operation names any of `faces`: a face, hole or floor it picked, or (an edge row
/// only) an edge of one of them.
fn cuts(st: &ModelState, bodies: &[String], op: &Operation, faces: &[(String, usize)], edge_row: bool) -> bool {
    let Ok(kind) = serde_json::to_value(&op.kind) else {
        return false;
    };
    let mut face_refs = Vec::new();
    let mut edge_refs = Vec::new();
    refs_in(&kind, &mut face_refs, &mut edge_refs);
    let hit_face =
        face_refs.iter().any(|r| locate(st, bodies, r, RefKind::Face).is_ok_and(|(b, i)| faces.iter().any(|(fb, fi)| *fb == b.name && *fi == i)));
    hit_face
        || (edge_row
            && edge_refs.iter().any(|r| {
                locate(st, bodies, r, RefKind::Edge)
                    .is_ok_and(|(b, e)| b.body.topology().edge_faces(e).into_iter().any(|f| faces.iter().any(|(fb, fi)| *fb == b.name && *fi == f)))
            }))
}

/// The geometry refs an operation's strategy names, by the field that holds them: `faces`,
/// `holes` and `face` are faces, `edges` are edges. Read off the saved shape, so a strategy added
/// later is read the same way.
fn refs_in(v: &Value, faces: &mut Vec<String>, edges: &mut Vec<String>) {
    match v {
        Value::Object(map) => {
            for (key, item) in map {
                let into = match key.as_str() {
                    "faces" | "holes" | "face" => Some(&mut *faces),
                    "edges" => Some(&mut *edges),
                    _ => None,
                };
                match (into, item) {
                    (Some(list), Value::String(r)) => list.push(r.clone()),
                    (Some(list), Value::Array(items)) => list.extend(items.iter().filter_map(Value::as_str).map(str::to_owned)),
                    _ => refs_in(item, faces, edges),
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|item| refs_in(item, faces, edges)),
        _ => {}
    }
}

/// How the op is said on the card and in warnings: `OP50`, else the setup's name.
pub(super) fn op_words(op: &FeatureOp, name: Option<&str>) -> String {
    match (op.op_number, name) {
        (Some(n), _) => format!("OP{n}"),
        (None, Some(name)) => name.to_owned(),
        (None, None) => op.setup_id.clone(),
    }
}

/// The op as `print.rows` lists it.
pub(super) fn listed_op(found: &OpFor) -> Option<PrintOpListed> {
    let op = found.op.as_ref()?;
    Some(PrintOpListed { setup: op.setup_id.clone(), op_number: op.op_number, words: op_words(op, found.name.as_deref()), how: found.how.to_owned() })
}

fn check_op(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintCheckOpParams = crate::schema::read(CHECK_OP, p)?;
    let index = s
        .doc
        .manufacture
        .prints
        .iter()
        .position(|r| r.plane == request.plane)
        .ok_or_else(|| bad(CHECK_OP, format!("no print on annotation plane {}", request.plane)))?;
    let pick = match request.op.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(FINAL) => Some(CheckOp::FinalInspection),
        Some(id) => {
            if !s.doc.manufacture.setups.iter().any(|x| x.id == id) {
                return Err(bad(CHECK_OP, format!("there is no setup {id:?}")));
            }
            Some(CheckOp::Setup { id: id.to_owned() })
        }
    };
    let row_at = s.doc.manufacture.prints[index]
        .rows
        .iter()
        .position(|r| r.number == request.row)
        .ok_or_else(|| bad(CHECK_OP, format!("F{} is not a row of this print", request.row)))?;
    super::manufacture::manufacture(s).prints[index].rows[row_at].check_op = pick.clone();
    let row = s.doc.manufacture.prints[index].rows[row_at].clone();
    let found = op_for(s, &row);
    let reply = PrintCheckOpSet {
        row: request.row,
        check_op: match &pick {
            None | Some(CheckOp::Unknown) => None,
            Some(CheckOp::FinalInspection) => Some(FINAL.to_owned()),
            Some(CheckOp::Setup { id }) => Some(id.clone()),
        },
        op: listed_op(&found),
        final_inspection: found.final_inspection,
    };
    serde_json::to_value(reply).map_err(|e| EngineError::Other(e.to_string()))
}

/// The decimal places a length turned into the other unit is listed to, as the app shows sizes.
const TURNED_PLACES_INCH: u32 = 4;
const TURNED_PLACES_MM: u32 = 3;

/// A row's lengths from the unit it was read in to the list's. An angle stays degrees, and the
/// number of a note, a finish or a row of no known kind is no length.
fn in_units(f: &mut Feature, from: PrintUnits, to: PrintUnits) {
    let scale = |u| if u == PrintUnits::Inches { MM_PER_INCH } else { 1.0 };
    let by = scale(from) / scale(to);
    if let Some(v) = f.gdt.as_mut().and_then(|g| g.tolerance.as_mut()) {
        *v = tidy(*v * by);
    }
    if matches!(f.kind, FeatureKind::Angle | FeatureKind::Finish | FeatureKind::Note | FeatureKind::Other) {
        return;
    }
    for v in [&mut f.nominal, &mut f.upper, &mut f.lower, &mut f.default_upper, &mut f.default_lower].into_iter().flatten() {
        *v = tidy(*v * by);
    }
    f.places = f.places.map(|_| if to == PrintUnits::Inches { TURNED_PLACES_INCH } else { TURNED_PLACES_MM });
}

/// The places of a callout that covers several, each with its label, point and its own size as
/// the model has it now (none where its faces don't give one).
fn places_in(s: &Session, row: &PrintRow, scale: f64) -> Vec<FeaturePlace> {
    let first = row.size.as_ref().and_then(|z| z.candidates.first());
    let own = |p: &PrintPlace| first.and_then(|c| super::print_places::own_size(s, c, p));
    let place = |p: &PrintPlace| FeaturePlace {
        sub: p.sub,
        label: row.place_label(p.sub),
        at: p.at.map(|v| tidy(v / scale)),
        model_value: own(p).map(|mm| tidy(mm / scale)),
    };
    row.places.iter().map(place).collect()
}

/// Why a row's places can't each be a row in ProShop, for a size on the model. A note, a GD&T
/// frame or a finish is on no place of the model.
fn places_short(f: &Feature) -> Option<String> {
    if matches!(f.kind, FeatureKind::Note | FeatureKind::Gdt | FeatureKind::Finish | FeatureKind::Other) {
        return None;
    }
    match (f.count, f.places_list.len()) {
        (0, _) => Some("TYP, and nobody has said how many places: say it on the print card".to_owned()),
        (1, _) => None,
        (count, places) if usize::try_from(count).ok() == Some(places) => None,
        (count, _) => Some(format!("the print calls out {count} places and they were not all told apart on the model: a person checks it")),
    }
}

/// The list of one print as the model has it now.
pub(super) fn list_of(s: &Session, record: &PrintRecord, created: Option<String>) -> (FeatureList, usize, usize) {
    let units = record.units.unwrap_or(PrintUnits::Inches);
    let part = PartId { number: record.part.clone(), revision: record.revision.clone(), name: None };
    let print = PrintFile { file: record.file.clone(), sha256: record.sha256.clone(), pages: None };
    let mut list = FeatureList::new(&format!("SolidCraft {}", env!("CARGO_PKG_VERSION")), units, part, print);
    list.created = created;
    list.job = (s.cam_job != Default::default()).then(|| s.cam_job.clone());
    if record.units.is_none() {
        list.warnings.push("the print's units were not kept with it: read as inch".to_owned());
    }
    let scale = if units == PrintUnits::Inches { MM_PER_INCH } else { 1.0 };
    let (mut left_off, mut without_op) = (0, 0);
    for row in &record.rows {
        let n = row.number;
        if row.left_off {
            left_off += 1;
            list.warnings.push(format!("F{n}: left off on the print card"));
            continue;
        }
        let Some(read) = row.listed.as_deref() else {
            list.warnings.push(format!("F{n}: read before the list could be kept with the print: read the print again to list it"));
            continue;
        };
        let mut f: Feature = read.clone();
        if let Some(own) = row.listed_units.filter(|own| *own != units) {
            in_units(&mut f, own, units);
            let (own, units) = if own == PrintUnits::Inches { ("inches", "mm") } else { ("mm", "inches") };
            list.warnings.push(format!("F{n}: read in {own} before the print was read in {units}, its numbers turned into {units}: check it"));
        }
        f.number = n;
        // TYP with no number: how many is what a person said.
        f.count = if row.count_unknown() { 0 } else { row.count_said.unwrap_or(f.count) };
        f.places_list = places_in(s, row, scale);
        let mut accepted = row.accepted && standing(s, row);
        // ProShop takes a row a place, so an accepted callout lists as many as it counts.
        if let Some(why) = places_short(&f) {
            list.warnings.push(format!("F{n}: {why}"));
            if accepted {
                accepted = false;
                f.status = FeatureStatus::NeedsReview;
            }
        }
        f.accepted_by_person = accepted;
        if accepted {
            f.status = FeatureStatus::Confirmed;
        }
        // The model's value from the size a person picked (kept first on accepting), in the
        // print's units (degrees for an angle), as the model has it now: never the copy kept
        // when the print was read. A row kept as an OK'd note has none, and no in/out verdict.
        f.model_value = None;
        f.in_tolerance = None;
        let as_note = accepted && matches!(row.annotation, Some(PrintAnnotation::Note { .. }));
        if !as_note
            && let Some(size) = &row.size
            && let Some(c) = size.candidates.first()
        {
            let angle = f.kind == FeatureKind::Angle || c.what == "angle";
            f.model_value = Some(if angle { c.size } else { c.size / scale });
            f.in_tolerance = limits_hold(c, size);
        }
        let found = op_for(s, row);
        if row.check_op == Some(CheckOp::Unknown) {
            list.warnings.push(format!("F{n}: its op was picked in a newer build and is not known here: the suggested op is used"));
        }
        if let Some(id) = &found.gone {
            let then = match &found.op {
                Some(op) => format!("suggested {}", op_words(op, found.name.as_deref())),
                None => "no op suggested".to_owned(),
            };
            list.warnings.push(format!("F{n}: its op (setup {id}) is gone; {then}"));
        }
        if found.op.is_none() && !found.final_inspection {
            without_op += 1;
            list.warnings.push(format!("F{n}: no operation cuts it: pick one on the print card"));
        }
        f.operation = found.op;
        f.final_inspection = found.final_inspection;
        f.picture = None;
        list.features.push(f);
    }
    (fl::checked(list), left_off, without_op)
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintFeaturesSaveParams = crate::schema::read(SAVE, p)?;
    let record = s
        .doc
        .manufacture
        .prints
        .iter()
        .find(|r| r.plane == request.plane)
        .cloned()
        .ok_or_else(|| bad(SAVE, format!("no print on annotation plane {}", request.plane)))?;
    let folder = folder_for(s, request.folder.as_deref())?;
    match std::fs::metadata(&folder) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(bad(SAVE, format!("{} is not a folder", folder.display()))),
        Err(_) => return Err(bad(SAVE, format!("there is no folder {}", folder.display()))),
    }
    let part = PartId { number: record.part.clone(), revision: record.revision.clone(), name: None };
    let path = folder.join(fl::file_name(&part));
    if !request.overwrite
        && let Ok(m) = std::fs::metadata(&path)
    {
        let when =
            m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| super::manufacture_output::iso_utc(d.as_secs()));
        return Err(bad(
            SAVE,
            match when {
                Some(t) => format!("a feature list is already there, saved {t} (UTC): pass overwrite to replace it"),
                None => "a feature list is already there: pass overwrite to replace it".to_owned(),
            },
        ));
    }
    let saved_at = super::manufacture_output::utc_now();
    let (list, left_off, without_op) = list_of(s, &record, saved_at.clone());
    let written = list.features.len();
    let warnings = list.warnings.clone();
    let text = fl::to_json(list).map_err(EngineError::Other)?;
    write_file(&path, text.as_bytes(), request.overwrite)?;
    let design = s.path.as_deref().map(Path::new);
    let design_saved_at = design
        .and_then(|d| std::fs::metadata(d).ok())
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| super::manufacture_output::iso_utc(d.as_secs()));
    let reply = PrintFeaturesSaved {
        path: path.display().to_string(),
        saved_at,
        rows: record.rows.len(),
        written,
        left_off,
        without_op,
        warnings,
        design: design.and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()),
        design_saved_at,
    };
    serde_json::to_value(reply).map_err(|e| EngineError::Other(e.to_string()))
}

/// The folder asked for, else the job's sheet folder, else the design's own folder.
fn folder_for(s: &Session, asked: Option<&str>) -> Result<PathBuf> {
    if let Some(folder) = asked {
        let folder = folder.trim();
        if folder.is_empty() || folder.len() > MAX_PATH_BYTES || folder.chars().any(char::is_control) {
            return Err(bad(SAVE, format!("`folder` must be a folder path of at most {MAX_PATH_BYTES} bytes")));
        }
        return Ok(PathBuf::from(folder));
    }
    if let Some(sheet) = s.cam_job.sheet_folder.as_deref().filter(|f| !f.trim().is_empty()) {
        return Ok(PathBuf::from(sheet));
    }
    s.path
        .as_deref()
        .and_then(|d| Path::new(d).parent())
        .filter(|d| !d.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .ok_or_else(|| bad(SAVE, "there is no folder to save in: give `folder`, set the job's sheet folder, or save the design first"))
}

/// Writes the file whole: to a scratch file beside it, then renamed over it (only when replacing
/// is allowed; otherwise the name must still be free).
fn write_file(path: &Path, bytes: &[u8], overwrite: bool) -> Result<()> {
    let io = |e: std::io::Error| EngineError::Other(format!("{}: {e}", path.display()));
    if !overwrite {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).map_err(io)?;
        return file.write_all(bytes).map_err(io);
    }
    let scratch = path.with_extension("json.part");
    std::fs::write(&scratch, bytes).map_err(io)?;
    std::fs::rename(&scratch, path).map_err(|e| {
        let _ = std::fs::remove_file(&scratch);
        io(e)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_length_turns_into_the_other_unit_and_an_angle_does_not() {
        let feature = |kind: &str, nominal: f64, places: u32| -> Feature {
            serde_json::from_value(serde_json::json!({
                "number": 1, "kind": kind, "nominal_text": "", "nominal": nominal, "places": places, "upper": 0.5, "lower": -0.5,
                "status": "confirmed", "source": "text"
            }))
            .expect("a feature")
        };
        let mut length = feature("linear", 40.0, 1);
        in_units(&mut length, PrintUnits::Millimetres, PrintUnits::Inches);
        assert_eq!((length.nominal, length.places, length.upper), (Some(1.574803), Some(4), Some(0.019685)));
        for kind in ["angle", "note", "other"] {
            let mut kept = feature(kind, 30.5, 1);
            in_units(&mut kept, PrintUnits::Millimetres, PrintUnits::Inches);
            assert_eq!(kept, feature(kind, 30.5, 1));
        }
    }
}
