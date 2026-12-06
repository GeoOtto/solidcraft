//! Generated toolpaths drawn over the model, in the viewport's overlay pass (no camera of its
//! own: [`Proj`] is the one `navigation::handle` drives). Rapids are dashed, moves at feed solid;
//! the operation picked in the Manufacture window is drawn in the selection colour and the others
//! dimmed. The engine gives the paths already placed in the design (`shown_toolpaths`): nothing
//! here measures or decides geometry.

use egui::{Color32, Pos2, Stroke};

use crate::SolveApp;
use crate::viewport::Proj;
use solidcraft_engine::cmd::manufacture_toolpath::{DisplayPath, ShownFinding, shown_toolpaths};
use solidcraft_engine::doc::manufacture::model::{FindingKind, SkipReason};
use solidcraft_theme::Tokens;

/// Points drawn for all toolpaths in one frame at most; past it the rest waits for a closer look.
const MAX_POINTS_PER_FRAME: usize = 400_000;

fn picked_id() -> egui::Id {
    egui::Id::unique("manufacture_toolpath_view.picked")
}

fn hidden_id() -> egui::Id {
    egui::Id::unique("manufacture_toolpath_view.hidden")
}

/// The operation to draw highlighted (the Manufacture window's pick), or none.
pub(crate) fn set_picked(ctx: &egui::Context, operation: Option<String>) {
    ctx.data_mut(|d| match operation {
        Some(op) => {
            d.insert_temp(picked_id(), op);
        }
        None => d.remove::<String>(picked_id()),
    });
}

pub(crate) fn picked(ctx: &egui::Context) -> Option<String> {
    ctx.data(|d| d.get_temp::<String>(picked_id()))
}

/// Shows or hides every toolpath (shown by default).
pub(crate) fn set_shown(ctx: &egui::Context, shown: bool) {
    ctx.data_mut(|d| {
        d.insert_temp(hidden_id(), !shown);
    });
}

pub(crate) fn shown(ctx: &egui::Context) -> bool {
    !ctx.data(|d| d.get_temp::<bool>(hidden_id()).unwrap_or(false))
}

fn failures_id() -> egui::Id {
    egui::Id::unique("manufacture_toolpath_view.failures")
}

/// Remembers which operations the last Generate could not make, and why, from its parameters
/// and its answer: a setup's answer lists them, a single operation's failure is the error.
pub(crate) fn note_generate(ctx: &egui::Context, params: &serde_json::Value, result: &Result<serde_json::Value, String>) {
    let mut failures: Vec<(String, String)> = ctx.data(|d| d.get_temp(failures_id())).unwrap_or_default();
    let forget = |op: &str, failures: &mut Vec<(String, String)>| failures.retain(|(o, _)| o != op);
    match result {
        Ok(v) => {
            for g in v["generated"].as_array().into_iter().flatten() {
                forget(g["operation"].as_str().unwrap_or_default(), &mut failures);
            }
            for f in v["failed"].as_array().into_iter().flatten() {
                let op = f["operation"].as_str().unwrap_or_default().to_string();
                forget(&op, &mut failures);
                failures.push((op, f["error"].as_str().unwrap_or_default().to_string()));
            }
        }
        Err(e) => {
            if let Some(op) = params["operation"].as_str() {
                forget(op, &mut failures);
                failures.push((op.to_string(), e.clone()));
            }
        }
    }
    ctx.data_mut(|d| {
        d.insert_temp(failures_id(), failures);
    });
}

/// Why the last Generate could not make `operation`'s toolpath, if it could not.
pub(crate) fn failure(ctx: &egui::Context, operation: &str) -> Option<String> {
    ctx.data(|d| d.get_temp::<Vec<(String, String)>>(failures_id())).and_then(|f| f.into_iter().find(|(o, _)| o == operation).map(|(_, e)| e))
}

/// The colours and widths an operation's moves are drawn with.
struct Look {
    cut: Stroke,
    rapid: Stroke,
}

fn look(t: &Tokens, picked: Option<&str>, operation: &str) -> Look {
    match picked {
        Some(p) if p == operation => Look { cut: Stroke::new(2.0, t.sel_edge), rapid: Stroke::new(1.5, t.sel_edge) },
        Some(_) => Look { cut: Stroke::new(1.0, faded(t.accent)), rapid: Stroke::new(1.0, faded(t.warning)) },
        None => Look { cut: Stroke::new(1.5, t.accent), rapid: Stroke::new(1.0, t.warning) },
    }
}

fn faded(c: Color32) -> Color32 {
    c.gamma_multiply(0.35)
}

/// Draws the current toolpaths of the open design.
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, proj: &Proj) {
    if !shown(painter.ctx()) {
        return;
    }
    let toolpaths = shown_toolpaths(&app.session);
    if toolpaths.is_empty() {
        return;
    }
    let t = Tokens::get();
    let picked = picked(painter.ctx());
    let mut budget = MAX_POINTS_PER_FRAME;
    // The picked operation last, so it is drawn on top of the others.
    let (on_top, rest): (Vec<_>, Vec<_>) = toolpaths.iter().partition(|tp| picked.as_deref() == Some(tp.operation.as_str()));
    for tp in rest.into_iter().chain(on_top) {
        let look = look(&t, picked.as_deref(), &tp.operation);
        for path in tp.paths.iter() {
            if budget < path.points.len() {
                return;
            }
            budget -= path.points.len();
            draw(painter, proj, path, &look);
        }
        if let Some((at, axis)) = tp.axis {
            draw_axis(painter, proj, at, axis, look.cut);
        }
        let mark = if picked.is_none() || picked.as_deref() == Some(tp.operation.as_str()) { t.warning } else { faded(t.warning) };
        for f in tp.findings.iter() {
            draw_finding(painter, proj, f, Stroke::new(2.0, mark));
        }
    }
}

/// Radius of a finding's mark on screen, points.
const FINDING_MARK: f32 = 7.0;

/// A finding's place: a ring with a dot, a fixed size on screen.
fn draw_finding(painter: &egui::Painter, proj: &Proj, f: &ShownFinding, stroke: Stroke) {
    if let Some(at) = proj.to_screen(f.at) {
        painter.circle_stroke(at, FINDING_MARK, stroke);
        painter.circle_filled(at, 1.5, stroke.color);
    }
}

/// The findings of `operation`'s current toolpath (none when it has none, or none is made).
fn findings_of(app: &SolveApp, operation: &str) -> Vec<ShownFinding> {
    shown_toolpaths(&app.session).into_iter().find(|tp| tp.operation == operation).map(|tp| tp.findings.to_vec()).unwrap_or_default()
}

/// How many findings `operation`'s current toolpath has: the count shown beside it in the tree.
pub(crate) fn findings_count(app: &SolveApp, operation: &str) -> usize {
    findings_of(app, operation).len()
}

/// Degrees, rounded, from radians, for the words of a finding.
fn degrees(radians: f64) -> String {
    format!("{:.0}", radians * (180.0 / std::f64::consts::PI))
}

fn millimetres(v: f64) -> String {
    format!("{v:.2}")
}

/// One finding in words.
pub(crate) fn finding_text(kind: &FindingKind) -> String {
    match kind {
        FindingKind::CornerEngagement { angle, .. } => tr!("ui.cam.finding.corner_engagement", angle = &degrees(*angle)).to_string(),
        FindingKind::EngagementOverLimit { angle, limit, length } => {
            tr!("ui.cam.finding.engagement_over_limit", angle = &degrees(*angle), limit = &degrees(*limit), length = &millimetres(*length))
                .to_string()
        }
        FindingKind::NoEntry { helix_diameter } => tr!("ui.cam.finding.no_entry", diameter = &millimetres(*helix_diameter)).to_string(),
        FindingKind::Unreached => tr!("ui.cam.finding.unreached").to_string(),
        FindingKind::TooNarrow { needs } => tr!("ui.cam.finding.too_narrow", needs = &millimetres(*needs)).to_string(),
        FindingKind::EditSkipped { edit, why } => tr!("ui.cam.finding.edit_skipped", edit = edit, why = &skip_reason_text(*why)).to_string(),
        FindingKind::EditLeftUncut { edit, length } => tr!("ui.cam.finding.edit_left_uncut", edit = edit, length = &millimetres(*length)).to_string(),
        FindingKind::Other => tr!("ui.cam.finding.other").to_string(),
    }
}

/// Why an edit was skipped, in words that finish the sentence of `ui.cam.finding.edit_skipped`.
fn skip_reason_text(why: SkipReason) -> String {
    match why {
        SkipReason::PassNotFound => tr!("ui.cam.edit_skip.pass_not_found"),
        SkipReason::LeftNothing => tr!("ui.cam.edit_skip.left_nothing"),
        SkipReason::WouldGouge => tr!("ui.cam.edit_skip.would_gouge"),
        SkipReason::NotEditableHere => tr!("ui.cam.edit_skip.not_editable_here"),
        SkipReason::CutsUnclearedLevel => tr!("ui.cam.edit_skip.cuts_uncleared_level"),
        SkipReason::BoundaryUnreadable => tr!("ui.cam.edit_skip.boundary_unreadable"),
        SkipReason::Other => tr!("ui.cam.edit_skip.other"),
    }
    .to_string()
}

/// The picked operation's findings, one line each, under the tree. Nothing when it has none.
pub(crate) fn findings_list(app: &SolveApp, ui: &mut egui::Ui, operation: &str) {
    let findings = findings_of(app, operation);
    if findings.is_empty() {
        return;
    }
    crate::ui_kit::text(ui, &tr!("ui.cam.findings_heading", count = &findings.len().to_string()), crate::ui_kit::Text::Heading("cam_findings"));
    for (i, f) in findings.iter().enumerate() {
        crate::ui_kit::text(ui, &finding_text(&f.kind), crate::ui_kit::Text::Report(&format!("cam_finding_{i}"), false));
    }
}

/// Length of the tool axis arrow on screen, points.
const AXIS_ARROW: f32 = 36.0;

/// The tool axis at the toolpath's start: an arrow from the tool tip toward the shank, a fixed
/// length on screen whatever the zoom (a tilted 3+2 operation's arrow leans with its plane).
fn draw_axis(painter: &egui::Painter, proj: &Proj, at: solidcraft_kernel::api::Vec3, axis: solidcraft_kernel::api::Vec3, stroke: Stroke) {
    let (Some(a), Some(b)) = (proj.to_screen(at), proj.to_screen(at + axis)) else { return };
    let v = b - a;
    let l = v.length();
    if !(l.is_finite() && l > 0.5) {
        // Straight at the eye: a ring marks where the tool comes down.
        painter.circle_stroke(a, 5.0, stroke);
        return;
    }
    painter.arrow(a, v * (AXIS_ARROW / l), stroke);
}

fn draw(painter: &egui::Painter, proj: &Proj, path: &DisplayPath, look: &Look) {
    // A point behind the eye breaks the line there.
    let mut run: Vec<Pos2> = Vec::with_capacity(path.points.len());
    let flush = |run: &mut Vec<Pos2>| {
        if run.len() >= 2 {
            if path.rapid {
                painter.extend(egui::Shape::dashed_line(run, look.rapid, 6.0, 4.0));
            } else {
                painter.add(egui::Shape::line(std::mem::take(run), look.cut));
            }
        }
        run.clear();
    };
    for p in &path.points {
        match proj.to_screen(*p) {
            Some(s) => run.push(s),
            None => flush(&mut run),
        }
    }
    flush(&mut run);
}

#[cfg(test)]
#[path = "manufacture_toolpath_view_tests.rs"]
mod tests;
