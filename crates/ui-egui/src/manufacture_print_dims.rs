//! One set of dimensions on the part for a print's callouts (George, 2026-12-23: "is there away we
//! can just make the annotations look the way the canvases look? we dont need both but i like
//! being able to click them"; "it would be good if you could see all the tagged dims in the list
//! in the annotations too"; "I do still want the dual dims"; 2026-12-24, his card: with the tag
//! numbers beside them).
//!
//! - A callout on a view of the print laid over the part is drawn by that view's picture. The
//!   note, dimension, frame or datum standing for it is not drawn as well ([`hides_note`],
//!   [`hides_dimension`], [`hides_annotation`]); its size in the other unit goes under it when the
//!   print gives only one.
//! - A callout the match found is drawn on the face it is for instead, at that face's depth, from
//!   either side (George, 2026-12-24: "I would kind of like all the dimensions to like project onto
//!   the face they're for, even if they're showing on the reverse side"), and only while what it
//!   measures can be seen ("hiding and showing dimensions, based on what you can actually see"). The
//!   view's picture then shows only its other texts ([`picture_shows`]); the panel's "Print lines"
//!   brings the whole picture back.
//! - Any other callout is drawn in the same ink ([`crate::print_look`]): one waiting for a person
//!   beside its point on the part, an accepted one as its dimension.
//! - Each has its tag number, in the colour its tag has in the list. The callout under the pointer
//!   lights its line in the list and a click jumps to it; the line under the pointer, or open,
//!   outlines its callout. One the model is outside of is outlined red.
//! - With "Along the tool" on, only what a tool standing as the picked setup's or toolpath's does
//!   can make shows: sizes and places looking down it, and depths along it (George, 2026-12-24:
//!   "an option to show dimensions in line with this tool axis").
//! - A callout with several places (4X, TYP) has a tag at each as well, 24.1 to 24.4 (George's card,
//!   2026-12-24): a click on one opens its line with that place alone lit, a click on the callout
//!   with all of them.
//! - A callout with no place on the part says so on its line ([`on_part`]).
//!
//! Where everything stands is worked out when the design changes, not every frame.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use cad_values::{Loop2, Vec2, Vec3};
use egui::{Color32, FontId, Pos2, Rect, Stroke, pos2, vec2};
use serde_json::json;
use solidcraft_engine::SectionPlane;
use solidcraft_engine::doc::manufacture_print::{LaidText, PrintAnnotation, PrintRecord, PrintRow};
use solidcraft_engine::geom::Vec3Geom as _;
use solidcraft_kernel::affine::{loop_distance, loop_holds, loop_signed_area};
use solidcraft_theme::Tokens;

use crate::view_pick::InTheWay;
use crate::viewport::Proj;
use crate::{SolveApp, manufacture_print_rows, print_look};

/// A print's plane and the callout's balloon number.
pub(crate) type Key = (u64, u64);
/// A callout, and which of its places when it is one's tag that is meant.
pub(crate) type Hit = (Key, Option<u32>);

/// A tag's radius, points, and the room beside it.
const TAG_RADIUS: f32 = 9.0;
const TAG_GAP: f32 = 4.0;
/// Print text smaller than this on screen can't be read: nothing is written beside it, points.
const LEAST_TEXT: f32 = 4.5;
/// Where a callout's text beside its point wraps, points.
const WRAP: f32 = 220.0;
/// Room between two callouts beside their points, points.
const APART: f32 = 5.0;
/// How far a place's tag stands from the place, points: beside a small hole, not over it.
const PLACE_OFF: f32 = 14.0;
/// Most view tiles whose sight is kept.
const MAX_TILES: usize = 8;
/// The kinds of callout that are a length, to give in the other unit as well.
const LENGTHS: [&str; 4] = ["linear", "diameter", "radius", "chamfer"];

/// A callout on a view of the print laid over the part.
struct OnView {
    canvas: u64,
    /// In the model as the print reads: bottom left, bottom right, top right, top left.
    corners: [[f64; 3]; 4],
    /// Its text runs up the sheet.
    upright: bool,
    /// Its lines of text.
    lines: f32,
    /// On a section of the print, which lies on the cut and is drawn whole.
    on_section: bool,
    /// On a section, the way its distance runs, when that is told.
    runs: Option<Vec3>,
}

struct Dim {
    key: Key,
    text: String,
    /// Its size in the other unit, `[50.80]`, when the print gives only one.
    other: Option<String>,
    /// Where its line stands, for its tag's colour: its state, and what the match said.
    state: &'static str,
    status: Option<String>,
    on_view: Option<OnView>,
    /// The places it has on the faces it is for, drawn instead of its view's picture of it.
    on_faces: Vec<Place>,
    /// Its numbered places, when it covers several.
    numbered: Vec<Numbered>,
    /// The note standing for it, while it waits or once it is accepted as a note.
    note: Option<u64>,
    annotation: Option<PrintAnnotation>,
}

/// One place of a callout with several: its sub-number, its label (24.3), where it is and the way
/// it faces, and its other end when it goes through.
struct Numbered {
    sub: u32,
    label: String,
    at: Vec3,
    out: Vec3,
    far: Option<Vec3>,
}

/// What `print.laid_rows` says of a callout: its view and corners, its places on the faces it is
/// for, and the other ends of its numbered ones.
struct Laid {
    canvas: u64,
    corners: [[f64; 3]; 4],
    places: Vec<Place>,
    runs: Option<[f64; 3]>,
    far_ends: Vec<FarEnd>,
}

#[derive(serde::Deserialize)]
struct FarEnd {
    sub: u32,
    at: [f64; 3],
}

/// A callout on the face it is for, from one side (`print.laid_rows`' `on_faces`).
#[derive(Clone, serde::Deserialize)]
struct Place {
    right: [f64; 3],
    up: [f64; 3],
    middle: [f64; 3],
    wide: f64,
    high: f64,
    lines: Vec<Vec<[f64; 3]>>,
    arrows: Vec<[[f64; 3]; 2]>,
    seen: Vec<Vec<[f64; 3]>>,
}

impl OnView {
    /// Toward whoever reads it.
    fn out(&self) -> Vec3 {
        let [bl, br, _, tl] = self.corners.map(Vec3::from);
        (br - bl).cross(tl - bl)
    }

    /// Whether it is a distance on a section that runs another way than a tool standing along `axis`.
    fn across(&self, axis: Vec3) -> bool {
        self.runs.is_some_and(|r| r.normalized().is_none_or(|d| d.dot(axis).abs() < ALONG))
    }

    /// Whether the section on show takes the middle of it away, and its picture with it.
    fn cut_away(&self, by: Vec3, cuts: &[SectionPlane]) -> bool {
        let [from, _, to, _] = self.corners.map(Vec3::from);
        let middle = from + (to - from) * 0.5 + by;
        !self.on_section && cuts.iter().any(|c| !c.keeps(middle, 1e-6))
    }
}

impl Dim {
    fn placed(&self) -> bool {
        self.on_view.is_some() || self.note.is_some() || self.annotation.is_some()
    }
}

/// The callouts of every print, as read at one state of the design.
struct Known {
    document: String,
    revision: u64,
    /// The Browser's Canvases eye was off: no view shows.
    canvases_hidden: bool,
    /// Sizes were given in the other unit too.
    dual: bool,
    dims: Vec<Dim>,
    /// What the print's own notes are, all drawn here; and the dimensions and other annotations a
    /// laid view draws.
    notes: HashSet<u64>,
    dimensions: HashSet<(u64, String)>,
    annotations: HashSet<u64>,
    /// For each laid view not shown whole, the strips of its picture that are ([`picture_shows`]).
    texts: HashMap<u64, Arc<Vec<[f64; 5]>>>,
    /// For each section laid, its texts by the callout they are.
    section_texts: HashMap<u64, Vec<LaidText>>,
}

/// How nearly along the tool counts as along it: about 0.1 degree, as the cosine.
const ALONG: f64 = 0.999_998;

/// Which way the tool stands, from its tip to the spindle, for the picked toolpath (its own tilt
/// when it has one), else the picked setup, else the only setup; none with nothing to go by.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn tool_axis(app: &SolveApp) -> Option<Vec3> {
    use crate::manufacture_window::Pick;
    let setups = &app.session.doc.manufacture.setups;
    let pick = app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id)).and_then(|w| w.pick.as_ref());
    let (setup, op) = match pick {
        Some(Pick::Setup(id)) => (setups.iter().find(|s| s.id == *id)?, None),
        Some(Pick::Operation(id)) => setups.iter().find_map(|s| Some((s, Some(s.operations.iter().find(|o| o.id == *id)?))))?,
        None => (setups.first().filter(|_| setups.len() == 1)?, None),
    };
    let up = Vec3::from(setup.wcs.z_axis).normalized()?;
    match op.map(|o| &o.kind) {
        Some(solidcraft_engine::doc::manufacture::model::OperationKind::Positional { z_axis, .. }) => {
            let right = Vec3::from(setup.wcs.x_axis).normalized()?;
            let [x, y, z] = *z_axis;
            (right * x + up.cross(right) * y + up * z).normalized()
        }
        _ => Some(up),
    }
}

/// The tool's axis while only what is in line with it shows.
#[cfg(not(target_arch = "wasm32"))]
fn only_along(app: &SolveApp) -> Option<Vec3> {
    tool_axis(app).filter(|_| crate::manufacture_print_on_part::along_tool())
}

#[cfg(target_arch = "wasm32")]
fn only_along(_app: &SolveApp) -> Option<Vec3> {
    None
}

/// Whether a laid view, not a section, whose front looks along `out` is hidden for not looking down the tool.
pub(crate) fn off_the_tool(app: &SolveApp, canvas: u64, out: Vec3) -> bool {
    let Some(axis) = only_along(app) else { return false };
    let laid = |v: &&solidcraft_engine::doc::manufacture_print::LaidView| v.canvas == canvas;
    let view = app.session.doc.manufacture.prints.iter().flat_map(|r| &r.laid).find(laid);
    view.is_some_and(|v| !solidcraft_engine::cmd::print_view_is_section(v)) && !down_the_tool(out, axis)
}

/// Whether the print is switched off in the Manufacture panel (its plane is hidden): nothing of it shows.
pub(crate) fn switched_off(app: &SolveApp, print: &PrintRecord) -> bool {
    app.session.doc.annotations.plane(print.plane).is_some_and(|p| p.hidden)
}

/// Whether canvas `canvas` is a view of a print that is switched off.
pub(crate) fn of_print_off(app: &SolveApp, canvas: u64) -> bool {
    let of = |r: &&PrintRecord| r.laid.iter().any(|v| v.canvas == canvas);
    app.session.doc.manufacture.prints.iter().find(of).is_some_and(|r| switched_off(app, r))
}

/// Whether something that faces `out` is looked at straight down the tool.
fn down_the_tool(out: Vec3, axis: Vec3) -> bool {
    out.normalized().is_some_and(|n| n.dot(axis) >= ALONG)
}

impl Place {
    /// Whether a tool standing along `axis` makes what this measures: it is read looking down the
    /// tool, or it measures along it.
    fn in_line(&self, axis: Vec3) -> bool {
        let out = Vec3::from(self.right).cross(Vec3::from(self.up));
        let depth = |[tip, from]: &[[f64; 3]; 2]| (Vec3::from(*tip) - Vec3::from(*from)).normalized().is_some_and(|d| d.dot(axis).abs() >= ALONG);
        // A depth has an arrow at each end; one arrow alone is a leader to something.
        down_the_tool(out, axis) || (self.arrows.len() >= 2 && self.arrows.iter().all(depth))
    }
}

/// A callout or a place's tag as drawn last: the view tile, whose it is and its corners on screen.
type Drawn = (Rect, Hit, [Pos2; 4]);

/// A dimension of an annotation plane as drawn this frame: the view tile, the plane, the dimension
/// and its value's corners, bottom left, bottom right, top right, top left.
type DrawnValue = (Rect, u64, String, [Pos2; 4]);

/// Told by the drawing of the model's dimensions: where one's value is.
pub(crate) fn value_drawn(tile: Rect, plane: u64, id: &str, corners: [Pos2; 4]) {
    if KNOWN.with(|k| k.borrow().is_some()) {
        let [tl, tr, br, bl] = corners;
        VALUES.with(|v| v.borrow_mut().push((tile, plane, id.to_owned(), [bl, br, tr, tl])));
    }
}

thread_local! {
    static VALUES: RefCell<Vec<DrawnValue>> = const { RefCell::new(Vec::new()) };
    static KNOWN: RefCell<Option<Known>> = const { RefCell::new(None) };
    static DRAWN: RefCell<Vec<Drawn>> = const { RefCell::new(Vec::new()) };
    /// The callout under the pointer over the part.
    static HOVERED: RefCell<Option<Hit>> = const { RefCell::new(None) };
    static SIGHT: RefCell<Vec<Sight>> = const { RefCell::new(Vec::new()) };
    /// A callout clicked on the part, until the list has jumped to it.
    static CLICKED: RefCell<Option<Hit>> = const { RefCell::new(None) };
}

fn with_known<R>(app: &SolveApp, f: impl FnOnce(&Known) -> R) -> Option<R> {
    KNOWN.with(|k| k.borrow().as_ref().filter(|k| k.document == app.session.document_id).map(f))
}

/// Whether note `id` is a print callout's, drawn here instead.
pub(crate) fn hides_note(app: &SolveApp, id: u64) -> bool {
    with_known(app, |k| k.notes.contains(&id)) == Some(true)
}

/// Whether a laid view of the print already draws dimension `id` of annotation plane `plane`.
pub(crate) fn hides_dimension(app: &SolveApp, plane: u64, id: &str) -> bool {
    with_known(app, |k| !k.dimensions.is_empty() && k.dimensions.contains(&(plane, id.to_owned()))) == Some(true)
}

/// Whether a laid view of the print already draws frame or datum `id`.
pub(crate) fn hides_annotation(app: &SolveApp, id: u64) -> bool {
    with_known(app, |k| k.annotations.contains(&id)) == Some(true)
}

/// Strips of a laid view's picture, as [`LaidText::strips`].
pub(crate) type Strips = Vec<[f64; 5]>;

/// What shows of the picture of a laid view that isn't shown whole.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Shows {
    /// These alone: its other texts and their leaders, when the matched callouts are drawn on their faces.
    Only(Arc<Strips>),
    /// All but the first, save where the second are: a section without the distances that don't run
    /// along the tool.
    Without(Arc<Strips>, Arc<Strips>),
}

/// What shows of a laid view's picture; none when all of it does.
pub(crate) fn picture_shows(app: &SolveApp, canvas: u64) -> Option<Shows> {
    let axis = only_along(app);
    with_known(app, |k| k.texts.get(&canvas).cloned().map(Shows::Only).or_else(|| section_along(k, canvas, axis?))).flatten()
}

/// Whether only the words left over of a laid view show.
pub(crate) fn words_only(app: &SolveApp, canvas: u64) -> bool {
    with_known(app, |k| k.texts.contains_key(&canvas)).unwrap_or(false)
}

/// A section's picture with the distances that don't run along the tool taken out; none when there
/// are no such.
fn section_along(k: &Known, canvas: u64, axis: Vec3) -> Option<Shows> {
    let across = |d: &&Dim| d.on_view.as_ref().is_some_and(|v| v.canvas == canvas && v.across(axis));
    let gone: HashSet<u64> = k.dims.iter().filter(across).map(|d| d.key.1).collect();
    let (out, kept): (Vec<&LaidText>, Vec<_>) =
        k.section_texts.get(&canvas)?.iter().partition(|t| t.number.is_some_and(|n| gone.contains(&u64::from(n))));
    let strips = |texts: Vec<&LaidText>| Arc::new(texts.iter().flat_map(|t| t.strips.iter().copied()).collect());
    (!out.is_empty()).then(|| Shows::Without(strips(out), strips(kept)))
}

/// Whether the callout is drawn somewhere on the part; none before the design was looked at.
pub(crate) fn on_part(app: &SolveApp, key: Key) -> Option<bool> {
    with_known(app, |k| k.dims.iter().find(|d| d.key == key).map(Dim::placed)).flatten()
}

/// The callout under the pointer over the part, for the list to light.
pub(crate) fn hovered() -> Option<Hit> {
    HOVERED.with(|h| *h.borrow())
}

/// The callout clicked on the part, told once, for the list to jump to.
pub(crate) fn clicked() -> Option<Hit> {
    CLICKED.with(|c| c.borrow_mut().take())
}

/// Once a frame: the callouts worked out again when the design changed, and the list opened for a
/// callout clicked while it was closed.
pub(crate) fn show(app: &mut SolveApp) {
    if app.session.doc.manufacture.prints.is_empty() {
        KNOWN.with(|k| *k.borrow_mut() = None);
        HOVERED.with(|h| *h.borrow_mut() = None);
        CLICKED.with(|c| *c.borrow_mut() = None);
        return;
    }
    if CLICKED.with(|c| c.borrow().is_some()) && !manufacture_print_rows::open(app) {
        manufacture_print_rows::start(app, manufacture_print_rows::PRINT_ROWS);
    }
    let canvases_hidden = app.session.folder_hidden(crate::browser::CANVASES);
    let revision = app.session.revision;
    if with_known(app, |k| k.revision == revision && k.canvases_hidden == canvases_hidden && k.dual == app.preferences.dimension_dual_units)
        == Some(true)
    {
        return;
    }
    let known = work_out(app, canvases_hidden);
    KNOWN.with(|k| *k.borrow_mut() = Some(known));
}

fn work_out(app: &mut SolveApp, canvases_hidden: bool) -> Known {
    let prints: Vec<PrintRecord> = app.session.doc.manufacture.prints.clone();
    let mut known = Known {
        document: app.session.document_id.clone(),
        revision: app.session.revision,
        canvases_hidden,
        dual: app.preferences.dimension_dual_units,
        dims: Vec::new(),
        notes: HashSet::new(),
        dimensions: HashSet::new(),
        annotations: HashSet::new(),
        texts: HashMap::new(),
        section_texts: HashMap::new(),
    };
    for print in &prints {
        // Switched off, nothing of it shows: not its views either, nor the tags at its places.
        let off = switched_off(app, print);
        let mut views = if off || print.laid.is_empty() || canvases_hidden { HashMap::new() } else { on_views(app, print.plane) };
        for kept in &print.rows {
            let number = u64::from(kept.number);
            let note = match &kept.annotation {
                Some(PrintAnnotation::Note { id }) => Some(*id),
                _ => kept.note,
            }
            .filter(|id| app.session.doc.notes.iter().any(|n| n.id == *id));
            let annotation = kept.annotation.clone().filter(|a| stands(app, a));
            let (mut on_faces, mut far_ends) = (Vec::new(), Vec::new());
            let on_view = views.remove(&number).map(|Laid { canvas, corners, places, runs, far_ends: ends }| {
                (on_faces, far_ends) = (places, ends);
                let (upright, lines) = set_of(&kept.text, corners);
                let on_section = print.laid.iter().any(|l| l.canvas == canvas && solidcraft_engine::cmd::print_view_is_section(l));
                OnView { canvas, corners, upright, lines, on_section, runs: runs.map(Vec3::from) }
            });
            known.notes.extend(note);
            if on_view.is_some() {
                match &annotation {
                    Some(PrintAnnotation::Dimension { plane, constraint }) => {
                        known.dimensions.insert((*plane, constraint.clone()));
                    }
                    Some(PrintAnnotation::Frame { id } | PrintAnnotation::Datum { id }) => {
                        known.annotations.insert(*id);
                    }
                    _ => {}
                }
            }
            // As the list has it (`print.rows`), whose reading of the model isn't needed for this.
            let state = match (kept.accepted, note.is_some(), annotation.is_some()) {
                (true, _, true) => "accepted",
                (true, true, _) if matches!(kept.annotation, Some(PrintAnnotation::Note { .. })) => "accepted",
                (true, ..) => "not_on_model",
                _ if kept.left_off => "left_off",
                (_, true, _) => "waiting",
                _ => "not_on_model",
            };
            // A note was never looked for on the model: it waits, it isn't missing.
            let status = kept.size.as_ref().map(|z| z.status.as_str()).or_else(|| kept.never_looked_for().then_some("note"));
            let other = kept.size.as_ref().filter(|_| app.preferences.dimension_dual_units);
            let read_in = serde_json::to_value(kept.listed_units.or(print.units)).unwrap_or_default();
            let unit = if read_in == "mm" { "mm" } else { "in" };
            known.dims.push(Dim {
                key: (print.plane, number),
                other: other.and_then(|z| other_unit(&z.kind, z.nominal?, &kept.text, unit)),
                text: kept.text.clone(),
                state,
                status: status.map(str::to_owned),
                on_view,
                on_faces,
                numbered: if off { Vec::new() } else { numbered(kept, &far_ends) },
                note,
                annotation,
            });
        }
        for view in print.laid.iter().filter(|v| solidcraft_engine::cmd::print_view_is_section(v)) {
            known.section_texts.extend(view.texts.clone().map(|t| (view.canvas, t)));
        }
        if !print.print_lines {
            let drawn: HashSet<u64> = known.dims.iter().filter(|d| d.key.0 == print.plane && !d.on_faces.is_empty()).map(|d| d.key.1).collect();
            for view in print.laid.iter().filter(|v| !solidcraft_engine::cmd::print_view_is_section(v)) {
                let Some(texts) = &view.texts else { continue };
                let shown = texts.iter().filter(|t| t.number.is_none_or(|n| !drawn.contains(&u64::from(n))));
                known.texts.insert(view.canvas, Arc::new(shown.flat_map(|t| t.strips.iter().copied()).collect()));
            }
        }
    }
    known
}

/// Where each callout lies on the views that show.
fn on_views(app: &mut SolveApp, plane: u64) -> HashMap<u64, Laid> {
    let Ok(v) = app.run("print.laid_rows", json!({"plane": plane})) else { return HashMap::new() };
    let rows = v["rows"].as_array().into_iter().flatten().filter(|r| r["shown"] == true);
    rows.filter_map(|r| {
        let corners = serde_json::from_value(r["corners"].clone()).ok()?;
        let places = serde_json::from_value(r["on_faces"].clone()).unwrap_or_default();
        let far_ends = serde_json::from_value(r["far_ends"].clone()).unwrap_or_default();
        let runs = serde_json::from_value(r["runs"].clone()).unwrap_or_default();
        Some((r["number"].as_u64()?, Laid { canvas: r["canvas"].as_u64()?, corners, places, runs, far_ends }))
    })
    .collect()
}

/// The places of a callout to tag, labelled as the list labels them.
fn numbered(row: &PrintRow, far_ends: &[FarEnd]) -> Vec<Numbered> {
    if row.left_off {
        return Vec::new();
    }
    let far = |sub: u32| far_ends.iter().find(|f| f.sub == sub).map(|f| Vec3::from(f.at));
    let places = row.places.iter().filter(|p| p.sub > 0);
    places.map(|p| Numbered { sub: p.sub, label: row.place_label(p.sub), at: Vec3::from(p.at), out: Vec3::from(p.out), far: far(p.sub) }).collect()
}

/// Whether the design still has a dimension, frame or datum (a note is looked at by itself).
fn stands(app: &SolveApp, a: &PrintAnnotation) -> bool {
    let planes = &app.session.doc.annotations.planes;
    match a {
        PrintAnnotation::Dimension { plane, constraint } => {
            planes.iter().any(|p| p.id == *plane && p.sketch.constraints.iter().any(|c| c.id == *constraint))
        }
        PrintAnnotation::Frame { id } => planes.iter().any(|p| p.frames.iter().any(|f| f.id == *id)),
        PrintAnnotation::Datum { id } => planes.iter().any(|p| p.datums.iter().any(|d| d.id == *id)),
        PrintAnnotation::Note { .. } | PrintAnnotation::Unknown => false,
    }
}

/// The callout's size in the unit the print does not give, `[50.80]`: to one place fewer in mm
/// and in inches to 3, or 4 when the print has a decimal, so nothing of a metric size is lost.
fn other_unit(kind: &str, mm: f64, text: &str, unit: &str) -> Option<String> {
    if text.contains('[') || !LENGTHS.contains(&kind) {
        return None;
    }
    let places = text.split_once('.').map(|(_, after)| after.chars().take_while(char::is_ascii_digit).count());
    let (to, places) = match (unit, places) {
        ("mm", None) => ("in", 3),
        ("mm", Some(n)) => ("in", (n + 1).clamp(4, 5)),
        (_, n) => ("mm", n.unwrap_or(3).saturating_sub(1).clamp(1, 5)),
    };
    Some(format!("[{:.places$}]", mm * crate::prefs::unit_scale(to).0))
}

/// How a callout's text is set in its box on the print: whether it runs up the sheet, and about
/// how many lines it has, a letter being a little over half as wide as a line is high.
fn set_of(text: &str, corners: [[f64; 3]; 4]) -> (bool, f32) {
    let [bl, br, _, tl] = corners.map(Vec3::from);
    let (wide, high) = ((br - bl).len(), (tl - bl).len());
    let letters = text.chars().count();
    let upright = letters >= 3 && high > wide * 1.5;
    let (along, across) = if upright { (high, wide) } else { (wide, high) };
    let lines = (letters as f64 * 0.55 * across / along.max(1e-9)).sqrt().round().clamp(1.0, 12.0);
    (upright, lines as f32)
}

/// Draws the callouts over the part, after the model's own dimensions (which carry their tags).
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, proj: &Proj) {
    let tile = painter.clip_rect();
    DRAWN.with(|d| d.borrow_mut().retain(|(other, ..)| !other.intersects(tile)));
    let values: Vec<DrawnValue> = VALUES.with(|v| v.borrow_mut().extract_if(.., |(t, ..)| *t == tile).collect());
    if crate::sketch_view::active_sketch(app).is_some() {
        return;
    }
    let ink = print_look::ink(&app.preferences);
    let cuts = crate::viewport::section_planes(app);
    let axis = only_along(app);
    let mut sight = Sight::of(app, proj, tile, &cuts);
    let mut drawn: Vec<(usize, [Pos2; 4])> = Vec::new();
    with_known(app, |k| {
        for (i, dim) in k.dims.iter().enumerate() {
            if !dim.on_faces.is_empty() {
                for (at, p) in dim.on_faces.iter().enumerate() {
                    if axis.is_none_or(|a| p.in_line(a)) {
                        drawn.extend(on_face(app, painter, proj, dim, at, &mut sight, ink).map(|q| (i, q)));
                    }
                }
                continue;
            }
            let own = match (&dim.on_view, &dim.annotation) {
                (Some(v), _) if off_the_tool(app, v.canvas, v.out()) || axis.is_some_and(|a| v.across(a)) => None,
                (Some(v), _) => on_view(app, painter, proj, dim, v, &cuts, ink),
                (None, Some(PrintAnnotation::Dimension { plane, constraint })) => {
                    values.iter().find(|(_, p, id, _)| p == plane && id == constraint).map(|(.., q)| *q)
                }
                (None, Some(PrintAnnotation::Frame { id } | PrintAnnotation::Datum { id })) => {
                    crate::model_annotations::drawn_rect_in(tile, *id).map(square)
                }
                _ => None,
            };
            drawn.extend(own.map(|q| (i, q)));
        }
        beside_points(app, painter, proj, k, ink, &mut drawn);
        let tags = tag_places(&drawn.iter().map(|(_, q)| *q).collect::<Vec<_>>());
        let open = manufacture_print_rows::row_open(app);
        let subs = place_tags(proj, k, axis, &mut sight, open, &drawn, &tags);
        // The pointer, and what the list has lit or open.
        let ctx = painter.ctx();
        let pointer = ctx.pointer_hover_pos().filter(|p| tile.contains(*p) && ctx.layer_id_at(*p).is_none_or(|l| l == painter.layer_id()));
        let key_of = |i: usize| k.dims.get(i).map(|d| d.key);
        if let Some(p) = pointer {
            let sub = subs.iter().rev().find(|s| s.rect.contains(p)).and_then(|s| Some((key_of(s.dim)?, Some(s.sub))));
            let whole = || drawn.iter().zip(&tags).rev().find(|((_, q), t)| holds(q, p) || holds(&tag_box(t), p));
            let under = sub.or_else(|| whole().and_then(|((i, _), _)| Some((key_of(*i)?, None))));
            if under != hovered() {
                ctx.request_repaint();
            }
            HOVERED.with(|h| *h.borrow_mut() = under);
        } else if ctx.pointer_hover_pos().is_none_or(|p| !DRAWN.with(|d| d.borrow().iter().any(|(t, ..)| t.contains(p)))) {
            HOVERED.with(|h| *h.borrow_mut() = None);
        }
        let lit = hovered().map(|(key, _)| key).or_else(|| manufacture_print_rows::row_under_pointer(app));
        let t = Tokens::get();
        for ((i, q), at) in drawn.iter().zip(&tags) {
            let Some(dim) = k.dims.get(*i) else { continue };
            // As the model is now for one accepted, as it was matched for one waiting.
            let now = dim.annotation.as_ref().and_then(|a| crate::model_annotations::wrong_now(app, a));
            let wrong = now.unwrap_or_else(|| dim.status.as_deref() == Some("outside"));
            // The one open in the list stands out; one only pointed at gets a thin line in its own color.
            let picked = Some(dim.key) == open;
            let own = manufacture_print_rows::state_colour(Some(dim.state), dim.status.as_deref());
            if picked {
                painter.add(egui::Shape::convex_polygon(q.to_vec(), t.accent.gamma_multiply(0.18), Stroke::new(2.0, t.accent)));
            } else if wrong || Some(dim.key) == lit {
                painter.add(egui::Shape::closed_line(q.to_vec(), Stroke::new(1.2, if wrong { t.error } else { own })));
            }
            tag(painter, dim.key.1, *at, if picked { t.accent } else { own });
            crate::scenario::publish_target(&format!("print_dim:{}", dim.key.1), Rect::from_points(q));
        }
        let place_open = manufacture_print_rows::place_open(app);
        for s in &subs {
            let Some(dim) = k.dims.get(s.dim) else { continue };
            // Every place with its callout open or pointed at, one alone when it is the one picked.
            let picked = Some(dim.key) == open && place_open.is_none_or(|p| p == (dim.key, s.sub));
            let own = manufacture_print_rows::state_colour(Some(dim.state), dim.status.as_deref());
            let pointed = hovered().map_or(Some(dim.key) == lit, |(key, sub)| key == dim.key && sub.is_none_or(|n| n == s.sub));
            place_tag(painter, s, if picked { t.accent } else { own }, picked || pointed);
            crate::scenario::publish_target(&format!("print_place:{}", s.label), s.rect);
        }
        DRAWN.with(|d| {
            let mut d = d.borrow_mut();
            for ((i, q), at) in drawn.iter().zip(&tags) {
                let Some(key) = key_of(*i) else { continue };
                d.extend([(tile, (key, None), *q), (tile, (key, None), tag_box(at))]);
            }
            d.extend(subs.iter().filter_map(|s| Some((tile, (key_of(s.dim)?, Some(s.sub)), corners_of(s.rect)))));
        });
    });
    sight.keep();
}

/// A click in the view with no tool running: true when it was on a callout, which its line in the
/// list then shows. Not while a toolpath or setup form, or the list's "Point at face", picks on the
/// model, nor with a key held that adds to the selection: the click is the model's then.
pub(crate) fn click(app: &SolveApp, p: Pos2, held: egui::Modifiers) -> bool {
    if held.shift || held.ctrl || held.command || crate::manufacture_window::form_open(app) || manufacture_print_rows::pointing(app) {
        return false;
    }
    let on = DRAWN.with(|d| d.borrow().iter().rev().find(|(tile, _, q)| tile.contains(p) && holds(q, p)).map(|(_, hit, _)| *hit));
    let Some(hit) = on.filter(|_| with_known(app, |_| ()).is_some()) else { return false };
    CLICKED.with(|c| *c.borrow_mut() = Some(hit));
    true
}

/// A callout a laid view draws: its place on screen when it faces us, is not cut away and is big
/// enough to read, its size in the other unit written under it.
fn on_view(app: &SolveApp, painter: &egui::Painter, proj: &Proj, dim: &Dim, v: &OnView, cuts: &[SectionPlane], ink: Color32) -> Option<[Pos2; 4]> {
    #[cfg(not(target_arch = "wasm32"))]
    let by = crate::manufacture_print_on_part::slid_by(app, v.canvas);
    #[cfg(target_arch = "wasm32")]
    let by = Vec3::ZERO;
    if v.cut_away(by, cuts) {
        return None;
    }
    let at = |c: [f64; 3]| proj.to_screen(Vec3::from(c) + by);
    let [bl, br, tr, tl] = [at(v.corners[0])?, at(v.corners[1])?, at(v.corners[2])?, at(v.corners[3])?];
    // A view seen from behind (through the part, or mirrored) points at nothing.
    if !toward_us(&[bl, br, tr, tl]) {
        return None;
    }
    // As its text reads: from its start to its end, and down to the next line.
    let [start, end, below_end, below] = if v.upright { [bl, tl, tr, br] } else { [tl, tr, br, bl] };
    let (along, down) = (end - start, below - start);
    let high = down.length() / v.lines;
    if high.min(along.length()) < LEAST_TEXT {
        return None;
    }
    let mut foot = 0.0;
    if let Some(other) = &dim.other {
        let galley = painter.layout_no_wrap(other.clone(), FontId::proportional(type_size(high)), ink);
        // Set as high as the print's own letters, which stand in about 0.8 of their line.
        let scale = high / galley.size().y.max(1.0) * 1.15;
        let (right, under) = (along.normalized() * scale, down.normalized() * scale);
        let half = galley.size() * 0.5;
        let centre = below + right * half.x + under * (half.y + 1.0);
        print_look::text(painter, &galley, centre, right, under, ink, 1.0);
        foot = galley.size().y * scale;
    }
    let room = 2.0;
    let (r, d) = (along.normalized() * room, down.normalized() * room);
    let foot = down.normalized() * foot;
    let (_, mut a, mut b) = (below_end, below + foot, below_end + foot);
    a += d - r;
    b += d + r;
    // Corners as the print reads: bottom left, bottom right, top right, top left.
    Some([a, b, end + r - d, start - r - d])
}

/// A callout drawn on the face it is for: its text, lines and arrows, and its corners on screen as
/// [`on_view`] gives them. None from behind, too small to read, or with what it measures out of
/// sight; one for something inside the part, which its view shows by hidden lines, stays on that side.
fn on_face(app: &SolveApp, painter: &egui::Painter, proj: &Proj, dim: &Dim, at_place: usize, sight: &mut Sight, ink: Color32) -> Option<[Pos2; 4]> {
    let (view, p) = (dim.on_view.as_ref()?, dim.on_faces.get(at_place)?);
    let toward = Vec3::from(p.right).cross(Vec3::from(p.up));
    #[cfg(not(target_arch = "wasm32"))]
    let by = {
        // Off its own face, as far as the slider being dragged takes the view off the part.
        let [bl, br, _, tl] = view.corners.map(Vec3::from);
        let out = (br - bl).cross(tl - bl).normalized().unwrap_or(toward);
        toward * crate::manufacture_print_on_part::slid_by(app, view.canvas).dot(out)
    };
    #[cfg(target_arch = "wasm32")]
    let by = Vec3::ZERO;
    let at = |c: Vec3| proj.to_screen(c + by);
    // As the callout reads: along its text, and down to its next line.
    let (right, up) = (Vec3::from(p.right), Vec3::from(p.up));
    let (along, down, long, high) = if view.upright { (up, right, p.high, p.wide) } else { (right, -up, p.wide, p.high) };
    let middle = Vec3::from(p.middle);
    let corner = |a: f64, d: f64| at(middle + along * (long * 0.5 * a) + down * (high * 0.5 * d));
    let [mut start, mut end, mut below_end, mut below] = [corner(-1.0, -1.0)?, corner(1.0, -1.0)?, corner(1.0, 1.0)?, corner(-1.0, 1.0)?];
    let square_on = [
        corner_of(at, middle, right, up, p, -1.0, -1.0)?,
        corner_of(at, middle, right, up, p, 1.0, -1.0)?,
        corner_of(at, middle, right, up, p, 1.0, 1.0)?,
    ];
    if !toward_us(&square_on) {
        return None;
    }
    let line_high = (below - start).length() / view.lines;
    let readable = line_high.min((end - start).length()) >= LEAST_TEXT;
    if !readable || !(sight.shows(proj, dim.key, at_place, p) || (toward.dot(view.out()) > 0.0 && sight.inside(dim))) {
        return None;
    }
    // Its words, filling the box they had on the print, its size in the other unit under them.
    let font = FontId::proportional(type_size(line_high));
    let whole = painter.layout_no_wrap(dim.text.clone(), font.clone(), ink);
    let lines = view.lines.max(1.0);
    let galley = if lines > 1.0 { painter.layout(dim.text.clone(), font.clone(), ink, whole.size().x / lines * 1.25) } else { whole };
    let box_size = vec2((end - start).length(), (below - start).length());
    let scale = (box_size.y / galley.size().y.max(1.0) * 1.15).min(box_size.x / galley.size().x.max(1.0) * 1.1);
    let (r, d) = ((end - start).normalized() * scale, (below - start).normalized() * scale);
    let (r, d) = print_look::readable(r, d);
    let centre = start + (below_end - start) * 0.5;
    print_look::text(painter, &galley, centre, r, d, ink, 1.0);
    let mut reach = galley.size().x;
    if let Some(other) = &dim.other {
        let galley_other = painter.layout_no_wrap(other.clone(), font, ink);
        let under = (galley.size().y + galley_other.size().y) * 0.5;
        print_look::text(painter, &galley_other, centre + d * under, r, d, ink, 1.0);
        reach = reach.max(galley_other.size().x);
        let foot = d * galley_other.size().y;
        if d.dot(below - start) > 0.0 { (below, below_end) = (below + foot, below_end + foot) } else { (start, end) = (start + foot, end + foot) }
    }
    // Out to the ends of its longest line, which may be wider than its box on the print.
    let more = (end - start).normalized() * ((reach * scale - box_size.x) * 0.5).max(0.0);
    (start, below, end, below_end) = (start - more, below - more, end + more, below_end + more);
    let taken = [below, below_end, end, start];
    let width = (line_high * 0.09).clamp(0.9, 1.6);
    for l in &p.lines {
        let points: Vec<Pos2> = l.iter().filter_map(|c| at(Vec3::from(*c))).collect();
        if points.len() == l.len() {
            // Never through its words: the size in the other unit is not on the print.
            for piece in points.windows(2).flat_map(|w| clear_of([w[0], w[1]], &taken)) {
                print_look::line(painter, piece.to_vec(), width, ink, 1.0);
            }
        }
    }
    for [tip, from] in &p.arrows {
        // As long as a letter is high, in its face.
        let (tip, from) = (Vec3::from(*tip), Vec3::from(*from));
        let size = if view.upright { p.wide } else { p.high } / f64::from(view.lines);
        let Some(back) = (from - tip).normalized() else { continue };
        let foot = tip + back * size.min(tip.dist(from));
        let half = toward.cross(back) * (size * 0.18);
        if let (Some(a), Some(b), Some(c)) = (at(tip), at(foot + half), at(foot - half)) {
            painter.add(egui::Shape::convex_polygon(vec![a, b, c], ink, Stroke::NONE));
        }
    }
    let (r, d) = ((end - start).normalized() * 2.0, (below - start).normalized() * 2.0);
    Some([below - r + d, below_end + r + d, end + r - d, start - r - d])
}

/// A corner of a place's box on screen, as its view reads.
fn corner_of(at: impl Fn(Vec3) -> Option<Pos2>, middle: Vec3, right: Vec3, up: Vec3, p: &Place, a: f64, b: f64) -> Option<Pos2> {
    at(middle + right * (p.wide * 0.5 * a) + up * (p.high * 0.5 * b))
}

/// What can be seen in one view tile, kept until something that decides it changes: a mouse moving
/// over a still view asks nothing again.
struct Sight {
    tile: Rect,
    document: String,
    revision: u64,
    vp: [[f64; 4]; 4],
    cuts: Vec<SectionPlane>,
    bodies: Vec<InTheWay>,
    /// Whether a callout's place shows what it measures.
    answers: HashMap<(Key, usize), bool>,
    /// Whether an end of a callout's numbered place shows, by its sub-number and whether it is the
    /// far one.
    places: HashMap<(Key, u32, bool), bool>,
    /// Whether what a callout is for is out of sight from its own sides too ([`Sight::inside`]).
    inside: HashMap<Key, bool>,
    /// The point each thing was last seen by, asked first while the view turns.
    last: HashMap<(Key, usize, usize), usize>,
}

impl Sight {
    /// The view's as kept, its answers forgotten when it does not look the same.
    fn of(app: &SolveApp, proj: &Proj, tile: Rect, cuts: &[SectionPlane]) -> Self {
        let now = Self {
            tile,
            document: app.session.document_id.clone(),
            revision: app.session.revision,
            vp: proj.vp.0,
            cuts: cuts.to_vec(),
            bodies: crate::view_pick::in_the_way(app),
            answers: HashMap::new(),
            places: HashMap::new(),
            inside: HashMap::new(),
            last: HashMap::new(),
        };
        let kept = SIGHT.with(|s| {
            let mut s = s.borrow_mut();
            let at = s.iter().position(|k| k.tile == tile)?;
            Some(s.swap_remove(at))
        });
        let Some(kept) = kept.filter(|k| k.document == now.document && k.revision == now.revision) else { return now };
        let part = kept.cuts == now.cuts && kept.bodies == now.bodies;
        let (answers, places) = if part && kept.vp == now.vp { (kept.answers, kept.places) } else { Default::default() };
        let inside = if part { kept.inside } else { HashMap::new() };
        Self { answers, places, inside, last: kept.last, ..now }
    }

    fn keep(self) {
        SIGHT.with(|s| {
            let mut s = s.borrow_mut();
            // A view that is gone, or was another size.
            // Views side by side share an edge.
            s.retain(|k| !k.tile.shrink(1.0).intersects(self.tile));
            s.truncate(MAX_TILES);
            s.push(self);
        });
    }

    /// Whether an end of a numbered place, facing `way`, faces us, not cut away, with nothing of the
    /// model in front of it.
    fn shows_place(&mut self, proj: &Proj, end: (Key, u32, bool), at: Vec3, way: Vec3) -> bool {
        let Self { cuts, bodies, places, .. } = self;
        *places.entry(end).or_insert_with(|| {
            let faces_us = proj.to_screen(at).is_some_and(|q| proj.ray(q).1.dot(way) < -1e-3);
            faces_us && cuts.iter().all(|s| s.keeps(at, 1e-6)) && crate::view_pick::in_sight(bodies, proj, at, cuts)
        })
    }

    /// Whether no place of a callout shows all it is for when looked at straight on: a depth inside a
    /// bore, a face behind a wall. Hidden with its feature it would never be seen from a square view.
    /// Not so for one whose feature the section on show takes away.
    fn inside(&mut self, dim: &Dim) -> bool {
        let Self { cuts, bodies, inside, .. } = self;
        *inside.entry(dim.key).or_insert_with(|| {
            let kept = |c: &[f64; 3]| cuts.iter().all(|s| s.keeps(Vec3::from(*c), 1e-6));
            let shows = |p: &Place| {
                let toward = Vec3::from(p.right).cross(Vec3::from(p.up));
                let seen = |c: &[f64; 3]| kept(c) && crate::view_pick::clear_toward(bodies, Vec3::from(*c), toward, cuts);
                p.seen.iter().all(|points| points.iter().any(seen))
            };
            let there = |p: &Place| p.seen.iter().all(|points| points.iter().any(kept));
            dim.on_faces.iter().any(there) && !dim.on_faces.iter().any(shows)
        })
    }

    /// Whether each thing a place is for shows a point of itself: not cut away, and nothing of the
    /// model in front of it.
    fn shows(&mut self, proj: &Proj, key: Key, at: usize, p: &Place) -> bool {
        if let Some(known) = self.answers.get(&(key, at)) {
            return *known;
        }
        let Self { cuts, bodies, last, .. } = self;
        let (cuts, bodies) = (&*cuts, &*bodies);
        let seen = |c: &[f64; 3]| {
            let c = Vec3::from(*c);
            cuts.iter().all(|s| s.keeps(c, 1e-6)) && crate::view_pick::in_sight(bodies, proj, c, cuts)
        };
        let shows = p.seen.iter().enumerate().all(|(thing, points)| {
            let before = last.get(&(key, at, thing)).copied();
            if before.and_then(|b| points.get(b)).is_some_and(&seen) {
                return true;
            }
            let found = points.iter().enumerate().find(|(i, c)| Some(*i) != before && seen(c)).map(|(i, _)| i);
            if let Some(i) = found {
                last.insert((key, at, thing), i);
            }
            found.is_some()
        });
        self.answers.insert((key, at), shows);
        shows
    }
}

/// A font size near `high` points, of a few, so zooming does not lay the letters out anew at every step.
fn type_size(high: f32) -> f32 {
    [10.0, 14.0, 20.0, 28.0, 40.0].into_iter().find(|s| *s >= high).unwrap_or(56.0)
}

fn square(r: Rect) -> [Pos2; 4] {
    let r = r.expand(2.0);
    [r.left_bottom(), r.right_bottom(), r.right_top(), r.left_top()]
}

/// The callouts no view shows that stand as a note: the text up and to the right of its point,
/// moved up past what is already there, a leader back to the point.
fn beside_points(app: &SolveApp, painter: &egui::Painter, proj: &Proj, k: &Known, ink: Color32, drawn: &mut Vec<(usize, [Pos2; 4])>) {
    let font = FontId::proportional(Tokens::get().font_small);
    let mut waiting: Vec<_> = k
        .dims
        .iter()
        .enumerate()
        .filter(|(_, d)| d.on_view.is_none())
        .filter_map(|(i, d)| {
            let note = app.session.doc.notes.iter().find(|n| Some(n.id) == d.note)?;
            if note.hidden || !crate::model_annotations::note_shown(app, note) {
                return None;
            }
            let point = proj.to_screen(note.anchor)?;
            let text = d.other.as_ref().map_or_else(|| d.text.clone(), |o| format!("{} {o}", d.text));
            Some((i, point, painter.layout(text, font.clone(), ink, WRAP)))
        })
        .collect();
    waiting.sort_by(|a, b| b.1.y.total_cmp(&a.1.y));
    let mut taken: Vec<Rect> = drawn.iter().map(|(_, q)| Rect::from_points(q)).collect();
    for (i, point, galley) in waiting {
        // Room for its tag before the text.
        let tag = TAG_RADIUS * 2.0 + TAG_GAP * 2.0;
        let mut rect = Rect::from_min_size(point + vec2(16.0, -16.0 - galley.size().y), galley.size());
        let whole = |r: Rect| Rect::from_min_max(r.min - vec2(tag, 0.0), r.max).expand(APART * 0.5);
        for _ in 0..=taken.len() {
            let Some(top) = taken.iter().filter(|t| t.intersects(whole(rect))).map(|t| t.top()).reduce(f32::min) else { break };
            rect = rect.translate(vec2(0.0, top - 0.5 - whole(rect).bottom()));
        }
        taken.push(whole(rect));
        let start = pos2(rect.left() - tag + TAG_RADIUS, rect.center().y + TAG_RADIUS);
        print_look::line(painter, vec![start, point], 1.0, ink, 1.0);
        painter.circle_filled(point, 2.5, ink);
        print_look::text(painter, &galley, rect.center(), vec2(1.0, 0.0), vec2(0.0, 1.0), ink, 1.0);
        drawn.push((i, square(rect)));
    }
}

/// Where each callout's tag goes, and its radius: before the callout, stepped up past another tag
/// already there.
fn tag_places(callouts: &[[Pos2; 4]]) -> Vec<(Pos2, f32)> {
    let mut places: Vec<(Pos2, f32)> = Vec::new();
    for q in callouts {
        let (start, along) = (q[3] + (q[0] - q[3]) * 0.5, q[2] - q[3]);
        let radius = TAG_RADIUS.min((q[0] - q[3]).length() * 0.6 + 3.0);
        // Text seen at a slant leans over the place before it: its side is cleared, not its middle.
        let (run, side) = (along.normalized(), (q[0] - q[3]).normalized());
        let slant = (run.x * side.y - run.y * side.x).abs().max(0.3);
        let mut at = start - run * ((radius + TAG_GAP * 0.5) / slant);
        for _ in 0..=places.len() {
            let Some((other, r)) = places.iter().find(|(o, r)| (*o - at).length() < radius + r) else { break };
            at.y = other.y - radius - r - 1.0;
        }
        places.push((at, radius));
    }
    places
}

/// The parts of a line on the screen outside the box `q`.
fn clear_of([a, b]: [Pos2; 2], q: &[Pos2; 4]) -> Vec<[Pos2; 2]> {
    let turn = |u: egui::Vec2, v: egui::Vec2| u.x * v.y - u.y * v.x;
    let round = turn(q[1] - q[0], q[2] - q[0]).signum();
    let (mut from, mut to) = (0.0_f32, 1.0_f32);
    for k in 0..4 {
        let (p, side) = (q[k], q[(k + 1) % 4] - q[k]);
        // How far in from this side each end is.
        let (start, end) = (turn(side, a - p) * round, turn(side, b - p) * round);
        if start < 0.0 && end < 0.0 {
            return vec![[a, b]];
        }
        if (start < 0.0) != (end < 0.0) {
            let t = start / (start - end);
            if start < 0.0 { from = from.max(t) } else { to = to.min(t) }
        }
    }
    if from >= to {
        return vec![[a, b]];
    }
    let at = |t: f32| a + (b - a) * t;
    [(0.0, from), (to, 1.0)].into_iter().filter(|(s, e)| e > s).map(|(s, e)| [at(s), at(e)]).collect()
}

/// A place's tag as laid out: whose it is, the point it is for and its box.
struct SubTag<'a> {
    dim: usize,
    sub: u32,
    label: &'a str,
    point: Pos2,
    rect: Rect,
}

/// The tags of the callouts' numbered places that can be seen, each beside its place, off the
/// callouts' words where there is room for it. One with no room among the tags is left out: zoomed
/// in it is there, and the callout itself still shows. The open callout's come first, so they are
/// the ones that stay.
fn place_tags<'a>(
    proj: &Proj,
    k: &'a Known,
    axis: Option<Vec3>,
    sight: &mut Sight,
    open: Option<Key>,
    drawn: &[(usize, [Pos2; 4])],
    tags: &[(Pos2, f32)],
) -> Vec<SubTag<'a>> {
    // At a slant the words lean, so a tag keeps off their own box, not the upright one round it.
    let words: Vec<(Rect, Loop2)> = drawn.iter().map(|(_, q)| (Rect::from_points(q), outline(q))).collect();
    let on_words = |r: &Rect| {
        let tag = outline(&corners_of(*r));
        let mid = Vec2::new(f64::from(r.center().x), -f64::from(r.center().y));
        let mut near = words.iter().filter(|(round, _)| round.intersects(*r));
        near.any(|(_, w)| loop_holds(w, mid) != Some(false) || loop_distance(&tag, w, 0.5).is_none_or(|d| d <= 0.5))
    };
    let mut taken: Vec<Rect> = tags.iter().map(|(at, r)| Rect::from_center_size(*at, vec2(*r, *r) * 2.0)).collect();
    let mut out: Vec<SubTag> = Vec::new();
    let (first, rest): (Vec<_>, Vec<_>) = k.dims.iter().enumerate().partition(|(_, d)| Some(d.key) == open);
    for (dim, d) in first.into_iter().chain(rest) {
        for n in &d.numbered {
            for (far, at, way) in [(false, Some(n.at), n.out), (true, n.far, -n.out)] {
                let Some(at) = at.filter(|_| axis.is_none_or(|a| down_the_tool(way, a))) else { continue };
                let Some(point) = proj.to_screen(at) else { continue };
                let size = vec2(TAG_RADIUS * 0.72 * n.label.chars().count() as f32 + 5.0, TAG_RADIUS * 1.6);
                let off = vec2(PLACE_OFF + size.x * 0.5 - TAG_GAP, PLACE_OFF);
                // Up and right of it, else the first of the other corners that is clear.
                let corners = [vec2(1.0, -1.0), vec2(-1.0, -1.0), vec2(1.0, 1.0), vec2(-1.0, 1.0)];
                let free: Vec<Rect> = corners
                    .map(|c| Rect::from_center_size(point + off * c, size))
                    .into_iter()
                    .filter(|r| proj.rect.intersects(*r) && !taken.iter().any(|t| t.intersects(*r)))
                    .collect();
                let clear = free.iter().find(|r| !on_words(r));
                let Some(rect) = clear.or(free.first()).copied() else { continue };
                if sight.shows_place(proj, (d.key, n.sub, far), at, way) {
                    taken.push(rect);
                    out.push(SubTag { dim, sub: n.sub, label: &n.label, point, rect });
                }
            }
        }
    }
    out
}

/// A place's tag: its number in a small box, a short line back to the place.
fn place_tag(painter: &egui::Painter, s: &SubTag, colour: Color32, strong: bool) {
    let near = pos2(s.point.x.clamp(s.rect.left(), s.rect.right()), s.point.y.clamp(s.rect.top(), s.rect.bottom()));
    print_look::line(painter, vec![near, s.point], if strong { 1.6 } else { 1.0 }, colour, 1.0);
    let ring = Stroke::new(if strong { 2.0 } else { 1.1 }, colour);
    painter.rect(s.rect, s.rect.height() * 0.5, Tokens::get().panel, ring, egui::StrokeKind::Middle);
    painter.text(s.rect.center(), egui::Align2::CENTER_CENTER, s.label, FontId::proportional(TAG_RADIUS * 1.15), colour);
}

fn corners_of(r: Rect) -> [Pos2; 4] {
    [r.left_bottom(), r.right_bottom(), r.right_top(), r.left_top()]
}

/// The box round a tag, for the pointer.
fn tag_box((at, radius): &(Pos2, f32)) -> [Pos2; 4] {
    corners_of(Rect::from_center_size(*at, vec2(*radius, *radius) * 2.0))
}

/// A tag: the callout's number in its ring.
fn tag(painter: &egui::Painter, number: u64, (at, radius): (Pos2, f32), colour: Color32) {
    painter.circle(at, radius, Tokens::get().panel, Stroke::new(1.3, colour));
    let number = number.to_string();
    let size = radius * if number.len() > 2 { 0.95 } else { 1.2 };
    painter.text(at, egui::Align2::CENTER_CENTER, number, FontId::proportional(size), colour);
}

/// The box on the screen as a loop, y up as the kernel reads one.
fn outline(q: &[Pos2]) -> Loop2 {
    Loop2::polygon(&q.iter().map(|p| Vec2::new(f64::from(p.x), -f64::from(p.y))).collect::<Vec<_>>())
}

/// Whether a box given counter-clockwise as its reader sees it faces the screen.
fn toward_us(q: &[Pos2]) -> bool {
    loop_signed_area(&outline(q)).is_ok_and(|a| a.value > 1.0)
}

/// Whether `p` is in the box `q`.
fn holds(q: &[Pos2], p: Pos2) -> bool {
    loop_holds(&outline(q), Vec2::new(f64::from(p.x), -f64::from(p.y))) == Some(true)
}

#[cfg(test)]
#[path = "manufacture_print_dims_tests.rs"]
mod tests;
