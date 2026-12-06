//! Picking drawn toolpaths in the view, the way a CAM programmer reads them: one click on a
//! toolpath line picks the whole pass it belongs to (the cutting between two retracts), a double
//! click picks the operation's whole toolpath, and Delete removes what is picked (George,
//! 2026-12-06). A picked move is described in a note beside it: the operation and tool, the feed,
//! the height, and how far it runs from the part, measured by the engine on the part's exact
//! faces (`cam.toolpath.inspect`), never on what is drawn.
//!
//! Deleting a pass adds a hand edit (`cam.toolpath.edit.add`, `delete_passes`) and generates the
//! toolpath again, so the edit is kept, undone and checked like any other; deleting the whole
//! toolpath deletes the operation (`cam.operation.delete`), as the tree's Delete does.
//!
//! Hit testing is on screen, against the drawn pieces ([`Proj::to_screen`], as they are painted);
//! the drawn point's move index (`DisplayPath::moves`) names the move.

use std::ops::Range;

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
}

fn picked_id() -> egui::Id {
    egui::Id::unique("manufacture_toolpath_pick.picked")
}

pub(crate) fn picked(ctx: &egui::Context) -> Option<Picked> {
    ctx.data(|d| d.get_temp::<Picked>(picked_id()))
}

pub(crate) fn clear(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<Picked>(picked_id()));
}

fn set(ctx: &egui::Context, p: Picked) {
    ctx.data_mut(|d| {
        d.insert_temp(picked_id(), p);
    });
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
    if !(primary || secondary) || app.tool.is_some() || app.dialog.is_some() || !crate::manufacture_toolpath_view::shown(&resp.ctx) {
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

/// Picks the drawn toolpath at `p`, its pass or (`double`) all of it: false when no toolpath is
/// drawn there.
pub(crate) fn pick_at(app: &mut SolveApp, ctx: &egui::Context, proj: &Proj, p: Pos2, double: bool) -> bool {
    let toolpaths = shown_toolpaths(&app.session);
    let Some((operation, index, at)) = hit(&toolpaths, proj, p) else { return false };
    let info =
        app.session.execute("cam.toolpath.inspect", &json!({"operation": operation, "move": index, "at": [at.x, at.y, at.z]})).unwrap_or(Value::Null);
    let (moves, pass) = picked_moves(&info, index, double);
    crate::manufacture_toolpath_view::set_picked(ctx, Some(operation.clone()));
    set(ctx, Picked { operation, moves, whole: double, pass, info, at });
    true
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

/// The note beside a picked move, one line per fact.
pub(crate) fn note_lines(p: &Picked) -> Vec<String> {
    let i = &p.info;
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
        out.push(tr!("ui.cam.pick.tool", number = &i["tool_number"].to_string(), diameter = &format!("{d:.3}")).to_string());
    }
    match i["kind"].as_str() {
        Some("rapid") => out.push(tr!("ui.cam.pick.rapid").to_string()),
        Some(_) => out.push(tr!("ui.cam.pick.feed", feed = &format!("{:.0}", i["feed"].as_f64().unwrap_or(0.0))).to_string()),
        None => {}
    }
    if let (Some(a), Some(b)) = (i["start"][2].as_f64(), i["end"][2].as_f64()) {
        let z = if (a - b).abs() < 1e-9 { format!("{b:.3}") } else { format!("{a:.3} → {b:.3}") };
        out.push(tr!("ui.cam.pick.z", z = &z).to_string());
    }
    match i["part"]["distance"].as_f64() {
        Some(d) => out.push(tr!("ui.cam.pick.part", distance = &format!("{d:.3}")).to_string()),
        None => out.push(tr!("ui.cam.pick.no_part").to_string()),
    }
    out.push(if p.whole || p.pass.is_some() { tr!("ui.cam.pick.delete_hint") } else { tr!("ui.cam.pick.link_hint") }.to_string());
    out
}

/// Draws what is picked over the toolpaths (thicker, in the selection colour), a mark where the
/// part is nearest, and the note.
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
    if let (Some(a), Some(b)) = (vec3(&p.info["part"]["on_move"]), vec3(&p.info["part"]["on_part"]))
        && let (Some(a), Some(b)) = (proj.to_screen(a), proj.to_screen(b))
    {
        painter.extend(egui::Shape::dashed_line(&[a, b], Stroke::new(1.5, t.warning), 4.0, 3.0));
        painter.circle_filled(b, 3.0, t.warning);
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

fn vec3(v: &Value) -> Option<Vec3> {
    Some(Vec3::new(v[0].as_f64()?, v[1].as_f64()?, v[2].as_f64()?))
}

/// The note: lines of text on the panel colour, just below and right of the click.
fn note(painter: &egui::Painter, at: Pos2, lines: &[String], t: &Tokens) {
    let font = egui::FontId::proportional(12.0);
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
