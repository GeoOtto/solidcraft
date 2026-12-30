//! The print laid over the part (George, 2026-12-22: "add the print to the 3d model to scale with
//! each view kind of on top of the part"; his pick: right on the part, with a slider to slide the
//! views out). The Print Callouts panel shows one button until the views are on; then a chip a
//! view to show or hide it, and the slider.
//!
//! The views are found and cut out on a worker thread (`print.lay_views`' slow part), then laid as
//! one command. While the slider is dragged the views move on screen only; letting go is one
//! `print.edit_views`, one undo step. The callouts on them are [`crate::manufacture_print_dims`]'s.

use std::cell::RefCell;
use std::sync::mpsc::{Receiver, TryRecvError};

use cad_values::Vec3;
use serde_json::{Value, json};
use solidcraft_engine::cmd::print_progress::PrintStep;
use solidcraft_engine::doc::canvas::{Canvas, CanvasCorners};
use solidcraft_engine::doc::manufacture_print::PrintRecord;

use crate::manufacture_print_dims::switched_off;
use crate::{SolveApp, manufacture_print_rows, ui_kit};

const LAY: &str = "print.lay_views";
const EDIT: &str = "print.edit_views";

/// A click in the panel, run after it is drawn.
pub(crate) enum Ask {
    Lay { plane: u64 },
    Edit { params: Value },
}

/// The views being found on a worker.
struct Laying {
    document: String,
    plane: u64,
    pdf: String,
    /// What the window said of a print just read, laid by itself; none for the button.
    read: Option<String>,
    done: Receiver<Result<(), String>>,
}

thread_local! {
    /// "Along the tool" is on: how the view is looked at, so not saved in the design.
    static ALONG_TOOL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static ASK: RefCell<Option<Ask>> = const { RefCell::new(None) };
    /// A print picked to lay, waiting for the file dialog to close: its plane and PDF.
    static PICKED: RefCell<Option<(String, u64, String)>> = const { RefCell::new(None) };
    static LAYING: RefCell<Option<Laying>> = const { RefCell::new(None) };
    /// The slider being dragged: its design, print, and how far out the views stand meanwhile, mm.
    static SLIDING: RefCell<Option<(String, u64, f64)>> = const { RefCell::new(None) };
}

fn record(app: &SolveApp, plane: u64) -> Option<&PrintRecord> {
    app.session.doc.manufacture.prints.iter().find(|p| p.plane == plane)
}

/// The steps that switch the print back on, for work that is to show some of it; none when it is on.
fn switch_on(app: &SolveApp, plane: u64) -> Vec<(&'static str, Value)> {
    let Some(print) = record(app, plane).filter(|r| switched_off(app, r)) else { return Vec::new() };
    let planes = std::iter::once(print.plane).chain(print.views.iter().map(|v| v.plane));
    let there = planes.filter(|id| app.session.doc.annotations.plane(*id).is_some());
    there.map(|id| ("annotation.plane.edit", json!({"plane": id, "set": {"hidden": false}}))).collect()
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

pub(crate) fn ask(ask: Ask) {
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
    let read = record(app, plane).is_some_and(|r| !r.rows.is_empty());
    if read {
        crate::manufacture_print_labels::choice(ui);
    }
    if views.is_empty() {
        let label = if laying { tr!("ui.print_on_part.laying") } else { tr!("ui.print_on_part.lay") };
        if tip(ui_kit::icon_label_action(ui, label, Some("canvas"), !busy, false), when_free(tr!("ui.print_on_part.lay_tip"))).clicked() {
            ask(Ask::Lay { plane });
        }
        if read && !laying {
            let words = tr!("ui.print_on_part.lay_first", button = tr!("ui.print_on_part.lay"));
            ui_kit::text(ui, &words, ui_kit::Text::Note("print_on_part_lay_first"));
        }
        return;
    }
    let off = record(app, plane).is_some_and(|r| switched_off(app, r));
    let several = views.iter().any(|(_, page, _)| *page != views[0].1);
    ui.horizontal_wrapped(|ui| {
        for (side, page, canvas) in &views {
            let mut label = side_label(side);
            if several {
                label = tr!("ui.print_on_part.on_page", view = &label, page = &page.to_string()).to_string();
            }
            let key = format!("print_on_part:{}", canvas.id);
            let hint = if side.starts_with("section ") { tr!("ui.print_on_part.section_tip") } else { tr!("ui.print_on_part.view_tip") };
            let shown = canvas.visible && !off;
            if tip(ui_kit::choice_chip(ui, &key, &label, shown), hint).clicked()
                && let Some(id) = canvas.id.number()
            {
                ask(Ask::Edit { params: json!({"plane": plane, "canvases": [id], "visible": !shown}) });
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
    let print = record(app, plane);
    ui.horizontal_wrapped(|ui| {
        // Laid by an earlier build, the views only show whole.
        if print.is_some_and(|r| r.laid.iter().any(|v| v.texts.is_some())) {
            let on = print.is_some_and(|r| r.print_lines);
            let chip = ui_kit::choice_chip(ui, "print_on_part:lines", tr!("ui.print_on_part.lines"), on);
            if tip(chip, tr!("ui.print_on_part.lines_tip")).clicked() {
                ask(Ask::Edit { params: json!({"plane": plane, "print_lines": !on}) });
            }
        }
        // Only for a design being programmed; with several setups, one is picked first.
        if !app.session.doc.manufacture.setups.is_empty() {
            let known = crate::manufacture_print_dims::tool_axis(app).is_some();
            let chip = ui_kit::choice_chip(ui, "print_on_part:along_tool", tr!("ui.print_on_part.along_tool"), along_tool());
            let hint = if known { tr!("ui.print_on_part.along_tool_tip") } else { tr!("ui.print_on_part.along_tool_pick") };
            if tip(chip, hint).clicked() {
                ALONG_TOOL.with(|a| a.set(!a.get()));
                ui.ctx().request_repaint();
            }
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

/// Whether only the dimensions in line with the tool show ("Along the tool").
pub(crate) fn along_tool() -> bool {
    ALONG_TOOL.with(std::cell::Cell::get)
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

/// How far canvas `id` is moved on screen while the slider that moves it is dragged.
pub(crate) fn slid_by(app: &SolveApp, id: u64) -> Vec3 {
    if SLIDING.with(|s| s.borrow().is_none()) {
        return Vec3::ZERO;
    }
    let canvas = app.session.doc.canvases.iter().find(|c| c.id.number() == Some(id));
    canvas.map_or(Vec3::ZERO, |c| slid(app, c, [Vec3::ZERO; 4])[0])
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
            // A view asked for shows, so the print it is of is on again.
            let plane = params["plane"].as_u64().filter(|_| params["visible"] == true);
            let mut steps = plane.map(|plane| switch_on(app, plane)).unwrap_or_default();
            steps.push((EDIT, params));
            if let Err(e) = app.run_as_one(&steps) {
                app.set_status(e, true);
            }
            SLIDING.with(|s| *s.borrow_mut() = None);
        }
        None => {}
    }
    if let Some((document, plane, pdf)) = PICKED.with(|p| p.borrow_mut().take())
        && document == app.session.document_id
    {
        start(app, plane, pdf, None);
    }
    finish(app, ctx);
    // A slider let go of by closing the panel it is in.
    if !manufacture_print_rows::open(app) {
        SLIDING.with(|s| *s.borrow_mut() = None);
    }
}

/// Lay the print on `plane`: its PDF asked for when not known.
fn lay(app: &mut SolveApp, plane: u64) {
    if let Some(pdf) = manufacture_print_rows::print_pdf(app, plane) {
        start(app, plane, pdf, None);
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

/// A print read for the first time goes on the part by itself, so its dimensions show there on
/// pointing. Not where there is nothing to lay it on; the button tells why. Nothing of this shows as
/// a fault, as nobody asked for it.
pub(crate) fn just_read(app: &mut SolveApp, plane: u64) {
    if manufacture_print_rows::working() {
        return;
    }
    let Some(pdf) = manufacture_print_rows::print_pdf(app, plane) else { return };
    if solidcraft_engine::cmd::print_lay_input(&app.session, plane, &pdf).is_ok() {
        let read = app.status.as_ref().map(|(text, ..)| text.clone()).unwrap_or_default();
        start(app, plane, pdf, Some(read));
    }
}

/// Start finding the views on a worker.
fn start(app: &mut SolveApp, plane: u64, pdf: String, read: Option<String>) {
    // The file picker can answer after other work on the print began.
    if manufacture_print_rows::working() {
        return app.set_localized_status(tr!("ui.print_on_part.wait").to_string(), true);
    }
    let input = match solidcraft_engine::cmd::print_lay_input(&app.session, plane, &pdf) {
        Ok(input) => input,
        Err(_) if read.is_some() => return,
        Err(e) => return app.set_status(e.to_string(), true),
    };
    let (tx, done) = std::sync::mpsc::channel();
    let progress = manufacture_print_rows::start_work(PrintStep::Laying);
    let started = std::thread::Builder::new().name("print-on-part".into()).spawn(move || {
        let _ = tx.send(progress.run(|| solidcraft_engine::cmd::print_lay_ahead(input)));
    });
    match started {
        Ok(_) => {
            if read.is_none() {
                app.set_localized_status(tr!("ui.print_on_part.laying").to_string(), false);
            }
            LAYING.with(|l| *l.borrow_mut() = Some(Laying { document: app.session.document_id.clone(), plane, pdf, read, done }));
        }
        Err(e) => {
            manufacture_print_rows::end_work();
            if read.is_none() {
                app.set_status(e.to_string(), true);
            }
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
        // Only the laying is stopped: the print is read and stays so.
        if let Some(read) = was.read {
            app.set_localized_status(read, false);
        }
        return;
    }
    if was.document != app.session.document_id {
        return;
    }
    // The part was changed while its views were found: found again, still off the window's thread.
    if answer.is_ok() && !solidcraft_engine::cmd::print_lay_is_ready(&app.session, was.plane, &was.pdf) {
        return start(app, was.plane, was.pdf, was.read);
    }
    let said = app.status.clone();
    match answer.and_then(|()| app.run(LAY, json!({"plane": was.plane, "pdf": was.pdf}))) {
        // Nobody asked for it, and the panel still has the button. A command that fails says so by itself.
        Err(_) if was.read.is_some() => app.status = said,
        Err(e) => app.set_status(e, true),
        Ok(v) => {
            let views: Vec<String> = v["views"].as_array().into_iter().flatten().filter_map(|w| w["side"].as_str()).map(side_label).collect();
            let mut text = tr!("ui.print_on_part.laid", views = &views.join(", ")).to_string();
            let left: Vec<&str> = v["left"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            // What stays on the sheet is told to who pressed the button.
            for why in left.iter().filter(|_| was.read.is_none()) {
                text = format!("{text} {why}.");
            }
            let off: Vec<&str> = v["switched_off"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            if !off.is_empty() {
                text = format!("{text} {}", tr!("ui.print_on_part.switched_off", views = &off.join(", ")));
            }
            if let Some(read) = was.read.filter(|read| app.status.as_ref().is_some_and(|(now, ..)| now == read)) {
                text = format!("{read} {text}");
            }
            // A drawing that stays on the sheet, a 3D picture say, is no fault.
            app.set_localized_status(text, false);
            let steps = switch_on(app, was.plane);
            if let Err(e) = app.run_as_one(&steps) {
                app.set_status(e, true);
            }
        }
    }
}

#[cfg(test)]
#[path = "manufacture_print_on_part_tests.rs"]
pub(crate) mod tests;
