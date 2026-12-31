//! The list a person goes down after a print is put on the model (cam-plan "Print callouts onto
//! the model", piece 2 screen): `print.rows` lists every print and every balloon of it, as
//! printed, with what it stands as on the model; `print.leave_off` takes rows off the model a
//! person chose not to keep ("Leave off"); `print.note_face` moves a row's note onto a face a
//! person picked ("Point at face": "HARDEN THIS FACE" on the face it means). Accepting is
//! `print.accept`.

use serde_json::Value;
use solidcraft_doc::manufacture_print::{PrintAnnotation, PrintFace, PrintRecord, PrintRow};

use super::CommandSpec;
use super::print_accept::{is_confirmed, makes_dimension, standing, word};
use crate::params::bad;
use crate::schema::print_features::{
    PrintAsideListed, PrintCountInParams, PrintCountedIn, PrintCropListed, PrintFaceListed, PrintLeaveOffParams, PrintLeftOff, PrintLeftOffRows,
    PrintListed, PrintMoveWordsParams, PrintMovedWords, PrintNoteFaceParams, PrintNoteFaced, PrintPlaceListed, PrintRowListed, PrintRows,
    PrintRowsParams, PrintSizeListed,
};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const ROWS: &str = "print.rows";
const LEAVE_OFF: &str = "print.leave_off";
const ROWS_CONTRACT: TypedContract<PrintRowsParams> = TypedContract::new();
const LEAVE_OFF_CONTRACT: TypedContract<PrintLeaveOffParams> = TypedContract::new();
const NOTE_FACE: &str = "print.note_face";
const MOVE_WORDS: &str = "print.move_words";
const MOVE_WORDS_CONTRACT: TypedContract<PrintMoveWordsParams> = TypedContract::new();
const COUNT_IN: &str = "print.count_in";
const COUNT_IN_CONTRACT: TypedContract<PrintCountInParams> = TypedContract::new();
const NOTE_FACE_CONTRACT: TypedContract<PrintNoteFaceParams> = TypedContract::new();
/// Most rows one call leaves off.
const MAX_LEAVE_OFF: usize = 2000;

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new(ROWS, "Print Callouts", crate::checked!("print.rows", print_rows))
        .icon("measure")
        .contract(&ROWS_CONTRACT)
        .output(output_schema_for::<PrintRows>)
        .noundo()
        .read_only()
        .params(
            "plane? (one print's annotation plane) → prints: [{plane, name, part, revision, file, confirmed, rows: [{number, text (as \
             printed), state: waiting|accepted|left_off|not_on_model, why?, kind?, status?, print_mm?, upper_mm?, lower_mm?, \
             tolerance_from?, sizes: [{what, model_mm, faces: [{body, index}]}], confirmed}], \
             aside: [{text, from: title_block|table|revision|label, page, area, counted_in}] (the print's words that are no callout)}]",
        ),
    CommandSpec::new(LEAVE_OFF, "Leave Print Callouts Off", crate::checked!("print.leave_off", leave_off))
        .begins_edit()
        .icon("measure")
        .contract(&LEAVE_OFF_CONTRACT)
        .output(output_schema_for::<PrintLeftOffRows>)
        .params(
            "plane (the print's), rows: [balloon numbers] → left_off: [numbers], left: [{number, why}]. Each row's \"not OK'd\" note \
             comes off and a rerun of print.to_model leaves it off; print.accept can still accept it. One undo step.",
        ),
    CommandSpec::new(NOTE_FACE, "Point Print Note at Face", crate::checked!("print.note_face", note_face))
        .begins_edit()
        .icon("measure")
        .contract(&NOTE_FACE_CONTRACT)
        .output(output_schema_for::<PrintNoteFaced>)
        .params(
            "plane (the print's), row (balloon number), face: {body, index} → number, note, anchor [x, y, z] mm. The row's note, waiting \
             or OK'd, moves onto the face (a point on its edge, on the exact model), and a rerun of print.to_model keeps it there. One \
             undo step.",
        ),
    CommandSpec::new(MOVE_WORDS, "Move Print Callout Words", crate::checked!("print.move_words", move_words))
        .begins_edit()
        .icon("measure")
        .contract(&MOVE_WORDS_CONTRACT)
        .output(output_schema_for::<PrintMovedWords>)
        .params(
            "plane (the print's), rows: [balloon numbers] (default every row), at?: [x, y, z] model mm, the middle of the words of one \
             row → moved: [numbers]. The words stand there with their leader still on the part, saved with the design; without at they \
             go back to where the app puts them. One undo step.",
        ),
    CommandSpec::new(COUNT_IN, "Count Print Text as Dimension", crate::checked!("print.count_in", count_in))
        .begins_edit()
        .icon("measure")
        .contract(&COUNT_IN_CONTRACT)
        .output(output_schema_for::<PrintCountedIn>)
        .params(
            "plane (the print's), index (its place in the print's aside list of print.rows, from 0), text (its words there) → \
             counted_in: [texts]. A size that stands in the title block or a table is a dimension of the part: print.to_model run \
             again on the same print gives it a balloon. One undo step.",
        ),
];

fn print_rows(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintRowsParams = crate::schema::read(ROWS, p)?;
    let round = super::print_places::RoundFaces::default();
    let prints = s
        .doc
        .manufacture
        .prints
        .iter()
        .filter(|r| request.plane.is_none_or(|id| r.plane == id))
        .map(|r| {
            let told = super::print_settle::together_kept(s, r);
            let rows: Vec<PrintRowListed> =
                r.rows.iter().map(|row| listed(s, r, &round, row, told.as_ref().and_then(|t| t.get(&row.number)))).collect();
            PrintListed {
                plane: r.plane,
                name: s.doc.annotations.plane(r.plane).map(|pl| pl.name.clone()).unwrap_or_default(),
                part: r.part.clone(),
                revision: r.revision.clone(),
                file: r.file.clone(),
                sha256: r.sha256.clone(),
                units: r.units,
                units_from: r.units_from,
                confirmed: rows.iter().filter(|row| row.confirmed).count(),
                rows,
                aside: r
                    .aside
                    .iter()
                    .map(|a| PrintAsideListed {
                        text: a.text.clone(),
                        from: a.from,
                        page: a.page,
                        area: a.area,
                        counted_in: r.counted_in.contains(a),
                    })
                    .collect(),
                zero: super::print_zero::zero_of(s, r),
            }
        })
        .collect();
    serde_json::to_value(PrintRows { prints }).map_err(|e| EngineError::Other(e.to_string()))
}

/// `print`: the one it is of. `round`: the round faces of the model. `told`: what the whole print says of its place.
fn listed(
    s: &Session,
    print: &PrintRecord,
    round: &super::print_places::RoundFaces,
    row: &PrintRow,
    told: Option<&super::print_settle::Together>,
) -> PrintRowListed {
    use super::print_settle::Together;
    let ready = match told {
        Some(Together::At(_)) => is_confirmed(row) || super::print_accept::waits_for_a_place(row),
        Some(Together::Clash(_)) => false,
        None => is_confirmed(row),
    };
    let noted = row.note.is_some_and(|id| s.doc.notes.iter().any(|n| n.id == id));
    let deleted = row.accepted && !standing(s, row);
    let state = if row.accepted && !deleted {
        "accepted"
    } else if deleted {
        "not_on_model"
    } else if row.left_off {
        "left_off"
    } else if noted {
        "waiting"
    } else {
        "not_on_model"
    };
    let why = match state {
        "not_on_model" if deleted => Some("it was deleted from the model: accept it again".to_owned()),
        "not_on_model" => Some(row.why.clone().unwrap_or_else(|| "its note was deleted: put the print on again".to_owned())),
        _ => None,
    };
    let size = row.size.as_ref();
    let found = super::print_list::op_for(s, row);
    let model = s.world_state().ok();
    let check_op = match &row.check_op {
        None | Some(solidcraft_doc::manufacture_print::CheckOp::Unknown) => None,
        Some(solidcraft_doc::manufacture_print::CheckOp::FinalInspection) => Some("final".to_owned()),
        Some(solidcraft_doc::manufacture_print::CheckOp::Setup { id }) => Some(id.clone()),
    };
    PrintRowListed {
        number: row.number,
        text: row.shown(print.units),
        read_in: row.listed_units,
        state: state.to_owned(),
        why,
        kind: size.map(|z| z.kind.clone()).or_else(|| {
            let kind = serde_json::to_value(row.listed.as_ref()?.kind).ok()?;
            kind.as_str().map(str::to_owned)
        }),
        status: size.map(|z| z.status.clone()),
        print_mm: size.and_then(|z| z.nominal),
        upper_mm: size.and_then(|z| z.upper),
        lower_mm: size.and_then(|z| z.lower),
        looked: looked(row).map(str::to_owned),
        no_sign: no_sign(row),
        makes_dimension: size.is_some_and(|z| z.candidates.first().is_some_and(|c| !c.note_only && makes_dimension(&z.kind, &c.what))),
        count: row.count_said.or_else(|| row.listed.as_ref().map(|f| f.count.max(1))).or_else(|| size.map(|z| z.count)),
        places: size.and_then(places),
        asks_count: row.asks_count(),
        places_listed: row
            .places
            .iter()
            .map(|p| PrintPlaceListed {
                label: row.place_label(p.sub),
                sub: p.sub,
                at: p.at,
                out: p.out,
                faces: p.faces.iter().map(|f| PrintFaceListed { body: f.body.clone(), index: f.index }).collect(),
            })
            .collect(),
        tolerance_from: row.tolerance_from.map(|f| word(f).to_owned()),
        tolerance_left: row.tolerance_left().map(str::to_owned),
        sizes: size
            .map(|z| {
                z.candidates
                    .iter()
                    .enumerate()
                    .map(|(k, c)| {
                        // Told which it is, it is on its own faces and no others of its size.
                        let faces = if k == 0 && (state == "accepted" || z.status == "matched") {
                            super::print_places::faces_meant(s, round, row, c)
                        } else {
                            c.faces.iter().map(|f| (f.body.clone(), f.index)).collect()
                        };
                        let (how, also) = model.as_ref().map(|st| super::print_measure::ways(st, c, z)).unwrap_or_default();
                        PrintSizeListed {
                            what: c.what.clone(),
                            model_mm: c.size,
                            how: how.map(str::to_owned),
                            also,
                            faces: faces.into_iter().map(|(body, index)| PrintFaceListed { body, index }).collect(),
                        }
                    })
                    .collect()
            })
            .unwrap_or_default(),
        confirmed: noted && ready,
        scan: row.scan,
        page: row.page,
        area: row.area,
        crop: row.crop.map(|c| PrintCropListed { picture: c.picture, rect_px: c.rect_px }),
        no_crop: row.no_crop.clone(),
        suggested_op: super::print_list::listed_op(&found),
        check_op,
        final_inspection: found.final_inspection,
        kept_as_note: row.accepted && matches!(row.annotation, Some(PrintAnnotation::Note { .. })),
        words_at: row.words_at,
        one_of: row.one_of.filter(|_| state == "accepted" || !row.accepted && !ready),
        general_note: row.general_note() && super::print_views::on_view(s, &print.laid, row) != Some(true),
        on_view: super::print_views::on_view(s, &print.laid, row),
        pointed: row.pointed.as_ref().map(|f| PrintFaceListed { body: f.body.clone(), index: f.index }),
    }
}

/// A diameter the print shows no sign for: it may be a distance. For a row read before that was
/// kept, its words tell.
pub(super) fn no_sign(row: &PrintRow) -> bool {
    use solidcraft_cam_sheet::features::FeatureKind;
    let said = || {
        let text = row.text.to_uppercase();
        text.contains(['\u{00D8}', '\u{2300}', '\u{2205}']) || ["DIA", "THRU", "DRILL", "DEEP", "REAM"].iter().any(|w| text.contains(w))
    };
    row.listed.as_ref().is_some_and(|f| f.kind == FeatureKind::Diameter) && !row.diameter_sign.unwrap_or_else(said)
}

/// Whether the model was searched for the row, and what came of it (`PrintRowListed::looked`).
fn looked(row: &PrintRow) -> Option<&'static str> {
    use solidcraft_cam_sheet::features::FeatureKind;
    if row.size.is_some() {
        return Some("found");
    }
    if row.never_looked_for() {
        return Some("not_looked_for");
    }
    let kind = row.listed.as_ref()?.kind;
    let old = row.why.as_deref() == Some(super::print_to_model::NOTHING_MATCHED);
    Some(if old && kind == FeatureKind::Chamfer { "read_again" } else { "not_found" })
}

/// How many places have the row's first size: told when the print calls out several,
/// else one point is kept for each hole or chamfer. None for
/// other sizes, and past the most points kept.
fn places(size: &solidcraft_doc::manufacture_print::PrintSize) -> Option<u32> {
    let first = size.candidates.first()?;
    if !first.places.is_empty() {
        return u32::try_from(first.places.len()).ok();
    }
    let first = Some(first).filter(|c| matches!(c.what.as_str(), "hole" | "chamfer"))?;
    let kept = first.at.len();
    (1..solidcraft_doc::manufacture_print::MAX_CANDIDATE_PARTS).contains(&kept).then(|| u32::try_from(kept).ok()).flatten()
}

fn leave_off(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintLeaveOffParams = crate::schema::read(LEAVE_OFF, p)?;
    if request.rows.len() > MAX_LEAVE_OFF {
        return Err(bad(LEAVE_OFF, format!("at most {MAX_LEAVE_OFF} rows a call")));
    }
    let index = s
        .doc
        .manufacture
        .prints
        .iter()
        .position(|r| r.plane == request.plane)
        .ok_or_else(|| bad(LEAVE_OFF, format!("no print on annotation plane {}", request.plane)))?;
    let mut record = s.doc.manufacture.prints[index].clone();
    let mut done = Vec::new();
    let mut left = Vec::new();
    let mut notes = Vec::new();
    for number in request.rows {
        let Some(row) = record.rows.iter_mut().find(|r| r.number == number) else {
            left.push(PrintLeftOff { number, why: "not a row of this print".into() });
            continue;
        };
        if row.accepted && standing(s, row) {
            left.push(PrintLeftOff { number, why: "already accepted: undo, or delete it from the model".into() });
            continue;
        }
        notes.extend(row.note.take());
        row.left_off = true;
        row.accepted = false;
        row.annotation = None;
        if !done.contains(&number) {
            done.push(number);
        }
    }
    s.doc_mut().notes.retain(|n| !notes.contains(&n.id));
    super::manufacture::manufacture(s).prints[index] = record;
    serde_json::to_value(PrintLeftOffRows { left_off: done, left }).map_err(|e| EngineError::Other(e.to_string()))
}

fn count_in(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintCountInParams = crate::schema::read(COUNT_IN, p)?;
    let prints = &s.doc.manufacture.prints;
    let index = prints
        .iter()
        .position(|r| r.plane == request.plane)
        .ok_or_else(|| bad(COUNT_IN, format!("no print on annotation plane {}", request.plane)))?;
    let said = prints[index]
        .aside
        .get(request.index)
        .filter(|a| a.text == request.text)
        .cloned()
        .ok_or_else(|| bad(COUNT_IN, "the print has no such text there: list its rows again"))?;
    let counted = &mut super::manufacture::manufacture(s).prints[index].counted_in;
    if !counted.contains(&said) {
        counted.push(said);
    }
    let counted_in = counted.iter().map(|a| a.text.clone()).collect();
    serde_json::to_value(PrintCountedIn { counted_in }).map_err(|e| EngineError::Other(e.to_string()))
}

fn note_face(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintNoteFaceParams = crate::schema::read(NOTE_FACE, p)?;
    let index = s
        .doc
        .manufacture
        .prints
        .iter()
        .position(|r| r.plane == request.plane)
        .ok_or_else(|| bad(NOTE_FACE, format!("no print on annotation plane {}", request.plane)))?;
    let mut record = s.doc.manufacture.prints[index].clone();
    let row = record.rows.iter_mut().find(|r| r.number == request.row).ok_or_else(|| bad(NOTE_FACE, "not a row of this print"))?;
    let note = match (&row.annotation, row.note) {
        (Some(PrintAnnotation::Note { id }), _) => Some(*id),
        (None, note) => note,
        _ => None,
    }
    .filter(|id| s.doc.notes.iter().any(|n| n.id == *id))
    .ok_or_else(|| bad(NOTE_FACE, "the row has no note on the model to point: put the print on again"))?;
    let face = &request.face;
    let name = {
        let st = s.world_state()?;
        let body = st.body(&face.body).ok_or_else(|| bad(NOTE_FACE, format!("no body {}", face.body)))?;
        if face.index >= body.body.face_count() {
            return Err(bad(NOTE_FACE, format!("{} has no face {}", face.body, face.index)));
        }
        solidcraft_doc::naming::face_names(body).get(face.index).cloned()
    };
    let at =
        super::print_to_model::face_point(s, &face.body, face.index)?.ok_or_else(|| bad(NOTE_FACE, "that face gave no point to put the note on"))?;
    row.pointed = Some(PrintFace { body: face.body.clone(), index: face.index, name });
    let number = row.number;
    if let Some(n) = s.doc_mut().notes.iter_mut().find(|n| n.id == note) {
        n.anchor = at;
    }
    super::manufacture::manufacture(s).prints[index] = record;
    serde_json::to_value(PrintNoteFaced { number, note, anchor: [at.x, at.y, at.z] }).map_err(|e| EngineError::Other(e.to_string()))
}

fn move_words(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintMoveWordsParams = crate::schema::read(MOVE_WORDS, p)?;
    let prints = &s.doc.manufacture.prints;
    let index = prints
        .iter()
        .position(|r| r.plane == request.plane)
        .ok_or_else(|| bad(MOVE_WORDS, format!("no print on annotation plane {}", request.plane)))?;
    let has = |number: &u32| prints.get(index).is_some_and(|r| r.rows.iter().any(|row| row.number == *number));
    if let Some(number) = request.rows.iter().find(|n| !has(n)) {
        return Err(bad(MOVE_WORDS, format!("{number} is not a row of this print")));
    }
    if request.at.is_some_and(|at| request.rows.len() != 1 || at.iter().any(|v| !v.is_finite())) {
        return Err(bad(MOVE_WORDS, "`at` is where the words of one row go"));
    }
    let meant = |number: u32| request.rows.is_empty() || request.rows.contains(&number);
    let mut moved = Vec::new();
    if let Some(record) = super::manufacture::manufacture(s).prints.get_mut(index) {
        for row in record.rows.iter_mut().filter(|r| meant(r.number) && r.words_at != request.at) {
            row.words_at = request.at;
            moved.push(row.number);
        }
    }
    serde_json::to_value(PrintMovedWords { moved }).map_err(|e| EngineError::Other(e.to_string()))
}
