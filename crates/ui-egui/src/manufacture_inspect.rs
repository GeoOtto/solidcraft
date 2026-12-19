//! The Manufacture tab's INSPECT group (George, 2026-12-09): Min Radius and Accessibility.
//! Plan: `cam-plan/Plan - Minimum radius and accessibility (2026-12-09).md`.
//!
//! - **Min Radius** opens a card with the part's smallest inside radius as a number, the largest
//!   end mill that fits it, the next sizes, the smallest hole and the sharp inside corners. There
//!   is nothing to type ("Fusion makes you type numbers in to see if it is smaller or bigger").
//!   The card reads `cam.inspect.min_radius` again whenever the model or the setup changes.
//!   Hovering a row lights its faces; its eye button keeps them lit. Lit faces are not picked:
//!   an open operation form's picks stay as they are (Fern's rule, 2026-12-09).
//! - **Accessibility** turns upstream's Accessibility analysis on from the setup's tool axis, or
//!   off when it is on.
//!
//! The setup is the one picked in the program tree (or the picked operation's), else the last;
//! with no setup, the shown solid bodies along +Z.

use std::cell::RefCell;

use serde_json::{Value, json};
use solidcraft_engine::Sel;
use solidcraft_engine::doc::display_units::format_length;
use solidcraft_kernel::api::record::Vec3;

use crate::{SolveApp, ui_kit};

/// The ribbon commands this file answers.
pub const MIN_RADIUS: &str = "cam.inspect.min_radius";
pub const ACCESSIBILITY: &str = "cam.inspect.accessibility";
/// The analysis upstream's Accessibility turns on.
const UPSTREAM_ACCESSIBILITY: &str = "inspect.accessibility";
/// Decimal places radii are shown to, in the shop's unit.
const PLACES: u8 = 4;

/// Which rows of the card light their faces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Size(usize),
    Hole,
    Corners,
}

/// The open Min Radius card.
struct Card {
    document: String,
    /// The setup measured, or `None` for the shown bodies.
    setup: Option<String>,
    /// What the reply was read on: the model revision and the setup.
    read: (u64, Option<String>),
    reply: Result<Value, String>,
    /// The read running beside the window, when one is: a big mold plate takes long enough to
    /// freeze the window if read on it. The last reply stays shown until it answers.
    job: Option<std::sync::mpsc::Receiver<Result<Value, String>>>,
    /// The row whose eye is on.
    lit: Option<Row>,
    /// The row under the pointer last frame.
    hovered: Option<Row>,
}

thread_local! {
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
}

/// Whether `id` is one of this file's commands.
pub fn handles(id: &str) -> bool {
    id == MIN_RADIUS || id == ACCESSIBILITY
}

/// A ribbon click (or shortcut) on one of this file's commands.
pub fn start(app: &mut SolveApp, id: &str) {
    let setup = target_setup(app);
    if id == ACCESSIBILITY {
        let on = app.session.active_analysis() == Some(UPSTREAM_ACCESSIBILITY);
        let params = if on { json!({"clear": true}) } else { setup.as_ref().map_or_else(|| json!({}), |s| json!({ "setup": s })) };
        match app.run(ACCESSIBILITY, params) {
            Err(e) => app.set_status(e, true),
            // Seen from +Z with no setup to take a tool axis from: said, so a tilted part is not
            // read wrong.
            Ok(_) if !on && setup.is_none() => app.set_status(tr!("ui.cam.access.from_z"), false),
            Ok(_) => {}
        }
        return;
    }
    if open(app) {
        // The button again closes the card, as the analyses' buttons turn theirs off.
        CARD.with(|c| *c.borrow_mut() = None);
        return;
    }
    let mut card = Card {
        document: app.session.document_id.clone(),
        setup,
        read: (u64::MAX, None),
        reply: Ok(Value::Null),
        job: None,
        lit: None,
        hovered: None,
    };
    refresh(app, &mut card);
    CARD.with(|c| *c.borrow_mut() = Some(card));
}

/// Whether the Min Radius card is open on the open design.
pub fn open(app: &SolveApp) -> bool {
    CARD.with(|c| c.borrow().as_ref().is_some_and(|k| k.document == app.session.document_id))
}

/// Closes the Min Radius card (its ribbon button clicked again while open).
pub fn close(_app: &mut SolveApp) {
    CARD.with(|c| *c.borrow_mut() = None);
}

/// Whether upstream's Accessibility analysis, which the Accessibility button turns on, is on.
pub fn accessibility_on(app: &SolveApp) -> bool {
    app.session.active_analysis() == Some(UPSTREAM_ACCESSIBILITY)
}

/// Turns the Accessibility analysis off, as the button clicked again does.
pub fn accessibility_off(app: &mut SolveApp) {
    if let Err(e) = app.run(ACCESSIBILITY, json!({"clear": true})) {
        app.set_status(e, true);
    }
}

/// The setup the checks read, by the rule Simulate and Post use
/// ([`crate::manufacture_window::target_setup`]): the picked setup, the picked operation's, the
/// only one; else none (the shown bodies, along +Z).
fn target_setup(app: &SolveApp) -> Option<String> {
    let setups = &app.session.doc.manufacture.setups;
    match app.manufacture.as_ref() {
        Some(w) => {
            let listed: Vec<Value> = setups.iter().filter_map(|s| serde_json::to_value(s).ok()).collect();
            crate::manufacture_window::target_setup(w, &listed)
        }
        None if setups.len() == 1 => setups.first().map(|s| s.id.clone()),
        None => None,
    }
}

fn refresh(app: &mut SolveApp, card: &mut Card) {
    // A setup deleted (or undone) since: the last one, or the shown bodies.
    if card.setup.as_ref().is_some_and(|id| app.session.doc.manufacture.setup(id).is_none()) {
        card.setup = target_setup(app);
    }
    let now = (app.session.revision, card.setup.clone());
    if card.read == now {
        return;
    }
    // One read at a time: while one runs, a change waits for it, then the next read starts on
    // the model as it is then. Reads never stack up on a big part edited quickly.
    if card.job.is_some() {
        return;
    }
    card.read = now;
    let params = card.setup.as_ref().map_or_else(|| json!({}), |s| json!({ "setup": s }));
    card.lit = None;
    // On a copy of the design beside the window.
    #[cfg(not(target_arch = "wasm32"))]
    {
        let copy = app.session.scratch();
        let (tx, rx) = std::sync::mpsc::channel();
        let given = params.clone();
        let job = std::thread::Builder::new().name("min radius".into()).spawn(move || {
            let mut copy = copy;
            let _ = tx.send(copy.execute(MIN_RADIUS, &given).map_err(|e| e.to_string()));
        });
        if job.is_ok() {
            card.job = Some(rx);
            return;
        }
    }
    card.job = None;
    card.reply = app.run(MIN_RADIUS, params).map_err(|e| e.to_string());
}

/// Take the running read's answer when it has come (`wait`: wait for it).
fn poll(card: &mut Card, wait: bool) {
    let Some(rx) = &card.job else { return };
    let got = if wait { rx.recv().ok() } else { rx.try_recv().ok() };
    let gone = matches!(rx.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected));
    if let Some(reply) = got {
        card.reply = reply;
        card.job = None;
    } else if gone {
        card.reply = Err(tr!("ui.cam.min_radius.failed").to_string());
        card.job = None;
    }
}

/// Is the card's answer about the model as it is? Not while a read runs or waits for a change
/// made since: the old answer's face numbers may name other faces of the new model.
fn current(app: &SolveApp, card: &Card) -> bool {
    card.document == app.session.document_id && card.job.is_none() && card.read.0 == app.session.revision
}

/// Does the card light anything now? Cheap: the viewport asks it every frame before it builds
/// the lit list.
pub(crate) fn lights(app: &SolveApp) -> bool {
    CARD.with(|c| c.borrow().as_ref().is_some_and(|k| current(app, k) && k.reply.is_ok() && (k.lit.is_some() || k.hovered.is_some())))
}

/// The faces (and edges) lit on the model: the lit row's, else the hovered row's.
pub(crate) fn highlighted(app: &SolveApp) -> Vec<Sel> {
    CARD.with(|c| {
        let c = c.borrow();
        let Some(card) = c.as_ref().filter(|k| current(app, k)) else { return Vec::new() };
        let Ok(reply) = &card.reply else { return Vec::new() };
        card.lit.or(card.hovered).map_or_else(Vec::new, |row| row_sels(reply, row))
    })
}

fn point(v: &Value) -> Vec3 {
    let n = |i: usize| v.get(i).and_then(Value::as_f64).unwrap_or(0.0);
    Vec3::new(n(0), n(1), n(2))
}

fn faces(list: &Value) -> Vec<Sel> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            Some(Sel::Face { body: f["body"].as_str()?.to_string(), index: usize::try_from(f["face"].as_u64()?).ok()?, point: point(&f["at"]) })
        })
        .collect()
}

fn row_sels(reply: &Value, row: Row) -> Vec<Sel> {
    match row {
        Row::Size(i) => faces(&reply["sizes"][i]["faces"]),
        Row::Hole => faces(&reply["smallest_hole"]["faces"]),
        Row::Corners => reply["sharp_corners"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| {
                Some(Sel::Edge { body: c["body"].as_str()?.to_string(), index: usize::try_from(c["edge"].as_u64()?).ok()?, point: point(&c["at"]) })
            })
            .collect(),
    }
}

/// Draw the card when it is open. Called once per frame.
pub fn show(app: &mut SolveApp, ctx: &egui::Context) {
    let Some(mut card) = CARD.with(|c| c.borrow_mut().take()) else { return };
    if card.document != app.session.document_id {
        CARD.with(|c| *c.borrow_mut() = Some(card));
        return;
    }
    let keep = crate::manufacture_window::in_shop_unit(app, |app| draw(app, ctx, &mut card));
    if keep {
        CARD.with(|c| *c.borrow_mut() = Some(card));
    }
}

/// The card; `false` once it is closed.
fn draw(app: &mut SolveApp, ctx: &egui::Context, card: &mut Card) -> bool {
    // The answer in first, so a change made while it ran starts its read this frame.
    poll(card, false);
    refresh(app, card);
    let measuring = card.job.is_some();
    if measuring {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
    let unit = crate::length_input::unit(&app.session.doc).to_string();
    let len = |mm: f64| format_length(mm, &unit, PLACES);
    let setup_name = card.setup.as_ref().and_then(|id| app.session.doc.manufacture.setup(id)).map(|s| s.name.clone());
    let title = tr!("cmd.cam.inspect.min_radius").to_string();
    let (pivot, at) = crate::shell::floating_editor_anchor(app, ctx);
    let mut hovered = None;
    let mut lit = card.lit;
    let (closed, action) = ui_kit::Window::new(egui::Id::unique("sc_cam_min_radius"), "fillet", &title)
        .placed(pivot, at)
        .actions("", tr!("ui.close"), None)
        .show(ctx, true, |ui| {
            if measuring {
                ui_kit::text(ui, tr!("ui.cam.min_radius.measuring"), ui_kit::Text::Note("cam_min_radius_measuring"));
            }
            let reply = match &card.reply {
                Ok(Value::Null) => return,
                Ok(v) => v,
                Err(e) => {
                    ui_kit::text(ui, e, ui_kit::Text::Error("cam_min_radius_error"));
                    return;
                }
            };
            // The setup's name only when its own part was measured.
            let of = setup_name
                .as_deref()
                .filter(|_| reply["setup_part"].as_bool() == Some(true))
                .map_or_else(|| tr!("ui.cam.min_radius.shown_bodies").to_string(), str::to_string);
            ui_kit::text(ui, &tr!("ui.cam.min_radius.of", what = &of), ui_kit::Text::Note("cam_min_radius_of"));
            let mut row = |ui: &mut egui::Ui, which: Row, text: &str, tip: &str, kind: ui_kit::Text<'_>| {
                ui.horizontal(|ui| {
                    let on = lit == Some(which);
                    let eye = ui_kit::icon_label_button(
                        ui,
                        if on { tr!("ui.cam.min_radius.hide") } else { tr!("ui.cam.min_radius.show") },
                        "eye",
                        true,
                        false,
                    )
                    .on_hover_text(tr!("ui.cam.min_radius.show_tip"));
                    if eye.clicked() {
                        lit = if on { None } else { Some(which) };
                    }
                    let label = ui_kit::text(ui, text, kind).on_hover_text(tip);
                    if label.hovered() || eye.hovered() {
                        hovered = Some(which);
                    }
                });
            };
            match reply["minimum"]["radius_mm"].as_f64() {
                Some(r) => {
                    let count = reply["minimum"]["faces"].as_array().map_or(0, Vec::len);
                    ui_kit::heading_value(ui, tr!("ui.cam.min_radius.smallest"), Some(&format!("R {}", len(r))));
                    let fits = tr!("ui.cam.min_radius.fits", diameter = &len(2.0 * r));
                    ui_kit::text(ui, &fits, ui_kit::Text::Note("cam_min_radius_fits"));
                    row(
                        ui,
                        Row::Size(0),
                        &tr!("ui.cam.min_radius.on_faces", count = &count.to_string()),
                        tr!("ui.cam.min_radius.smallest_tip"),
                        ui_kit::Text::Cell,
                    );
                }
                None => {
                    ui_kit::heading_value(ui, tr!("ui.cam.min_radius.smallest"), Some(tr!("ui.cam.min_radius.none")));
                }
            }
            let sizes = reply["sizes"].as_array().cloned().unwrap_or_default();
            if sizes.len() > 1 {
                ui_kit::section(ui, "sc_cam_min_radius_sizes", tr!("ui.cam.min_radius.next_sizes"), true, |ui| {
                    for (i, s) in sizes.iter().enumerate().skip(1) {
                        let (Some(r), Some(n)) = (s["radius_mm"].as_f64(), s["faces"].as_array().map(Vec::len)) else { continue };
                        let text = tr!("ui.cam.min_radius.size_row", radius = &len(r), count = &n.to_string());
                        row(ui, Row::Size(i), &text, tr!("ui.cam.min_radius.size_tip"), ui_kit::Text::Cell);
                    }
                });
            }
            if let Some(r) = reply["smallest_hole"]["radius_mm"].as_f64() {
                let text = tr!("ui.cam.min_radius.hole_row", diameter = &len(2.0 * r));
                row(ui, Row::Hole, &text, tr!("ui.cam.min_radius.hole_tip"), ui_kit::Text::Cell);
            }
            let corners = reply["sharp_corners"].as_array().map_or(0, Vec::len);
            if corners > 0 {
                let text = tr!("ui.cam.min_radius.corners_row", count = &corners.to_string());
                row(ui, Row::Corners, &text, tr!("ui.cam.min_radius.corners_tip"), ui_kit::Text::Report("cam_min_radius_corners", true));
            } else if reply["sharp_corners_checked"].as_bool() == Some(true) {
                ui_kit::text(ui, tr!("ui.cam.min_radius.no_corners"), ui_kit::Text::Note("cam_min_radius_no_corners"));
            }
            let unchecked = reply["unchecked"].as_array().map_or(0, |v| v.iter().filter(|u| u["face"].is_u64()).count());
            if unchecked > 0 {
                ui_kit::text(
                    ui,
                    &tr!("ui.cam.min_radius.unchecked", count = &unchecked.to_string()),
                    ui_kit::Text::Report("cam_min_radius_unchecked", false),
                );
            }
        });
    card.lit = lit;
    card.hovered = hovered;
    if hovered.is_some() {
        ctx.request_repaint();
    }
    !(closed || action == ui_kit::Action::Cancel)
}

#[cfg(test)]
#[path = "manufacture_inspect_tests.rs"]
mod tests;
