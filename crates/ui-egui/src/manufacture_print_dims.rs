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
//! - They don't all show at once, and their words face the reader, never backward nor on their heads
//!   (George, 2026-12-29: "Too much many dims and upside down and backwards"; his card: only what is
//!   pointed at to start with, or the sizes of the side looked at): [`crate::manufacture_print_labels`].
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

use cad_geom::callout_place::{self, Sheet};
use cad_geom::flat_text::{self, TagSizes};
use cad_values::{Loop2, Vec2, Vec3};
use egui::{Color32, FontId, Pos2, Rect, Stroke, pos2, vec2};
use serde_json::json;
use solidcraft_engine::SectionPlane;
use solidcraft_engine::doc::manufacture_print::{LaidText, PrintAnnotation, PrintPlace, PrintRecord, PrintRow};
use solidcraft_engine::geom::{Vec2Geom as _, Vec3Geom as _};
use solidcraft_kernel::affine::{loop_distance, loop_holds, loop_signed_area};
use solidcraft_theme::Tokens;

use crate::manufacture_print_labels::{self as labels, At, Show};
use crate::view_pick::InTheWay;
use crate::viewport::Proj;
use crate::{SolveApp, manufacture_print_rows, print_look};

/// A print's plane and the callout's balloon number.
pub(crate) type Key = (u64, u64);
/// A callout, and which of its places when it is one's tag that is meant.
pub(crate) type Hit = (Key, Option<u32>);

/// The tags, points.
const TAGS: TagSizes = TagSizes { radius: 9.0, gap: 2.0, apart: 1.0 };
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
/// What a size on the model measures when it is of one thing, not a distance between two.
const OWN_SIZES: [&str; 6] = ["hole", "diameter", "counterbore", "countersink", "radius", "chamfer"];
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
    /// Its size in the other unit, `[50.80]`, when the print gives only one; of a tapped hole its
    /// tap drill, on a line of its own.
    other: Option<String>,
    tapped: bool,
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
    /// The faces of the model it is for, and whether it is the size of one thing: a hole, a radius,
    /// a chamfer.
    faces: Vec<labels::Face>,
    own_size: bool,
    /// Not OK'd or left off yet: while its print is being checked it stays where the print has it.
    open: bool,
    /// Where a person dragged its words to, once it is checked.
    words_at: Option<Vec3>,
    /// A sentence beside the views, for nothing on the part: shown only when it is meant.
    general: bool,
}

/// One place of a callout with several: its sub-number, its label (24.3), where it is and the way
/// it faces, and its other end when it goes through.
struct Numbered {
    sub: u32,
    label: String,
    faces: Vec<labels::Face>,
    at: Vec3,
    out: Vec3,
    far: Option<Vec3>,
}

/// What `print.laid_rows` says of a callout: its view and corners, its places on the faces it is
/// for, the faces themselves, and the other ends of its numbered ones.
struct Laid {
    canvas: u64,
    corners: [[f64; 3]; 4],
    places: Vec<Place>,
    faces: Vec<labels::Face>,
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
        callout_place::front(self.corners.map(Vec3::from))
    }

    /// Whether it is a distance on a section that runs another way than a tool standing along `axis`.
    fn across(&self, axis: Vec3) -> bool {
        self.runs.is_some_and(|r| !callout_place::arrows_along(&[[r, Vec3::ZERO]], axis))
    }

    /// Whether the section on show takes the middle of it away, and its picture with it.
    fn cut_away(&self, by: Vec3, cuts: &[SectionPlane]) -> bool {
        let [from, _, to, _] = self.corners.map(Vec3::from);
        let middle = from + (to - from) * 0.5 + by;
        !self.on_section && cuts.iter().any(|c| !c.keeps(middle, 1e-6))
    }
}

/// A callout's words being dragged: whose they are, from the pointer to their middle, and where
/// that is now, once it has moved.
#[derive(Clone, Copy)]
struct Drag {
    key: Key,
    grip: egui::Vec2,
    at: Option<Vec3>,
}

impl Dim {
    /// OK'd: its words can be dragged.
    fn accepted(&self) -> bool {
        self.state == "accepted" && self.on_view.is_some()
    }

    /// Where its words are at rest: what they are dragged across the screen at the depth of.
    fn rest(&self) -> Option<Vec3> {
        let on_face = self.on_faces.first().map(|p| Vec3::from(p.middle));
        let view = || self.on_view.as_ref().map(|v| Vec3::from(v.corners[0]) + (Vec3::from(v.corners[2]) - Vec3::from(v.corners[0])) * 0.5);
        self.words_at.or(on_face).or_else(view)
    }

    fn placed(&self) -> bool {
        self.on_view.is_some() || self.note.is_some() || self.annotation.is_some()
    }

    /// Its words, for a plate.
    fn words(&self) -> labels::Words {
        labels::Words { text: self.text.clone(), other: self.other.clone(), tapped: self.tapped }
    }

    /// Its words, its size in the other unit after them.
    fn said(&self) -> String {
        self.other.as_ref().map_or_else(|| self.text.clone(), |o| format!("{}{}{o}", self.text, if self.tapped { "\n" } else { " " }))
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
    /// The prints being checked: laid on the part, with callouts not OK'd yet. Those stay where the
    /// print has them, and the OK'd ones only show when meant, until none is left.
    checking: HashSet<u64>,
    /// For each view of those, the strips of its picture that are callouts not OK'd yet.
    open_texts: HashMap<u64, Arc<Strips>>,
}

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
    let (right, up) = (Vec3::from(setup.wcs.x_axis), Vec3::from(setup.wcs.z_axis));
    let own = match op.map(|o| &o.kind) {
        Some(solidcraft_engine::doc::manufacture::model::OperationKind::Positional { z_axis, .. }) => *z_axis,
        _ => [0.0, 0.0, 1.0],
    };
    callout_place::direction_in(right, up, own)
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

/// Whether the print is switched off in the Manufacture panel (its plane is hidden): nothing of it shows.
pub(crate) fn switched_off(app: &SolveApp, print: &PrintRecord) -> bool {
    app.session.doc.annotations.plane(print.plane).is_some_and(|p| p.hidden)
}

/// Whether canvas `canvas` is a view of a print that is switched off.
pub(crate) fn of_print_off(app: &SolveApp, canvas: u64) -> bool {
    let of = |r: &&PrintRecord| r.laid.iter().any(|v| v.canvas == canvas);
    app.session.doc.manufacture.prints.iter().find(of).is_some_and(|r| switched_off(app, r))
}

/// Whether a laid view, not a section, whose front looks along `out` is hidden for not looking down the tool.
pub(crate) fn off_the_tool(app: &SolveApp, canvas: u64, out: Vec3) -> bool {
    let Some(axis) = only_along(app) else { return false };
    let laid = |v: &&solidcraft_engine::doc::manufacture_print::LaidView| v.canvas == canvas;
    let view = app.session.doc.manufacture.prints.iter().flat_map(|r| &r.laid).find(laid);
    view.is_some_and(|v| !solidcraft_engine::cmd::print_view_is_section(v)) && !callout_place::faces_along(out, axis)
}

impl Place {
    /// How it lies on the face it is for.
    fn sheet(&self) -> Sheet {
        Sheet { right: self.right.into(), up: self.up.into(), middle: self.middle.into(), wide: self.wide, high: self.high }
    }

    /// Whether a tool standing along `axis` makes what this measures: it is read looking down the
    /// tool, or it measures along it.
    fn in_line(&self, axis: Vec3) -> bool {
        let arrows: Vec<[Vec3; 2]> = self.arrows.iter().map(|a| a.map(Vec3::from)).collect();
        // A depth has an arrow at each end; one arrow alone is a leader to something.
        callout_place::faces_along(self.sheet().toward(), axis) || (arrows.len() >= 2 && callout_place::arrows_along(&arrows, axis))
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
    /// The callout whose words are being dragged.
    static DRAG: RefCell<Option<Drag>> = const { RefCell::new(None) };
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
    with_known(app, |k| {
        let whole = || section_upside_down(k, canvas, &app.cam).or_else(|| section_along(k, canvas, axis?));
        let open = k.open_texts.get(&canvas).filter(|_| labels::show() != Show::All);
        open.or_else(|| k.texts.get(&canvas)).cloned().map(Shows::Only).or_else(whole)
    })
    .flatten()
}

/// A section's picture without any of its texts while they would stand on their heads: its callouts
/// are written the right way up instead.
fn section_upside_down(k: &Known, canvas: u64, cam: &solidcraft_viewport::Camera) -> Option<Shows> {
    let texts = k.section_texts.get(&canvas)?;
    let on = k.dims.iter().filter_map(|d| d.on_view.as_ref()).find(|v| v.canvas == canvas)?;
    let strips = || Arc::new(texts.iter().flat_map(|t| t.strips.iter().copied()).collect());
    upside_down(cam, on.corners.map(Vec3::from)).then(|| Shows::Without(strips(), Arc::default()))
}

/// Whether only the words left over of a laid view show.
pub(crate) fn words_only(app: &SolveApp, canvas: u64) -> bool {
    with_known(app, |k| k.texts.contains_key(&canvas)).unwrap_or(false)
}

/// Whether the picture of a laid view, its corners bottom left, bottom right, top right, top left,
/// can be read from where the view is seen: not from behind, where all of it is backward, nor its
/// leftover words upside down. Those show only with all of the print's dimensions. Any other canvas
/// always shows.
pub(crate) fn picture_reads(app: &SolveApp, canvas: u64, corners: [Vec3; 4]) -> bool {
    if !app.session.doc.manufacture.prints.iter().flat_map(|r| &r.laid).any(|v| v.canvas == canvas) {
        return true;
    }
    let leftover = words_only(app, canvas);
    let checked = with_known(app, |k| k.open_texts.contains_key(&canvas)) != Some(true);
    callout_place::seen_from_front(callout_place::front(corners), -app.cam.back())
        && !(leftover && ((labels::show() != Show::All && checked) || upside_down(&app.cam, corners)))
}

/// Whether words set along a box with these corners read upside down on the screen.
fn upside_down(cam: &solidcraft_viewport::Camera, [bl, br, _, tl]: [Vec3; 4]) -> bool {
    let (across, up, _) = cam.basis();
    let step = |v: Vec3| Vec2::new(v.dot(across), -v.dot(up));
    let right = step(br - bl);
    flat_text::readable(right, step(bl - tl)).0.dot(right) < 0.0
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
        checking: HashSet::new(),
        open_texts: HashMap::new(),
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
            let (mut on_faces, mut far_ends, mut faces) = (Vec::new(), Vec::new(), faces_of(kept));
            let on_view = views.remove(&number).map(|Laid { canvas, corners, places, faces: now, runs, far_ends: ends }| {
                (on_faces, far_ends, faces) = (places, ends, now);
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
            let measured = kept.size.as_ref().and_then(|z| Some((z.kind.as_str(), z.candidates.first()?.what.as_str())));
            let one_thing = measured.is_some_and(|(_, what)| OWN_SIZES.contains(&what));
            // A plain length that is a hole's size too says where something is, as a rule: it isn't
            // shown for that hole.
            let own_size = one_thing && measured.is_some_and(|(kind, _)| kind != "linear");
            if one_thing && !own_size {
                faces.clear();
            }
            let tap = crate::manufacture_print_tap::line(kept);
            known.dims.push(Dim {
                key: (print.plane, number),
                tapped: tap.is_some(),
                other: tap.or_else(|| other.and_then(|z| other_unit(&z.kind, z.nominal?, &kept.text, unit))),
                text: kept.shown(print.units),
                state,
                status: status.map(str::to_owned),
                open: !kept.accepted && !kept.left_off && !off,
                words_at: kept.words_at.map(Vec3::from).filter(|_| kept.accepted),
                general: on_view.is_none() && kept.general_note(),
                on_view,
                on_faces,
                numbered: if off { Vec::new() } else { numbered(kept, &far_ends) },
                note,
                annotation,
                faces,
                own_size,
            });
        }
        for view in print.laid.iter().filter(|v| solidcraft_engine::cmd::print_view_is_section(v)) {
            known.section_texts.extend(view.texts.clone().map(|t| (view.canvas, t)));
        }
        let waiting = known.dims.iter().filter(|d| d.key.0 == print.plane && d.open && d.on_view.is_some());
        let open: HashSet<u64> = waiting.map(|d| d.key.1).collect();
        if !open.is_empty() {
            known.checking.insert(print.plane);
        }
        if !print.print_lines {
            let drawn: HashSet<u64> =
                known.dims.iter().filter(|d| d.key.0 == print.plane && (!d.on_faces.is_empty() || d.words_at.is_some())).map(|d| d.key.1).collect();
            for view in print.laid.iter().filter(|v| !solidcraft_engine::cmd::print_view_is_section(v)) {
                let Some(texts) = &view.texts else { continue };
                let waits = |t: &&LaidText| t.number.is_some_and(|n| open.contains(&u64::from(n)) && !drawn.contains(&u64::from(n)));
                if !open.is_empty() {
                    let strips = texts.iter().filter(waits).flat_map(|t| t.strips.iter().copied()).collect();
                    known.open_texts.insert(view.canvas, Arc::new(strips));
                }
                let shown = texts.iter().filter(|t| t.number.is_none_or(|n| !drawn.contains(&u64::from(n))));
                known.texts.insert(view.canvas, Arc::new(shown.flat_map(|t| t.strips.iter().copied()).collect()));
            }
        }
    }
    known
}

/// The faces a callout is for: those its size was measured on, and those of its places.
fn faces_of(row: &PrintRow) -> Vec<labels::Face> {
    let measured = row.size.as_ref().and_then(|z| z.candidates.first()).into_iter().flat_map(|c| &c.faces);
    let faces = measured.chain(row.places.iter().flat_map(|p| &p.faces));
    faces.map(|f| (f.body.clone(), f.index)).collect::<HashSet<_>>().into_iter().collect()
}

/// Where each callout lies on the views that show.
fn on_views(app: &mut SolveApp, plane: u64) -> HashMap<u64, Laid> {
    let Ok(v) = app.run("print.laid_rows", json!({"plane": plane})) else { return HashMap::new() };
    let rows = v["rows"].as_array().into_iter().flatten().filter(|r| r["shown"] == true);
    rows.filter_map(|r| {
        let corners = serde_json::from_value(r["corners"].clone()).ok()?;
        let places = serde_json::from_value(r["on_faces"].clone()).unwrap_or_default();
        let far_ends = serde_json::from_value(r["far_ends"].clone()).unwrap_or_default();
        let faces = r["faces"].as_array().into_iter().flatten();
        let faces = faces.filter_map(|f| Some((f["body"].as_str()?.to_owned(), usize::try_from(f["index"].as_u64()?).ok()?))).collect();
        let runs = serde_json::from_value(r["runs"].clone()).unwrap_or_default();
        Some((r["number"].as_u64()?, Laid { canvas: r["canvas"].as_u64()?, corners, places, faces, runs, far_ends }))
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
    let numbered = |p: &PrintPlace| Numbered {
        sub: p.sub,
        label: row.place_label(p.sub),
        faces: p.faces.iter().map(|f| (f.body.clone(), f.index)).collect(),
        at: Vec3::from(p.at),
        out: Vec3::from(p.out),
        far: far(p.sub),
    };
    places.map(numbered).collect()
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
    // What stands in front of what is only asked with callouts to draw: it places the design.
    if with_known(app, |_| ()).is_none() {
        return;
    }
    let ink = print_look::ink(&app.preferences);
    let cuts = crate::viewport::section_planes(app);
    let axis = only_along(app);
    let mut sight = Sight::of(app, proj, tile, &cuts);
    let mut drawn: Vec<(usize, [Pos2; 4])> = Vec::new();
    with_known(app, |k| {
        let open = manufacture_print_rows::row_open(app);
        let show = labels::show();
        let meant = Meant {
            under: labels::faces_pointed(app),
            faces: labels::faces_meant(app),
            keys: [open, manufacture_print_rows::row_under_pointer(app), hovered().map(|(key, _)| key)],
        };
        let side = (show == Show::Side).then(|| side_faced(k, proj)).flatten();
        let mut callouts: Vec<labels::Callout> = Vec::new();
        let mut shown: HashSet<Key> = HashSet::new();
        let held = DRAG.with(|d| *d.borrow());
        // Where a person has its words, or is dragging them now.
        let moved = |dim: &Dim, waits: bool| {
            let own = held.filter(|h| h.key == dim.key).and_then(|h| h.at).or(dim.words_at).filter(|_| !waits)?;
            proj.to_screen(own)
        };
        let put = |c: labels::Callout, dim: &Dim, waits: bool| match moved(dim, waits) {
            Some(at) => labels::Callout { at: c.at.moved(at), ..c },
            None => c,
        };
        for (i, dim) in k.dims.iter().enumerate() {
            let checking = k.checking.contains(&dim.key.0);
            let waits = checking && dim.open && dim.on_view.is_some();
            let of_side = !checking && side.is_some_and(|s| dim.of_side(s));
            let on = held.is_some_and(|h| h.key == dim.key) || meant.has(dim) || (!dim.general && (show == Show::All || waits || of_side));
            if on {
                shown.insert(dim.key);
            }
            if !dim.on_faces.is_empty() {
                let own = on.then(|| on_face(app, proj, i, dim, axis, &meant, waits, &mut sight)).flatten().or_else(|| {
                    // What it is for is out of sight: where its view has it.
                    let v = dim.on_view.as_ref().filter(|v| waits && !off_the_tool(app, v.canvas, v.out()))?;
                    on_print(app, proj, i, dim, v, waits, &cuts)
                });
                callouts.extend(own.map(|c| put(c, dim, waits)));
                continue;
            }
            let own = match (&dim.on_view, &dim.annotation) {
                (Some(v), _) if off_the_tool(app, v.canvas, v.out()) || axis.is_some_and(|a| v.across(a)) => None,
                // Its words were in a picture that is put away.
                (Some(v), _) if show != Show::All && k.texts.contains_key(&v.canvas) => {
                    callouts.extend(on.then(|| on_print(app, proj, i, dim, v, waits, &cuts)).flatten().map(|c| put(c, dim, waits)));
                    None
                }
                (Some(v), _) if moved(dim, waits).is_some() => {
                    callouts.extend(on_print(app, proj, i, dim, v, waits, &cuts).map(|c| put(c, dim, waits)));
                    None
                }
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
        beside_points(app, painter, proj, k, &shown, &meant, ink, &mut drawn);
        // The one meant keeps its words where two are in each other's way.
        callouts.sort_by_key(|c| !k.dims.get(c.dim).is_some_and(|d| meant.keys.contains(&Some(d.key))));
        let mut tags = tag_places(&drawn.iter().map(|(_, q)| *q).collect::<Vec<_>>());
        for (i, q, at) in labels::write(painter, open_view(app, tile), on_screen(app, proj), callouts, ink) {
            drawn.push((i, q));
            tags.push(at);
        }
        let subs = place_tags(proj, k, axis, &mut sight, open, &drawn, &tags, &|key| show == Show::All || meant.keys.contains(&Some(key)));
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
                filled_box(painter, q, t.accent);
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

/// The box round the callout picked in the list: tinted, with a thicker line.
fn filled_box(painter: &egui::Painter, corners: &[Pos2; 4], color: Color32) {
    painter.add(egui::Shape::convex_polygon(corners.to_vec(), color.gamma_multiply(0.18), Stroke::new(2.0, color)));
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

/// Whether a callout's words are being dragged now: the view draws no selection box for it.
pub(crate) fn dragging() -> bool {
    DRAG.with(|d| d.borrow().is_some())
}

/// Dragging the words of an OK'd callout on the part: they follow the pointer, and stay there, saved
/// with the design, once it is let go. `free` when nothing else wants the drag.
pub(crate) fn drag(app: &mut SolveApp, proj: &Proj, resp: &egui::Response, free: bool) {
    let primary = egui::PointerButton::Primary;
    let (press, now, down) = resp.ctx.input(|i| (i.pointer.press_origin(), i.pointer.interact_pos(), i.pointer.primary_down()));
    let form = crate::manufacture_window::form_open(app) || manufacture_print_rows::pointing(app);
    let idle = free && app.tool.is_none() && app.dialog.is_none() && !form;
    if idle && resp.drag_started_by(primary) {
        let on = |p: Pos2| {
            DRAWN
                .with(|d| d.borrow().iter().rev().find(|(t, (_, sub), q)| sub.is_none() && t.contains(p) && holds(q, p)).map(|(_, (key, _), _)| *key))
        };
        let grabbed = press.and_then(|p| Some((p, on(p)?))).and_then(|(p, key)| {
            let own = with_known(app, |k| k.dims.iter().any(|d| d.key == key && d.accepted() && d.rest().is_some()))?;
            // Its plate, not its tag, which lies on it.
            let plates = DRAWN.with(|d| {
                d.borrow().iter().filter(|(t, hit, _)| t.contains(p) && *hit == (key, None)).map(|(.., q)| Rect::from_points(q)).collect::<Vec<_>>()
            });
            let plate = plates.into_iter().max_by(|a, b| a.area().total_cmp(&b.area()))?;
            own.then(|| Drag { key, grip: plate.center() - p, at: None })
        });
        DRAG.with(|d| *d.borrow_mut() = grabbed);
    }
    let Some(mut held) = DRAG.with(|d| *d.borrow()) else {
        // A hand over words that can be moved.
        if let Some((key, None)) = hovered().filter(|_| idle && resp.hovered()) {
            let can = with_known(app, |k| k.dims.iter().any(|d| d.key == key && d.accepted() && d.rest().is_some()));
            if can == Some(true) {
                resp.ctx.set_cursor_icon(egui::CursorIcon::Grab);
            }
        }
        return;
    };
    let rest = with_known(app, |k| k.dims.iter().find(|d| d.key == held.key)?.rest()).flatten();
    let far = matches!((press, now), (Some(a), Some(b)) if a.distance(b) > 3.0) || held.at.is_some();
    if let (Some(rest), Some(p), true) = (rest, now, far) {
        let (from, way) = proj.ray(p + held.grip);
        let back = proj.cam.back();
        let steep = way.dot(back);
        let at = from + way * ((rest - from).dot(back) / steep);
        if steep.abs() > 1e-9 && at.is_finite() {
            held.at = Some(at);
        }
    }
    if down && rest.is_some() {
        DRAG.with(|d| *d.borrow_mut() = Some(held));
        resp.ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
        resp.ctx.request_repaint();
        return;
    }
    DRAG.with(|d| *d.borrow_mut() = None);
    if let Some(at) = held.at.filter(|_| rest.is_some()) {
        let (plane, row) = held.key;
        if let Err(e) = app.run(manufacture_print_rows::MOVE_WORDS, serde_json::json!({"plane": plane, "rows": [row], "at": [at.x, at.y, at.z]})) {
            app.set_status(e, true);
        }
    }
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
    // As its text reads: its box, from the text's start to its end and down to the next line.
    let read = if v.upright { [br, tr, tl, bl] } else { [bl, br, tr, tl] };
    let (wide, high) = wide_high(&read);
    let high = high / v.lines;
    if high.min(wide) < LEAST_TEXT {
        return None;
    }
    // Its picture is put away while its words would stand on their heads: they are written instead.
    if (v.on_section || words_only(app, v.canvas)) && upside_down(&proj.cam, v.corners.map(Vec3::from)) {
        return Some(flat_text::padded(words(painter, dim, &read, v.lines, ink), 0.0, 2.0).map(seen));
    }
    let read = plain(&read);
    let mut foot = 0.0;
    if let Some(other) = &dim.other {
        let galley = painter.layout_no_wrap(other.clone(), FontId::proportional(type_size(high)), ink);
        // Set as high as the print's own letters, which stand in about 0.8 of their line.
        let scale = f64::from(high / galley.size().y.max(1.0) * 1.15);
        let (right, down) = flat_text::box_steps(read, read[0]);
        let (right, down) = (right * scale, down * scale);
        let size = Vec2::new(f64::from(galley.size().x), f64::from(galley.size().y));
        let centre = seen(flat_text::under_box(read, size, right, down, 1.0));
        print_look::text(painter, &galley, centre, seen(right).to_vec2(), seen(down).to_vec2(), ink, 1.0);
        foot = size.y * scale;
    }
    // Corners as the print reads: bottom left, bottom right, top right, top left.
    Some(flat_text::padded(read, foot, 2.0).map(seen))
}

/// How wide and high a box as its text reads is on the screen.
fn wide_high([below, _, end, start]: &[Pos2; 4]) -> (f32, f32) {
    ((*end - *start).length(), (*below - *start).length())
}

/// A callout's words filling the box `read` they had on the print, on `lines` lines, its size in
/// the other unit under them, turned to read from where the view is seen; the box they take.
fn words(painter: &egui::Painter, dim: &Dim, read: &[Pos2; 4], lines: f32, ink: Color32) -> [Vec2; 4] {
    let (wide, high) = wide_high(read);
    let font = FontId::proportional(type_size(high / lines));
    let whole = painter.layout_no_wrap(dim.text.clone(), font.clone(), ink);
    let lines = lines.max(1.0);
    let galley = if lines > 1.0 { painter.layout(dim.text.clone(), font.clone(), ink, whole.size().x / lines * 1.25) } else { whole };
    let scale = (high / galley.size().y.max(1.0) * 1.15).min(wide / galley.size().x.max(1.0) * 1.1);
    let start = read[3];
    let read = plain(read);
    let (right, down) = flat_text::box_steps(read, read[0]);
    let (right, down) = flat_text::readable(right * f64::from(scale), down * f64::from(scale));
    let (r, d) = (seen(right).to_vec2(), seen(down).to_vec2());
    let centre = start + (seen(read[1]) - start) * 0.5;
    print_look::text(painter, &galley, centre, r, d, ink, 1.0);
    let (mut reach, mut foot) = (galley.size().x, 0.0);
    if let Some(other) = &dim.other {
        let galley_other = painter.layout_no_wrap(other.clone(), font, ink);
        let (tall, other_tall) = (galley.size().y, galley_other.size().y);
        let under = (tall + other_tall) * 0.5;
        print_look::text(painter, &galley_other, centre + d * under, r, d, ink, 1.0);
        reach = reach.max(galley_other.size().x);
        foot = other_tall * scale;
    }
    flat_text::grown(read, f64::from(reach * scale), down, f64::from(foot))
}

/// What is meant by the pointer, the selection and the list: faces of the model, and callouts.
struct Meant {
    /// The faces under the pointer, which are in `faces` too.
    under: HashSet<labels::Face>,
    faces: HashSet<labels::Face>,
    keys: [Option<Key>; 3],
}

impl Meant {
    fn has(&self, dim: &Dim) -> bool {
        self.keys.contains(&Some(dim.key)) || dim.faces.iter().any(|f| self.faces.contains(f))
    }

    /// Of a callout's places alike, the one meant: the one pointed at, before one only selected.
    fn place<'a>(&self, dim: &'a Dim) -> Option<&'a Numbered> {
        let of = |faces: &HashSet<labels::Face>| dim.numbered.iter().find(|n| n.faces.iter().any(|f| faces.contains(f)));
        of(&self.under).or_else(|| of(&self.faces))
    }
}

/// The way the side of the part looked at most squarely faces, of the sides that have dimensions.
fn side_faced(k: &Known, proj: &Proj) -> Option<Vec3> {
    let back = proj.cam.back();
    let sides = k.dims.iter().flat_map(|d| &d.on_faces).filter_map(|p| p.sheet().toward().normalized());
    sides.max_by(|a, b| a.dot(back).total_cmp(&b.dot(back))).filter(|s| s.dot(back) > 0.0)
}

impl Dim {
    /// Whether it is the size of something on the side that faces `side`.
    fn of_side(&self, side: Vec3) -> bool {
        self.own_size && self.on_faces.iter().any(|p| callout_place::faces_along(p.sheet().toward(), side))
    }
}

/// The largest part of a view no panel lies over.
fn open_view(app: &SolveApp, tile: Rect) -> Rect {
    let open = crate::viewport_layout::free_rect(tile, &crate::shell::covered_rects(app));
    if open.is_positive() { open } else { tile }
}

/// The part on the screen: the bodies that show.
fn on_screen(app: &SolveApp, proj: &Proj) -> Rect {
    let boxes = crate::viewport::body_bounds(app, &crate::open_meshing::session_world(&app.session));
    let mut on = Rect::NOTHING;
    for b in boxes.iter().filter(|(name, b)| !b.is_empty() && crate::viewport::body_shown(app, name)).map(|(_, b)| b) {
        for i in 0..8 {
            let pick = |bit: usize, low: f64, high: f64| if i & bit == 0 { low } else { high };
            let corner = Vec3::new(pick(1, b.min.x, b.max.x), pick(2, b.min.y, b.max.y), pick(4, b.min.z, b.max.z));
            if let Some(p) = proj.to_screen(corner) {
                on.extend_with(p);
            }
        }
    }
    if on.is_positive() { on } else { Rect::from_center_size(proj.rect.center(), egui::Vec2::ZERO) }
}

/// A callout for the face it is for, at the place of it seen most squarely: its lines and arrows
/// there, its words the reader's way up ([`labels`]). None from behind, or with what it measures out
/// of sight; one for something inside the part, which its view shows by hidden lines, stays on that
/// side. Of several alike it leads to the one pointed at.
/// One that `waits` to be checked has its words where the print has them.
#[allow(clippy::too_many_arguments)]
fn on_face(
    app: &SolveApp,
    proj: &Proj,
    i: usize,
    dim: &Dim,
    axis: Option<Vec3>,
    meant: &Meant,
    waits: bool,
    sight: &mut Sight,
) -> Option<labels::Callout> {
    let view = dim.on_view.as_ref()?;
    let square = |p: &Place| p.sheet().toward().normalized().map_or(-1.0, |t| t.dot(proj.cam.back()));
    let mut places: Vec<(usize, &Place)> = dim.on_faces.iter().enumerate().filter(|(_, p)| axis.is_none_or(|a| p.in_line(a))).collect();
    places.sort_by(|(_, a), (_, b)| square(b).total_cmp(&square(a)));
    let pointed = meant.place(dim).filter(|_| !waits).filter(|n| sight.shows_place(proj, (dim.key, n.sub, false), n.at, n.out));
    places.into_iter().find_map(|(at_place, p)| {
        let sheet = p.sheet();
        // Off its own face, as far as the slider being dragged takes the view off the part.
        #[cfg(not(target_arch = "wasm32"))]
        let by = callout_place::slid_along(sheet.toward(), view.out(), crate::manufacture_print_on_part::slid_by(app, view.canvas));
        #[cfg(target_arch = "wasm32")]
        let by = Vec3::ZERO;
        let at = |c: Vec3| proj.to_screen(c + by);
        let [a, b, c, d] = sheet.corners();
        let corners = [at(a)?, at(b)?, at(c)?, at(d)?];
        let faces_us = toward_us(&corners);
        // Only a leader is drawn anew to the place pointed at; anything else shows where it is itself.
        let moved = pointed.is_some() && p.arrows.len() == 1 && p.seen.first().is_some_and(|ring| !ring.is_empty());
        if !faces_us || !(moved || sight.shows(proj, dim.key, at_place, p) || (sheet.toward().dot(view.out()) > 0.0 && sight.inside(dim))) {
            return None;
        }
        let points = |l: &Vec<[f64; 3]>| l.iter().map(|c| at(Vec3::from(*c))).collect::<Option<Vec<Pos2>>>();
        let arrows = p.arrows.iter().filter_map(|[tip, from]| Some([at(Vec3::from(*tip))?, at(Vec3::from(*from))?]));
        let arrows: Vec<[Pos2; 2]> = arrows.collect();
        // A distance has an arrow at each end; one arrow alone is a leader, drawn anew to the words.
        let there = |tip: Option<Pos2>| Some(At::Print { at: at(sheet.middle)?, high: line_high(corners, view), tip });
        let (lines, arrows, at) = match arrows.as_slice() {
            [[tip, _]] if waits => (p.lines.iter().filter(|l| l.len() > 2).filter_map(points).collect(), Vec::new(), there(Some(*tip))?),
            _ if waits => (p.lines.iter().filter_map(points).collect(), arrows, there(None)?),
            [[tip, _]] => {
                let ring = p.seen.first().map(Vec::as_slice).unwrap_or_default();
                if let Some(around) = pointed.and_then(|n| ring_at(ring, n.at)?.into_iter().map(at).collect::<Option<Vec<Pos2>>>()) {
                    return Some(labels::Callout {
                        dim: i,
                        number: dim.key.1,
                        text: dim.words(),
                        at: At::Beside(around),
                        lines: Vec::new(),
                        arrows: Vec::new(),
                    });
                }
                let around = p.seen.first().and_then(points).unwrap_or_default();
                let rings = p.lines.iter().filter(|l| l.len() > 2).filter_map(points).collect();
                (rings, Vec::new(), At::Beside(std::iter::once(*tip).chain(around).collect()))
            }
            _ => (p.lines.iter().filter_map(points).collect(), arrows, At::Line(at(sheet.middle)?)),
        };
        Some(labels::Callout { dim: i, number: dim.key.1, text: dim.words(), at, lines, arrows })
    })
}

/// The points round one place of a callout, moved to another alike, at `to`. Only moved: they lie
/// the way the first place does also round one on another axis, which is near enough for a leader.
fn ring_at(ring: &[[f64; 3]], to: Vec3) -> Option<Vec<Vec3>> {
    let around: Vec<Vec3> = ring.iter().copied().map(Vec3::from).collect();
    let middle = around.iter().copied().reduce(|a, b| a + b)? * (1.0 / around.len() as f64);
    Some(around.into_iter().map(|p| p + (to - middle)).collect())
}

/// How high one line of a callout's words is in the box they have on the print, on the screen.
fn line_high([bl, br, _, tl]: [Pos2; 4], v: &OnView) -> f32 {
    (if v.upright { br - bl } else { tl - bl }).length() / v.lines.max(1.0)
}

/// A callout with no face of its own, or one that `waits` to be checked, where its view has it on
/// the part. None from behind.
fn on_print(app: &SolveApp, proj: &Proj, i: usize, dim: &Dim, v: &OnView, waits: bool, cuts: &[SectionPlane]) -> Option<labels::Callout> {
    #[cfg(not(target_arch = "wasm32"))]
    let by = crate::manufacture_print_on_part::slid_by(app, v.canvas);
    #[cfg(target_arch = "wasm32")]
    let by = Vec3::ZERO;
    let [a, b, c, d] = v.corners.map(|c| proj.to_screen(Vec3::from(c) + by));
    let q = [a?, b?, c?, d?];
    if v.cut_away(by, cuts) || !toward_us(&q) {
        return None;
    }
    let middle = q[0] + (q[2] - q[0]) * 0.5;
    let at = if waits { At::Print { at: middle, high: line_high(q, v), tip: None } } else { At::Here(middle) };
    Some(labels::Callout { dim: i, number: dim.key.1, text: dim.words(), at, lines: Vec::new(), arrows: Vec::new() })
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
            let faces_us = proj.to_screen(at).is_some_and(|q| callout_place::seen_from_front(way, proj.ray(q).1));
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
                let toward = p.sheet().toward();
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
            if before.and_then(|b| points.get(b)).is_some_and(seen) {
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
/// moved up past what is already there, a leader back to the point. Of several places alike the
/// point is the one pointed at; with none meant it is the note's own.
#[allow(clippy::too_many_arguments)]
fn beside_points(
    app: &SolveApp,
    painter: &egui::Painter,
    proj: &Proj,
    k: &Known,
    shown: &HashSet<Key>,
    meant: &Meant,
    ink: Color32,
    drawn: &mut Vec<(usize, [Pos2; 4])>,
) {
    let font = FontId::proportional(Tokens::get().font_small);
    let mut waiting: Vec<_> = k
        .dims
        .iter()
        .enumerate()
        .filter(|(_, d)| d.on_view.is_none() && shown.contains(&d.key))
        .filter_map(|(i, d)| {
            let note = app.session.doc.notes.iter().find(|n| Some(n.id) == d.note)?;
            if note.hidden || !crate::model_annotations::note_shown(app, note) {
                return None;
            }
            let point = proj.to_screen(meant.place(d).map_or(note.anchor, |n| n.at))?;
            Some((i, point, painter.layout(d.said(), font.clone(), ink, WRAP)))
        })
        .collect();
    waiting.sort_by(|a, b| b.1.y.total_cmp(&a.1.y));
    let mut taken: Vec<Rect> = drawn.iter().map(|(_, q)| Rect::from_points(q)).collect();
    for (i, point, galley) in waiting {
        // Room for its tag before the text.
        let radius = TAGS.radius as f32;
        let tag = (radius + TAGS.gap as f32 * 2.0) * 2.0;
        let mut rect = Rect::from_min_size(point + vec2(16.0, -16.0 - galley.size().y), galley.size());
        let whole = |r: Rect| Rect::from_min_max(r.min - vec2(tag, 0.0), r.max).expand(APART * 0.5);
        for _ in 0..=taken.len() {
            let Some(top) = taken.iter().filter(|t| t.intersects(whole(rect))).map(|t| t.top()).reduce(f32::min) else { break };
            rect = rect.translate(vec2(0.0, top - 0.5 - whole(rect).bottom()));
        }
        taken.push(whole(rect));
        let start = pos2(rect.left() - tag + radius, rect.center().y + radius);
        print_look::line(painter, vec![start, point], 1.0, ink, 1.0);
        painter.circle_filled(point, 2.5, ink);
        print_look::text(painter, &galley, rect.center(), vec2(1.0, 0.0), vec2(0.0, 1.0), ink, 1.0);
        drawn.push((i, square(rect)));
    }
}

/// Where each callout's tag goes, and its radius: before the callout, stepped up past another tag
/// already there.
fn tag_places(callouts: &[[Pos2; 4]]) -> Vec<(Pos2, f32)> {
    let callouts: Vec<_> = callouts.iter().map(plain).collect();
    flat_text::tags_before(&callouts, TAGS).into_iter().map(|(at, radius)| (seen(at), radius as f32)).collect()
}

/// A box on the screen as solidcore's plain numbers.
fn plain(q: &[Pos2; 4]) -> [Vec2; 4] {
    q.map(plain_point)
}

fn plain_point(p: Pos2) -> Vec2 {
    Vec2::new(f64::from(p.x), f64::from(p.y))
}

/// A place in plain numbers on the screen.
fn seen(p: Vec2) -> Pos2 {
    pos2(p.x as f32, p.y as f32)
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
/// callouts' words where there is room for it. Only of the callouts `shown` says. One with no room among the tags is left out: zoomed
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
    shown: &dyn Fn(Key) -> bool,
) -> Vec<SubTag<'a>> {
    // At a slant the words lean, so a tag keeps off their own box, not the upright one round it.
    let words: Vec<(Rect, Loop2)> = drawn.iter().map(|(_, q)| (Rect::from_points(q), outline(q))).collect();
    let on_words = |r: &Rect| {
        let tag = outline(&corners_of(*r));
        let mid = Vec2::new(f64::from(r.center().x), -f64::from(r.center().y));
        let mut near = words.iter().filter(|(round, _)| round.intersects(*r));
        near.any(|(_, w)| loop_holds(w, mid) != Some(false) || loop_distance(&tag, w, 0.5).is_none_or(|d| d <= 0.5))
    };
    let radius = TAGS.radius as f32;
    let mut taken: Vec<Rect> = tags.iter().map(|(at, r)| Rect::from_center_size(*at, vec2(*r, *r) * 2.0)).collect();
    let mut out: Vec<SubTag> = Vec::new();
    let (first, rest): (Vec<_>, Vec<_>) = k.dims.iter().enumerate().filter(|(_, d)| shown(d.key)).partition(|(_, d)| Some(d.key) == open);
    for (dim, d) in first.into_iter().chain(rest) {
        for n in &d.numbered {
            for (far, at, way) in [(false, Some(n.at), n.out), (true, n.far, -n.out)] {
                let Some(at) = at.filter(|_| axis.is_none_or(|a| callout_place::faces_along(way, a))) else { continue };
                let Some(point) = proj.to_screen(at) else { continue };
                let size = vec2(radius * 0.72 * n.label.chars().count() as f32 + 5.0, radius * 1.6);
                let off = vec2(PLACE_OFF + size.x * 0.5 - TAGS.gap as f32, PLACE_OFF);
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
    painter.text(s.rect.center(), egui::Align2::CENTER_CENTER, s.label, FontId::proportional(TAGS.radius as f32 * 1.15), colour);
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
