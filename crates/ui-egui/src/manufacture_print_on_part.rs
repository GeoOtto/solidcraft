//! The print laid over the part (George, 2026-12-22: "add the print to the 3d model to scale with
//! each view kind of on top of the part"; his pick: right on the part, with a slider to slide the
//! views out). The Print Callouts panel shows one button until the views are on; then a chip a
//! view to show or hide it, and the slider.
//!
//! The views are found and cut out on a worker thread (`print.lay_views`' slow part), then laid as
//! one command. While the slider is dragged the views move on screen only; letting go is one
//! `print.edit_views`, one undo step. A callout under the pointer on a laid view lights its row in
//! the list, a click jumps to the row, and a row under the pointer outlines its callout on the part.

use std::cell::RefCell;
use std::sync::mpsc::{Receiver, TryRecvError};

use cad_values::{Loop2, Vec2};
use serde_json::{Value, json};
use solidcraft_engine::cmd::print_progress::PrintStep;
use solidcraft_engine::doc::canvas::{Canvas, CanvasCorners};
use solidcraft_engine::doc::manufacture_print::PrintRecord;
use solidcraft_kernel::affine::{loop_holds, loop_signed_area};

use crate::viewport::Proj;
use crate::{SolveApp, manufacture_print_rows, ui_kit};

const LAY: &str = "print.lay_views";
const EDIT: &str = "print.edit_views";
const ROWS: &str = "print.laid_rows";

/// A click in the panel, run after it is drawn.
enum Ask {
    Lay { plane: u64 },
    Edit { params: Value },
}

/// The views being found on a worker.
struct Laying {
    document: String,
    plane: u64,
    pdf: String,
    done: Receiver<Result<(), String>>,
}

/// Where the callouts are over the part, as read at `revision`.
struct Rows {
    document: String,
    revision: u64,
    /// Plane, balloon number, and the callout's corners in the model.
    at: Vec<(u64, u64, [[f64; 3]; 4])>,
}

thread_local! {
    static ASK: RefCell<Option<Ask>> = const { RefCell::new(None) };
    /// A print picked to lay, waiting for the file dialog to close: its plane and PDF.
    static PICKED: RefCell<Option<(String, u64, String)>> = const { RefCell::new(None) };
    static LAYING: RefCell<Option<Laying>> = const { RefCell::new(None) };
    /// The slider being dragged: its design, print, and how far out the views stand meanwhile, mm.
    static SLIDING: RefCell<Option<(String, u64, f64)>> = const { RefCell::new(None) };
    static ROWS_AT: RefCell<Option<Rows>> = const { RefCell::new(None) };
    /// The callout under the pointer over the part, and whether it was clicked.
    static HOVERED: RefCell<Option<((u64, u64), bool)>> = const { RefCell::new(None) };
}

fn record(app: &SolveApp, plane: u64) -> Option<&PrintRecord> {
    app.session.doc.manufacture.prints.iter().find(|p| p.plane == plane)
}

/// The print's laid views the design still has: side, whether it shows, and its canvas.
fn laid(app: &SolveApp, plane: u64) -> Vec<(&str, u32, &Canvas)> {
    let canvas = |id: u64| app.session.doc.canvases.iter().find(|c| c.id.number() == Some(id));
    record(app, plane).into_iter().flat_map(|r| &r.laid).filter_map(|v| Some((v.side.as_str(), v.page, canvas(v.canvas)?))).collect()
}

/// A side's name on its chip.
fn side_label(side: &str) -> String {
    match side {
        "front" => tr!("ui.print_on_part.front"),
        "back" => tr!("ui.print_on_part.back"),
        "top" => tr!("ui.print_on_part.top"),
        "bottom" => tr!("ui.print_on_part.bottom"),
        "right" => tr!("ui.print_on_part.right"),
        "left" => tr!("ui.print_on_part.left"),
        other => {
            return match other.strip_prefix("section ") {
                Some(letters) => tr!("ui.print_on_part.section", letters = &letters.to_uppercase()).to_string(),
                None => other.to_owned(),
            };
        }
    }
    .to_string()
}

fn ask(ask: Ask) {
    ASK.with(|a| *a.borrow_mut() = Some(ask));
}

fn tip(response: egui::Response, text: &str) -> egui::Response {
    use ui_kit::BackingTooltipExt as _;
    // An off button says why it is off.
    if response.enabled() { response.backing_on_hover_text(text) } else { response.backing_on_disabled_hover_text(text) }
}

/// The panel's part: "Lay print on part", or the laid views' chips and slider.
pub(crate) fn section(app: &SolveApp, ui: &mut egui::Ui, plane: u64) {
    let views = laid(app, plane);
    let laying = LAYING.with(|l| l.borrow().is_some());
    // One piece of print work at a time: they share one step box and its Stop.
    let busy = manufacture_print_rows::working();
    let when_free = |text| if busy { tr!("ui.print_on_part.wait") } else { text };
    if views.is_empty() {
        let label = if laying { tr!("ui.print_on_part.laying") } else { tr!("ui.print_on_part.lay") };
        if tip(ui_kit::icon_label_action(ui, label, Some("canvas"), !busy, false), when_free(tr!("ui.print_on_part.lay_tip"))).clicked() {
            ask(Ask::Lay { plane });
        }
        return;
    }
    let several = views.iter().any(|(_, page, _)| *page != views[0].1);
    ui.horizontal_wrapped(|ui| {
        for (side, page, canvas) in &views {
            let mut label = side_label(side);
            if several {
                label = tr!("ui.print_on_part.on_page", view = &label, page = &page.to_string()).to_string();
            }
            let key = format!("print_on_part:{}", canvas.id);
            let hint = if side.starts_with("section ") { tr!("ui.print_on_part.section_tip") } else { tr!("ui.print_on_part.view_tip") };
            if tip(ui_kit::choice_chip(ui, &key, &label, canvas.visible), hint).clicked()
                && let Some(id) = canvas.id.number()
            {
                ask(Ask::Edit { params: json!({"plane": plane, "canvases": [id], "visible": !canvas.visible}) });
            }
        }
        if tip(ui_kit::icon_action(ui, tr!("ui.print_on_part.again"), "refresh", !busy, false), when_free(tr!("ui.print_on_part.again_tip")))
            .clicked()
        {
            ask(Ask::Lay { plane });
        }
        let remove = ui_kit::icon_action(ui, tr!("ui.print_on_part.remove"), "delete", !busy, false);
        if (if busy { tip(remove, tr!("ui.print_on_part.wait")) } else { remove }).clicked() {
            ask(Ask::Edit { params: json!({"plane": plane, "remove": true}) });
        }
    });
    // Out to the biggest view's width: far enough to see round the part.
    let most = views.iter().map(|(_, _, c)| c.width).fold(1.0, f64::max);
    let now = views.iter().find_map(|(_, _, c)| solidcraft_engine::cmd::print_view_stands_off(&c.plane)).unwrap_or(0.0);
    let dragged = SLIDING.with(|s| s.borrow().as_ref().filter(|(d, p, _)| *d == app.session.document_id && *p == plane).map(|(_, _, mm)| *mm));
    // The slider works in the shop's unit, so a distance can be typed beside it.
    let (format, unit_mm): (fn(f64) -> String, f64) =
        if crate::length_input::unit(&app.session.doc) == "in" { (|v| format!("{v:.3} in"), 25.4) } else { (|v| format!("{v:.1} mm"), 1.0) };
    let mut shown = dragged.unwrap_or(now) / unit_mm;
    let options = ui_kit::Slider { format, ..Default::default() };
    let slider = ui_kit::row(ui, tr!("ui.print_on_part.slide"), |ui| ui_kit::slider(ui, &mut shown, 0.0..=most / unit_mm, options));
    if slider.changed() {
        // The first hundredth of the slider is "right on the part".
        let mm = if shown * unit_mm < most * 0.01 { 0.0 } else { shown * unit_mm };
        SLIDING.with(|s| *s.borrow_mut() = Some((app.session.document_id.clone(), plane, mm)));
        ui.ctx().request_repaint();
    } else if let Some(mm) = dragged
        && !ui.input(|i| i.pointer.any_down())
        && !ui.ctx().egui_wants_keyboard_input()
    {
        // Let go, or typed and left: one command, one undo step.
        ask(Ask::Edit { params: json!({"plane": plane, "stand_off_mm": mm}) });
    }
    tip(slider, tr!("ui.print_on_part.slide_tip"));
}

/// The canvas's corners while the slider that moves it is dragged.
pub(crate) fn slid(app: &SolveApp, canvas: &Canvas, corners: CanvasCorners) -> CanvasCorners {
    let Some((plane, mm)) =
        SLIDING.with(|s| s.borrow().as_ref().filter(|(d, _, _)| *d == app.session.document_id).map(|(_, plane, mm)| (*plane, *mm)))
    else {
        return corners;
    };
    let ours = canvas.id.number().is_some_and(|id| record(app, plane).is_some_and(|r| r.laid.iter().any(|v| v.canvas == id)));
    if !ours {
        return corners;
    }
    solidcraft_engine::cmd::print_view_slid(&canvas.plane, mm).map_or(corners, |by| corners.map(|p| p + by))
}

/// Whether a canvas is a print's section, laid on the cut it shows: it stands just off the part's
/// cut face, where the cut would take it away with the rest.
pub(crate) fn is_section(app: &SolveApp, canvas: &Canvas) -> bool {
    let laid = |v: &solidcraft_engine::doc::manufacture_print::LaidView| {
        Some(v.canvas) == canvas.id.number() && solidcraft_engine::cmd::print_view_is_section(v)
    };
    app.session.doc.manufacture.prints.iter().flat_map(|r| &r.laid).any(laid)
}

/// Once a frame, whether or not the panel is unfolded: what was asked, and the views being found.
pub(crate) fn show(app: &mut SolveApp, ctx: &egui::Context) {
    match ASK.with(|a| a.borrow_mut().take()) {
        Some(Ask::Lay { plane }) => lay(app, plane),
        Some(Ask::Edit { params }) => {
            if let Err(e) = app.run(EDIT, params) {
                app.set_status(e, true);
            }
            SLIDING.with(|s| *s.borrow_mut() = None);
        }
        None => {}
    }
    if let Some((document, plane, pdf)) = PICKED.with(|p| p.borrow_mut().take())
        && document == app.session.document_id
    {
        start(app, plane, pdf);
    }
    finish(app, ctx);
    read_rows(app);
}

/// Lay the print on `plane`: its PDF asked for when not known.
fn lay(app: &mut SolveApp, plane: u64) {
    if let Some(pdf) = manufacture_print_rows::print_pdf(app, plane) {
        start(app, plane, pdf);
        return;
    }
    let document = app.session.document_id.clone();
    app.pick_file(tr!("ui.print_on_part.pick"), &["pdf"], move |app, path| {
        if let Some(path) = path {
            manufacture_print_rows::keep_print_pdf(app, plane, path.clone());
            PICKED.with(|p| *p.borrow_mut() = Some((document, plane, path)));
        }
    });
}

/// Start finding the views on a worker.
fn start(app: &mut SolveApp, plane: u64, pdf: String) {
    // The file picker can answer after other work on the print began.
    if manufacture_print_rows::working() {
        return app.set_localized_status(tr!("ui.print_on_part.wait").to_string(), true);
    }
    let input = match solidcraft_engine::cmd::print_lay_input(&app.session, plane, &pdf) {
        Ok(input) => input,
        Err(e) => return app.set_status(e.to_string(), true),
    };
    let (tx, done) = std::sync::mpsc::channel();
    let progress = manufacture_print_rows::start_work(PrintStep::Laying);
    let started = std::thread::Builder::new().name("print-on-part".into()).spawn(move || {
        let _ = tx.send(progress.run(|| solidcraft_engine::cmd::print_lay_ahead(input)));
    });
    match started {
        Ok(_) => {
            app.set_localized_status(tr!("ui.print_on_part.laying").to_string(), false);
            LAYING.with(|l| *l.borrow_mut() = Some(Laying { document: app.session.document_id.clone(), plane, pdf, done }));
        }
        Err(e) => {
            manufacture_print_rows::end_work();
            app.set_status(e.to_string(), true);
        }
    }
}

/// Lay the views once the worker has found them.
fn finish(app: &mut SolveApp, ctx: &egui::Context) {
    let done = LAYING.with(|l| {
        let mut l = l.borrow_mut();
        let answer = match l.as_ref().map(|k| k.done.try_recv()) {
            None => return None,
            Some(Err(TryRecvError::Empty)) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                return None;
            }
            Some(Ok(answer)) => answer,
            Some(Err(TryRecvError::Disconnected)) => Err(tr!("ui.print_on_part.failed").to_string()),
        };
        l.take().map(|k| (k, answer))
    });
    let Some((was, answer)) = done else { return };
    if manufacture_print_rows::end_work_stopped(app) {
        return;
    }
    if was.document != app.session.document_id {
        return;
    }
    // The part was changed while its views were found: found again, still off the window's thread.
    if answer.is_ok() && !solidcraft_engine::cmd::print_lay_is_ready(&app.session, was.plane, &was.pdf) {
        return start(app, was.plane, was.pdf);
    }
    match answer.and_then(|()| app.run(LAY, json!({"plane": was.plane, "pdf": was.pdf}))) {
        Err(e) => app.set_status(e, true),
        Ok(v) => {
            let views: Vec<String> = v["views"].as_array().into_iter().flatten().filter_map(|w| w["side"].as_str()).map(side_label).collect();
            let mut text = tr!("ui.print_on_part.laid", views = &views.join(", ")).to_string();
            let left: Vec<&str> = v["left"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            for why in &left {
                text = format!("{text} {why}.");
            }
            let off: Vec<&str> = v["switched_off"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if !off.is_empty() {
                text = format!("{text} {}", tr!("ui.print_on_part.switched_off", views = &off.join(", ")));
            }
            app.set_localized_status(text, !left.is_empty());
        }
    }
}

/// Where the callouts are over the part, read again when the design changes and only while the
/// panel is open.
fn read_rows(app: &mut SolveApp) {
    let planes: Vec<u64> = app.session.doc.manufacture.prints.iter().filter(|p| !p.laid.is_empty()).map(|p| p.plane).collect();
    if planes.is_empty() || !manufacture_print_rows::open(app) {
        ROWS_AT.with(|r| *r.borrow_mut() = None);
        HOVERED.with(|h| *h.borrow_mut() = None);
        SLIDING.with(|s| *s.borrow_mut() = None);
        return;
    }
    let (document, revision) = (app.session.document_id.clone(), app.session.revision);
    if ROWS_AT.with(|r| r.borrow().as_ref().is_some_and(|k| k.document == document && k.revision == revision)) {
        return;
    }
    let mut at = Vec::new();
    for plane in planes {
        let Ok(v) = app.run(ROWS, json!({"plane": plane})) else { continue };
        for row in v["rows"].as_array().into_iter().flatten().filter(|r| r["shown"] == true) {
            if let (Some(number), Ok(corners)) = (row["number"].as_u64(), serde_json::from_value(row["corners"].clone())) {
                at.push((plane, number, corners));
            }
        }
    }
    ROWS_AT.with(|r| *r.borrow_mut() = Some(Rows { document, revision, at }));
}

/// The callout under the pointer over the part, for the list to light; and whether it was
/// clicked, for the list to jump to it (told once).
pub(crate) fn hovered() -> Option<((u64, u64), bool)> {
    HOVERED.with(|h| {
        let mut h = h.borrow_mut();
        let now = *h;
        if let Some((_, clicked)) = h.as_mut() {
            *clicked = false;
        }
        now
    })
}

/// Outline the callout under the pointer, on the part or in the list.
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, proj: &Proj) {
    let ctx = painter.ctx();
    let sliding = SLIDING.with(|s| s.borrow().is_some());
    let boxes: Vec<((u64, u64), Vec<egui::Pos2>)> = ROWS_AT.with(|r| {
        let r = r.borrow();
        let rows = r.as_ref().filter(|k| k.document == app.session.document_id && !sliding);
        let on_screen = |(plane, number, corners): &(u64, u64, [[f64; 3]; 4])| {
            let at: Option<Vec<egui::Pos2>> = corners.iter().map(|c| proj.on_screen_at(*c)).collect();
            // A view seen from behind (through the part, or mirrored) points at nothing.
            at.filter(|q| toward_us(q)).map(|q| ((*plane, *number), q))
        };
        rows.into_iter().flat_map(|k| &k.at).filter_map(on_screen).collect()
    });
    let pointer = ctx.pointer_hover_pos().filter(|p| painter.clip_rect().contains(*p) && ctx.layer_id_at(*p).is_none_or(|l| l == painter.layer_id()));
    let under = pointer.and_then(|p| boxes.iter().find(|(_, q)| holds(q, p)).map(|(row, _)| *row));
    let before = HOVERED.with(|h| h.borrow().map(|(row, _)| row));
    if under != before {
        ctx.request_repaint();
    }
    let clicked = under.is_some() && ctx.input(|i| i.pointer.primary_clicked());
    HOVERED.with(|h| *h.borrow_mut() = under.map(|row| (row, clicked)));
    let lit = under.or_else(|| manufacture_print_rows::row_under_pointer(app));
    if let Some((_, q)) = lit.and_then(|row| boxes.iter().find(|(r, _)| *r == row)) {
        let t = solidcraft_theme::Tokens::get();
        painter.add(egui::Shape::convex_polygon(q.clone(), t.accent.gamma_multiply(0.18), egui::Stroke::new(2.0, t.accent)));
    }
}

/// The box on the screen as a loop, y up as the kernel reads one.
fn outline(q: &[egui::Pos2]) -> Loop2 {
    Loop2::polygon(&q.iter().map(|p| Vec2::new(f64::from(p.x), -f64::from(p.y))).collect::<Vec<_>>())
}

/// Whether a box given counter-clockwise as its reader sees it faces the screen.
fn toward_us(q: &[egui::Pos2]) -> bool {
    loop_signed_area(&outline(q)).is_ok_and(|a| a.value > 1.0)
}

/// Whether `p` is in the box `q`.
fn holds(q: &[egui::Pos2], p: egui::Pos2) -> bool {
    loop_holds(&outline(q), Vec2::new(f64::from(p.x), -f64::from(p.y))) == Some(true)
}

#[cfg(test)]
#[path = "manufacture_print_on_part_tests.rs"]
mod tests;
