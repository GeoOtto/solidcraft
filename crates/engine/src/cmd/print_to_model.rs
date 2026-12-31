//! `print.to_model`: the print's numbered feature list put on the 3D model, each row as a note
//! beside the face it was matched to, on one annotation plane for the print, every one read
//! "not OK'd" (cam-plan "Print callouts onto the model", piece 1). A note is never
//! semantic PMI, so no unaccepted row reaches an exported STEP; accepting a row (piece 2) turns its
//! note into a dimension, frame or datum.

use serde_json::Value;
use solidcraft_cam_sheet::features::{Feature, FeatureKind, FeatureList, FeatureSource, FeatureStatus, PrintUnits};
use solidcraft_doc::PlaneRef;
use solidcraft_doc::annotations::{AnnotationPlane, PlaneSource, check_name};
use solidcraft_doc::manufacture_print::{
    MAX_CANDIDATE_PARTS, MAX_PRINT_ROWS, MAX_PRINTS, PrintAnnotation, PrintCandidate, PrintFace, PrintRecord, PrintRow, PrintSize, PrintView,
    ToleranceFrom, is_sha256,
};
use solidcraft_doc::notes::{MAX_NOTE_CHARS, Note};
use solidcraft_kernel::api::record::Vec3;

use super::CommandSpec;
use super::print_accept::{makes_dimension, only_a_note};
use super::print_features::{Cand, Listed, Matched, feature_list};
use super::print_match::MAX_NAMED_FACES;
use super::print_places::{places_of, settle};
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
         time, facing front), anchored on the face it was matched to and reading `F<n>  <callout>  ... (not OK'd)`; \
         the design keeps a record of the print (part, revision, file, SHA-256) and each row's note and tolerance source beside its \
         Manufacture data. A second run on the same print replaces its unaccepted notes; the same part and revision with another \
         SHA-256 is a changed print and gets a plane of its own (changed_print). Notes are not semantic PMI: nothing reaches an exported \
         STEP until a row is accepted. One undo step.",
    )];

/// What the note of a size not found on the model says before [`NOT_OKD`].
pub(super) const NOT_FOUND_WORDS: &str = "  not found on the model";
/// What every note says until a person accepts its row.
pub(crate) const NOT_OKD: &str = "(not OK'd)";

fn print_to_model(s: &mut Session, p: &Value) -> Result<Value> {
    let Listed { list, sizes, signs, units_from, ordinates, aside } = feature_list(s, p, CMD)?;
    let key = PrintKey::of(&list);

    // The print's record: the same part, revision and file contents as one put on before. The
    // same part and revision with a different SHA-256 is a changed print: a plane of its own,
    // never merged into the old rows.
    let records = &s.doc.manufacture.prints;
    let same_part = |r: &PrintRecord| r.part == key.part && r.revision == key.revision;
    let found = key.record(records);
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
    let mut old_rows: Vec<PrintRow> = found.map(|i| records[i].rows.clone()).unwrap_or_default();
    // The same print's views laid over the part stay where they are.
    let mut laid = found.map(|i| records[i].laid.clone()).unwrap_or_default();
    // Every note not OK'd comes off, whatever becomes of its row.
    let old_notes: Vec<u64> = old_rows.iter().filter(|r| !r.accepted).filter_map(|r| r.note).collect();
    renumber(&mut old_rows, &mut laid, &list);
    // A row a person decided on (accepted, or left off) stays as they left it.
    let decided = |n: u32| old_rows.iter().any(|r| r.number == n && (r.accepted || r.left_off));
    // A note a person pointed at a face ("Point at face") goes back on that face.
    // A face that is gone: the note goes where it would unpointed, and the person is told (Vera).
    let mut pointed: Vec<(u32, PrintFace, Vec3)> = Vec::new();
    let mut warnings = Vec::new();
    for r in old_rows.iter().filter(|r| !(r.accepted || r.left_off)) {
        let Some(f) = &r.pointed else { continue };
        match face_point(s, &f.body, f.index)? {
            Some(at) => pointed.push((r.number, f.clone(), at)),
            None => warnings.push(format!(
                "F{}: the face its note was pointed at ({}) is gone, so the note went back to where it goes unpointed: point it again",
                r.number,
                f.name.clone().unwrap_or_else(|| format!("face {} of {}", f.index, f.body))
            )),
        }
    }
    let pointed_at = |n: u32| pointed.iter().find(|(m, ..)| *m == n);

    // Where each row goes, before anything changes. An accepted row keeps what it became.
    let mut wanted: Vec<(u32, Vec3, String, Option<ToleranceFrom>, PrintSize, String)> = Vec::new();
    let mut left_off = Vec::new();
    // Rows with no face to sit on (a note or GD&T frame on the print, a size the model doesn't
    // have): notes in a column beside the part on the print's top view, so every row is on the
    // model to accept (George: "notes should be added as well to the plan view").
    let mut beside: Vec<(u32, String, String, Option<PrintSize>, String)> = Vec::new();
    let inch = list.units == PrintUnits::Inches;
    let mut off = |feature: &Feature, size: Option<&Matched>, why: &str| {
        let words = match feature.kind {
            FeatureKind::Note | FeatureKind::Finish => "",
            FeatureKind::Gdt => "  GD&T: point it at its face",
            _ => NOT_FOUND_WORDS,
        };
        let text = with_words(&note_text(feature, inch), words);
        let size = size.filter(|m| !m.candidates.is_empty()).map(|m| print_size(s, feature, m));
        beside.push((feature.number, text, feature.nominal_text.clone(), size, why.to_owned()));
    };
    for (feature, size) in list.features.iter().zip(&sizes) {
        if decided(feature.number) {
            continue;
        }
        let text = feature.nominal_text.as_str();
        let why = match (feature.kind, size) {
            (FeatureKind::Note, _) => Some("a note on the print, not a size"),
            (FeatureKind::Gdt, _) => Some("a GD&T frame: which face it controls is not read yet"),
            (FeatureKind::Finish, _) => Some("a surface finish, not a size"),
            (_, None) => Some(not_found(feature.kind)),
            _ => None,
        };
        if let Some(why) = why {
            off(feature, size.as_ref(), why);
            continue;
        }
        let Some(matched) = size else { continue };
        let Some(best) = matched.candidates.first() else {
            off(feature, Some(matched), not_found(feature.kind));
            continue;
        };
        let at = match pointed_at(feature.number) {
            Some((_, _, at)) => Some(*at),
            None => anchor(s, best)?,
        };
        match at {
            Some(at) => {
                wanted.push((feature.number, at, note_text(feature, inch), tolerance_from(feature), print_size(s, feature, matched), text.to_owned()))
            }
            None => off(feature, Some(matched), "its face gave no point to put the note on"),
        }
    }
    // The column beside the part, from the model's exact box: none with no solid to go beside.
    let column = if beside.is_empty() { None } else { column_start(s, p)? };
    let mut off_rows: Vec<PrintRow> = Vec::new();
    if column.is_none() {
        for (number, _, printed, size, why) in beside.drain(..) {
            left_off.push(PrintLeftOff { number, why: why.clone() });
            off_rows.push(PrintRow { number, text: printed, why: Some(why), size, ..PrintRow::default() });
        }
    }
    if wanted.len() + beside.len() + off_rows.len() + old_rows.len() > MAX_PRINT_ROWS {
        return Err(bad(CMD, format!("more than {MAX_PRINT_ROWS} rows")));
    }

    // Everything that can fail is checked and every id taken before the design changes, so a
    // refusal leaves it as it was.
    let staying = s.doc.notes.iter().filter(|n| !old_notes.contains(&n.id)).count();
    if staying + wanted.len() + beside.len() > super::notes::MAX_NOTES {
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
    let mut beside_ids = Vec::with_capacity(beside.len());
    for _ in 0..beside.len() {
        beside_ids.push(s.doc_mut().allocate_id()?);
    }
    // The print's top view plane for the column: its record's while the design still has it.
    let old_views = found.map(|i| s.doc.manufacture.prints[i].views.clone()).unwrap_or_default();
    let kept_top = old_views.iter().find(|v| v.view == "top").map(|v| v.plane).filter(|id| s.doc.annotations.plane(*id).is_some());
    let top_id = match (beside.is_empty(), kept_top) {
        (true, _) | (false, Some(_)) => None,
        (false, None) => Some(s.doc_mut().allocate_id()?),
    };
    let base_name = kept_plane.and_then(|id| s.doc.annotations.plane(id)).map_or_else(|| plane_name.clone(), |pl| pl.name.clone());
    let top_name = format!("{base_name} top");
    if top_id.is_some() {
        check_name(&top_name).map_err(|e| bad(CMD, e.to_string()))?;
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
    let mut views = old_views;
    let top = match (kept_top, top_id) {
        (Some(id), _) => Some(id),
        (None, Some(id)) => {
            let name = top_name;
            let at = super::annotation::view_plane("top").ok_or_else(|| EngineError::Other("no top view plane".into()))?;
            let made = AnnotationPlane {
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
            probe.planes.push(made.clone());
            probe.validate().map_err(|e| bad(CMD, e.to_string()))?;
            s.doc_mut().annotations.planes.push(made);
            views.retain(|v| v.view != "top");
            views.push(PrintView { view: "top".into(), plane: id });
            Some(id)
        }
        (None, None) => None,
    };

    // The earlier run's notes come off (an id already gone is simply not on the model).
    let before = s.doc.notes.len();
    s.doc_mut().notes.retain(|n| !old_notes.contains(&n.id));
    let replaced = before - s.doc.notes.len();
    let mut notes = Vec::new();
    let counted: Vec<PrintRow> = old_rows.iter().filter(|r| r.count_said.is_some() || !r.places.is_empty()).cloned().collect();
    let by_hand: Vec<PrintRow> =
        old_rows.iter().filter(|r| !(r.accepted || r.left_off) && r.size.as_ref().is_some_and(|z| z.by_hand)).cloned().collect();
    let mut rows: Vec<PrintRow> = old_rows.into_iter().filter(|r| r.accepted || r.left_off).collect();
    for row in &rows {
        let Some(PrintAnnotation::Note { id }) = row.annotation else { continue };
        if let Some(note) = s.doc_mut().notes.iter_mut().find(|n| n.id == id) {
            note.text = numbered(&note.text, row.number);
        }
    }
    rows.extend(off_rows);
    for ((number, anchor, text, from, size, printed), id) in wanted.into_iter().zip(note_ids) {
        s.doc_mut().notes.push(Note { id, anchor, text: text.clone(), hidden: false, component: 0, plane: Some(plane) });
        notes.push(PrintNote { number, note: id, text });
        let pointed = pointed_at(number).map(|(_, f, _)| f.clone());
        rows.push(PrintRow { number, note: Some(id), tolerance_from: from, size: Some(size), text: printed, pointed, ..PrintRow::default() });
    }
    if let (Some(top), Some((start, step))) = (top, column) {
        for (k, ((number, text, printed, size, why), id)) in beside.into_iter().zip(beside_ids).enumerate() {
            let (anchor, pointed) = match pointed_at(number) {
                Some((_, f, at)) => (*at, Some(f.clone())),
                None => (Vec3::new(start.x, start.y - step * k as f64, start.z), None),
            };
            s.doc_mut().notes.push(Note { id, anchor, text: text.clone(), hidden: false, component: 0, plane: Some(top) });
            notes.push(PrintNote { number, note: id, text });
            rows.push(PrintRow { number, note: Some(id), size, text: printed, why: Some(why), pointed, ..PrintRow::default() });
        }
    }
    // A row kept from a reading in the other unit says so: its numbers stay in that unit.
    let before = found.map_or(list.units, |i| s.doc.manufacture.prints[i].units.unwrap_or(PrintUnits::Inches));
    for row in rows.iter_mut().filter(|r| r.accepted || r.left_off) {
        let own = row.listed_units.unwrap_or(before);
        row.listed_units = (own != list.units).then_some(own);
    }
    // Which places a callout over several covers. The person's answer to a TYP with no number, and
    // each place's sub-number, stay through another reading of the same callout.
    for row in rows.iter_mut().filter(|r| !(r.accepted || r.left_off)) {
        let Some(size) = sizes.get(row.number.wrapping_sub(1) as usize).and_then(Option::as_ref) else { continue };
        let before = counted.iter().find(|r| r.number == row.number && r.text == row.text);
        row.count_said = before.and_then(|r| r.count_said);
        if let (Some(n), Some(z)) = (row.count_said, row.size.as_mut()) {
            z.count = n;
        }
        let asks = row.asks_count();
        let Some(z) = row.size.as_mut() else { continue };
        if !asks && z.count < 2 {
            continue;
        }
        for (kept, found) in z.candidates.iter_mut().zip(&size.candidates) {
            // A list of faces cut short leaves places out.
            if found.faces.len() > MAX_NAMED_FACES {
                continue;
            }
            let faces: Vec<PrintFace> = found.faces.iter().filter_map(face_of).collect();
            kept.places = places_of(s, &found.what, found.size, &faces, &found.at);
        }
        settle(row, before.map(|r| r.places.as_slice()).unwrap_or_default());
    }
    // Where each new row sits on the print, and whether it was read off a scan.
    for row in rows.iter_mut().filter(|r| !(r.accepted || r.left_off)) {
        row.diameter_sign = signs.get(row.number.wrapping_sub(1) as usize).copied();
        if let Some(f) = list.features.iter().find(|f| f.number == row.number) {
            row.scan = f.source == FeatureSource::Scan;
            row.page = f.print.as_ref().map(|p| p.page);
            row.area = f.print.as_ref().and_then(|p| p.area).filter(|a| a.iter().all(|v| (0.0..=1.0).contains(v)));
            row.listed = Some(Box::new(f.clone()));
        }
    }
    rows.sort_by_key(|r| r.number);
    let sha256 = key.sha256.or_else(|| found.and_then(|i| s.doc.manufacture.prints[i].sha256.clone()));
    let counted_in = found.map(|i| s.doc.manufacture.prints[i].counted_in.clone()).unwrap_or_default();
    let print_lines = found.is_some_and(|i| s.doc.manufacture.prints[i].print_lines);
    let record = PrintRecord {
        part: key.part,
        revision: key.revision,
        file: key.file,
        sha256,
        plane,
        views,
        rows,
        units: Some(list.units),
        units_from,
        laid,
        print_lines,
        ordinates,
        aside,
        counted_in,
    };
    let prints = &mut super::manufacture::manufacture(s).prints;
    let index = found.unwrap_or(prints.len());
    match found {
        Some(i) => prints[i] = record,
        None => prints.push(record),
    }
    // A size a person measured is measured again on the same faces, against the limits just read.
    for old in &by_hand {
        if let Err(why) = super::print_measure::again(s, index, old) {
            warnings.push(format!("F{}: the size measured on it by hand was dropped, {why}: measure it again", old.number));
        }
    }
    super::print_views::tell_doubts(s, index);
    let read_now = |id: u64| s.doc.notes.iter().find(|n| n.id == id).map(|n| n.text.clone());
    for note in &mut notes {
        note.text = read_now(note.note).unwrap_or_else(|| std::mem::take(&mut note.text));
    }
    let reply = PrintToModel { plane, plane_name, notes, replaced, left_off, changed_print, warnings };
    serde_json::to_value(reply).map_err(|e| EngineError::Other(e.to_string()))
}

/// The rows of an earlier reading under the numbers this one gives the same callouts, told by their
/// place on the print: a reading that takes a text for a callout, or no longer does, moves the
/// numbers after it. A row whose callout is no callout now goes, unless it was accepted: that one
/// keeps a number past the others, for a person to take off.
fn renumber(rows: &mut Vec<PrintRow>, laid: &mut [solidcraft_doc::manufacture_print::LaidView], list: &FeatureList) {
    let placed = |f: &Feature| f.print.as_ref().and_then(|p| Some((p.page, p.area?)));
    // A reading that says no places (a list typed in) is told by its numbers, as it always was.
    if !list.features.iter().any(|f| placed(f).is_some()) {
        return;
    }
    // How far apart two boxes are, for two that are one callout's.
    let apart = |a: &[f64; 4], b: &[f64; 4]| {
        let far = a.iter().zip(b).map(|(x, y)| (x - y).abs());
        (far.clone().fold(0.0, f64::max) <= SAME_PLACE).then(|| far.sum::<f64>())
    };
    let mut last = list.features.iter().map(|f| f.number).max().unwrap_or(0);
    let mut moved: Vec<(u32, u32)> = Vec::new();
    rows.retain_mut(|row| {
        let (Some(page), Some(area)) = (row.page, row.area) else { return true };
        // The nearest one no other row has.
        let near = |f: &Feature| placed(f).filter(|(p, _)| *p == page).and_then(|(_, a)| apart(&a, &area));
        let free = list.features.iter().filter(|f| !moved.iter().any(|(_, taken)| *taken == f.number));
        let now = free.filter_map(|f| Some((f, near(f)?))).min_by(|(_, a), (_, b)| a.total_cmp(b)).map(|(f, _)| f);
        let number = match now {
            Some(f) => {
                // Read in the same unit, its words are the same callout's, as they are read now.
                if row.listed_units.is_none() || row.listed_units == Some(list.units) {
                    row.text.clone_from(&f.nominal_text);
                }
                f.number
            }
            None if row.accepted => {
                last = last.saturating_add(1);
                last
            }
            None => return false,
        };
        moved.push((row.number, number));
        row.number = number;
        if let Some(f) = row.listed.as_mut() {
            f.number = number;
        }
        true
    });
    for text in laid.iter_mut().flat_map(|v| v.texts.iter_mut().flatten()) {
        text.number = text.number.and_then(|n| moved.iter().find(|(old, _)| *old == n)).map(|(_, now)| *now);
    }
}

/// How near two boxes on a page are the same callout's, as a share of the page.
const SAME_PLACE: f64 = 0.004;

/// What a row keeps for accepting it later: its kind, the match's word, the print's value and
/// limits in model mm (the print's own, else the title block's), its count and the sizes it could be.
fn print_size(s: &Session, f: &Feature, m: &Matched) -> PrintSize {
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
            note_only: false,
            places: Vec::new(),
        })
        .map(|c| PrintCandidate { note_only: makes_dimension(&kind, &c.what) && only_a_note(s, &kind, &c), ..c })
        .collect();
    PrintSize { kind, status: m.status.clone(), nominal: m.value_mm, upper, lower, count: f.count.max(1), candidates, ..PrintSize::default() }
}

/// Why a size that was looked for is not on the model. A chamfer says so in its own words: builds
/// before chamfers were looked for wrote the other ones, and that row has to be read again.
fn not_found(kind: FeatureKind) -> &'static str {
    if kind == FeatureKind::Chamfer { "no chamfer on the model matched it" } else { NOTHING_MATCHED }
}

pub(super) const NOTHING_MATCHED: &str = "nothing on the model matched it";

fn face_of(v: &Value) -> Option<PrintFace> {
    Some(PrintFace {
        body: v["body"].as_str()?.to_owned(),
        index: usize::try_from(v["index"].as_u64()?).ok()?,
        name: v["name"].as_str().map(str::to_owned),
    })
}

/// A print's key: its part, revision, file name (no folder) and SHA-256.
pub(super) struct PrintKey {
    part: String,
    revision: Option<String>,
    file: String,
    sha256: Option<String>,
}

impl PrintKey {
    fn of(list: &FeatureList) -> Self {
        Self::new(&list.part.number, list.part.revision.as_deref(), &list.print.file, list.print.sha256.as_deref())
    }

    pub(super) fn new(part: &str, revision: Option<&str>, file: &str, sha256: Option<&str>) -> Self {
        let file = file.rsplit(['/', '\\']).next().unwrap_or("").to_owned();
        let revision = revision.map(str::trim).filter(|r| !r.is_empty()).map(str::to_owned);
        let sha256 = sha256.map(str::to_ascii_lowercase).filter(|h| is_sha256(h));
        PrintKey { part: part.trim().to_owned(), revision, file, sha256 }
    }

    /// The record of this print: the same part, revision and file contents. A missing SHA-256 on
    /// either side can't tell two prints apart: that is the same print.
    pub(super) fn record(&self, records: &[PrintRecord]) -> Option<usize> {
        let same_part = |r: &PrintRecord| r.part == self.part && r.revision == self.revision;
        records
            .iter()
            .position(|r| same_part(r) && r.sha256 == self.sha256)
            .or_else(|| records.iter().position(|r| same_part(r) && (r.sha256.is_none() || self.sha256.is_none())))
    }
}

/// Where a row's tolerance comes from: printed with it, else the title block's default for its
/// decimal places as printed (the match picks that default by the places, never the model).
pub(super) fn tolerance_from(f: &Feature) -> Option<ToleranceFrom> {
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

/// A kept note's text under the number its row has now.
fn numbered(text: &str, number: u32) -> String {
    match text.split_once(' ') {
        Some((head, rest)) if head.strip_prefix('F').is_some_and(|n| n.parse::<u32>().is_ok()) => format!("F{number} {rest}"),
        _ => text.to_owned(),
    }
}

/// A row's note: `F<n>  <callout as printed>`, then what a person must look at, then
/// [`NOT_OKD`]. Values in the print's units.
fn note_text(f: &Feature, inch: bool) -> String {
    let row = PrintRow { text: f.nominal_text.clone(), listed: Some(Box::new(f.clone())), ..PrintRow::default() };
    let units = if inch { PrintUnits::Inches } else { PrintUnits::Millimetres };
    let mut text = format!("F{}  {}", f.number, row.shown(Some(units)));
    if f.default_applied
        && let (Some(u), Some(l)) = (f.default_upper, f.default_lower)
    {
        // The way the title block writes it: ".xxx tol ±.005" for three places (George).
        let pattern = match f.places {
            Some(0) => "x tol".to_owned(),
            Some(p) => format!(".{} tol", "x".repeat(p.min(6) as usize)),
            None => "tol".to_owned(),
        };
        if (u + l).abs() <= 1e-9 {
            text.push_str(&format!("  {pattern} \u{00B1}{}", number(u, inch)));
        } else {
            text.push_str(&format!("  {pattern} +{}/{}", number(u, inch), number(l, inch)));
        }
    }
    // Which face to use is asked on the Print Callouts card, not in the view: one short label per
    // callout, so they don't pile on each other.
    if f.status == FeatureStatus::NeedsReview
        && f.in_tolerance == Some(false)
        && let Some(v) = f.model_value
    {
        // All its places, as the panel shows it: "model 2" says nothing of how far out it is.
        let model = if inch { format!("{v:.4}") } else { format!("{v:.3}") };
        let model = model.strip_prefix('0').filter(|_| inch).unwrap_or(&model);
        text.push_str(&format!("  model {model}, outside"));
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
    let Ok(index) = usize::try_from(index) else { return Ok(None) };
    face_point(s, body, index)
}

/// A point on face `index` of `body` for a note: the middle of the first edge of its outline,
/// on the model's exact geometry. None when the body or face is gone or has no edge.
pub(super) fn face_point(s: &Session, body: &str, index: usize) -> Result<Option<Vec3>> {
    let st = s.world_state()?;
    let Some(body) = st.body(body) else { return Ok(None) };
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

/// A note's text with `words` put just before [`NOT_OKD`].
fn with_words(text: &str, words: &str) -> String {
    match text.strip_suffix(NOT_OKD) {
        Some(head) if !words.is_empty() => format!("{}{words}  {NOT_OKD}", head.trim_end()),
        _ => text.to_owned(),
    }
}

/// Where the column of notes beside the part starts and how far apart they go, model mm: right
/// of the part's exact box (the bodies asked for, else every solid), level with its top-back
/// corner. None with no solid.
fn column_start(s: &Session, p: &Value) -> Result<Option<(Vec3, f64)>> {
    let asked: Option<Vec<&str>> = p["bodies"].as_array().map(|b| b.iter().filter_map(Value::as_str).collect());
    let st = s.world_state()?;
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for b in st.bodies.iter().filter(|b| !b.body.is_mesh() && asked.as_ref().is_none_or(|a| a.contains(&b.name.as_str()))) {
        let Ok(bx) = b.body.exact_bounds() else { continue };
        for (k, (l, h)) in [(bx.min.x, bx.max.x), (bx.min.y, bx.max.y), (bx.min.z, bx.max.z)].into_iter().enumerate() {
            lo[k] = lo[k].min(l);
            hi[k] = hi[k].max(h);
        }
    }
    if !(lo.iter().chain(&hi).all(|v| v.is_finite())) {
        return Ok(None);
    }
    let size = (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1.0);
    let step = (0.06 * size).clamp(3.0, 25.0);
    Ok(Some((Vec3::new(hi[0] + 2.0 * step, hi[1], hi[2]), step)))
}
