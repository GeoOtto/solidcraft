//! The print over the model (George, 2026-12-22: "add the print to the 3d model to scale with
//! each view kind of on top of the part"). `print.lay_views` finds each outside view of the part
//! on the print (the model's own visible lines from its six sides laid over the print's line work,
//! `solidcraft_io::print_views`), cuts it out with its dimensions and lays it on that side of the
//! part at true size, as a canvas. `print.edit_views` slides the views off the part or back on,
//! shows and hides them and takes them off. `print.laid_rows` says where each callout of the list
//! landed over the model.
//!
//! The views are pictures for a person: nothing here changes the model, a row or a tolerance. The
//! PDF is only read. A section is laid on a cut through the part where the print's cutting line is,
//! and showing it cuts the part there (a saved section of the same name). A detail at its own scale,
//! a 3D picture and a scanned page have no side of the part to lie on; they stay on the sheet and
//! the reply says so.

use serde_json::Value;
use solidcraft_doc::PlaneRef;
#[cfg(not(target_arch = "wasm32"))]
use solidcraft_doc::manufacture_print::{LaidText, MAX_LAID_TEXTS, MAX_TEXT_STRIPS};
use solidcraft_doc::manufacture_print::{LaidView, MAX_LAID, PrintAnnotation, PrintRecord, PrintRow};
use solidcraft_geom::prelude::*;

use super::CommandSpec;
use super::section::PrintCut;
use crate::params::bad;
use crate::schema::print_features::{
    PrintEditViewsParams, PrintFaceListed, PrintFacePlace, PrintLaidRow, PrintLaidRows, PrintLaidRowsParams, PrintLaidView, PrintLayViewsParams,
    PrintViewsEdited, PrintViewsLaid,
};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const LAY: &str = "print.lay_views";
const LAY_CONTRACT: TypedContract<PrintLayViewsParams> = TypedContract::new();
const EDIT: &str = "print.edit_views";
const EDIT_CONTRACT: TypedContract<PrintEditViewsParams> = TypedContract::new();
const ROWS: &str = "print.laid_rows";
const ROWS_CONTRACT: TypedContract<PrintLaidRowsParams> = TypedContract::new();
/// The furthest the views slide off the part, mm.
const MAX_STAND_OFF_MM: f64 = 10_000.0;

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new(LAY, "Lay Print on Part", crate::checked!("print.lay_views", lay_views))
        .begins_edit()
        .icon("canvas")
        .contract(&LAY_CONTRACT)
        .output(output_schema_for::<PrintViewsLaid>)
        .params(
            "plane (the print's), pdf (the print it was read from: the same bytes), stand_off_mm? (0: right on the part; the default is \
             where the views stand now), bodies? (default: every solid shown) → views: [{canvas, name, side, page, scale, fit, shown}], \
             left: [why a page or view stays on the sheet, or what to look at], replaced, switched_off: [another print's views on those \
             sides, hidden so two sets of dimensions don't lie on one face]. Lays each outside view of the part the print shows, with its \
             dimensions, on that side of the part at true size, as a canvas; the views laid before are replaced. Only pictures: \
             nothing on the model changes. One undo step.",
        ),
    CommandSpec::new(EDIT, "Move Print Views", crate::checked!("print.edit_views", edit_views))
        .begins_edit()
        .icon("canvas")
        .contract(&EDIT_CONTRACT)
        .output(output_schema_for::<PrintViewsEdited>)
        .params(
            "plane (the print's), canvases? (the views to change; default all), stand_off_mm? (how far off the part they stand, 0 on \
             it), visible?, remove? (true takes them off), print_lines? (all of the print's lines, or only what the model doesn't show) → views, removed. Slides the print views laid on the part, shows or hides \
             them, or takes them off. One undo step.",
        ),
    CommandSpec::new(ROWS, "Print Callouts on Part", crate::checked!("print.laid_rows", laid_rows))
        .icon("canvas")
        .contract(&ROWS_CONTRACT)
        .output(output_schema_for::<PrintLaidRows>)
        .noundo()
        .read_only()
        .params(
            "plane (the print's) → rows: [{number, canvas, shown, corners: [[x, y, z] x4], on_faces?}]: where each callout of the list landed on the \
             views laid over the part, mm, and where a matched one goes on the faces it is for. A callout on no laid view is left out.",
        ),
];

fn lay_views(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintLayViewsParams = crate::schema::read(LAY, p)?;
    reply(lay(s, &request)?)
}

fn reply(r: impl serde::Serialize) -> Result<Value> {
    serde_json::to_value(r).map_err(|e| EngineError::Other(e.to_string()))
}

fn print_at(s: &Session, plane: u64, cmd: &str) -> Result<usize> {
    s.doc.manufacture.prints.iter().position(|r| r.plane == plane).ok_or_else(|| bad(cmd, format!("no print is on plane {plane}")))
}

fn stand_off(mm: f64, cmd: &str) -> Result<f64> {
    if (0.0..=MAX_STAND_OFF_MM).contains(&mm) { Ok(mm) } else { Err(bad(cmd, format!("stand_off_mm must be from 0 to {MAX_STAND_OFF_MM}"))) }
}

/// How far off the part a laid view's canvas stands, mm; none when its plane was changed by hand.
pub fn stands_off(plane: &PlaneRef) -> Option<f64> {
    match plane {
        PlaneRef::Offset { base, distance } if matches!(**base, PlaneRef::Custom { .. }) => {
            distance.as_str().trim().strip_suffix("mm")?.trim().parse().ok().filter(|v: &f64| v.is_finite())
        }
        _ => None,
    }
}

/// How far a laid view's canvas moves to stand `mm` off the part, for the app to show while a
/// slider is dragged; none when its plane was changed by hand.
pub fn slid(plane: &PlaneRef, mm: f64) -> Option<cad_values::Vec3> {
    let now = stands_off(plane)?;
    match plane {
        PlaneRef::Offset { base, .. } => match base.as_ref() {
            PlaneRef::Custom { plane } => Some(plane.normal() * (mm - now)),
            _ => None,
        },
        _ => None,
    }
}

fn off_part(plane: cad_values::Plane, mm: f64) -> PlaneRef {
    PlaneRef::Offset { base: Box::new(PlaneRef::Custom { plane }), distance: format!("{mm} mm").as_str().into() }
}

/// Carry the laid views with the part they lie on (`print.zero_move`).
pub(super) fn carry(s: &mut Session, laid: &[LaidView], by: [f64; 3]) {
    let cuts = section_cuts(s, laid, &|_| true);
    super::section::carry_cuts(s, &cuts, by.into());
    for c in s.doc_mut().canvases.iter_mut().filter(|c| laid.iter().any(|v| c.id.number() == Some(v.canvas))) {
        if let PlaneRef::Offset { base, .. } = &mut c.plane
            && let PlaneRef::Custom { plane } = base.as_mut()
        {
            plane.origin += cad_values::Vec3::from(by);
        }
    }
}

fn edit_views(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintEditViewsParams = crate::schema::read(EDIT, p)?;
    let index = print_at(s, request.plane, EDIT)?;
    let to = request.stand_off_mm.map(|mm| stand_off(mm, EDIT)).transpose()?;
    let laid = s.doc.manufacture.prints[index].laid.clone();
    if let Some(other) = request.canvases.iter().flatten().find(|id| laid.iter().all(|v| v.canvas != **id)) {
        return Err(bad(EDIT, format!("canvas {other} is not a view of this print")));
    }
    let wanted =
        |id: Option<u64>| id.is_some_and(|id| laid.iter().any(|v| v.canvas == id) && request.canvases.as_ref().is_none_or(|c| c.contains(&id)));
    let mut views = 0;
    if let Some(lines) = request.print_lines {
        super::manufacture::manufacture(s).prints[index].print_lines = lines;
    }
    if request.remove == Some(true) {
        let before = s.doc.canvases.len();
        let gone = section_cuts(s, &laid, &wanted);
        super::section::drop_cuts(s, &gone);
        s.doc_mut().canvases.retain(|c| !wanted(c.id.number()));
        let removed = before - s.doc.canvases.len();
        super::manufacture::manufacture(s).prints[index].laid.retain(|v| !wanted(Some(v.canvas)));
        return reply(PrintViewsEdited { views, removed });
    }
    for c in s.doc_mut().canvases.iter_mut().filter(|c| wanted(c.id.number())) {
        if let Some(mm) = to
            && let PlaneRef::Offset { base, .. } = &c.plane
            && let PlaneRef::Custom { plane } = base.as_ref()
        {
            c.plane = off_part(*plane, mm);
        }
        if let Some(v) = request.visible {
            c.visible = v;
        }
        views += 1;
    }
    if let Some(on) = request.visible {
        show_cuts(s, &laid, &wanted, on);
    }
    reply(PrintViewsEdited { views, removed: 0 })
}

/// Whether a laid view is a section of the print, lying on a cut through the part.
pub fn is_section(v: &LaidView) -> bool {
    v.side.starts_with("section ")
}

/// The cuts of the print's sections among the `wanted` views; not one whose canvas was put on
/// another plane by hand.
fn section_cuts(s: &Session, laid: &[LaidView], wanted: &dyn Fn(Option<u64>) -> bool) -> Vec<PrintCut> {
    let cut = |v: &LaidView| {
        let c = s.doc.canvases.iter().find(|c| c.id.number() == Some(v.canvas))?;
        let PlaneRef::Offset { base, .. } = &c.plane else { return None };
        let PlaneRef::Custom { plane } = base.as_ref() else { return None };
        Some(PrintCut { canvas: v.canvas, name: c.name.clone(), plane: *plane })
    };
    laid.iter().filter(|v| is_section(v) && wanted(Some(v.canvas))).filter_map(cut).collect()
}

/// Cut the part where a print's section shown is, or stop cutting it there. One section is cut at a
/// time, so the last one shown hides the others.
fn show_cuts(s: &mut Session, laid: &[LaidView], wanted: &dyn Fn(Option<u64>) -> bool, on: bool) {
    let cuts = section_cuts(s, laid, wanted);
    let Some(last) = cuts.last() else { return };
    if !on {
        super::section::stop_cuts(s, &cuts);
        return;
    }
    super::section::show_cut(s, last);
    let others: Vec<u64> = s.doc.manufacture.prints.iter().flat_map(|r| &r.laid).filter(|v| is_section(v)).map(|v| v.canvas).collect();
    for c in s.doc_mut().canvases.iter_mut().filter(|c| c.id.number().is_some_and(|id| id != last.canvas && others.contains(&id))) {
        c.visible = false;
    }
}

fn laid_rows(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintLaidRowsParams = crate::schema::read(ROWS, p)?;
    let record = &s.doc.manufacture.prints[print_at(s, request.plane, ROWS)?];
    reply(PrintLaidRows { rows: rows_on(s, record) })
}

/// A laid view, whether it shows, and its canvas corners in the model: bottom left, bottom right,
/// top right, top left.
type ViewOn<'a> = (&'a LaidView, bool, [cad_values::Vec3; 4]);

fn views_on<'a>(s: &Session, record: &'a PrintRecord) -> Vec<ViewOn<'a>> {
    let vals = s.doc.evaluation_values();
    let state = s.model.state();
    let on = |v: &'a LaidView| {
        let c = s.doc.canvases.iter().find(|c| c.id.number() == Some(v.canvas))?;
        Some((v, c.visible, s.doc.canvas_corners(&vals, c, &state).ok()?))
    };
    record.laid.iter().filter_map(on).collect()
}

/// Whether a callout's middle is on the piece of the sheet a laid view shows.
fn holds(v: &LaidView, page: u32, [x0, y0, x1, y1]: [f64; 4]) -> bool {
    let (cx, cy, a) = (f64::midpoint(x0, x1), f64::midpoint(y0, y1), v.area);
    v.page == page && cx >= a[0] && cx <= a[2] && cy >= a[1] && cy <= a[3]
}

/// Whether one of the views `laid` on the part shows a row's callout; `None` when none is laid, or
/// the row has no place on the sheet.
pub(super) fn on_view(s: &Session, laid: &[LaidView], row: &PrintRow) -> Option<bool> {
    let (page, area) = (row.page?, row.area?);
    let mut there = laid.iter().filter(|v| s.doc.canvases.iter().any(|c| c.id.number() == Some(v.canvas))).peekable();
    there.peek()?;
    Some(there.any(|v| holds(v, page, area)))
}

/// The view a callout is on, and its box over the model, cornered as the view is.
fn box_on<'v, 'a>(views: &'v [ViewOn<'a>], row: &PrintRow) -> Option<(&'v ViewOn<'a>, [[f64; 3]; 4])> {
    let (page, [x0, y0, x1, y1]) = (row.page?, row.area?);
    // A callout in two pieces' reach is the smaller one's: the view it sits closest round.
    let size = |a: &[f64; 4]| (a[2] - a[0]) * (a[3] - a[1]);
    let view = views.iter().filter(|(v, _, _)| holds(v, page, [x0, y0, x1, y1])).min_by(|a, b| size(&a.0.area).total_cmp(&size(&b.0.area)))?;
    let (a, corners) = (view.0.area, view.2);
    let at = |x: f64, y: f64| {
        let (u, w) = ((x - a[0]) / (a[2] - a[0]), (a[3] - y) / (a[3] - a[1]));
        let along = corners[0].lerp(corners[1], u) + (corners[3] - corners[0]) * w;
        <[f64; 3]>::from(along)
    };
    Some((view, [at(x0, y1), at(x1, y1), at(x1, y0), at(x0, y0)]))
}

/// The ends of a callout's leader lines on its view, over the model (the first strip is its words).
fn leader_on((view, _, corners): &ViewOn, number: u32) -> Vec<cad_values::Vec3> {
    let texts = view.texts.iter().flatten().filter(|t| t.number == Some(number));
    let at = |u: f64, down: f64| corners[0].lerp(corners[1], u) + (corners[3] - corners[0]) * (1.0 - down);
    texts.flat_map(|t| t.strips.iter().skip(1)).flat_map(|[u0, v0, u1, v1, _]| [at(*u0, *v0), at(*u1, *v1)]).collect()
}

/// The print's zero for each row counted from one, and what each view's sizes are counted from.
#[derive(Default)]
struct Zeros {
    rows: std::collections::HashMap<u32, cad_geom::callout_place::Zero>,
    /// By the view's canvas.
    views: std::collections::HashMap<u64, cad_geom::callout_place::Zero>,
}

/// A print with no 0 has none. A 0 is often on one side of its view only, with sizes counted from it
/// on the other too, or in a view beside it: those tell by where their own lines stand. `together`:
/// a view that tells of none takes the one the others agree on.
fn zeros_told(
    s: &Session,
    st: &solidcraft_doc::ModelState,
    rims: &super::print_faces::Rims,
    record: &PrintRecord,
    views: &[ViewOn],
    together: bool,
) -> Zeros {
    if record.ordinates.is_empty() {
        return Zeros::default();
    }
    let print = super::print_zero::zero_of(s, record).map_or([None; 3], |z| z.zero_mm);
    let mut views_count: std::collections::HashMap<u64, Vec<cad_geom::callout_place::Counted>> = Default::default();
    for row in &record.rows {
        let Some((view, corners)) = box_on(views, row) else { continue };
        let counted = super::print_faces::counted_from(st, rims, row, corners, &leader_on(view, row.number));
        views_count.entry(view.0.canvas).or_default().extend(counted);
    }
    let (canvases, counted): (Vec<u64>, Vec<Vec<_>>) = views_count.into_iter().unzip();
    let zeros = if together {
        cad_geom::callout_place::views_zeros(&counted, print)
    } else {
        counted.iter().map(|on| cad_geom::callout_place::view_zero(on, print)).collect()
    };
    let zero = |at| cad_geom::callout_place::Zero { at, at_line: true, ..Default::default() };
    Zeros { rows: super::print_zero::of_rows(s, record), views: canvases.into_iter().zip(zeros.into_iter().map(zero)).collect() }
}

/// What a laid view says of where a row's callout is.
fn told(view: &ViewOn, number: u32, zeros: &Zeros) -> super::print_faces::Told {
    super::print_faces::Told {
        lines: leader_on(view, number),
        zero: zeros.rows.get(&number).copied().unwrap_or_default(),
        by_line: zeros.views.get(&view.0.canvas).copied().unwrap_or_default(),
    }
}

/// Every place each row's size could be, with the view its callout is on; none for a row with no
/// size told a place this way, or left off. Ends early when a person presses Stop: the caller asks.
pub(super) fn could_be(s: &Session, record: &PrintRecord) -> Vec<(u32, Option<u64>, super::print_faces::Could)> {
    let views = views_on(s, record);
    let Ok(st) = s.world_state() else { return Vec::new() };
    let rims = super::print_faces::Rims::of(&st);
    let zero = zeros_told(s, &st, &rims, record, &views, true);
    let of = |row: &PrintRow| {
        let on = box_on(&views, row).map(|(view, corners)| (view.0.canvas, corners, told(view, row.number, &zero)));
        let could = super::print_faces::could_be(&st, &rims, row, on.as_ref().map(|(_, corners, told)| (*corners, told)))?;
        Some((row.number, on.map(|(canvas, ..)| canvas), could))
    };
    record.rows.iter().filter(|r| !r.left_off).take_while(|_| !super::print_progress::stopped()).filter_map(of).collect()
}

/// Where a row's dimension goes, and what else it could be: the place its callout stands at on the
/// views laid over the part, when that tells, and how many places on the part have its size.
#[derive(Default)]
pub(super) struct Standing {
    pub spot: Option<super::print_faces::Spot>,
    pub places: usize,
    /// A laid view shows its callout.
    pub laid: bool,
    /// Its own dimension line runs another way than every place found.
    pub elsewhere: bool,
    /// Only the whole print's dimensions together tell the spot.
    pub together: bool,
    /// The dimensions it can't be at one place with, by their lines.
    pub clash: Vec<u32>,
}

/// [`Standing`] of each asked row by balloon number. `asked` is each row's number and the size
/// picked.
pub(super) fn standing_at(s: &Session, record: &PrintRecord, asked: &[(u32, Option<usize>)]) -> std::collections::HashMap<u32, Standing> {
    let views = views_on(s, record);
    let Ok(st) = s.world_state() else { return Default::default() };
    let rims = super::print_faces::Rims::of(&st);
    let zero = zeros_told(s, &st, &rims, record, &views, false);
    let stands = |(number, pick): &(u32, Option<usize>)| {
        let row = record.rows.iter().find(|r| r.number == *number)?;
        let on = box_on(&views, row);
        let laid = on.is_some();
        let on = on.map(|(view, corners)| (corners, told(view, *number, &zero)));
        let spot = on.as_ref().and_then(|(corners, told)| super::print_faces::stands_at(&st, &rims, row, *pick, *corners, told));
        let elsewhere =
            spot.is_none() && on.as_ref().is_some_and(|(corners, told)| super::print_faces::drawn_elsewhere(&st, &rims, row, *pick, *corners, told));
        let places = super::print_faces::places_with(&st, &rims, row, *pick);
        Some((*number, Standing { spot, places, laid, elsewhere, ..Default::default() }))
    };
    asked.iter().filter_map(stands).collect()
}

/// [`standing_at`], and for a row its own lines alone don't tell, what the whole print's dimensions
/// settled together do. A size a person picked keeps to that one.
pub(super) fn standing_together(s: &Session, record: &PrintRecord, asked: &[(u32, Option<usize>)]) -> std::collections::HashMap<u32, Standing> {
    let mut standing = standing_at(s, record, asked);
    // Its own lines were looked at for the first of the sizes that fit only: which of them it is, the
    // whole print tells.
    let several = |z: &solidcraft_doc::manufacture_print::PrintSize| z.status == "several" && !z.by_hand && !z.picked;
    let several = |number: u32| record.rows.iter().any(|r| r.number == number && r.size.as_ref().is_some_and(several));
    for (number, _) in asked.iter().filter(|(number, pick)| pick.is_none() && several(*number)) {
        if let Some(stands) = standing.get_mut(number) {
            stands.spot = None;
        }
    }
    // One by one a row its own lines tell needs no other; all at once they are checked together.
    let untold = |t: &Standing| t.laid && (t.spot.is_none() || asked.len() > 1);
    let Some(st) = s.world_state().ok().filter(|_| standing.values().any(untold)) else { return standing };
    let together = super::print_settle::together_kept(s, record).unwrap_or_else(|| super::print_settle::together(s, record));
    let (views, rims) = (views_on(s, record), super::print_faces::Rims::of(&st));
    for (number, pick) in asked {
        let (Some(told), Some(stands)) = (together.get(number), standing.get_mut(number).filter(|t| t.laid)) else { continue };
        let place = match told {
            super::print_settle::Together::At(place) => place,
            super::print_settle::Together::Clash(with) => {
                stands.clash.clone_from(with);
                continue;
            }
        };
        if stands.spot.is_some() {
            continue;
        }
        let Some(row) = record.rows.iter().find(|r| r.number == *number) else { continue };
        let spot = box_on(&views, row).and_then(|(_, corners)| super::print_faces::spot_of(&st, &rims, row, corners, place));
        stands.spot = spot.filter(|spot| pick.is_none_or(|k| k == spot.index));
        stands.together = stands.spot.is_some();
        stands.elsewhere &= !stands.together;
    }
    standing
}

/// Rows accepted before that may be on another place than the print means say so, and stay as they
/// are.
pub(super) fn tell_doubts(s: &mut Session, index: usize) {
    let doubts = {
        let Some(record) = s.doc.manufacture.prints.get(index) else { return };
        let dimension = |r: &&PrintRow| r.accepted && r.one_of.is_none() && !matches!(r.annotation, None | Some(PrintAnnotation::Note { .. }));
        let asked: Vec<&PrintRow> = record.rows.iter().filter(dimension).collect();
        let Ok(st) = s.world_state() else { return };
        if asked.is_empty() {
            return;
        }
        let rims = super::print_faces::Rims::of(&st);
        let numbers: Vec<(u32, Option<usize>)> = asked.iter().map(|r| (r.number, None)).collect();
        let standing = standing_at(s, record, &numbers);
        let sized = |r: &PrintRow, k: usize| r.size.as_ref().and_then(|z| z.candidates.get(k)).map(|c| c.size);
        // The print's lines tell the size it was accepted with (that one is first).
        let its_size = |r: &PrintRow| {
            let told = standing.get(&r.number).and_then(|t| t.spot.as_ref()).and_then(|spot| sized(r, spot.index));
            told.zip(sized(r, 0)).is_some_and(|(told, own)| (told - own).abs() <= cad_geom::callout_place::SAME_MM)
        };
        // A round's leader tells the same as when it was accepted.
        let led = |r: &PrintRow| its_size(r) && standing.get(&r.number).and_then(|t| t.spot.as_ref()).is_some_and(|spot| spot.along.is_none());
        // Another size of the part reads the same on the print, and neither its lines nor a person
        // said this one.
        let picked = |r: &PrintRow| r.size.as_ref().is_some_and(|z| z.picked);
        let reads_same = |r: &PrintRow| {
            let t = standing.get(&r.number).filter(|t| t.laid && !picked(r) && !its_size(r) && super::print_faces::another_reads_same(r))?;
            u32::try_from(t.places).ok().filter(|n| *n > r.size.as_ref().map_or(1, |z| super::print_faces::called_out(z, z.candidates.first())))
        };
        let elsewhere = |r: &PrintRow| {
            let places = r.size.as_ref().map_or(1, |z| super::print_faces::called_out(z, z.candidates.first()));
            standing.get(&r.number).filter(|t| t.elsewhere).map(|_| places.saturating_add(1))
        };
        let doubt = |r: &PrintRow| Some((r.number, super::print_faces::in_doubt(&st, &rims, r).or_else(|| elsewhere(r)).or_else(|| reads_same(r))?));
        asked.into_iter().filter(|r| !led(r)).filter_map(doubt).collect::<Vec<(u32, u32)>>()
    };
    if doubts.is_empty() {
        return;
    }
    if let Some(print) = super::manufacture::manufacture(s).prints.get_mut(index) {
        for row in &mut print.rows {
            row.one_of = doubts.iter().find(|(n, _)| *n == row.number).map(|(_, places)| *places).or(row.one_of);
        }
    }
}

/// Where a print's callouts landed over the model.
fn rows_on(s: &Session, record: &PrintRecord) -> Vec<PrintLaidRow> {
    let views = views_on(s, record);
    let rims = (!record.print_lines && !views.is_empty())
        .then(|| s.world_state().ok())
        .flatten()
        .map(|st| (super::print_faces::Rims::of(&st), st))
        .map(|(rims, st)| (st, rims));
    let zero = rims.as_ref().map(|(st, rims)| zeros_told(s, st, rims, record, &views, false)).unwrap_or_default();
    let round = super::print_places::RoundFaces::default();
    let place = |row: &PrintRow| {
        let (view, corners) = box_on(&views, row)?;
        let (v, shown, _) = view;
        // A section's callouts lie on its cut, with its picture.
        let on_faces = match &rims {
            Some((st, rims)) if v.texts.is_some() && !is_section(v) => on_faces(s, st, rims, view, row, corners, &told(view, row.number, &zero)),
            _ => Vec::new(),
        };
        let far_ends = rims.as_ref().map(|(_, rims)| super::print_faces::far_ends(rims, row)).unwrap_or_default();
        let runs = rims
            .as_ref()
            .filter(|_| is_section(v))
            .and_then(|(st, rims)| super::print_faces::runs(st, rims, row, corners, &told(view, row.number, &zero)));
        let size = row.size.as_ref().and_then(|z| z.candidates.first());
        let between = rims.as_ref().filter(|_| row.places.is_empty());
        let between = between.and_then(|(st, rims)| super::print_faces::length_faces(st, rims, row, corners, &told(view, row.number, &zero)));
        let faces = between.or_else(|| Some(super::print_places::faces_meant(s, &round, row, size?))).unwrap_or_default();
        let faces = faces.into_iter().map(|(body, index)| PrintFaceListed { body, index }).collect();
        Some(PrintLaidRow { number: row.number, canvas: v.canvas, shown: *shown, corners, on_faces, faces, runs, far_ends })
    };
    record.rows.iter().filter_map(place).collect()
}

/// A matched callout's places on the faces it is for, standing as far off them as its view stands
/// off the part.
fn on_faces(
    s: &Session,
    st: &solidcraft_doc::ModelState,
    rims: &super::print_faces::Rims,
    view: &ViewOn,
    row: &PrintRow,
    corners: [[f64; 3]; 4],
    told: &super::print_faces::Told,
) -> Vec<PrintFacePlace> {
    let off = s.doc.canvases.iter().find(|c| c.id.number() == Some(view.0.canvas)).and_then(|c| stands_off(&c.plane)).unwrap_or(0.0);
    super::print_faces::places(st, rims, row, corners, told, off.max(0.0))
}

#[cfg(target_arch = "wasm32")]
fn lay(_s: &mut Session, _request: &PrintLayViewsParams) -> Result<PrintViewsLaid> {
    Err(bad(LAY, "a print is laid on the part in the desktop app"))
}

#[cfg(not(target_arch = "wasm32"))]
use desktop::lay;
#[cfg(not(target_arch = "wasm32"))]
pub use desktop::{LayInput, lay_ahead, lay_input, lay_is_ready};

#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use std::sync::{Arc, Mutex};

    use cad_values::{Plane, Seg2, Vec2, Vec3};
    use solidcraft_doc::ModelState;
    use solidcraft_doc::canvas::Canvas;
    use solidcraft_io::print_cut::{Cut, TextStrips, cut_view, text_strips};
    use solidcraft_io::print_lines::PageLines;
    use solidcraft_io::print_lines::read_page_lines;
    use solidcraft_io::print_read::TextSpan;
    use solidcraft_io::print_views::sections::{CuttingLine, cutting_lines, place_section, share_again};
    use solidcraft_io::print_views::{FoundView, Left, ModelView, Side, look_for_views, stated_scales, toward_reader};
    use solidcraft_kernel::hlr::{self, Visibility};

    use super::super::print_progress::{self, PRINT_STOPPED};
    use super::*;

    /// Most pages looked through for views, and most bodies and edges a side is drawn from.
    const MAX_PAGES: usize = 12;
    const MAX_BODIES: usize = 500;
    const MAX_EDGES: usize = 20_000;
    /// How closely a curve's points follow it, mm, and the points an edge is taken at.
    const CHORD_MM: f64 = 0.02;
    const EDGE_POINTS: u32 = 24;
    /// How far off the part's outermost face a view lies when it is "right on" it, as a share of the
    /// part's size, so the picture is not half in the face.
    const LIFT: f64 = 5e-4;
    /// Longest the part's hidden lines are worked out.
    const HLR_TIME: std::time::Duration = std::time::Duration::from_secs(20);

    /// The share of its lines under which a view laid is said to be worth checking.
    const SURE_FIT: f64 = 0.7;
    /// Longest the part is cut to find where a page's sections are.
    const SECTION_TIME: std::time::Duration = std::time::Duration::from_secs(30);
    /// How much a cut looking the way the print's arrows do is favored over one looking back, as a
    /// share of its lines; and each less likely line, less.
    const ARROWS_FAVOR: f64 = 0.05;
    const LATER_LINE: f64 = 0.004;

    /// What laying a print's views needs, taken from the session so the slow part can run on a
    /// worker thread.
    #[derive(Clone)]
    pub struct LayInput {
        state: Arc<ModelState>,
        /// The solids the views are found by.
        bodies: Vec<String>,
        pdf: String,
        /// The print the list was read from.
        sha256: Option<String>,
    }

    /// A view found and cut out, ready to lay.
    #[derive(Clone)]
    struct Ready {
        page: u32,
        view: FoundView,
        cut: Cut,
        /// The view's texts, by where each stands on the page.
        texts: Vec<TextStrips>,
        /// The page's size, mm.
        sheet: [f64; 2],
        /// The model's outermost point toward the view's reader (the cut, for a section), along its
        /// axis, mm.
        reach: f64,
        /// For a section, its title (`SECTION B-B`), and the cut along the same axis, mm.
        section: Option<(String, f64)>,
    }

    struct Made {
        ready: Vec<Ready>,
        left: Vec<String>,
    }

    /// The last views made ahead ([`lay_ahead`]), and what for.
    static AHEAD: Mutex<Option<(LayInput, Arc<Made>)>> = Mutex::new(None);

    /// The input for [`lay_ahead`] as the session holds it now.
    pub fn lay_input(s: &Session, plane: u64, pdf: &str) -> Result<LayInput> {
        input(s, print_at(s, plane, LAY)?, pdf, None)
    }

    fn input(s: &Session, index: usize, pdf: &str, asked: Option<&[String]>) -> Result<LayInput> {
        let state = s.world_state()?;
        if let Some(missing) = asked.into_iter().flatten().find(|n| state.bodies.iter().all(|b| b.name != **n)) {
            return Err(bad(LAY, format!("no body `{missing}`")));
        }
        let fixtures = super::super::manufacture_fixture_left_out::not_the_part(s);
        let wanted = |name: &str| asked.map_or_else(|| s.body_visible(name) && !fixtures.contains(name), |a| a.iter().any(|n| n == name));
        let bodies: Vec<String> = state.bodies.iter().filter(|b| !b.body.is_mesh() && wanted(&b.name)).map(|b| b.name.clone()).collect();
        if bodies.is_empty() {
            return Err(bad(LAY, "no solid is shown to lay the print on"));
        }
        if bodies.len() > MAX_BODIES {
            return Err(bad(LAY, format!("more than {MAX_BODIES} bodies are shown: show only the part the print is of")));
        }
        Ok(LayInput { state, bodies, pdf: pdf.to_owned(), sha256: s.doc.manufacture.prints[index].sha256.clone() })
    }

    /// Finds and cuts out the print's views without the session, so the app can do it on a worker
    /// thread while the window keeps drawing; a `print.lay_views` of the same print on the same
    /// model right after takes them. The error is the one the command would give.
    pub fn lay_ahead(input: LayInput) -> std::result::Result<(), String> {
        let keep = |made| {
            if let Ok(mut last) = AHEAD.lock() {
                *last = made;
            }
        };
        keep(None);
        let made = make(&input)?;
        keep(Some((input, Arc::new(made))));
        Ok(())
    }

    impl LayInput {
        /// Whether what was made for `was` is what this one asks for: the same solids, shown the
        /// same, and the same print.
        fn same_as(&self, was: &Self) -> bool {
            // The solids themselves, not the state holding them: in an assembly that is made anew by
            // any edit, a setup's too.
            let solid = |of: &Self, name: &String| of.state.bodies.iter().find(|b| b.name == *name).map(|b| b.body.clone());
            let unchanged = |name: &String| solid(was, name).zip(solid(self, name)).is_some_and(|(a, b)| a.same_shape(&b) || a.same_content(&b));
            (&was.bodies, &was.pdf, &was.sha256) == (&self.bodies, &self.pdf, &self.sha256)
                && (Arc::ptr_eq(&was.state, &self.state) || self.bodies.iter().all(unchanged))
        }
    }

    /// Whether `print.lay_views` would take what [`lay_ahead`] made. False when the design was
    /// changed meanwhile: the command would then find the views again, on the caller's thread.
    pub fn lay_is_ready(s: &Session, plane: u64, pdf: &str) -> bool {
        lay_input(s, plane, pdf).is_ok_and(|input| AHEAD.lock().is_ok_and(|last| last.as_ref().is_some_and(|(was, _)| input.same_as(was))))
    }

    /// The views made ahead for this very model and print, else made now.
    fn made(input: &LayInput) -> std::result::Result<Arc<Made>, String> {
        let ahead = AHEAD.lock().ok().and_then(|mut last| last.take_if(|(was, _)| input.same_as(was)));
        match ahead {
            Some((_, made)) => Ok(made),
            None => make(input).map(Arc::new),
        }
    }

    fn make(input: &LayInput) -> std::result::Result<Made, String> {
        let (bytes, _) = super::super::print_read::read_files(&input.pdf, None)?;
        if input.sha256.as_deref().is_some_and(|sha| super::super::print_read::sha256(&bytes) != sha) {
            return Err("that PDF is not the print the list was read from: pick the print it was read from".into());
        }
        let text = solidcraft_io::print_read::read_print_text(&bytes).map_err(|e| e.to_string())?;
        let bodies: Vec<_> = input.state.bodies.iter().filter(|b| input.bodies.contains(&b.name)).map(|b| &b.body).collect();
        // Told to this thread's progress, and asked by the threads the sides are drawn on too.
        let told = print_progress::current();
        let stop = || told.as_ref().is_some_and(|p| p.stopped());
        let started = std::time::Instant::now();
        let seen = model_views_of(&bodies, &Side::ALL, &|| stop() || started.elapsed() > HLR_TIME);
        if stop() {
            return Err(PRINT_STOPPED.into());
        }
        let mut out = Made { ready: Vec::new(), left: Vec::new() };
        // Matched by every edge, hidden ones and all, a casting's views come out too unlike the print
        // to find, so it is said.
        let models = seen.unwrap_or_else(|| {
            out.left.push("the part's hidden lines could not be worked out in time, so some views may not be found".to_owned());
            model_views_of(&bodies, &Side::ALL, &|| true).unwrap_or_default()
        });
        if text.pages.len() > MAX_PAGES {
            out.left.push(format!("only the first {MAX_PAGES} pages were looked at"));
        }
        for page in text.pages.iter().take(MAX_PAGES) {
            if stop() {
                return Err(PRINT_STOPPED.into());
            }
            let n = page.number;
            let lines = match read_page_lines(&bytes, n) {
                Ok(l) => l,
                Err(e) => {
                    out.left.push(format!("page {n}: {e}"));
                    continue;
                }
            };
            if lines.lines.is_empty() && lines.curves.is_empty() {
                out.left.push(format!("page {n} is a scan or a picture: its views can't be lined up yet"));
                continue;
            }
            let stated = stated_scales(&page.spans);
            let looked = look_for_views(&lines, &page.spans, &models);
            let outside = looked.views;
            let mut cut_short = Vec::new();
            let (found, sections) =
                if outside.is_empty() { (outside, Vec::new()) } else { with_sections(&bodies, &lines, &page.spans, outside, &mut cut_short, &stop) };
            if stop() {
                return Err(PRINT_STOPPED.into());
            }
            let on_part = |l: &&Left| matches!(l, Left::Named(t) if sections.iter().any(|c| c.title == *t));
            out.left.extend(looked.left.iter().filter(|l| !on_part(l)).map(|l| left_line(n, l, [lines.width_mm, lines.height_mm])));
            if found.is_empty() {
                out.left.push(format!("page {n}: no view of the outside of this part was found"));
                continue;
            }
            // A part brought in in the wrong unit, or another size of it, fits at a scale the sheet
            // does not name: said, since the callouts will not match either.
            if let Some(v) = found.iter().find(|v| !stated.is_empty() && stated.iter().all(|s| (v.scale / s - 1.0).abs() > 0.01)) {
                out.left.push(format!(
                    "page {n}: the views fit the part at {:.4} to 1, which the print does not name: the PDF may have been shrunk to fit its \
                     page, or the part is the wrong size",
                    v.scale
                ));
            }
            // No more than the design keeps (`tidy_prints`): one past that would stay on the part with
            // nothing to take it off.
            let room = MAX_LAID.saturating_sub(out.ready.len());
            if let Some(over) = found.get(room..).filter(|o| !o.is_empty()) {
                let sides: Vec<&str> = over.iter().map(|v| v.side.word()).collect();
                out.left.push(format!("page {n}: {} not laid: a print lays at most {MAX_LAID} views", sides.join(", ")));
            }
            if room == 0 {
                continue;
            }
            out.left.extend(cut_short.iter().map(|title| format!("page {n}: {title} was not looked for to the end: it took too long")));
            for (k, v) in found.iter().enumerate().take(room) {
                let section = k.checked_sub(found.len() - sections.len()).and_then(|k| sections.get(k));
                let name = section.map_or_else(|| v.side.word().to_owned(), |c| section_word(&c.title));
                if v.fit < SURE_FIT {
                    out.left.push(format!("page {n}: {name} matches only {:.0}% of its lines: check it against the print", v.fit * 100.0));
                }
                if section.is_some_and(|c| !c.arrows) {
                    out.left.push(format!("page {n}: which way {name} looks was not read from its arrows: check it against the print"));
                }
            }
            for v in found.iter().take(room).filter(|v| !v.also.is_empty()) {
                let sides: Vec<&str> = v.also.iter().map(|s| s.word()).collect();
                out.left.push(format!("page {n}: {} could also be {}", v.side.word(), sides.join(" or ")));
            }
            let picture = page_picture(&bytes, n)?;
            for (k, view) in found.iter().enumerate().take(room) {
                let cut = cut_view(&picture, &lines, &page.spans, &found, k).map_err(|e| e.to_string())?;
                // The sections come after the outside views.
                let section = k.checked_sub(found.len() - sections.len()).and_then(|k| sections.get(k));
                let Some(reach) = reach(&bodies, toward_reader(view.axes), section.map(|c| c.at)) else {
                    out.left.push(format!("page {n}: the size of the part could not be measured"));
                    continue;
                };
                let section = section.map(|c| (c.title.clone(), c.at));
                let texts = text_strips(&lines, &page.spans, view, &cut);
                out.ready.push(Ready { page: n, view: view.clone(), cut, texts, sheet: [lines.width_mm, lines.height_mm], reach, section });
            }
        }
        Ok(out)
    }

    /// A section of the print and where the part is cut for it.
    struct PartCut {
        title: String,
        /// Along its axis toward the reader, mm.
        at: f64,
        /// Its arrows said which way it looks.
        arrows: bool,
    }

    /// `views` with the print's sections after them: the part cut at each cutting line the sheet
    /// draws, looking both ways, and the cut the print's section shows taken. The titles not tried to
    /// the end within [`SECTION_TIME`] go in `cut_short`.
    fn with_sections(
        bodies: &[&solidcraft_kernel::Body],
        lines: &PageLines,
        spans: &[TextSpan],
        mut views: Vec<FoundView>,
        cut_short: &mut Vec<String>,
        stop: &(dyn Fn() -> bool + Sync),
    ) -> (Vec<FoundView>, Vec<PartCut>) {
        let started = std::time::Instant::now();
        let late = || stop() || started.elapsed() > SECTION_TIME;
        let outside = views.len();
        let mut sections = Vec::new();
        for line in cutting_lines(lines, spans, &views[..outside]) {
            let (mut cuts, mut places): (Vec<(ModelView, f64)>, Vec<f64>) = (Vec::new(), Vec::new());
            for (level, looks, favor) in tries(bodies, &line) {
                let toward = -looks * line.axis;
                let Some(side) = Side::ALL.into_iter().find(|s| toward_reader(s.axes()) == toward) else { continue };
                if late() {
                    break;
                }
                if let Some(cut) = cut_view_lines(bodies, line.axis, level, side, &late) {
                    cuts.push((cut, favor));
                    places.push(level * f64::from(toward.signum()));
                }
            }
            if late() && !cut_short.contains(&line.title) {
                cut_short.push(line.title.clone());
            }
            if let Some((k, found)) = place_section(lines, spans, line.titled, &cuts, &views)
                && let Some(at) = places.get(k)
            {
                views.push(found);
                sections.push(PartCut { title: line.title, at: *at, arrows: line.looks.is_some() });
            }
        }
        if !sections.is_empty() {
            share_again(lines, spans, &mut views);
        }
        (views, sections)
    }

    /// The cuts to try for a cutting line: where along its axis, which way it looks, and how much
    /// each is favored. A place the sheet puts within its drawing's give of a hole's or a round's
    /// center line, or the part's middle, is that: a section is cut through one.
    fn tries(bodies: &[&solidcraft_kernel::Body], line: &CuttingLine) -> Vec<(f64, i8, f64)> {
        let mut centers: Vec<f64> = Vec::new();
        for b in bodies {
            if let Ok(bx) = b.exact_bounds() {
                centers.push(f64::midpoint(along(bx.min, line.axis), along(bx.max, line.axis)));
            }
            for face in 0..b.face_count().min(MAX_EDGES) {
                if let Some(solidcraft_kernel::FaceSurface::Cylinder { origin, axis, .. }) = solidcraft_kernel::face_surface(b, face)
                    && along(*axis, line.axis).abs() < 1e-9
                {
                    centers.push(along(origin, line.axis));
                }
            }
        }
        let mut out: Vec<(f64, i8, f64)> = Vec::new();
        for (k, level) in line.levels.iter().enumerate() {
            let near =
                centers.iter().copied().filter(|c| (c - level).abs() <= line.give).min_by(|a, b| (a - level).abs().total_cmp(&(b - level).abs()));
            let level = near.unwrap_or(*level);
            for looks in [1, -1] {
                if !out.iter().any(|(l, w, _)| (l - level).abs() < 1e-6 && *w == looks) {
                    let arrows = if line.looks == Some(looks) { ARROWS_FAVOR } else { 0.0 };
                    out.push((level, looks, arrows - LATER_LINE * k as f64));
                }
            }
        }
        out
    }

    /// The part cut square to `axis` at `level`, as seen from `side`; none when that is `late`.
    fn cut_view_lines(bodies: &[&solidcraft_kernel::Body], axis: i8, level: f64, side: Side, late: &(dyn Fn() -> bool + Sync)) -> Option<ModelView> {
        // The side a plane's normal points to is kept: the one looked at.
        let [x, y] = side.axes().map(direction);
        let plane = Plane { origin: direction(axis) * level, x: y, y: x };
        let kept: Vec<solidcraft_kernel::Body> = bodies.iter().filter_map(|b| solidcraft_kernel::half_space(b, &plane, true).ok()?.0).collect();
        if kept.is_empty() {
            return None;
        }
        model_views_of(&kept.iter().collect::<Vec<_>>(), &[side], late)?.pop()
    }

    /// Why a drawing stays on the sheet, in a line.
    fn left_line(page: u32, left: &Left, [width, height]: [f64; 2]) -> String {
        match left {
            Left::Named(title) => format!("page {page}: {title} stays on the sheet"),
            Left::Unlike { area, .. } | Left::Picture { area } => {
                let [x0, y0, x1, y1] = area;
                let third = |v: f64, of: f64, words: [&'static str; 3]| words[((v / of * 3.0) as usize).min(2)];
                let place = [
                    third(f64::midpoint(*y0, *y1), height, ["bottom", "middle", "top"]),
                    third(f64::midpoint(*x0, *x1), width, ["left", "center", "right"]),
                ];
                let why = match left {
                    Left::Unlike { nearest: Some((side, fit)), .. } => {
                        format!("stays there: no side of the part looks like it (nearest {}, {:.0}% of its lines)", side.word(), fit * 100.0)
                    }
                    Left::Unlike { .. } => "stays there: no side of the part looks like it".to_owned(),
                    _ => "looks like a 3D picture and stays there".to_owned(),
                };
                let inches = |mm: f64| mm / 25.4;
                let size = format!("{:.1} x {:.1} in", inches(x1 - x0), inches(y1 - y0));
                format!("page {page}: the drawing at the {} {}, {size} on the sheet, {why}", place[0], place[1])
            }
        }
    }

    /// The page drawn at full size, a few seconds waited for the print view's own drawings.
    fn page_picture(bytes: &[u8], page: u32) -> std::result::Result<solidcraft_io::print_render::PagePicture, String> {
        use solidcraft_io::print_render::{MAX_SIDE_PX, render_page, render_page_when_free};
        for _ in 0..20 {
            if let Some(picture) = render_page_when_free(bytes, page, MAX_SIDE_PX).map_err(|e| e.to_string())? {
                return Ok(picture);
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        render_page(bytes, page, MAX_SIDE_PX).map_err(|e| e.to_string())
    }

    /// The model direction of a signed axis (`3` is +z, `-1` is -x).
    fn direction(axis: i8) -> Vec3 {
        let mut d = [0.0; 3];
        if let Some(v) = d.get_mut(usize::from(axis.unsigned_abs()).wrapping_sub(1)) {
            *v = f64::from(axis.signum());
        }
        Vec3::from(d)
    }

    /// How far a point is along a signed axis.
    fn along(p: Vec3, axis: i8) -> f64 {
        <[f64; 3]>::from(p).get(usize::from(axis.unsigned_abs()).wrapping_sub(1)).map_or(0.0, |v| v * f64::from(axis.signum()))
    }

    /// The bodies' outermost point along a signed axis, on their exact box (or the cut `at`), with
    /// the lift.
    fn reach(bodies: &[&solidcraft_kernel::Body], axis: i8, at: Option<f64>) -> Option<f64> {
        let mut furthest = f64::NEG_INFINITY;
        let mut size = 0.0f64;
        for b in bodies {
            let bx = b.exact_bounds().ok()?;
            furthest = furthest.max(along(bx.min, axis)).max(along(bx.max, axis));
            for k in 1..=3 {
                size = size.max(along(bx.max, k) - along(bx.min, k));
            }
        }
        let furthest = at.unwrap_or(furthest);
        furthest.is_finite().then_some(furthest + (size * LIFT).clamp(0.02, PrintCut::LIFT_MM))
    }

    /// The bodies' visible lines from each of `sides`, from their exact curves; none when `late`
    /// stopped it. Late from the start, every body gives its edges.
    fn model_views_of(bodies: &[&solidcraft_kernel::Body], sides: &[Side], late: &(dyn Fn() -> bool + Sync)) -> Option<Vec<ModelView>> {
        // A body's freeform faces are read, so its other edges are drawn and its soft ones are not;
        // but they are not looked through: that takes minutes, and what only they hide counts as seen.
        let read = hlr::Options { tangent_edges: false, freeform: true, threads: 1, ..hlr::Options::default() };
        let opts = hlr::Options { freeform: false, ..read };
        let given_up = late();
        let mut defs = Vec::new();
        let mut loose: Vec<&solidcraft_kernel::Body> = Vec::new();
        for b in bodies {
            if given_up {
                loose.push(b);
                continue;
            }
            match hlr::prepare_body_unless_freeform(b, &read, late) {
                Ok(Some(def)) => defs.push(def),
                _ if late() => return None,
                _ => loose.push(b),
            }
        }
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        let scene: Vec<hlr::Placement> = (0..defs.len()).map(|body| hlr::Placement { body, rotation: axes, translation: Vec3::ZERO }).collect();
        let edges = edge_points(&loose);
        let one = |side: Side| {
            let [right, up] = side.axes();
            let mut out = ModelView { side, lines: Vec::new(), curves: Vec::new(), circles: Vec::new() };
            let view = hlr::View { x: direction(right), y: direction(up), d: direction(-toward_reader([right, up])) };
            if !defs.is_empty() {
                let drawing = hlr::hidden_lines(&defs, &scene, &view, &opts, late).ok()?;
                for line in &drawing.lines {
                    let mut run: Vec<Seg2> = Vec::new();
                    for piece in line.pieces.iter().filter(|p| p.visibility != Visibility::Hidden && !p.covered) {
                        run.extend(piece.geometry.iter().copied());
                    }
                    add(&mut out, &run);
                }
            }
            for points in &edges {
                let flat: Vec<[f64; 2]> = points.iter().map(|p| [along(*p, right), along(*p, up)]).collect();
                match flat.as_slice() {
                    [a, b] => out.lines.push([*a, *b]),
                    _ => out.curves.push(flat),
                }
            }
            Some(out)
        };
        std::thread::scope(|scope| {
            let runs: Vec<_> = sides.iter().copied().map(|side| scope.spawn(move || one(side))).collect();
            runs.into_iter().map(|r| r.join().ok().flatten()).collect()
        })
    }

    /// One edge's visible run onto a side: straight pieces that meet end to end joined into one
    /// line, as the print draws them.
    fn add(out: &mut ModelView, run: &[Seg2]) {
        let mut open: Option<[[f64; 2]; 2]> = None;
        for seg in run {
            if let Seg2::Line { a, b } = seg {
                let (a, b) = (<[f64; 2]>::from(*a), <[f64; 2]>::from(*b));
                match &mut open {
                    Some([_, end]) if (end[0] - a[0]).abs() < 1e-6 && (end[1] - a[1]).abs() < 1e-6 => *end = b,
                    _ => out.lines.extend(open.replace([a, b])),
                }
                continue;
            }
            out.lines.extend(open.take());
            if let Seg2::Arc { center, radius, .. } = seg {
                let c = <[f64; 2]>::from(*center);
                if !out.circles.iter().any(|(d, r)| (d[0] - c[0]).abs() < 1e-4 && (d[1] - c[1]).abs() < 1e-4 && (r - radius).abs() < 1e-4) {
                    out.circles.push((c, *radius));
                }
            }
            out.curves.push(seg.polyline(CHORD_MM).into_iter().map(<[f64; 2]>::from).collect());
        }
        out.lines.extend(open);
    }

    /// The bodies' edges as points on their exact curves; a straight one as its two ends.
    fn edge_points(bodies: &[&solidcraft_kernel::Body]) -> Vec<Vec<Vec3>> {
        let mut out = Vec::new();
        for body in bodies {
            for e in 0..body.edge_count().min(MAX_EDGES.saturating_sub(out.len())) {
                let Some(curve) = body.edge_curve(e) else { continue };
                let [from, to] = curve.interval();
                let straight = matches!(curve.kind(), solidcraft_kernel::EdgeCurveKind::Line);
                let n = if straight { 1 } else { EDGE_POINTS };
                let points: Vec<Vec3> = (0..=n).filter_map(|k| curve.point(from + (to - from) * f64::from(k) / f64::from(n))).collect();
                if points.len() > 1 {
                    out.push(points);
                }
            }
        }
        out
    }

    pub(super) fn lay(s: &mut Session, request: &PrintLayViewsParams) -> Result<PrintViewsLaid> {
        let index = print_at(s, request.plane, LAY)?;
        let old: Vec<u64> = s.doc.manufacture.prints[index].laid.iter().map(|v| v.canvas).collect();
        let now = s.doc.canvases.iter().filter(|c| c.id.number().is_some_and(|id| old.contains(&id))).find_map(|c| stands_off(&c.plane));
        let off = stand_off(request.stand_off_mm.or(now).unwrap_or(0.0), LAY)?;
        let input = input(s, index, &request.pdf, request.bodies.as_deref())?;
        let made = made(&input).map_err(|e| bad(LAY, e))?;
        if made.ready.is_empty() {
            let why = made.left.join("; ");
            return Err(bad(LAY, if why.is_empty() { "no view of this part was found on the print".to_owned() } else { why }));
        }
        let before = s.doc.canvases.len();
        let was = s.doc.manufacture.prints[index].laid.clone();
        let gone = section_cuts(s, &was, &|_| true);
        super::super::section::drop_cuts(s, &gone);
        s.doc_mut().canvases.retain(|c| !c.id.number().is_some_and(|id| old.contains(&id)));
        let replaced = before - s.doc.canvases.len();
        let (mut laid, mut views): (Vec<LaidView>, Vec<PrintLaidView>) = (Vec::new(), Vec::new());
        for r in &made.ready {
            let v = &r.view;
            let word = r.section.as_ref().map_or_else(|| v.side.word().to_owned(), |(title, _)| section_word(title));
            let side = word.to_lowercase();
            // A side another page already shows is laid but off, so two pictures don't lie on one
            // face; so is a section, inside the part until it is cut there.
            let shown = r.section.is_none() && views.iter().all(|w| w.side != side);
            let [x0, y0, x1, y1] = r.cut.rect;
            let plane = Plane { origin: direction(toward_reader(v.axes)) * r.reach, x: direction(v.axes[0]), y: direction(v.axes[1]) };
            let center = Vec2::from([((x0 + x1) / 2.0 - v.origin[0]) / v.scale, ((y0 + y1) / 2.0 - v.origin[1]) / v.scale]);
            let name = name_for(s, &word, r.page, made.ready.iter().any(|o| o.page != r.page));
            let doc = s.doc_mut();
            let id = doc.new_object_id()?;
            let canvas = id.number().ok_or_else(|| bad(LAY, "the view got no id"))?;
            doc.canvases.push(Canvas {
                id,
                name: name.clone(),
                format: "png".into(),
                data: r.cut.png.clone().into(),
                pixels: r.cut.pixels,
                orientation: 1,
                plane: off_part(plane, off),
                center,
                width: (x1 - x0) / v.scale,
                angle: 0.0,
                opacity: 1.0,
                flip: false,
                visible: shown,
                locked: false,
                // World places: the root component's.
                component: 0,
                anchor: None,
            });
            let [w, h] = r.sheet;
            let share = |a: f64, of: f64| (a / of).clamp(0.0, 1.0);
            let rows = &s.doc.manufacture.prints[index].rows;
            let texts = r.texts.iter().take(MAX_LAID_TEXTS).map(|t| {
                let (x, y) = (t.middle[0] / w, 1.0 - t.middle[1] / h);
                let holds = |a: [f64; 4]| x >= a[0] && x <= a[2] && y >= a[1] && y <= a[3];
                let number = rows.iter().find(|row| row.page == Some(r.page) && row.area.is_some_and(holds)).map(|row| row.number);
                LaidText { number, strips: t.strips.iter().copied().take(MAX_TEXT_STRIPS).collect() }
            });
            let texts = Some(texts.collect());
            let area = [share(x0, w), share(h - y1, h), share(x1, w), share(h - y0, h)];
            laid.push(LaidView { canvas, side: side.clone(), page: r.page, area, texts });
            if let Some((_, at)) = &r.section {
                let toward = direction(toward_reader(v.axes));
                super::super::section::keep_cut(s, &name, toward * *at, toward);
            }
            views.push(PrintLaidView { canvas, name, side, page: r.page, scale: v.scale, fit: v.fit, shown });
        }
        let print = &mut super::super::manufacture::manufacture(s).prints[index];
        print.laid = laid;
        // Laid, it may tell the sizes it couldn't before.
        print.rows.iter_mut().filter(|r| !r.accepted).for_each(|r| r.one_of = None);
        super::tell_doubts(s, index);
        // Once here, for the list and Accept.
        if let Some(record) = s.doc.manufacture.prints.get(index) {
            super::super::print_settle::together(s, record);
        }
        let switched_off = switch_off_others(s, index, &views);
        Ok(PrintViewsLaid { views, left: made.left.clone(), replaced, switched_off })
    }

    /// Hide every other print's view on a side this one now shows, so an older revision's sizes
    /// don't lie on the same face. They stay laid, to be shown again from that print's own list.
    fn switch_off_others(s: &mut Session, index: usize, views: &[PrintLaidView]) -> Vec<String> {
        let shows = |side: &str| views.iter().any(|v| v.shown && v.side == side);
        let others: Vec<(u64, String)> = (s.doc.manufacture.prints.iter().enumerate())
            .filter(|(k, _)| *k != index)
            .flat_map(|(_, r)| r.laid.iter().filter(|v| shows(&v.side)).map(move |v| (v.canvas, format!("{} of {}", v.side, print_name(r)))))
            .collect();
        let mut off = Vec::new();
        for c in s.doc_mut().canvases.iter_mut().filter(|c| c.visible) {
            if let Some((_, what)) = others.iter().find(|(id, _)| c.id.number() == Some(*id)) {
                c.visible = false;
                off.push(what.clone());
            }
        }
        off
    }

    fn print_name(r: &PrintRecord) -> String {
        r.revision.as_ref().map_or_else(|| r.part.clone(), |rev| format!("{} Rev {rev}", r.part))
    }

    /// `SECTION B-B` as a view's name: `Section B-B`.
    fn section_word(title: &str) -> String {
        title.strip_prefix("SECTION").map_or_else(|| title.to_owned(), |letters| format!("Section{letters}"))
    }

    /// `Print: Top`, with the page when the views are on several, and a number when the name is taken.
    fn name_for(s: &Session, side: &str, page: u32, pages: bool) -> String {
        let base = if pages { format!("Print: {side} (page {page})") } else { format!("Print: {side}") };
        let taken = |name: &str| s.doc.canvases.iter().any(|c| c.name == name) || s.doc.saved_sections.iter().any(|x| x.name == name);
        (1u32..).map(|k| if k == 1 { base.clone() } else { format!("{base} {k}") }).find(|n| !taken(n)).unwrap_or(base)
    }
}
