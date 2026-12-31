//! `print.accept`: rows of a print that a person OK'd, each turned from its "(not
//! OK'd)" note into a driven dimension with the print's tolerance on an annotation plane, so it is
//! semantic PMI an exported STEP carries (cam-plan "Print callouts onto the model", piece 2; Vera's
//! rules on #555).
//!
//! - A row outside its limits is accepted only alone and only when the person says so
//!   (`outside_ok`); a row more than one size fits needs a `pick`, or the laid print
//!   to tell. "Accept all" (`confirmed`) takes neither, nor a row with no tolerance.
//! - A size in several places on the part, or one several sizes fit, goes where its callout points
//!   on the laid print, or where the print's dimensions only fit together one way. One whose place
//!   can't be right beside another's is accepted only alone.
//! - A size in several places that nothing told is accepted only alone, and the reply and the
//!   row say it is on one of them (`one_of`).
//! - A row read from a scan is accepted only alone (a person looks at its picture), and never
//!   with no picture.
//! - The tolerance is the print's, else the title block's (picked by the places as printed), else
//!   one the person typed; a row with none waits.
//! - Sizes put on today: diameters and radii of round faces square to a view, lengths between
//!   two parallel flat faces with a straight edge each that a view sees, a hole's centre from a
//!   flat face (its edge seen side on), and the spacing between two holes' centres (along the
//!   view's across or up when that is what the print gives, else straight between them), the holes
//!   seen end on, a hole's centre from a round part's axis (the axis seen end on), and a bolt
//!   circle's diameter as the distance between two holes straight across it (a drawn circle
//!   would not reach the STEP file).
//! - Accept always goes through (George): a row that can't be put on as a dimension yet (a size
//!   measured some other way, a bolt circle with no hole straight across from another, no
//!   tolerance on the print or its title block, a size the model doesn't have, a note or GD&T
//!   frame on the print) keeps its own note, reworded "(OK'd)", with a warning that
//!   it is a note, not a dimension (`kept_as_note`). A note is never semantic PMI.
//! - One undo step for the whole call (the command begins an edit; the dimensions it adds are
//!   inner commands).

use serde_json::{Value, json};
use solidcraft_doc::PlaneRef;
use solidcraft_doc::annotations::{AnnotationPlane, PlaneSource, check_name};
use solidcraft_doc::manufacture_print::{
    MAX_PRINT_VIEWS, PrintAnnotation, PrintCandidate, PrintFace, PrintRecord, PrintRow, PrintView, ToleranceFrom,
};
use solidcraft_kernel::{EdgeCurveKind, FaceSurface};
use solidcraft_sketch::DimensionTolerance;

use super::CommandSpec;
use crate::params::bad;
use crate::schema::print_features::{AcceptRow, AcceptedRow, PrintAcceptParams, PrintAccepted, PrintLeftOff};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const CMD: &str = "print.accept";
const CONTRACT: TypedContract<PrintAcceptParams> = TypedContract::new();

/// How near a measured place or size must be to count as the same, model mm.
const SAME_MM: f64 = 1e-3;
/// Most rows one call accepts.
const MAX_ACCEPT: usize = 500;
/// How near the model must be to the print's size for a +/- tolerance to be written as is, mm.
const ON_NOMINAL_MM: f64 = 1e-4;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Accept Print Callouts", crate::checked!("print.accept", print_accept))
    .begins_edit()
    .icon("measure")
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintAccepted>)
    .params(
        "plane (the print's, from print.to_model), rows: [{number, pick?, outside_ok?, plus_mm?, minus_mm?}], confirmed? → accepted: \
         [{number, plane, dimension, tolerance_from, model_mm, print_mm}], left: [{number, why}]. Each accepted row's note is replaced \
         by a driven dimension with the print's tolerance (else the title block's, else the typed one) on an annotation plane, which \
         file.export_step with pmi:true writes. A row outside its limits is accepted only alone with outside_ok; a row more than one \
         size fits needs pick; one whose size is in several places, with neither its lines nor the print's other dimensions to tell which, only alone (one_of: how many places); a row read from a scan only alone, with its picture; confirmed (Accept all) takes none of these. One undo step.",
    )];

fn print_accept(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintAcceptParams = crate::schema::read(CMD, p)?;
    let index = s
        .doc
        .manufacture
        .prints
        .iter()
        .position(|r| r.plane == request.plane)
        .ok_or_else(|| bad(CMD, format!("no print on annotation plane {}", request.plane)))?;
    if s.doc.annotations.plane(request.plane).is_none() {
        return Err(bad(CMD, "the print's plane is gone: run print.to_model again"));
    }
    if request.rows.len() > MAX_ACCEPT {
        return Err(bad(CMD, format!("at most {MAX_ACCEPT} rows a call")));
    }
    let record = s.doc.manufacture.prints[index].clone();

    // The rows asked for, then (Accept all) every confirmed one not asked for by number.
    let mut asked: Vec<AcceptRow> = Vec::new();
    for r in request.rows {
        if !asked.iter().any(|a| a.number == r.number) {
            asked.push(r);
        }
    }
    let alone = asked.len() == 1 && !request.confirmed;
    let by_number: Vec<u32> = asked.iter().map(|a| a.number).collect();
    if request.confirmed {
        for row in &record.rows {
            if (is_confirmed(row) || waits_for_a_place(row)) && !asked.iter().any(|a| a.number == row.number) {
                asked.push(AcceptRow { number: row.number, pick: None, outside_ok: false, plus_mm: None, minus_mm: None });
            }
        }
    }

    let mut accepted = Vec::new();
    let mut left = Vec::new();
    let mut record = record;
    // The same size at several places on the part goes on where its callout points, when the print is
    // laid on the part to tell.
    let picks: Vec<(u32, Option<usize>)> = asked.iter().map(|a| (a.number, a.pick)).collect();
    let mut standing = super::print_views::standing_together(s, &record, &picks);
    // Stopped, only part of the print was looked at: a dimension that can't be right beside another
    // may be missed.
    if super::print_progress::stopped() {
        return Err(bad(CMD, super::print_progress::PRINT_STOPPED));
    }
    if request.confirmed {
        // One that waits for its place comes on when the print's dimensions together tell it.
        let named = |n: u32| by_number.contains(&n);
        let told = |n: u32| standing.get(&n).is_some_and(|t| t.together && t.clash.is_empty());
        let waits = |n: u32| record.rows.iter().any(|r| r.number == n && !is_confirmed(r));
        asked.retain(|a| named(a.number) || !waits(a.number) || told(a.number));
    }
    for ask in &asked {
        match accept_one(s, &mut record, ask, standing.remove(&ask.number).unwrap_or_default(), alone) {
            Ok(done) => accepted.push(done),
            Err(why) => left.push(PrintLeftOff { number: ask.number, why }),
        }
    }
    super::manufacture::manufacture(s).prints[index] = record;
    let reply = PrintAccepted { accepted, left };
    serde_json::to_value(reply).map_err(|e| EngineError::Other(e.to_string()))
}

/// Accepts one row, or says why not (nothing changed then). `stands` is where its callout stands on
/// the part.
fn accept_one(
    s: &mut Session,
    record: &mut PrintRecord,
    ask: &AcceptRow,
    stands: super::print_views::Standing,
    alone: bool,
) -> std::result::Result<AcceptedRow, String> {
    let i = record.rows.iter().position(|r| r.number == ask.number).ok_or("not a row of this print")?;
    let row = record.rows[i].clone();
    if row.accepted && standing(s, &row) {
        return Err("already accepted".into());
    }
    if row.scan && row.crop.is_none() {
        return Err(format!(
            "it was read from a scan and no picture of it could be cut from the print ({}), so it can't be checked against the print",
            row.no_crop.as_deref().unwrap_or("no crop")
        ));
    }
    // A number read off a scan is checked by a person against its picture: one row at a time.
    if row.scan && !alone {
        return Err("read from a scan: accept it by itself, looking at its picture".into());
    }
    if row.asks_count() {
        return Err("the print says TYP and no number: say how many places it covers first".into());
    }
    let Some(mut size) = row.size.clone() else {
        let why = row.why.clone().unwrap_or_else(|| "the model has no size for it".into());
        return as_note(s, record, i, None, None, why, None, alone);
    };
    let pick = match (size.status.as_str(), ask.pick) {
        ("several", None) if !stands.together => return Err("more than one size of the model fits: pick one".into()),
        (_, Some(k)) => k,
        _ => stands.spot.as_ref().map_or(0, |at| at.index),
    };
    let cand = size.candidates.get(pick).ok_or("no such size to pick")?.clone();
    // Taken for a diameter with no sign on the print: its line between two faces says it is a length.
    if size.kind == "diameter" && stands.spot.as_ref().is_some_and(|at| at.index == pick && at.along.is_some()) {
        size.kind = "linear".into();
    }
    if !alone && !stands.clash.is_empty() {
        let with: Vec<String> = stands.clash.iter().map(u32::to_string).collect();
        return Err(format!("its line and the one of {} can't both be right: check them, or accept it by itself", with.join(", ")));
    }
    // Whatever is picked, a size outside the print's limits is accepted only alone; the same for one
    // outside the tolerance typed for it. Where the print gives none, the typed one is the limit,
    // not the places the number is written to.
    let typed = match (ask.plus_mm, ask.minus_mm) {
        (Some(plus), Some(minus)) => Some(solidcraft_doc::manufacture_print::PrintSize { upper: Some(plus), lower: Some(-minus), ..size.clone() }),
        _ => None,
    };
    let only_as_written = typed.is_some() && row.tolerance_from.is_none() && !within(&cand, &size);
    let outside = !only_as_written && (size.status == "outside" || !within(&cand, &size));
    let outside_typed = typed.is_some_and(|t| !within(&cand, &t));
    if (outside || outside_typed) && !(alone && ask.outside_ok) {
        let model = if cand.what == "angle" { format!("{:.3}°", cand.size) } else { super::print_match::length_said(cand.size, &s.doc.units) };
        let of = if outside { "the print's limits" } else { "the tolerance typed for it" };
        return Err(format!("the model is {model}, outside {of}: accept it by itself to keep it"));
    }

    // The places its size is in, when there are more than the print calls out.
    let called_out = super::print_faces::called_out(&size, Some(&cand));
    let several = u32::try_from(stands.places).ok().filter(|n| *n > called_out);
    let as_a_note = several.filter(|_| stands.spot.is_none());

    // The tolerance: typed, else the print's or the title block's.
    let (upper, lower, from) = match (ask.plus_mm, ask.minus_mm) {
        (Some(plus), Some(minus)) => (plus, -minus, ToleranceFrom::Typed),
        (None, None) => match (size.upper, size.lower, row.tolerance_from) {
            (Some(u), Some(l), Some(from)) => (u, l, from),
            _ => {
                let why = "the print and its title block give no tolerance for it (type one to make it a dimension)".to_owned();
                return as_note(s, record, i, Some(&cand), size.nominal, why, as_a_note, alone);
            }
        },
        _ => return Err("a typed tolerance needs both plus_mm and minus_mm".into()),
    };
    // A driven dimension's value is the model's, so a +/- is written only when the model is the
    // print's size; otherwise the print's own limits, so the STEP carries the print's band.
    let on_nominal = size.nominal.is_some_and(|n| (cand.size - n).abs() <= ON_NOMINAL_MM);
    let tolerance = if upper >= 0.0 && lower <= 0.0 && (on_nominal || size.nominal.is_none()) {
        DimensionTolerance::PlusMinus { plus: upper, minus: -lower }
    } else {
        let nominal = size.nominal.ok_or("the print's value is not known, so its limits can't be written")?;
        DimensionTolerance::Limits { upper: nominal + upper, lower: nominal + lower }
    };
    // A bolt circle's count is its holes', not how many circles: none on the dimension.
    let count = (size.count >= 2 && cand.what != "bolt_circle").then_some(size.count);
    solidcraft_sketch::tolerance::check_annotation(solidcraft_sketch::DimensionRole::Normal, Some(&tolerance), count, false)?;

    // Where it goes on the model, from the exact faces it was measured on: the ones the callout
    // stands at, else any of the same size a view can show.
    let there = stands.spot.as_ref().and_then(|at| place(s, &size.kind, &at.here, at.along.map(<[f64; 3]>::from)).ok());
    let on_its_spot = there.is_some();
    // On one of several places and nothing said which: told, so a person looks.
    let mut one_of = several.filter(|_| there.is_none());
    if stands.elsewhere {
        // The places found, and the one its line is drawn for.
        let places = one_of.unwrap_or(called_out).saturating_add(1);
        one_of = Some(places);
        if !alone {
            record.rows[i].one_of = one_of;
            return Err(
                "its line on the print runs another way than the places the part has that size: pick its faces, or accept it by itself".into()
            );
        }
    }
    // One that goes on as a note is left with that said.
    let dimension = !matches!(cand.what.as_str(), "chamfer" | "angle");
    if let Some(places) = one_of.filter(|_| !alone && dimension) {
        let todo = if cand.what == "bolt_circle" {
            "nothing tells which: accept it by itself"
        } else if stands.laid {
            "the print's lines don't tell which: pick its faces, or accept it by itself"
        } else if super::print_views::on_view(s, &record.laid, &row) == Some(false) {
            "its callout is on none of the views laid on the part: pick its faces, or accept it by itself"
        } else {
            "nothing tells which: lay the print on the part, or accept it by itself"
        };
        // Its row says so, and Accept all doesn't take it again.
        record.rows[i].one_of = Some(places);
        return Err(format!("its size is in {places} places on the part and {todo}"));
    }
    let placed = match there.map_or_else(|| place(s, &size.kind, &cand, None), Ok) {
        Ok(placed) => placed,
        Err(why) => return as_note(s, record, i, Some(&cand), size.nominal, why, one_of.or(as_a_note), alone),
    };
    // From here the plane and dimension are added: any failure puts the annotations and the
    // record's views back, so a row that is not accepted never leaves a dimension (PMI) behind.
    let saved_annotations = s.doc.annotations.clone();
    let saved_views = record.views.clone();
    let (plane, dimension) = match put_on(s, record, &placed, tolerance, count) {
        Ok(done) => done,
        Err(why) => {
            s.doc_mut().annotations = saved_annotations;
            record.views = saved_views;
            return as_note(s, record, i, Some(&cand), size.nominal, why, one_of.or(as_a_note), alone);
        }
    };

    if let Some(note) = row.note {
        s.doc_mut().notes.retain(|n| n.id != note);
    }
    let kept = &mut record.rows[i];
    kept.note = None;
    kept.annotation = Some(PrintAnnotation::Dimension { plane, constraint: dimension.clone() });
    kept.tolerance_from = Some(from);
    kept.one_of = one_of;
    if let Some(z) = kept.size.as_mut() {
        z.kind.clone_from(&size.kind);
        // Told by the whole print, it is as sure as picked: its own lines alone would doubt it again.
        z.picked = ask.pick.is_some() || stands.together;
    }
    first_goes(kept, &cand);
    // The row then lights the faces it is really between.
    let one = size.count < 2;
    if let Some(at) = stands.spot.filter(|at| on_its_spot && (at.along.is_some() || one))
        && let Some(first) = kept.size.as_mut().and_then(|z| z.candidates.first_mut())
    {
        (first.faces, first.at) = (named(s, at.here.faces), at.here.at);
    }
    kept.accepted = true;
    super::print_places::settle(kept, &[]);
    kept.left_off = false;
    Ok(AcceptedRow {
        number: ask.number,
        plane,
        dimension,
        tolerance_from: word(from).into(),
        model_mm: cand.size,
        print_mm: size.nominal,
        one_of,
        kept_as_note: None,
    })
}

/// Faces with their names, so a model changed since is found out.
fn named(s: &Session, mut faces: Vec<PrintFace>) -> Vec<PrintFace> {
    if let Ok(st) = s.world_state() {
        for f in &mut faces {
            f.name = st.body(&f.body).and_then(|b| solidcraft_doc::naming::face_names(b).get(f.index).cloned());
        }
    }
    faces.truncate(solidcraft_doc::manufacture_print::MAX_CANDIDATE_PARTS);
    faces
}

/// The size a person picked goes first: the feature list takes the model's value from it, and its
/// places are the row's.
fn first_goes(row: &mut PrintRow, cand: &PrintCandidate) {
    if let Some(z) = row.size.as_mut()
        && let Some(k) = z.candidates.iter().position(|c| c == cand)
    {
        let picked = z.candidates.remove(k);
        z.candidates.insert(0, picked);
    }
}

/// What a row's note says once a person OK'd it.
pub(super) const OKD: &str = "(OK'd)";

/// Accepts row `i` as its own note, reworded as OK'd: the way through for a row that can't be a
/// dimension yet. Only a row accepted by itself (Vera): "Accept all" leaves it waiting with its
/// why, so a person sees each one kept as a note. Refused too when the note is gone from the model.
/// `one_of`: how many places its size is in, when nothing tells which the print means.
#[allow(clippy::too_many_arguments)]
fn as_note(
    s: &mut Session,
    record: &mut PrintRecord,
    i: usize,
    cand: Option<&PrintCandidate>,
    print_mm: Option<f64>,
    why: String,
    one_of: Option<u32>,
    alone: bool,
) -> std::result::Result<AcceptedRow, String> {
    if !alone {
        return Err(format!("{why}: accept it by itself to keep it as an OK'd note"));
    }
    let places = if one_of.is_some() { "; its size is in more than one place on the part" } else { "" };
    let row = &record.rows[i];
    let id = row
        .note
        .filter(|id| s.doc.notes.iter().any(|n| n.id == *id))
        .ok_or_else(|| format!("{why}, and its note was deleted from the model: put the print on again"))?;
    let tolerance_from = row.tolerance_from.map(|f| word(f).to_owned()).unwrap_or_default();
    let mut plane = record.plane;
    if let Some(note) = s.doc_mut().notes.iter_mut().find(|n| n.id == id) {
        note.text = okd_text(&note.text);
        plane = note.plane.unwrap_or(plane);
    }
    let kept = &mut record.rows[i];
    kept.note = None;
    kept.annotation = Some(PrintAnnotation::Note { id });
    kept.one_of = one_of;
    if let Some(cand) = cand {
        first_goes(kept, cand);
    }
    kept.accepted = true;
    super::print_places::settle(kept, &[]);
    kept.left_off = false;
    Ok(AcceptedRow {
        number: kept.number,
        plane,
        dimension: String::new(),
        tolerance_from,
        model_mm: cand.map_or(0.0, |c| c.size),
        print_mm,
        one_of,
        kept_as_note: Some(format!("kept as an OK'd note, not a dimension: {why}{places}")),
    })
}

/// A note's text with "(not OK'd)" turned into "(OK'd)" (an older design's "(from print, not
/// OK'd)" too).
fn okd_text(text: &str) -> String {
    let not_okd = super::print_to_model::NOT_OKD;
    match text.strip_suffix(not_okd).or_else(|| text.strip_suffix("(from print, not OK'd)")) {
        Some(head) => format!("{head}{OKD}"),
        None if text.ends_with(OKD) => text.to_owned(),
        None => format!("{}  {OKD}", text.trim_end()),
    }
}

/// How a size was measured on the model, in shop words.
fn measured_as(kind: &str, what: &str) -> String {
    let how = match what {
        "hole_from_axis" => "hole's distance from the part's center line",
        "hole_to_face" => "hole's distance from a face",
        "hole_spacing" => "distance between two holes",
        "edge_distance" => "distance to a round edge",
        "outline" => "distance to an edge or a round end",
        "chamfer" => "chamfer",
        "counterbore" => "counterbore",
        "countersink" => "countersink",
        "angle" => "angle",
        "cone" => "taper",
        "distance" => "distance between two faces",
        "bolt_circle" => "bolt circle",
        _ => return format!("{kind} measured as {}", what.replace('_', " ")),
    };
    how.to_owned()
}

thread_local! {
    static FAIL_AFTER_DIMENSION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Test hook: the next accept on this thread fails right after its dimension is added, as a
/// dimension that "did not land" would, so a test can check nothing is left behind.
#[doc(hidden)]
pub fn fail_next_accept_after_dimension() {
    FAIL_AFTER_DIMENSION.with(|f| f.set(true));
}

/// Adds the row's dimension on the view's plane with its tolerance: (plane, dimension id).
fn put_on(
    s: &mut Session,
    record: &mut PrintRecord,
    placed: &Placed,
    tolerance: DimensionTolerance,
    count: Option<u32>,
) -> std::result::Result<(u64, String), String> {
    let plane = match placed.depth {
        Some(depth) => step_plane(s, record, placed.view, depth)?,
        None => view_plane(s, record, placed.view)?,
    };
    let before: Vec<String> = dimension_ids(s, plane);
    let mut entities = Vec::with_capacity(placed.entities.len());
    for e in &placed.entities {
        entities.push(match e.get(CENTRE) {
            Some(edge) => json!(centre_point(s, plane, edge)?),
            None => e.clone(),
        });
    }
    let mut params = json!({"sketch": plane, "entities": entities});
    if let Some(ty) = placed.ty {
        params["type"] = json!(ty);
    }
    if let Some(at) = placed.text_at {
        params["text_at"] = json!(at);
    }
    s.execute("sketch.dimension", &params).map_err(|e| format!("the dimension could not be put on: {e}"))?;
    let dimension = dimension_ids(s, plane).into_iter().find(|id| !before.contains(id)).ok_or("the dimension did not land on the plane")?;
    let Some(c) = s.doc_mut().annotations.plane_mut(plane).and_then(|pl| pl.sketch.constraints.iter_mut().find(|c| c.id == dimension)) else {
        return Err("the dimension did not land on the plane".into());
    };
    c.tolerance = Some(tolerance);
    c.count = count;
    if FAIL_AFTER_DIMENSION.with(|f| f.replace(false)) {
        return Err("the dimension did not land on the plane".into());
    }
    Ok((plane, dimension))
}

pub(super) fn word(from: ToleranceFrom) -> &'static str {
    match from {
        ToleranceFrom::Print => "print",
        ToleranceFrom::TitleBlock => "title_block",
        ToleranceFrom::Typed => "typed",
    }
}

/// Whether a picked size is inside the row's limits.
fn within(c: &PrintCandidate, size: &solidcraft_doc::manufacture_print::PrintSize) -> bool {
    limits_hold(c, size).unwrap_or(true)
}

/// Whether a size is inside the row's limits; a side the print doesn't give isn't checked, and
/// `None` when it gives neither (Vera: a lone upper limit still says when a size is over it).
pub(super) fn limits_hold(c: &PrintCandidate, size: &solidcraft_doc::manufacture_print::PrintSize) -> Option<bool> {
    let nominal = size.nominal?;
    if size.upper.is_none() && size.lower.is_none() {
        return None;
    }
    let under = size.upper.is_none_or(|u| c.size <= nominal + u + 1e-5);
    let over = size.lower.is_none_or(|l| c.size >= nominal + l - 1e-5);
    Some(under && over)
}

fn dimension_ids(s: &Session, plane: u64) -> Vec<String> {
    s.doc
        .annotations
        .plane(plane)
        .map(|pl| pl.sketch.constraints.iter().filter(|c| c.kind.is_dimension()).map(|c| c.id.clone()).collect())
        .unwrap_or_default()
}

/// A standard view a size is seen in: its plane's normal (front looks along Y, top along Z,
/// right along X, as `annotation.plane.add {view}` makes them).
#[derive(Clone, Copy, PartialEq)]
enum View {
    Front,
    Top,
    Right,
}

impl View {
    const ALL: [View; 3] = [View::Front, View::Top, View::Right];
    fn normal(self) -> [f64; 3] {
        match self {
            View::Front => [0.0, -1.0, 0.0],
            View::Top => [0.0, 0.0, 1.0],
            View::Right => [1.0, 0.0, 0.0],
        }
    }
    fn word(self) -> &'static str {
        match self {
            View::Front => "front",
            View::Top => "top",
            View::Right => "right",
        }
    }
}

/// An entity standing for the centre point of a model circle edge: `{"centre": {edge, body}}`.
const CENTRE: &str = "centre";

fn centre(edge: Value) -> Value {
    let mut m = serde_json::Map::new();
    m.insert(CENTRE.into(), edge);
    Value::Object(m)
}

/// Projects a model circle edge onto the plane's sketch and gives its centre point's id.
fn centre_point(s: &mut Session, plane: u64, edge: &Value) -> std::result::Result<String, String> {
    let projected = super::sketch_project::project_operand_array(s, &json!({"sketch": plane, "entities": [edge]}), CMD, "entities", false)
        .map_err(|e| format!("the hole could not be projected: {e}"))?;
    let curve = projected.get("entities").and_then(|v| v.get(0)).and_then(Value::as_str).ok_or("the hole projects to nothing on the plane")?;
    let sk = &s.doc.annotations.plane(plane).ok_or("the print's plane is gone")?.sketch;
    let c = sk.curves.iter().find(|c| c.id == curve).ok_or("the hole projects to nothing on the plane")?;
    match c.kind {
        solidcraft_sketch::CurveKind::Circle { c, .. } | solidcraft_sketch::CurveKind::Arc { c, .. } => {
            sk.points.get(c).map(|p| p.id.clone()).ok_or_else(|| "the hole's centre is not on the plane".into())
        }
        _ => Err("the hole is not seen end on in that view".into()),
    }
}

/// What a dimension measures: the model edges to project, its type, and the view that sees it.
struct Placed {
    view: View,
    entities: Vec<Value>,
    ty: Option<&'static str>,
    /// Where its text goes on the view's plane (sketch mm), when the default place could sit by
    /// another feature (a hole size's text next to its own hole, clear of the others).
    text_at: Option<[f64; 2]>,
    /// How far along the view's normal it lies, for a size at one place on it: a hole's at its own
    /// mouth, which may be on a step under the part's outermost face.
    depth: Option<f64>,
}

/// Whether a row's kind measured this way can go on the model as a dimension at all ([`place`] can
/// still find nothing to hang it on): what "Accept" makes of it.
pub(super) fn makes_dimension(kind: &str, what: &str) -> bool {
    matches!(
        (kind, what),
        ("diameter", "diameter" | "hole" | "counterbore" | "bolt_circle")
            | ("radius", "radius" | "diameter")
            | ("linear", "distance" | "edge_distance" | "hole_to_face" | "hole_spacing" | "hole_from_axis" | "bolt_circle")
    )
}

/// `along` is the way a length between two centers goes, when the print tells.
fn place(s: &Session, kind: &str, cand: &PrintCandidate, along: Option<[f64; 3]>) -> std::result::Result<Placed, String> {
    match (kind, cand.what.as_str()) {
        // Keep `makes_dimension` in step.
        ("diameter", "diameter" | "hole" | "counterbore") => round(s, cand, true),
        ("radius", "radius" | "diameter") => round(s, cand, false),
        ("linear", "distance") => between_flats(s, cand),
        ("linear", "edge_distance") => edge_distance(s, cand),
        ("linear", "hole_to_face") => hole_to_face(s, cand),
        ("linear", "hole_spacing") => hole_spacing(s, cand, along),
        ("linear", "hole_from_axis") => hole_from_axis(s, cand, along),
        ("diameter" | "linear", "bolt_circle") => bolt_circle(s, cand),
        _ => Err(format!("a {} can't be shown as a dimension yet", measured_as(kind, &cand.what))),
    }
}

/// A round face's circle edge, seen end on in a view, as a diameter or radius.
fn round(s: &Session, cand: &PrintCandidate, diameter: bool) -> std::result::Result<Placed, String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    let radius = if diameter { cand.size / 2.0 } else { cand.size };
    // The face: the one measured, else (a hole) the round face of that size through its centre.
    let mut faces: Vec<(String, usize)> = Vec::new();
    for f in &cand.faces {
        check_face(s, f)?;
        faces.push((f.body.clone(), f.index));
    }
    if faces.is_empty() {
        let at = cand.at.first().ok_or("the hole's place is not known")?;
        let fixtures = super::manufacture_fixture_left_out::not_the_part(s);
        faces = round_faces_at(&st, radius, *at);
        faces.retain(|(body, _)| !fixtures.contains(body));
    }
    for (body, index) in faces {
        let Some(b) = st.body(&body) else { continue };
        let Some(loops) = b.body.topology().face_edge_loops(index) else { continue };
        for (edge, _) in loops.iter().flatten() {
            let Some(curve) = usize::try_from(*edge).ok().and_then(|e| b.body.edge_curve(e)) else { continue };
            let EdgeCurveKind::Circle { axis, radius: r, .. } = curve.kind() else { continue };
            if (r - radius).abs() > SAME_MM {
                continue;
            }
            let Some(view) = View::ALL.into_iter().find(|v| parallel(arr(axis.into()), v.normal())) else { continue };
            let [t0, t1] = curve.interval();
            let Some(p) = curve.point(0.5 * (t0 + t1)) else { continue };
            let EdgeCurveKind::Circle { center, .. } = curve.kind() else { continue };
            return Ok(Placed {
                view,
                entities: vec![json!({"edge": [p.x, p.y, p.z], "body": body})],
                ty: Some(if diameter { "diameter" } else { "radius" }),
                text_at: Some(clear_of_holes(&st, view, arr(center), radius)),
                depth: super::print_faces::mouth(&st, &body, center, radius, view.normal()).map(|p| dot(p, view.normal())),
            });
        }
    }
    Err("no round edge of it is square to the front, top or right view".into())
}

/// Where a hole size's text goes on the view's plane: just outside its circle, on the side
/// farthest from the other holes the view sees end on (so its leader is plainly its own hole's).
fn clear_of_holes(st: &solidcraft_doc::ModelState, view: View, centre: [f64; 3], radius: f64) -> [f64; 2] {
    let Some(plane) = super::annotation::view_plane(view.word()) else { return [0.0, 0.0] };
    let (x, y) = (arr(plane.x), arr(plane.y));
    let flat = |p: [f64; 3]| [dot(p, x), dot(p, y)];
    let n = view.normal();
    // Each other hole's centre and radius: the text keeps clear of its edge, not only its centre.
    let mut others: Vec<([f64; 2], f64)> = Vec::new();
    for b in &st.bodies {
        let topology = b.body.topology();
        for index in 0..b.body.face_count().min(super::print_match::MAX_FACES) {
            let Some(loops) = topology.face_edge_loops(index) else { continue };
            for (edge, _) in loops.iter().flatten() {
                let Some(curve) = usize::try_from(*edge).ok().and_then(|e| b.body.edge_curve(e)) else { continue };
                let EdgeCurveKind::Circle { center, axis, radius: r, .. } = curve.kind() else { continue };
                if parallel(arr(axis.into()), n) && off_axis_sq(centre, n, arr(center)) > SAME_MM * SAME_MM && others.len() < MAX_OTHER_HOLES {
                    others.push((flat(arr(center)), r));
                }
            }
        }
    }
    let c = flat(centre);
    let reach = radius + LABEL_GAP_MM;
    let h = std::f64::consts::FRAC_1_SQRT_2;
    // Up and right first, as a drawing puts it; then the other corners, then straight out.
    let ways = [[h, h], [-h, h], [h, -h], [-h, -h], [1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.0, -1.0]];
    let mut best = ([c[0] + h * reach, c[1] + h * reach], f64::NEG_INFINITY);
    for w in ways {
        let q = [c[0] + w[0] * reach, c[1] + w[1] * reach];
        let clear =
            others.iter().map(|(o, r)| ((q[0] - o[0]) * (q[0] - o[0]) + (q[1] - o[1]) * (q[1] - o[1])).sqrt() - r).fold(f64::INFINITY, f64::min);
        if clear > best.1 + 1e-9 {
            best = (q, clear);
        }
    }
    best.0
}

/// How far outside its circle a hole size's text sits, mm.
const LABEL_GAP_MM: f64 = 6.0;
/// Most other holes looked at when placing a hole size's text.
const MAX_OTHER_HOLES: usize = 2_000;

/// Two parallel flat faces `size` apart, each with an edge a view sees side on.
fn between_flats(s: &Session, cand: &PrintCandidate) -> std::result::Result<Placed, String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    let mut flats: Vec<(&PrintFace, [f64; 3], [f64; 3])> = Vec::new();
    for f in &cand.faces {
        check_face(s, f)?;
        if let Some(b) = st.body(&f.body)
            && let Some(FaceSurface::Plane { normal, point }) = solidcraft_kernel::face_surface(&b.body, f.index)
        {
            flats.push((f, arr(normal.into()), arr(point)));
        }
    }
    for (i, a) in flats.iter().enumerate() {
        for b in &flats[i + 1..] {
            if !parallel(a.1, b.1) || (dot(a.1, sub(b.2, a.2)).abs() - cand.size).abs() > SAME_MM {
                continue;
            }
            for view in View::ALL {
                if dot(a.1, view.normal()).abs() > 1e-9 {
                    continue;
                }
                if let (Some(ea), Some(eb)) = (side_edge(&st, a.0, view), side_edge(&st, b.0, view)) {
                    return Ok(Placed {
                        view,
                        entities: vec![json!({"edge": ea, "body": a.0.body}), json!({"edge": eb, "body": b.0.body})],
                        ty: None,
                        text_at: None,
                        depth: None,
                    });
                }
            }
        }
    }
    Err("no two of its flat faces have an edge the front, top or right view sees side on".into())
}

/// A length to a round edge where no flat face is (a pin to where its taper starts): the round
/// edge centred on a place kept for it, to a flat face or another such edge `size` away, both side
/// on in one view.
fn edge_distance(s: &Session, cand: &PrintCandidate) -> std::result::Result<Placed, String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    let bodies = bodies_of(cand);
    let mut rims: Vec<([f64; 3], [f64; 3], Value)> = Vec::new();
    for b in st.bodies.iter().filter(|b| bodies.is_empty() || bodies.contains(&b.name)) {
        for e in 0..b.body.edge_count().min(super::print_match::MAX_FACES) {
            let Some(curve) = b.body.edge_curve(e) else { continue };
            let EdgeCurveKind::Circle { center, axis, .. } = curve.kind() else { continue };
            let center = arr(center);
            let near = |at: &[f64; 3]| dot(sub(*at, center), sub(*at, center)) <= SAME_MM * SAME_MM;
            let [t0, t1] = curve.interval();
            if let (true, Some(p)) = (cand.at.iter().any(near), curve.point(0.5 * (t0 + t1))) {
                rims.push((center, arr(axis.into()), json!({"edge": [p.x, p.y, p.z], "body": b.name})));
            }
        }
    }
    let side_on = |n: [f64; 3]| View::ALL.into_iter().find(|v| dot(n, v.normal()).abs() <= 1e-9);
    let apart = |n: [f64; 3], a: [f64; 3], b: [f64; 3]| (dot(n, sub(b, a)).abs() - cand.size).abs() <= SAME_MM;
    for f in &cand.faces {
        check_face(s, f)?;
        let Some(b) = st.body(&f.body) else { continue };
        let Some(FaceSurface::Plane { normal, point }) = solidcraft_kernel::face_surface(&b.body, f.index) else { continue };
        let n = arr(normal.into());
        for (center, axis, edge) in &rims {
            if !parallel(n, *axis) || !apart(n, *center, arr(point)) {
                continue;
            }
            for view in View::ALL.into_iter().filter(|v| dot(n, v.normal()).abs() <= 1e-9) {
                if let Some(side) = side_edge(&st, f, view) {
                    return Ok(Placed {
                        view,
                        entities: vec![edge.clone(), json!({"edge": side, "body": f.body})],
                        ty: None,
                        text_at: None,
                        depth: None,
                    });
                }
            }
        }
    }
    for (i, a) in rims.iter().enumerate() {
        for b in &rims[i + 1..] {
            if parallel(a.1, b.1)
                && apart(a.1, a.0, b.0)
                && let Some(view) = side_on(a.1)
            {
                return Ok(Placed { view, entities: vec![a.2.clone(), b.2.clone()], ty: None, text_at: None, depth: None });
            }
        }
    }
    Err("no round edge of it is side on in the front, top or right view".into())
}

/// A hole's centre from a flat face: a hole centre and a face `size` apart, the hole seen end on
/// and the face side on in one view.
fn hole_to_face(s: &Session, cand: &PrintCandidate) -> std::result::Result<Placed, String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    for f in &cand.faces {
        check_face(s, f)?;
        let Some(b) = st.body(&f.body) else { continue };
        let Some(FaceSurface::Plane { normal, point }) = solidcraft_kernel::face_surface(&b.body, f.index) else { continue };
        let (n, p) = (arr(normal.into()), arr(point));
        for at in &cand.at {
            if (dot(n, sub(*at, p)).abs() - cand.size).abs() > SAME_MM {
                continue;
            }
            for view in View::ALL {
                if dot(n, view.normal()).abs() > 1e-9 {
                    continue;
                }
                if let (Some(hole), Some(side)) = (hole_circle(&st, *at, view, &bodies_of(cand)), side_edge(&st, f, view)) {
                    return Ok(Placed {
                        view,
                        entities: vec![centre(hole), json!({"edge": side, "body": f.body})],
                        ty: None,
                        text_at: None,
                        depth: None,
                    });
                }
            }
        }
    }
    Err("no hole of it is seen end on beside a flat face's edge in the front, top or right view".into())
}

/// The spacing between two holes' centres, both seen end on in one view: along the view's across
/// or up when that is the spacing, else straight between them.
fn hole_spacing(s: &Session, cand: &PrintCandidate, along: Option<[f64; 3]>) -> std::result::Result<Placed, String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    for (i, a) in cand.at.iter().enumerate() {
        for b in &cand.at[i + 1..] {
            if let Some(placed) = centre_to_centre(&st, *a, *b, cand.size, &bodies_of(cand), along) {
                return Ok(placed);
            }
        }
    }
    Err("no two of its holes are seen end on in the front, top or right view".into())
}

/// A hole's centre from a round part's axis (an ordinate from the centre line), the axis and the
/// hole seen end on in one view.
fn hole_from_axis(s: &Session, cand: &PrintCandidate, along: Option<[f64; 3]>) -> std::result::Result<Placed, String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    for f in &cand.faces {
        check_face(s, f)?;
        let Some((origin, _)) = axis_of(&st, f) else { continue };
        for at in &cand.at {
            if let Some(placed) = centre_to_centre(&st, origin, *at, cand.size, &bodies_of(cand), along) {
                return Ok(placed);
            }
        }
    }
    Err("its hole and the part's axis are not seen end on together in the front, top or right view".into())
}

/// A bolt circle's diameter: two of its holes straight across the axis from each other, their
/// centres `size` apart, seen end on in one view.
fn bolt_circle(s: &Session, cand: &PrintCandidate) -> std::result::Result<Placed, String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    for f in &cand.faces {
        check_face(s, f)?;
        let Some((origin, axis)) = axis_of(&st, f) else { continue };
        for (i, a) in cand.at.iter().enumerate() {
            for b in &cand.at[i + 1..] {
                let middle = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1]), 0.5 * (a[2] + b[2])];
                if off_axis_sq(origin, axis, middle) > SAME_MM * SAME_MM {
                    continue;
                }
                if let Some(placed) = centre_to_centre(&st, *a, *b, cand.size, &bodies_of(cand), None) {
                    return Ok(placed);
                }
            }
        }
    }
    Err("a bolt circle with no hole straight across from another (an odd count) can't be shown as a dimension yet".into())
}

/// Two centres `size` apart in a view that sees both end on: along the view's across or up when
/// that is the size, else straight between them.
fn centre_to_centre(
    st: &solidcraft_doc::ModelState,
    a: [f64; 3],
    b: [f64; 3],
    size: f64,
    bodies: &[String],
    along: Option<[f64; 3]>,
) -> Option<Placed> {
    let d = sub(b, a);
    for view in View::ALL {
        let Some(plane) = super::annotation::view_plane(view.word()) else { continue };
        let (dx, dy) = (dot(d, arr(plane.x)), dot(d, arr(plane.y)));
        // Told to go up, it isn't the one across.
        let up = along.is_some_and(|w| parallel(w, arr(plane.y)));
        let ty = if (dx.abs() - size).abs() <= SAME_MM && !up {
            if dy.abs() <= SAME_MM { "distance" } else { "horizontal" }
        } else if (dy.abs() - size).abs() <= SAME_MM {
            if dx.abs() <= SAME_MM { "distance" } else { "vertical" }
        } else if (dx * dx + dy * dy - size * size).abs() <= 2.0 * size * SAME_MM {
            "distance"
        } else {
            continue;
        };
        if let (Some(ha), Some(hb)) = (hole_circle(st, a, view, bodies), hole_circle(st, b, view, bodies)) {
            return Some(Placed { view, entities: vec![centre(ha), centre(hb)], ty: Some(ty), text_at: None, depth: None });
        }
    }
    None
}

/// A round face's axis: a point on it and its unit direction.
fn axis_of(st: &solidcraft_doc::ModelState, f: &PrintFace) -> Option<([f64; 3], [f64; 3])> {
    let b = st.body(&f.body)?;
    match solidcraft_kernel::face_surface(&b.body, f.index)? {
        FaceSurface::Cylinder { origin, axis, .. } => Some((arr(origin), arr(axis.into()))),
        FaceSurface::Cone { apex, axis, .. } => Some((arr(apex), arr(axis.into()))),
        _ => None,
    }
}

/// A circle edge of the hole whose axis runs through `at`, seen end on in `view`, as an edge
/// reference (its middle and its body). Only `bodies` are looked at (the part the candidate was
/// measured on, never a fixture dowel under the hole; all bodies when it names none), and an edge
/// of the hole's own wall is taken before a counterbore, boss or chamfer ring on the same axis,
/// so the reference outlives a chamfer taken off (Vera on #581).
fn hole_circle(st: &solidcraft_doc::ModelState, at: [f64; 3], view: View, bodies: &[String]) -> Option<Value> {
    let n = view.normal();
    let mut any: Option<Value> = None;
    for b in st.bodies.iter().filter(|b| bodies.is_empty() || bodies.contains(&b.name)) {
        let topology = b.body.topology();
        for index in 0..b.body.face_count().min(super::print_match::MAX_FACES) {
            let Some(loops) = topology.face_edge_loops(index) else { continue };
            let wall = match solidcraft_kernel::face_surface(&b.body, index) {
                Some(FaceSurface::Cylinder { axis, radius, .. }) => parallel(arr(axis.into()), n).then_some(radius),
                _ => None,
            };
            for (edge, _) in loops.iter().flatten() {
                let Some(curve) = usize::try_from(*edge).ok().and_then(|e| b.body.edge_curve(e)) else { continue };
                let EdgeCurveKind::Circle { center, axis, radius, .. } = curve.kind() else { continue };
                if !parallel(arr(axis.into()), n) || off_axis_sq(at, n, arr(center)) > SAME_MM * SAME_MM {
                    continue;
                }
                let [t0, t1] = curve.interval();
                let Some(p) = curve.point(0.5 * (t0 + t1)) else { continue };
                let found = json!({"edge": [p.x, p.y, p.z], "body": b.name});
                if wall.is_some_and(|r| (r - radius).abs() <= SAME_MM) {
                    return Some(found);
                }
                any.get_or_insert(found);
            }
        }
    }
    any
}

/// The bodies a candidate was measured on.
fn bodies_of(cand: &PrintCandidate) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for f in &cand.faces {
        if !out.contains(&f.body) {
            out.push(f.body.clone());
        }
    }
    out
}

/// The middle of an edge of `face`, whose flat the view sees side on, that the view sees as a
/// line: a straight one lying square to the view, else a round one (the step in a bore, with no
/// straight edge at all), which lies in the flat and so shows as the line it covers.
fn side_edge(st: &solidcraft_doc::ModelState, face: &PrintFace, view: View) -> Option<[f64; 3]> {
    let b = st.body(&face.body)?;
    let loops = b.body.topology().face_edge_loops(face.index)?;
    let mut round = None;
    for (edge, _) in loops.iter().flatten() {
        let Some(curve) = usize::try_from(*edge).ok().and_then(|e| b.body.edge_curve(e)) else { continue };
        if let EdgeCurveKind::Circle { axis, .. } = curve.kind()
            && round.is_none()
            && dot(arr(axis.into()), view.normal()).abs() <= 1e-9
        {
            let [t0, t1] = curve.interval();
            round = curve.point(0.5 * (t0 + t1)).map(arr);
        }
        if !matches!(curve.kind(), EdgeCurveKind::Line) {
            continue;
        }
        let [t0, t1] = curve.interval();
        let (Some(p), Some(q), Some(middle)) = (curve.point(t0), curve.point(t1), curve.point(0.5 * (t0 + t1))) else { continue };
        let d = sub(arr(q), arr(p));
        let len_sq = dot(d, d);
        if len_sq > 1e-12 && dot(d, view.normal()) * dot(d, view.normal()) <= 1e-18 * len_sq.max(1.0) {
            return Some(arr(middle));
        }
    }
    round
}

/// A face still being the one measured: same body, same index, same name.
fn check_face(s: &Session, f: &PrintFace) -> std::result::Result<(), String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    let b = st.body(&f.body).ok_or_else(|| format!("body {} is gone: run print.to_model again", f.body))?;
    if f.index >= b.body.face_count() {
        return Err("the model changed since the print was put on: run print.to_model again".into());
    }
    if let Some(name) = &f.name
        && solidcraft_doc::naming::face_names(b).get(f.index) != Some(name)
    {
        return Err("the model changed since the print was put on: run print.to_model again".into());
    }
    Ok(())
}

/// The print's plane facing `view`: its own for front, else one kept in the record (made the
/// first time, named after the print's). With nothing on it yet it stands at the part's face
/// nearest that view's reader, so a through hole's size isn't drawn at the far side of the part.
fn view_plane(s: &mut Session, record: &mut PrintRecord, view: View) -> std::result::Result<u64, String> {
    let own = record.views.iter().find(|v| v.view == view.word() && s.doc.annotations.plane(v.plane).is_some()).map(|v| v.plane);
    if let Some(id) = if view == View::Front { Some(record.plane) } else { own } {
        if s.doc.annotations.plane(id).is_some_and(bare) {
            let at = reader_side(s, record, view)?;
            if let Some(plane) = s.doc_mut().annotations.plane_mut(id) {
                plane.on = PlaneSource::Plane { plane: PlaneRef::Custom { plane: at } };
            }
        }
        return Ok(id);
    }
    let at = reader_side(s, record, view)?;
    let id = add_plane(s, record, view.word(), at)?;
    record.views.retain(|v| v.view != view.word());
    record.views.push(PrintView { view: view.word().into(), plane: id });
    Ok(id)
}

/// A plane at `depth` along the view's normal, for a size at a step: the view's own where it stands
/// there, else one kept beside it, made when there is none yet. The view's own when a print has as
/// many planes as it keeps.
fn step_plane(s: &mut Session, record: &mut PrintRecord, view: View, depth: f64) -> std::result::Result<u64, String> {
    let level = |at: &solidcraft_kernel::api::record::Plane| (dot(arr(at.origin), view.normal()) - depth).abs() <= SAME_MM;
    let stands = |s: &Session, id: u64| {
        s.doc.annotations.plane(id).is_some_and(|p| matches!(&p.on, PlaneSource::Plane { plane: PlaneRef::Custom { plane } } if level(plane)))
    };
    let of = |record: &PrintRecord, word: &str| -> Vec<u64> { record.views.iter().filter(|v| v.view == word).map(|v| v.plane).collect() };
    let own = if view == View::Front { vec![record.plane] } else { of(record, view.word()) };
    let used = |s: &Session, id: u64| s.doc.annotations.plane(id).is_some_and(|p| !bare(p));
    if let Some(id) = own.iter().copied().find(|id| used(s, *id) && stands(s, *id)) {
        return Ok(id);
    }
    // Its own plane still has no size on it: it goes, or stays, at the outermost face.
    if !own.iter().any(|id| used(s, *id)) && level(&reader_side(s, record, view)?) {
        return view_plane(s, record, view);
    }
    let word = format!("{} step", view.word());
    if let Some(id) = of(record, &word).into_iter().find(|id| stands(s, *id)) {
        return Ok(id);
    }
    if record.views.len() >= MAX_PRINT_VIEWS {
        return view_plane(s, record, view);
    }
    let mut at = super::annotation::view_plane(view.word()).ok_or("no such view")?;
    let n = view.normal();
    let off = depth - dot(arr(at.origin), n);
    (at.origin.x, at.origin.y, at.origin.z) = (at.origin.x + n[0] * off, at.origin.y + n[1] * off, at.origin.z + n[2] * off);
    let id = add_plane(s, record, &word, at)?;
    record.views.push(PrintView { view: word, plane: id });
    Ok(id)
}

/// Adds an annotation plane at `at` named after the print's own and `word`.
fn add_plane(s: &mut Session, record: &PrintRecord, word: &str, at: solidcraft_kernel::api::record::Plane) -> std::result::Result<u64, String> {
    let base = s.doc.annotations.plane(record.plane).map(|p| p.name.clone()).unwrap_or_default();
    let taken = |name: &String| s.doc.annotations.planes.iter().any(|p| &p.name == name);
    let first = format!("{base} {word}");
    // Steps at other depths are numbered on.
    let name = std::iter::once(first.clone()).chain((2..=MAX_PRINT_VIEWS + 1).map(|k| format!("{first} {k}"))).find(|n| !taken(n)).unwrap_or(first);
    check_name(&name).map_err(|e| e.to_string())?;
    let id = s.doc_mut().allocate_id().map_err(|e| e.to_string())?;
    let plane = AnnotationPlane {
        id,
        component: 0,
        name,
        on: PlaneSource::Plane { plane: PlaneRef::Custom { plane: at } },
        sketch: solidcraft_sketch::Sketch::new(),
        frames: Vec::new(),
        datums: Vec::new(),
        hidden: false,
    };
    let mut probe = s.doc.annotations.clone();
    probe.planes.push(plane.clone());
    probe.validate().map_err(|e| e.to_string())?;
    s.doc_mut().annotations.planes.push(plane);
    Ok(id)
}

/// Whether nothing is drawn or dimensioned on an annotation plane.
fn bare(p: &AnnotationPlane) -> bool {
    p.sketch.curves.is_empty() && p.sketch.constraints.is_empty() && p.frames.is_empty() && p.datums.is_empty()
}

/// Standard view `view`'s plane at the outermost point, toward its reader, of the bodies the print's
/// sizes were found on (all of them when no row names one).
fn reader_side(s: &Session, record: &PrintRecord, view: View) -> std::result::Result<solidcraft_kernel::api::record::Plane, String> {
    let mut plane = super::annotation::view_plane(view.word()).ok_or("no such view")?;
    let st = s.world_state().map_err(|e| e.to_string())?;
    let sizes = record.rows.iter().filter_map(|r| r.size.as_ref());
    let named: std::collections::HashSet<&str> = sizes.flat_map(|z| &z.candidates).flat_map(|c| &c.faces).map(|f| f.body.as_str()).collect();
    let of_print = st.bodies.iter().any(|b| named.contains(b.name.as_str()));
    let mut out: Option<f64> = None;
    let fixtures = super::manufacture_fixture_left_out::not_the_part(s);
    let shown = |b: &str| if of_print { named.contains(b) } else { !fixtures.contains(b) };
    for b in st.bodies.iter().filter(|b| shown(&b.name)) {
        let Ok(within) = b.body.exact_bounds() else { continue };
        let far = match view {
            View::Front => within.min.y,
            View::Top => within.max.z,
            View::Right => within.max.x,
        };
        out = Some(out.map_or(far, |o| if view == View::Front { o.min(far) } else { o.max(far) }));
    }
    if let Some(out) = out.filter(|o| o.is_finite()) {
        match view {
            View::Front => plane.origin.y = out,
            View::Top => plane.origin.z = out,
            View::Right => plane.origin.x = out,
        }
    }
    Ok(plane)
}

fn arr(v: solidcraft_kernel::api::record::Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Whether two unit directions are parallel (either way).
fn parallel(a: [f64; 3], b: [f64; 3]) -> bool {
    dot(a, b).abs() >= 1.0 - 1e-9
}

/// The squared distance from `p` to the line through `origin` along unit `axis`.
fn off_axis_sq(origin: [f64; 3], axis: [f64; 3], p: [f64; 3]) -> f64 {
    let v = sub(p, origin);
    let along = dot(v, axis);
    (dot(v, v) - along * along).max(0.0)
}

/// Whether an accepted row's dimension is still on its plane (one deleted by hand leaves the
/// row not on the model, to be accepted again).
pub(super) fn standing(s: &Session, row: &PrintRow) -> bool {
    match &row.annotation {
        Some(PrintAnnotation::Dimension { plane, constraint }) => {
            s.doc.annotations.plane(*plane).is_some_and(|pl| pl.sketch.constraints.iter().any(|c| &c.id == constraint))
        }
        Some(PrintAnnotation::Note { id }) => s.doc.notes.iter().any(|n| n.id == *id),
        _ => false,
    }
}

/// A row "Accept all" takes: not accepted yet, one size fits inside its limits, and it has a
/// tolerance (the print's or the title block's), with none printed that its limits don't hold. One that would only stay a note is accepted by
/// itself, so it is not counted either.
pub(super) fn is_confirmed(row: &PrintRow) -> bool {
    let fits = |z: &solidcraft_doc::manufacture_print::PrintSize| {
        z.status == "matched" && z.candidates.first().is_some_and(|c| !c.note_only && makes_dimension(&z.kind, &c.what))
    };
    let waits = row.one_of.is_some() || row.scan || row.asks_count() || row.tolerance_left().is_some();
    !row.accepted && !waits && row.tolerance_from.is_some() && row.size.as_ref().is_some_and(fits)
}

/// A row "Accept all" would take if it were known which of its sizes and places the print means.
pub(super) fn waits_for_a_place(row: &PrintRow) -> bool {
    let mut told = row.clone();
    told.one_of = None;
    if let Some(z) = told.size.as_mut().filter(|z| z.status == "several" && !z.picked) {
        z.status = "matched".into();
    }
    is_confirmed(&told)
}

/// Whether accepting a size just matched can only keep its note: no view shows it as a dimension.
pub(super) fn only_a_note(s: &Session, kind: &str, cand: &PrintCandidate) -> bool {
    // The faces were read off this very model: without their names nothing is checked again.
    let mut fresh = cand.clone();
    fresh.faces.iter_mut().for_each(|f| f.name = None);
    place(s, kind, &fresh, None).is_err()
}

/// The round faces of `radius` whose axis passes through `at`: a hole found by its centre.
pub(super) fn round_faces_at(st: &solidcraft_doc::ModelState, radius: f64, at: [f64; 3]) -> Vec<(String, usize)> {
    let mut faces = Vec::new();
    for b in &st.bodies {
        for index in 0..b.body.face_count().min(super::print_match::MAX_FACES) {
            if let Some(FaceSurface::Cylinder { origin, axis, radius: r }) = solidcraft_kernel::face_surface(&b.body, index)
                && (r - radius).abs() <= SAME_MM
                && off_axis_sq(arr(origin), arr(axis.into()), at) <= SAME_MM * SAME_MM
            {
                faces.push((b.name.clone(), index));
            }
        }
    }
    faces
}
