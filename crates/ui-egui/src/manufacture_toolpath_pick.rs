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
use solidcraft_engine::cmd::manufacture_toolpath::{ShownToolpath, shown_toolpaths};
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

/// The drawn move nearest `p` on screen within [`PICK_RADIUS`]: its operation, its move index and
/// the design point under the pointer.
pub(crate) fn hit(toolpaths: &[ShownToolpath], proj: &Proj, p: Pos2) -> Option<(String, usize, Vec3)> {
    let mut best: Option<(f32, String, usize, Vec3)> = None;
    for tp in toolpaths {
        for path in tp.paths.iter() {
            for j in 1..path.points.len().min(path.moves.len()) {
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

/// What a click at `p` picks for measuring (the Measure tool open): the end of a drawn move
/// within [`PICK_RADIUS`] of it, else the drawn move under the pointer, as a selection the
/// Measure tool takes. The geometry is the drawn toolpath's, in design coordinates.
pub(crate) fn measure_pick(toolpaths: &[ShownToolpath], proj: &Proj, p: Pos2) -> Option<solidcraft_engine::Sel> {
    use solidcraft_engine::Sel;
    // A move's end near the pointer wins over the line through it: the nearest one.
    let mut end: Option<(f32, Sel)> = None;
    for tp in toolpaths {
        for path in tp.paths.iter() {
            let n = path.points.len().min(path.moves.len());
            for i in 1..n {
                let last_of_move = i + 1 == n || path.moves[i + 1] != path.moves[i];
                let Some(at) = proj.to_screen(path.points[i]).filter(|_| last_of_move) else { continue };
                let d = (at - p).length();
                if d <= PICK_RADIUS && end.as_ref().is_none_or(|x| d < x.0) {
                    end = Some((d, Sel::ToolpathPoint { operation: tp.operation.clone(), index: path.moves[i], point: path.points[i] }));
                }
            }
        }
    }
    if let Some((_, sel)) = end {
        return Some(sel);
    }
    let (operation, index, _) = hit(toolpaths, proj, p)?;
    let points = toolpaths.iter().filter(|t| t.operation == operation).flat_map(|t| t.paths.iter()).find_map(|path| move_points(path, index))?;
    Some(Sel::ToolpathMove { operation, index, points })
}

/// The drawn points of move `index` in `path`, from where it starts: none when the path doesn't
/// draw it.
fn move_points(path: &solidcraft_engine::cmd::manufacture_toolpath::DisplayPath, index: usize) -> Option<Vec<Vec3>> {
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
    let (operation, index) = match sel {
        Sel::ToolpathPoint { operation, index, .. } | Sel::ToolpathMove { operation, index, .. } => (operation, *index),
        _ => return true,
    };
    toolpaths.iter().filter(|t| &t.operation == operation).flat_map(|t| t.paths.iter()).filter_map(|path| move_points(path, index)).any(|drawn| {
        match sel {
            Sel::ToolpathPoint { point, .. } => drawn.last() == Some(point),
            Sel::ToolpathMove { points, .. } => drawn == *points,
            _ => true,
        }
    })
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
/// click anywhere else drops the pick and goes on as usual.
pub(crate) fn take_click(app: &mut SolveApp, proj: &Proj, p: Pos2, mut resp: egui::Response) -> egui::Response {
    let primary = resp.clicked_by(egui::PointerButton::Primary);
    let secondary = resp.clicked_by(egui::PointerButton::Secondary);
    // With the Measure tool open, a click on a toolpath picks its point or move to measure.
    if primary
        && app.tool.is_none()
        && app.dialog.as_ref().is_some_and(|d| matches!(d.kind, crate::dialogs::Kind::Measure { .. }))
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
/// deletes its operation. A link between passes is not removed (say so in the note).
pub(crate) fn delete(app: &mut SolveApp, ctx: &egui::Context) -> bool {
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
        let params = json!({"operation": p.operation});
        let result = app.run(crate::manufacture_toolpath_view::GENERATE_COMMAND, params.clone());
        crate::manufacture_toolpath_view::note_generate(ctx, &params, &result);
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
