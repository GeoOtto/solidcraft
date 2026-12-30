//! Picking drawn toolpaths in the view, the way a CAM programmer reads them: one click on a
//! toolpath line picks the whole pass it belongs to (the cutting between two retracts), a double
//! click picks the operation's whole toolpath, and Delete removes what is picked (George,
//! 2026-12-06). A picked move is described in a note beside it, in the design's units: the
//! operation and tool, the feed, the height, and the tool's clearance from the part along the
//! move (or how far it goes in), measured by the engine with the tool's own shape on the part's
//! exact faces (`cam.toolpath.inspect`), never on what is drawn. That measure can take a while on
//! a big part, so it runs beside the window: the pick shows at once and the note says
//! "Measuring" until the answer comes.
//!
//! Deleting a pass adds a hand edit (`cam.toolpath.edit.add`, `delete_passes`) and generates the
//! toolpath again, so the edit is kept, undone and checked like any other; deleting the whole
//! toolpath deletes the operation (`cam.operation.delete`), as the tree's Delete does.
//!
//! Hit testing is on screen, against the drawn pieces ([`Proj::to_screen`], as they are painted);
//! the drawn point's move index (`DisplayPath::moves`) names the move.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use egui::{Color32, Pos2, Stroke};
use serde_json::{Value, json};

use crate::SolveApp;
use crate::viewport::Proj;
use solidcraft_engine::cmd::manufacture_toolpath::{DisplayPath, ShownToolpath, design_to_operation_setup, shown_toolpaths};
use solidcraft_kernel::api::Vec3;
use solidcraft_theme::Tokens;

/// How near the pointer a drawn piece must pass to be picked, points.
const PICK_RADIUS: f32 = 6.0;

/// What is picked: moves of one operation's toolpath, and what the engine said of the clicked
/// move.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Picked {
    pub operation: String,
    pub moves: Range<usize>,
    /// The whole toolpath (a double click).
    pub whole: bool,
    /// The pass number `cam.toolpath.passes` lists it at, when one pass is picked.
    pub pass: Option<usize>,
    /// `cam.toolpath.inspect`'s answer for the clicked move.
    pub info: Value,
    /// Where it was clicked, for the note.
    pub at: Vec3,
    /// The design's units and length decimals when it was picked, for the note.
    pub units: String,
    pub decimals: u8,
    /// The tool's clearance from the part along the clicked move, once measured (`Null`: nothing
    /// to measure from).
    pub part: PartSlot,
}

/// Where the measure beside the window leaves its answer, and its stop: set once the pick is
/// replaced or cleared, so a measure nobody waits for ends.
#[derive(Clone, Debug, Default)]
pub(crate) struct PartSlot(pub Arc<OnceLock<Value>>, pub Arc<AtomicBool>);

impl PartialEq for PartSlot {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

fn picked_id() -> egui::Id {
    egui::Id::unique("manufacture_toolpath_pick.picked")
}

pub(crate) fn picked(ctx: &egui::Context) -> Option<Picked> {
    ctx.data(|d| d.get_temp::<Picked>(picked_id()))
}

pub(crate) fn clear(ctx: &egui::Context) {
    stop(ctx);
    ctx.data_mut(|d| d.remove::<Picked>(picked_id()));
}

fn set(ctx: &egui::Context, p: Picked) {
    stop(ctx);
    ctx.data_mut(|d| {
        d.insert_temp(picked_id(), p);
    });
}

/// Stops the measure of what is picked now, if it still runs.
fn stop(ctx: &egui::Context) {
    if let Some(old) = picked(ctx) {
        old.part.1.store(true, Ordering::Relaxed);
    }
}

/// Points in one stretch of a drawn path that is passed over or searched whole.
const STRETCH: usize = 128;

/// A stretch of one drawn path, and the box its points are in.
struct Stretch {
    path: usize,
    points: Range<usize>,
    low: Vec3,
    high: Vec3,
}

impl Stretch {
    /// Whether anything drawn of it can be within `radius` of `p` on screen: what a box holds is
    /// drawn within its corners. A box reaching behind the eye may be anywhere.
    fn may_be_near(&self, proj: &Proj, p: Pos2, radius: f32) -> bool {
        let mut on_screen = egui::Rect::NOTHING;
        for x in [self.low.x, self.high.x] {
            for y in [self.low.y, self.high.y] {
                for z in [self.low.z, self.high.z] {
                    match proj.to_screen(Vec3::new(x, y, z)) {
                        Some(at) => on_screen.extend_with(at),
                        None => return true,
                    }
                }
            }
        }
        on_screen.expand(radius).contains(p)
    }
}

/// The stretches of `paths`, each starting on the point the one before it ends on, so every
/// drawn piece is in one.
fn stretches_of(paths: &[DisplayPath]) -> Vec<Stretch> {
    let mut out = Vec::new();
    for (k, path) in paths.iter().enumerate() {
        let n = path.points.len().min(path.moves.len());
        let mut from = 0;
        while from + 1 < n {
            let to = (from + STRETCH).min(n - 1);
            let (mut low, mut high) = (path.points[from], path.points[from]);
            for q in &path.points[from..=to] {
                low = Vec3::new(low.x.min(q.x), low.y.min(q.y), low.z.min(q.z));
                high = Vec3::new(high.x.max(q.x), high.y.max(q.y), high.z.max(q.z));
            }
            out.push(Stretch { path: k, points: from..to + 1, low, high });
            from = to;
        }
    }
    out
}

/// One drawn toolpath's paths and their stretches, while the toolpath is kept.
type KeptStretches = (std::sync::Weak<Vec<DisplayPath>>, std::rc::Rc<Vec<Stretch>>);

/// What the pointer was over, and the drawn toolpaths, view and pointer it was found with.
struct LastHover {
    toolpaths: Vec<(String, std::sync::Weak<Vec<DisplayPath>>)>,
    view: (solidcraft_viewport::Mat4, egui::Rect, Pos2),
    over: Option<solidcraft_engine::Sel>,
}

thread_local! {
    /// The window thread's stretches, so a pointer moving over a 3D toolpath of a million points
    /// searches only the few near it on each frame.
    static STRETCHES: std::cell::RefCell<Vec<KeptStretches>> = const { std::cell::RefCell::new(Vec::new()) };
    /// The last hover, so a frame drawn with the pointer and the view still searches nothing.
    static LAST_HOVER: std::cell::RefCell<Option<LastHover>> = const { std::cell::RefCell::new(None) };
}

/// The stretches of `paths`, worked out once for as long as the toolpath is kept.
fn stretches(paths: &Arc<Vec<DisplayPath>>) -> std::rc::Rc<Vec<Stretch>> {
    STRETCHES.with_borrow_mut(|kept| {
        kept.retain(|(of, _)| of.strong_count() > 0);
        if let Some((_, s)) = kept.iter().find(|(of, _)| std::ptr::eq(of.as_ptr(), Arc::as_ptr(paths))) {
            return s.clone();
        }
        let made = std::rc::Rc::new(stretches_of(paths));
        kept.push((Arc::downgrade(paths), made.clone()));
        made
    })
}

/// The drawn move nearest `p` on screen within [`PICK_RADIUS`]: its operation, its move index and
/// the design point under the pointer.
pub(crate) fn hit(toolpaths: &[ShownToolpath], proj: &Proj, p: Pos2) -> Option<(String, usize, Vec3)> {
    let mut best: Option<(f32, String, usize, Vec3)> = None;
    for tp in toolpaths {
        for stretch in stretches(&tp.paths).iter().filter(|s| s.may_be_near(proj, p, PICK_RADIUS)) {
            let path = &tp.paths[stretch.path];
            for j in stretch.points.clone().skip(1) {
                let (a3, b3) = (path.points[j - 1], path.points[j]);
                let (Some(a), Some(b)) = (proj.to_screen(a3), proj.to_screen(b3)) else { continue };
                let (d, t) = segment_distance(p, a, b);
                if d <= PICK_RADIUS && best.as_ref().is_none_or(|x| d < x.0) {
                    let at = a3 + (b3 - a3) * f64::from(t);
                    best = Some((d, tp.operation.clone(), path.moves[j], at));
                }
            }
        }
    }
    best.map(|(_, op, m, at)| (op, m, at))
}

/// How near the pointer a move's end must be to be picked for measuring, points: more than a
/// line's [`PICK_RADIUS`], since a point is the smaller target and the usual pick.
const POINT_RADIUS: f32 = 9.0;

/// Two points this near each other on screen are one over the other: the one nearer the eye wins
/// (looking straight down, each level of a contour lies over the one below).
const SAME_SPOT: f32 = 0.5;

/// The move that ends at point `i` of a drawn path, if one does: where the path starts, the move
/// before it; after that, the last point of each move.
fn move_ending_at(path: &DisplayPath, i: usize) -> Option<usize> {
    let n = path.points.len().min(path.moves.len());
    match i {
        0 => (n > 1).then(|| path.moves[0].saturating_sub(1)),
        _ if i >= n => None,
        _ => (i + 1 == n || path.moves[i + 1] != path.moves[i]).then(|| path.moves[i]),
    }
}

/// What a click at `p` picks for measuring (the Measure tool open): the end of a drawn move
/// within [`POINT_RADIUS`] of it, else the drawn move under the pointer, as a selection the
/// Measure tool takes. The geometry is the drawn toolpath's, in design coordinates.
pub(crate) fn measure_pick(toolpaths: &[ShownToolpath], proj: &Proj, p: Pos2) -> Option<solidcraft_engine::Sel> {
    use solidcraft_engine::Sel;
    // The view's own depth: 0 near, 1 far.
    let depth = |at: Vec3| {
        let c = proj.vp.apply(at);
        c[2] / c[3]
    };
    // Every move's end near the pointer: these win over the line through them.
    let mut ends: Vec<(Pos2, &ShownToolpath, usize, Vec3)> = Vec::new();
    for tp in toolpaths {
        for stretch in stretches(&tp.paths).iter().filter(|s| s.may_be_near(proj, p, POINT_RADIUS)) {
            let path = &tp.paths[stretch.path];
            for i in stretch.points.clone() {
                let Some(index) = move_ending_at(path, i) else { continue };
                let point = path.points[i];
                let Some(at) = proj.to_screen(point) else { continue };
                if (at - p).length() <= POINT_RADIUS {
                    ends.push((at, tp, index, point));
                }
            }
        }
    }
    // The nearest to the pointer; of those drawn on the same spot as it, the one nearest the eye.
    if let Some(&(spot, ..)) = ends.iter().min_by(|a, b| (a.0 - p).length_sq().total_cmp(&(b.0 - p).length_sq())) {
        let on_spot = ends.iter().filter(|e| (e.0 - spot).length() <= SAME_SPOT);
        if let Some(&(_, tp, index, point)) = on_spot.min_by(|a, b| depth(a.3).total_cmp(&depth(b.3))) {
            return Some(Sel::ToolpathPoint { operation: tp.operation.clone(), index, point });
        }
    }
    let (operation, index, _) = hit(toolpaths, proj, p)?;
    let points = toolpaths.iter().filter(|t| t.operation == operation).flat_map(|t| t.paths.iter()).find_map(|path| move_points(path, index))?;
    Some(Sel::ToolpathMove { operation, index, points })
}

/// [`measure_pick`], kept while the pointer, the view and the drawn toolpaths stay the same.
fn hover_pick(toolpaths: &[ShownToolpath], proj: &Proj, p: Pos2) -> Option<solidcraft_engine::Sel> {
    let view = (proj.vp, proj.rect, p);
    let same = |last: &LastHover| {
        last.view == view
            && last.toolpaths.len() == toolpaths.len()
            && last.toolpaths.iter().zip(toolpaths).all(|((op, of), t)| *op == t.operation && std::ptr::eq(of.as_ptr(), Arc::as_ptr(&t.paths)))
    };
    LAST_HOVER.with_borrow_mut(|last| {
        if let Some(l) = last.as_ref().filter(|l| same(l)) {
            return l.over.clone();
        }
        let over = measure_pick(toolpaths, proj, p);
        let toolpaths = toolpaths.iter().map(|t| (t.operation.clone(), Arc::downgrade(&t.paths))).collect();
        *last = Some(LastHover { toolpaths, view, over: over.clone() });
        over
    })
}

/// Whether the Measure tool is open, with no sketch tool taking the clicks.
fn measuring(app: &SolveApp) -> bool {
    app.tool.is_none() && app.dialog.as_ref().is_some_and(|d| matches!(d.kind, crate::dialogs::Kind::Measure { .. }))
}

/// Whether the design has a toolpath made, so Measure says that it takes them.
pub(crate) fn any_made(app: &SolveApp) -> bool {
    !shown_toolpaths(&app.session).is_empty()
}

fn measure_hover_id() -> egui::Id {
    egui::Id::unique("manufacture_toolpath_pick.measure_hover")
}

/// With the Measure tool open, what a click at `p` (`None`: the pointer is elsewhere) would pick
/// on the drawn toolpaths, kept for [`paint_measure`] to show. True when it would pick something,
/// so nothing under the toolpath lights up as if it were the pick.
pub(crate) fn measure_hover(app: &SolveApp, ctx: &egui::Context, proj: &Proj, p: Option<Pos2>) -> bool {
    let over = p.filter(|_| measuring(app)).and_then(|p| hover_pick(&pickable(app, ctx), proj, p));
    let any = over.is_some();
    ctx.data_mut(|d| match over {
        Some(sel) => {
            d.insert_temp(measure_hover_id(), sel);
        }
        None => d.remove::<solidcraft_engine::Sel>(measure_hover_id()),
    });
    any
}

/// Marks on the view, with the Measure tool open: the toolpath points and moves picked, and the
/// one under the pointer with where it is from its setup's zero.
pub(crate) fn paint_measure(app: &SolveApp, painter: &egui::Painter, proj: &Proj) {
    use solidcraft_engine::Sel;
    if !measuring(app) {
        return;
    }
    let t = Tokens::get();
    let mark = |sel: &Sel, colour: Color32| match sel {
        Sel::ToolpathPoint { point, .. } => {
            if let Some(at) = proj.to_screen(*point) {
                // On the panel colour, so the mark reads on a line of any colour.
                painter.circle(at, 5.5, t.panel, Stroke::new(2.5, colour));
                painter.circle_filled(at, 2.0, colour);
            }
        }
        Sel::ToolpathMove { points, .. } => {
            let mut run: Vec<Pos2> = Vec::with_capacity(points.len());
            for p in points {
                match proj.to_screen(*p) {
                    Some(at) => run.push(at),
                    None => flush(painter, &mut run, Stroke::new(3.5, colour)),
                }
            }
            flush(painter, &mut run, Stroke::new(3.5, colour));
        }
        _ => {}
    };
    for sel in app.dialog.iter().flat_map(|d| &d.inputs).flat_map(|i| &i.items) {
        mark(sel, t.sel_edge);
    }
    let Some(over) = painter.ctx().data(|d| d.get_temp::<Sel>(measure_hover_id())) else { return };
    // The text colour stands out from every toolpath colour, in the dark and light themes.
    mark(&over, t.text);
    if let Sel::ToolpathPoint { operation, point, .. } = &over
        && let Some(at) = proj.to_screen(*point)
        && let Some((setup, zero)) = design_to_operation_setup(&app.session, operation, *point)
    {
        let [x, y, z] = zero.map(|v| crate::prefs::show_mm(app, v, 1));
        let mut lines = vec![item_label(&app.session, &over)];
        // The panel may read in another pick's setup, so with several this says whose zero it is.
        if app.session.doc.manufacture.setups.len() > 1 {
            lines.push(tr!("ui.cam.pick.from_setup_zero", setup = &setup).to_string());
        }
        lines.push(format!("X {x}   Y {y}   Z {z}"));
        note(painter, at, &lines, &t);
    }
}

/// The drawn points of move `index` in `path`, from where it starts: none when the path doesn't
/// draw it.
fn move_points(path: &DisplayPath, index: usize) -> Option<Vec<Vec3>> {
    let n = path.points.len().min(path.moves.len());
    let first = (0..n).find(|&i| path.moves[i] == index)?;
    let last = (first..n).take_while(|&i| path.moves[i] == index).last()?;
    // A point carries the move drawing the piece that ends there, so the move starts at the point
    // before its first (the path's first point starts the first piece itself).
    Some(path.points[first.saturating_sub(1)..=last].to_vec())
}

/// Takes out of the Measure tool the toolpath points and moves no longer drawn as picked: the
/// toolpath was made again (or its operation deleted), so the pick names a move that moved.
pub(crate) fn drop_remade_picks(s: &solidcraft_engine::Session, d: &mut crate::dialogs::Dialog) {
    use solidcraft_engine::Sel;
    let toolpath = |x: &Sel| matches!(x, Sel::ToolpathPoint { .. } | Sel::ToolpathMove { .. });
    if !d.inputs.iter().any(|i| i.items.iter().any(toolpath)) {
        return;
    }
    let toolpaths = shown_toolpaths(s);
    for input in &mut d.inputs {
        input.items.retain(|x| !toolpath(x) || still_drawn(&toolpaths, x));
    }
}

/// Whether a toolpath pick is still drawn as it was picked.
fn still_drawn(toolpaths: &[ShownToolpath], sel: &solidcraft_engine::Sel) -> bool {
    use solidcraft_engine::Sel;
    let mut paths = toolpaths.iter().flat_map(|t| t.paths.iter().map(move |path| (&t.operation, path)));
    match sel {
        Sel::ToolpathPoint { operation, index, point } => paths
            .any(|(op, path)| op == operation && (0..path.points.len()).any(|i| path.points[i] == *point && move_ending_at(path, i) == Some(*index))),
        Sel::ToolpathMove { operation, index, points } => {
            paths.any(|(op, path)| op == operation && move_points(path, *index).is_some_and(|drawn| drawn == *points))
        }
        _ => true,
    }
}

/// How a toolpath point or move reads in the Measure tool's list: the operation's name and the
/// move's number.
pub(crate) fn item_label(s: &solidcraft_engine::Session, sel: &solidcraft_engine::Sel) -> String {
    use solidcraft_engine::Sel;
    let name = |id: &str| {
        let m = &s.doc.manufacture;
        m.find_operation(id).and_then(|(si, oi)| m.setups.get(si)?.operations.get(oi)).map_or_else(|| id.to_string(), |o| o.name.clone())
    };
    match sel {
        Sel::ToolpathPoint { operation, index, .. } => {
            tr!("ui.cam.pick.measure_point", operation = &name(operation), number = &(index + 1).to_string()).to_string()
        }
        Sel::ToolpathMove { operation, index, .. } => {
            tr!("ui.cam.pick.measure_move", operation = &name(operation), number = &(index + 1).to_string()).to_string()
        }
        _ => String::new(),
    }
}

/// Distance from `p` to the segment `a`-`b` on screen, and where along it (0 at `a`, 1 at `b`).
fn segment_distance(p: Pos2, a: Pos2, b: Pos2) -> (f32, f32) {
    let ab = b - a;
    let l2 = ab.length_sq();
    let t = if l2 > 0.0 { ((p - a).dot(ab) / l2).clamp(0.0, 1.0) } else { 0.0 };
    ((a + ab * t - p).length(), t)
}

/// What a click at `index` of `operation` picks, from the engine's answer for it: the whole
/// toolpath on a double click, else its pass (a link between passes alone).
pub(crate) fn picked_moves(info: &Value, index: usize, double: bool) -> (Range<usize>, Option<usize>) {
    let n = info["moves"].as_u64().map_or(index + 1, |n| n as usize);
    if double {
        return (0..n, None);
    }
    let pass = info["pass"].as_u64().map(|p| p as usize);
    match (info["pass_moves"][0].as_u64(), info["pass_moves"][1].as_u64()) {
        (Some(a), Some(b)) => (a as usize..b as usize, pass),
        _ => (index..index + 1, None),
    }
}

/// The viewport's click, taken when it lands on a drawn toolpath (with no tool or dialog
/// running): the pick is made and the click is cleared from `resp`, so nothing under the line is
/// picked too. A right-click picks the same way and leaves the click for the view's menu. A
/// click anywhere else drops the pick and goes on as usual, and so does any click while a setup or
/// toolpath form is open: it is meant for the part, and a line drawn in front of it took the
/// setup's zero or the hole being picked without a word. A click on a warning's mark opens the
/// warnings at its line, whatever form is open.
pub(crate) fn take_click(app: &mut SolveApp, proj: &Proj, p: Pos2, mut resp: egui::Response) -> egui::Response {
    let primary = resp.clicked_by(egui::PointerButton::Primary);
    let secondary = resp.clicked_by(egui::PointerButton::Secondary);
    // With the Measure tool open, a click on a toolpath picks its point or move to measure.
    if primary
        && measuring(app)
        && let Some(sel) = measure_pick(&pickable(app, &resp.ctx), proj, p)
    {
        if let Some(d) = app.dialog.as_mut() {
            d.pick(&app.session, sel);
        }
        resp.flags.remove(egui::response::Flags::CLICKED);
        return resp;
    }
    if !(primary || secondary) || app.tool.is_some() || app.dialog.is_some() {
        return resp;
    }
    let ctx = resp.ctx.clone();
    // A warning's mark is drawn over everything, so a click on it is meant for it, a form open or not.
    if primary && crate::manufacture_toolpath_view::open_mark_at(app, &ctx, proj, p) {
        resp.flags.remove(egui::response::Flags::CLICKED);
        return resp;
    }
    if crate::manufacture_window::form_open(app) {
        if primary {
            clear(&ctx);
        }
        return resp;
    }
    if !pick_at(app, &ctx, proj, p, primary && resp.double_clicked()) {
        if primary {
            clear(&ctx);
        }
        return resp;
    }
    if primary {
        resp.flags.remove(egui::response::Flags::CLICKED);
    }
    resp
}

/// The toolpaths drawn in the view that can be picked: hidden ones can't be clicked, nor an open
/// form's draft (its operation isn't saved, so there is nothing to inspect yet).
fn pickable(app: &SolveApp, ctx: &egui::Context) -> Vec<ShownToolpath> {
    crate::manufacture_toolpath_view::drawn_toolpaths(app, ctx)
        .into_iter()
        .filter(|t| app.session.doc.manufacture.find_operation(&t.operation).is_some())
        .collect()
}

/// Picks the drawn toolpath at `p`, its pass or (`double`) all of it: false when no toolpath is
/// drawn there.
pub(crate) fn pick_at(app: &mut SolveApp, ctx: &egui::Context, proj: &Proj, p: Pos2, double: bool) -> bool {
    let toolpaths = pickable(app, ctx);
    let Some((operation, index, at)) = hit(&toolpaths, proj, p) else { return false };
    let info = app.session.execute("cam.toolpath.inspect", &json!({"operation": operation, "move": index, "part": false})).unwrap_or(Value::Null);
    let (moves, pass) = picked_moves(&info, index, double);
    crate::manufacture_toolpath_view::set_picked(ctx, Some(operation.clone()));
    let part = PartSlot::default();
    measure(ctx, &part, solidcraft_engine::cmd::manufacture_toolpath_inspect::clearance_job(&app.session, &operation, index, part.1.clone()));
    let p = Picked {
        operation,
        moves,
        whole: double,
        pass,
        info,
        at,
        units: app.session.doc.units.clone(),
        decimals: app.preferences.length_decimals,
        part,
    };
    set(ctx, p);
    true
}

/// Runs the clearance measure beside the window (in the page itself where there are no threads),
/// leaving its answer in `slot` and asking for a repaint.
fn measure<F>(ctx: &egui::Context, slot: &PartSlot, job: Option<F>)
where
    F: FnOnce() -> solidcraft_engine::cmd::manufacture_toolpath_inspect::Clearance + Send + 'static,
{
    let Some(job) = job else {
        let _ = slot.0.set(Value::Null);
        return;
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let (beside, ctx) = (slot.0.clone(), ctx.clone());
        let spawned = std::thread::Builder::new().name("toolpath-clearance".into()).spawn(move || {
            let _ = beside.set(slot_value(job()));
            ctx.request_repaint();
        });
        if let Err(e) = spawned {
            let _ = slot.0.set(json!({"error": e.to_string()}));
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = ctx;
        let _ = slot.0.set(slot_value(job()));
    }
}

/// What the slot holds for a measure's answer: the distance, `Null` for no part body, or
/// `{"error": why}`.
pub(crate) fn slot_value(c: solidcraft_engine::cmd::manufacture_toolpath_inspect::Clearance) -> Value {
    match c {
        Ok(Some(d)) => serde_json::to_value(d).unwrap_or(Value::Null),
        Ok(None) => Value::Null,
        Err(why) => json!({"error": why}),
    }
}

/// Delete pressed: removes what is picked (true), or leaves the key to the design (false). A
/// pass becomes a `delete_passes` edit and the toolpath is made again; the whole toolpath
/// deletes its operation. A link between passes is not removed (say so in the note). With a setup
/// or toolpath form open nothing is: a pick made before it opened is not what Delete means there.
pub(crate) fn delete(app: &mut SolveApp, ctx: &egui::Context) -> bool {
    if crate::manufacture_window::form_open(app) {
        return false;
    }
    let Some(p) = picked(ctx) else { return false };
    if p.whole {
        let result = app.run("cam.operation.delete", json!({"operation": p.operation}));
        clear(ctx);
        crate::manufacture_toolpath_view::set_picked(ctx, None);
        return result.is_ok();
    }
    let Some(pass) = p.pass else { return true };
    let refs = app.session.execute("cam.toolpath.passes", &json!({"operation": p.operation})).ok();
    let Some(r) = refs.as_ref().and_then(|v| v["passes"].get(pass)).cloned() else {
        clear(ctx);
        return true;
    };
    let added = app.run("cam.toolpath.edit.add", json!({"operation": p.operation, "edit": {"edit": "delete_passes", "passes": [r]}}));
    clear(ctx);
    if added.is_ok() {
        // One the program lacks by now is all it can be refused for: there is nothing to make.
        let _ = crate::manufacture_making::ask(app, ctx, &json!({"operation": p.operation}), None);
    }
    true
}

/// A length in the units the design had when it was picked, as `prefs::show_mm` gives it.
fn length(p: &Picked, mm: f64) -> String {
    let (k, unit) = crate::prefs::unit_scale(&p.units);
    let value = mm * k;
    format!("{:.*} {unit}", crate::prefs::length_precision(value, &p.units, p.decimals), value)
}

/// A feed (mm/min) in the design's length unit per minute, to the tenth as a feed is set (a
/// length's decimals are far finer than a feed is ever given).
fn feed(p: &Picked, mm_per_min: f64) -> String {
    let (k, unit) = crate::prefs::unit_scale(&p.units);
    format!("{:.1} {unit}", mm_per_min * k)
}

/// The note beside a picked move, one line per fact, lengths and feeds in the design's units.
pub(crate) fn note_lines(p: &Picked) -> Vec<String> {
    let i = &p.info;
    let len = |mm: f64| length(p, mm);
    let mut out = Vec::new();
    let what = if p.whole {
        tr!("ui.cam.pick.whole", count = &(p.moves.end - p.moves.start).to_string()).to_string()
    } else if let Some(pass) = p.pass {
        tr!("ui.cam.pick.pass", pass = &(pass + 1).to_string()).to_string()
    } else {
        tr!("ui.cam.pick.link").to_string()
    };
    out.push(format!("{} · {}", i["name"].as_str().unwrap_or(&p.operation), what));
    if let Some(d) = i["tool_diameter"].as_f64() {
        out.push(tr!("ui.cam.pick.tool", number = &i["tool_number"].to_string(), diameter = &len(d)).to_string());
    }
    match i["kind"].as_str() {
        Some("rapid") => out.push(tr!("ui.cam.pick.rapid").to_string()),
        Some(_) => out.push(tr!("ui.cam.pick.feed", feed = &feed(p, i["feed"].as_f64().unwrap_or(0.0))).to_string()),
        None => {}
    }
    if let (Some(a), Some(b)) = (i["start"][2].as_f64(), i["end"][2].as_f64()) {
        let z = if (a - b).abs() < 1e-9 { len(b) } else { format!("{} → {}", len(a), len(b)) };
        out.push(tr!("ui.cam.pick.z", z = &z).to_string());
    }
    let part = p.part.0.get();
    match part.map(|part| (part, part["clearance"].as_f64())) {
        None => out.push(tr!("ui.cam.pick.measuring").to_string()),
        Some((part, _)) if part["error"].is_string() => {
            out.push(tr!("ui.cam.pick.part_failed", why = part["error"].as_str().unwrap_or_default()).to_string());
        }
        Some((part, Some(c))) if part["at_least"] == true => out.push(tr!("ui.cam.pick.part_far", distance = &len(c)).to_string()),
        Some((part, Some(c))) if c < -part["resolution"].as_f64().unwrap_or(0.0) => {
            out.push(tr!("ui.cam.pick.part_inside", distance = &len(-c)).to_string())
        }
        Some((_, Some(c))) => out.push(tr!("ui.cam.pick.part", distance = &len(c.max(0.0))).to_string()),
        Some((_, None)) => out.push(tr!("ui.cam.pick.no_part").to_string()),
    }
    // Measured from the part plus the stock the operation leaves: say how much.
    if let Some(part) = part {
        let (r, a) = (part["radial_stock"].as_f64().unwrap_or(0.0), part["axial_stock"].as_f64().unwrap_or(0.0));
        if r != 0.0 || a != 0.0 {
            let stock = if r == a { len(r) } else { tr!("ui.cam.pick.stock_both", radial = &len(r), axial = &len(a)).to_string() };
            out.push(tr!("ui.cam.pick.with_stock", stock = &stock).to_string());
        }
    }
    out.push(if p.whole || p.pass.is_some() { tr!("ui.cam.pick.delete_hint") } else { tr!("ui.cam.pick.link_hint") }.to_string());
    out
}

/// Draws what is picked over the toolpaths (thicker, in the selection colour) and the note.
pub(crate) fn paint(painter: &egui::Painter, proj: &Proj, toolpaths: &[ShownToolpath]) {
    let Some(p) = picked(painter.ctx()) else { return };
    let Some(tp) = toolpaths.iter().find(|t| t.operation == p.operation) else { return };
    let t = Tokens::get();
    let stroke = Stroke::new(3.5, t.sel_edge);
    for path in tp.paths.iter() {
        let mut run: Vec<Pos2> = Vec::new();
        for j in 1..path.points.len().min(path.moves.len()) {
            let inside = p.moves.contains(&path.moves[j]);
            match (inside, proj.to_screen(path.points[j - 1]), proj.to_screen(path.points[j])) {
                (true, Some(a), Some(b)) => {
                    if run.last() != Some(&a) {
                        flush(painter, &mut run, stroke);
                        run.push(a);
                    }
                    run.push(b);
                }
                _ => flush(painter, &mut run, stroke),
            }
        }
        flush(painter, &mut run, stroke);
    }
    if let Some(at) = proj.to_screen(p.at) {
        note(painter, at, &note_lines(&p), &t);
    }
}

fn flush(painter: &egui::Painter, run: &mut Vec<Pos2>, stroke: Stroke) {
    if run.len() >= 2 {
        painter.add(egui::Shape::line(std::mem::take(run), stroke));
    }
    run.clear();
}

/// The note: lines of text on the panel colour, just below and right of the click.
fn note(painter: &egui::Painter, at: Pos2, lines: &[String], t: &Tokens) {
    let font = egui::FontId::proportional(t.font_body);
    let galleys: Vec<_> = lines.iter().map(|l| painter.layout_no_wrap(l.clone(), font.clone(), t.text)).collect();
    let w = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max);
    let h: f32 = galleys.iter().map(|g| g.size().y).sum();
    let pad = 6.0;
    let mut pos = at + egui::vec2(14.0, 14.0);
    let clip = painter.clip_rect();
    pos.x = pos.x.min(clip.right() - w - 2.0 * pad);
    pos.y = pos.y.min(clip.bottom() - h - 2.0 * pad);
    let rect = egui::Rect::from_min_size(pos, egui::vec2(w + 2.0 * pad, h + 2.0 * pad));
    painter.rect(rect, 4.0, t.panel, Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
    let mut y = rect.top() + pad;
    for g in galleys {
        let hy = g.size().y;
        painter.galley(egui::pos2(rect.left() + pad, y), g, Color32::PLACEHOLDER);
        y += hy;
    }
}

#[cfg(test)]
#[path = "manufacture_toolpath_pick_tests.rs"]
mod tests;
