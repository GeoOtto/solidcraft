//! `print.to_model`: the print's numbered feature list put on the 3D model, each row as a note
//! beside the face it was matched to, on one annotation plane for the print, every one read
//! "from print, not OK'd" (cam-plan "Print callouts onto the model", piece 1). A note is never
//! semantic PMI, so no unaccepted row reaches an exported STEP; accepting a row (piece 2) turns its
//! note into a dimension, frame or datum.

use serde_json::Value;
use solidcraft_cam_sheet::features::{Feature, FeatureKind, FeatureList, FeatureSource, FeatureStatus, PrintUnits};
use solidcraft_doc::PlaneRef;
use solidcraft_doc::annotations::{AnnotationPlane, PlaneSource, check_name};
use solidcraft_doc::manufacture_print::{
    MAX_CANDIDATE_PARTS, MAX_PRINT_ROWS, MAX_PRINTS, PrintCandidate, PrintFace, PrintRecord, PrintRow, PrintSize, ToleranceFrom, is_sha256,
};
use solidcraft_doc::notes::{MAX_NOTE_CHARS, Note};
use solidcraft_kernel::api::record::Vec3;

use super::CommandSpec;
use super::print_features::{Cand, Matched, feature_list};
use crate::params::bad;
use crate::schema::print_features::{PrintFeaturesParams, PrintLeftOff, PrintNote, PrintToModel};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const CMD: &str = "print.to_model";
const CONTRACT: TypedContract<PrintFeaturesParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Print Callouts to Model", crate::checked!("print.to_model", print_to_model))
    .begins_edit()
    .icon("measure")
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintToModel>)
    .params(
        "as print.features (callouts, pages?, part, print, bodies?, units?) → plane, plane_name, notes: [{number, note, text}], replaced, \
         left_off: [{number, why}], changed_print. Each matched row becomes a note on the annotation plane `Print <part> Rev <rev>` (made the first \
         time, facing front), anchored on the face it was matched to and reading `F<n>  <callout>  ... (from print, not OK'd)`; \
         the design keeps a record of the print (part, revision, file, SHA-256) and each row's note and tolerance source beside its \
         Manufacture data. A second run on the same print replaces its unaccepted notes; the same part and revision with another \
         SHA-256 is a changed print and gets a plane of its own (changed_print). Notes are not semantic PMI: nothing reaches an exported \
         STEP until a row is accepted. One undo step.",
    )];

/// What every note says until a person accepts its row.
pub(crate) const NOT_OKD: &str = "(from print, not OK'd)";

fn print_to_model(s: &mut Session, p: &Value) -> Result<Value> {
    let (list, sizes) = feature_list(s, p, CMD)?;
    let key = PrintKey::of(&list);

    // The print's record: the same part, revision and file contents as one put on before. The
    // same part and revision with a different SHA-256 is a changed print: a plane of its own,
    // never merged into the old rows.
    let records = &s.doc.manufacture.prints;
    let same_part = |r: &PrintRecord| r.part == key.part && r.revision == key.revision;
    // A missing SHA-256 on either side can't tell two prints apart: that is the same print.
    let found = records
        .iter()
        .position(|r| same_part(r) && r.sha256 == key.sha256)
        .or_else(|| records.iter().position(|r| same_part(r) && (r.sha256.is_none() || key.sha256.is_none())));
    let changed_print = found.is_none() && records.iter().any(|r| same_part(r) && r.sha256.is_some() && key.sha256.is_some());
    let mut plane_name = plane_name(&list);
    if changed_print {
        let short: String = key.sha256.as_deref().unwrap_or("").chars().take(8).collect();
        plane_name = format!("{plane_name} ({short})");
    }
    check_name(&plane_name).map_err(|e| bad(CMD, e.to_string()))?;
    if found.is_none() && records.len() >= MAX_PRINTS {
        return Err(bad(CMD, format!("the design already keeps {MAX_PRINTS} prints")));
    }
    let old_rows: Vec<PrintRow> = found.map(|i| records[i].rows.clone()).unwrap_or_default();
    // A row a person decided on (accepted, or left off) stays as they left it.
    let decided = |n: u32| old_rows.iter().any(|r| r.number == n && (r.accepted || r.left_off));

    // Where each row goes, before anything changes. An accepted row keeps what it became.
    let mut wanted: Vec<(u32, Vec3, String, Option<ToleranceFrom>, PrintSize, String)> = Vec::new();
    let mut left_off = Vec::new();
    // Rows not on the model, kept in the record so the list shows every balloon.
    let mut off_rows: Vec<PrintRow> = Vec::new();
    let mut off = |number: u32, text: &str, why: &str| {
        left_off.push(PrintLeftOff { number, why: why.to_owned() });
        off_rows.push(PrintRow { number, text: text.to_owned(), why: Some(why.to_owned()), ..PrintRow::default() });
    };
    for (feature, size) in list.features.iter().zip(&sizes) {
        if decided(feature.number) {
            continue;
        }
        let text = feature.nominal_text.as_str();
        let why = match (feature.kind, size) {
            (FeatureKind::Note, _) => Some("a note on the print, not a size"),
            (FeatureKind::Gdt, _) => Some("a GD&T frame: which face it controls is not read yet"),
            (_, None) => Some("nothing on the model matched it"),
            _ => None,
        };
        if let Some(why) = why {
            off(feature.number, text, why);
            continue;
        }
        let Some(matched) = size else { continue };
        let Some(best) = matched.candidates.first() else {
            off(feature.number, text, "nothing on the model matched it");
            continue;
        };
        match anchor(s, best)? {
            Some(at) => wanted.push((
                feature.number,
                at,
                note_text(feature, list.units == PrintUnits::Inches),
                tolerance_from(feature),
                print_size(feature, matched),
                text.to_owned(),
            )),
            None => off(feature.number, text, "its face gave no point to put the note on"),
        }
    }
    if wanted.len() + off_rows.len() + old_rows.len() > MAX_PRINT_ROWS {
        return Err(bad(CMD, format!("more than {MAX_PRINT_ROWS} rows")));
    }

    // Everything that can fail is checked and every id taken before the design changes, so a
    // refusal leaves it as it was.
    let old_notes: Vec<u64> = old_rows.iter().filter(|r| !r.accepted).filter_map(|r| r.note).collect();
    let staying = s.doc.notes.iter().filter(|n| !old_notes.contains(&n.id)).count();
    if staying + wanted.len() > super::notes::MAX_NOTES {
        return Err(bad(CMD, "too many notes"));
    }
    let kept_plane = found.map(|i| s.doc.manufacture.prints[i].plane).filter(|id| s.doc.annotations.plane(*id).is_some());
    let new_plane_id = match kept_plane {
        Some(_) => None,
        None => Some(s.doc_mut().allocate_id()?),
    };
    let mut note_ids = Vec::with_capacity(wanted.len());
    for _ in 0..wanted.len() {
        note_ids.push(s.doc_mut().allocate_id()?);
    }

    // The print's plane: its record's while the design still has it, else made facing front
    // (checked against the design's planes before it goes on).
    let new_plane = match new_plane_id {
        None => None,
        Some(id) => {
            let plane = super::annotation::view_plane("front").ok_or_else(|| EngineError::Other("no front view plane".into()))?;
            let plane = AnnotationPlane {
                id,
                component: 0,
                name: plane_name.clone(),
                on: PlaneSource::Plane { plane: PlaneRef::Custom { plane } },
                sketch: solidcraft_sketch::Sketch::new(),
                frames: Vec::new(),
                datums: Vec::new(),
                hidden: false,
            };
            let mut probe = s.doc.annotations.clone();
            probe.planes.push(plane.clone());
            probe.validate().map_err(|e| bad(CMD, e.to_string()))?;
            Some(plane)
        }
    };
    let plane = match (kept_plane, new_plane) {
        (Some(id), _) => id,
        (None, Some(made)) => {
            let id = made.id;
            s.doc_mut().annotations.planes.push(made);
            id
        }
        (None, None) => return Err(EngineError::Other("no plane for the print".into())),
    };
    let plane_name = s.doc.annotations.plane(plane).map_or(plane_name, |pl| pl.name.clone());

    // The earlier run's notes come off (an id already gone is simply not on the model).
    let before = s.doc.notes.len();
    s.doc_mut().notes.retain(|n| !old_notes.contains(&n.id));
    let replaced = before - s.doc.notes.len();
    let mut notes = Vec::new();
    let mut rows: Vec<PrintRow> = old_rows.into_iter().filter(|r| r.accepted || r.left_off).collect();
    rows.extend(off_rows);
    for ((number, anchor, text, from, size, printed), id) in wanted.into_iter().zip(note_ids) {
        s.doc_mut().notes.push(Note { id, anchor, text: text.clone(), hidden: false, component: 0, plane: Some(plane) });
        notes.push(PrintNote { number, note: id, text });
        rows.push(PrintRow { number, note: Some(id), tolerance_from: from, size: Some(size), text: printed, ..PrintRow::default() });
    }
    // Where each new row sits on the print, and whether it was read off a scan.
    for row in rows.iter_mut().filter(|r| !(r.accepted || r.left_off)) {
        if let Some(f) = list.features.iter().find(|f| f.number == row.number) {
            row.scan = f.source == FeatureSource::Scan;
            row.page = f.print.as_ref().map(|p| p.page);
            row.area = f.print.as_ref().and_then(|p| p.area).filter(|a| a.iter().all(|v| (0.0..=1.0).contains(v)));
            row.listed = Some(Box::new(f.clone()));
        }
    }
    rows.sort_by_key(|r| r.number);
    let sha256 = key.sha256.or_else(|| found.and_then(|i| s.doc.manufacture.prints[i].sha256.clone()));
    let views = found.map(|i| s.doc.manufacture.prints[i].views.clone()).unwrap_or_default();
    let record = PrintRecord { part: key.part, revision: key.revision, file: key.file, sha256, plane, views, rows, units: Some(list.units) };
    let prints = &mut super::manufacture::manufacture(s).prints;
    match found {
        Some(i) => prints[i] = record,
        None => prints.push(record),
    }
    let reply = PrintToModel { plane, plane_name, notes, replaced, left_off, changed_print };
    serde_json::to_value(reply).map_err(|e| EngineError::Other(e.to_string()))
}

/// What a row keeps for accepting it later: its kind, the match's word, the print's value and
/// limits in model mm (the print's own, else the title block's), its count and the sizes it could be.
fn print_size(f: &Feature, m: &Matched) -> PrintSize {
    let kind = serde_json::to_value(f.kind).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
    let (upper, lower) = match (m.value_mm, m.limits_mm) {
        (Some(v), Some([lo, hi])) => (Some(hi - v), Some(lo - v)),
        _ => (None, None),
    };
    let candidates = m
        .candidates
        .iter()
        .map(|c| PrintCandidate {
            what: c.what.clone(),
            size: c.size,
            faces: c.faces.iter().take(MAX_CANDIDATE_PARTS).filter_map(face_of).collect(),
            at: c.at.iter().take(MAX_CANDIDATE_PARTS).copied().collect(),
        })
        .collect();
    PrintSize { kind, status: m.status.clone(), nominal: m.value_mm, upper, lower, count: f.count.max(1), candidates }
}

fn face_of(v: &Value) -> Option<PrintFace> {
    Some(PrintFace {
        body: v["body"].as_str()?.to_owned(),
        index: usize::try_from(v["index"].as_u64()?).ok()?,
        name: v["name"].as_str().map(str::to_owned),
    })
}

/// A print's key: its part, revision, file name (no folder) and SHA-256.
struct PrintKey {
    part: String,
    revision: Option<String>,
    file: String,
    sha256: Option<String>,
}

impl PrintKey {
    fn of(list: &FeatureList) -> Self {
        let file = list.print.file.rsplit(['/', '\\']).next().unwrap_or("").to_owned();
        let revision = list.part.revision.as_deref().map(str::trim).filter(|r| !r.is_empty()).map(str::to_owned);
        let sha256 = list.print.sha256.as_deref().map(str::to_ascii_lowercase).filter(|h| is_sha256(h));
        PrintKey { part: list.part.number.clone(), revision, file, sha256 }
    }
}

/// Where a row's tolerance comes from: printed with it, else the title block's default for its
/// decimal places as printed (the match picks that default by the places, never the model).
fn tolerance_from(f: &Feature) -> Option<ToleranceFrom> {
    if f.upper.is_some() || f.lower.is_some() {
        Some(ToleranceFrom::Print)
    } else if f.default_applied {
        Some(ToleranceFrom::TitleBlock)
    } else {
        None
    }
}

/// `Print <part> Rev <rev>`, or `Print <part>` with no revision.
fn plane_name(list: &FeatureList) -> String {
    match list.part.revision.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        Some(rev) => format!("Print {} Rev {rev}", list.part.number),
        None => format!("Print {}", list.part.number),
    }
}

/// A row's note: `F<n>  <callout as printed>`, then what a person must look at, then
/// [`NOT_OKD`]. Values in the print's units.
fn note_text(f: &Feature, inch: bool) -> String {
    let mut text = format!("F{}  {}", f.number, f.nominal_text);
    if f.default_applied
        && let (Some(u), Some(l)) = (f.default_upper, f.default_lower)
    {
        // The way the title block writes it: ".xxx tol ±.005" for three places (George).
        let pattern = match f.places {
            Some(0) => "x".to_owned(),
            Some(p) => format!(".{}", "x".repeat(p.min(6) as usize)),
            None => "title block".to_owned(),
        };
        if (u + l).abs() <= 1e-9 {
            text.push_str(&format!("  {pattern} tol \u{00B1}{}", number(u, inch)));
        } else {
            text.push_str(&format!("  {pattern} tol +{}/{}", number(u, inch), number(l, inch)));
        }
    }
    match f.status {
        FeatureStatus::NeedsReview if f.in_tolerance == Some(false) => {
            if let Some(v) = f.model_value {
                text.push_str(&format!("  model {}, outside", number(v, inch)));
            }
        }
        FeatureStatus::NeedsReview => text.push_str("  check which face"),
        _ => {}
    }
    text.push_str("  ");
    text.push_str(NOT_OKD);
    if text.chars().count() > MAX_NOTE_CHARS {
        let keep = MAX_NOTE_CHARS - NOT_OKD.chars().count() - 4;
        text = format!("{} .. {NOT_OKD}", text.chars().take(keep).collect::<String>());
    }
    text
}

/// A value as a print writes it: 4 places in inch with no leading zero (.3946), 3 in mm, trailing
/// zeros dropped.
fn number(v: f64, inch: bool) -> String {
    let fixed = if inch { format!("{v:.4}") } else { format!("{v:.3}") };
    let s = fixed.trim_end_matches('0').trim_end_matches('.');
    let s = if s.is_empty() || s == "-0" { "0" } else { s };
    if !inch {
        return s.to_owned();
    }
    match s.strip_prefix("-0.") {
        Some(rest) => format!("-.{rest}"),
        None => s.strip_prefix("0.").map_or_else(|| s.to_owned(), |rest| format!(".{rest}")),
    }
}

/// Where a matched size's note goes: where a position starts, else the middle of the first
/// edge of its first face, on the model's exact geometry.
fn anchor(s: &Session, size: &Cand) -> Result<Option<Vec3>> {
    if let Some([x, y, z]) = size.at.first() {
        return Ok(Some(Vec3::new(*x, *y, *z)));
    }
    let Some(face) = size.faces.first() else { return Ok(None) };
    let (Some(body), Some(index)) = (face["body"].as_str(), face["index"].as_u64()) else { return Ok(None) };
    let st = s.world_state()?;
    let Some(body) = st.body(body) else { return Ok(None) };
    let Ok(index) = usize::try_from(index) else { return Ok(None) };
    let topo = body.body.topology();
    let Some(loops) = topo.face_edge_loops(index) else { return Ok(None) };
    for (edge, _) in loops.iter().flatten() {
        let Some(curve) = usize::try_from(*edge).ok().and_then(|e| body.body.edge_curve(e)) else { continue };
        let [t0, t1] = curve.interval();
        if let Some(p) = curve.point(0.5 * (t0 + t1)) {
            return Ok(Some(p));
        }
    }
    Ok(None)
}
