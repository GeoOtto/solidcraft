//! The Manufacture tab's INSPECT > Print Callouts card (cam-plan "Print callouts onto the
//! model", piece 2 screen): every balloon of a print put on the model, as printed, with
//! **Accept** and **Leave off** (George's words, via Iggy 2026-12-20).
//!
//! - Accept turns the row's "(from print, not OK'd)" note into a toleranced dimension
//!   (`print.accept`). A row the model is outside of shows both values and asks "Accept anyway",
//!   by itself; a row more than one size fits shows each size to pick; a row with no tolerance on
//!   the print or its title block takes a typed ±.
//! - Accept all takes only the rows that fit inside their limits with one size.
//! - Leave off takes the row's note away and keeps it off (`print.leave_off`).
//! - Hovering a row lights the faces it was matched to.
//! - **Read print** picks the part's print PDF and reads it onto the model (`print.read`): every
//!   row comes on waiting for a person.
//!
//! The list is read again (`print.rows`, read only) whenever the design changes.

use std::cell::RefCell;
use std::collections::HashMap;

use serde_json::{Value, json};
use solidcraft_engine::Sel;
use solidcraft_engine::doc::display_units::{format_length, unit_scale};
use solidcraft_kernel::api::record::Vec3;

use crate::{SolveApp, ui_kit};

/// The ribbon command this file answers.
pub const PRINT_ROWS: &str = "print.rows";
const ACCEPT: &str = "print.accept";
const LEAVE_OFF: &str = "print.leave_off";
const READ: &str = "print.read";
/// How far past a limit a size still counts as inside, mm (as the engine's check).
const LIMIT_SLACK_MM: f64 = 1e-5;
/// Decimal places sizes are shown to, in the shop's unit.
const PLACES: u8 = 4;

/// The open card.
struct Card {
    document: String,
    /// The model revision the list was read on.
    read: u64,
    reply: Result<Value, String>,
    /// Typed ± per (plane, balloon), in the shop's unit.
    typed: HashMap<(u64, u64), String>,
    /// An outside row whose "Accept anyway" is showing.
    asking: Option<(u64, u64, Option<usize>)>,
    /// The faces of the row under the pointer last frame.
    hovered: Vec<Sel>,
}

thread_local! {
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
}

/// Whether `id` is this file's command.
pub fn handles(id: &str) -> bool {
    id == PRINT_ROWS
}

/// A ribbon click: opens the card, or closes it when open.
pub fn start(app: &mut SolveApp, _id: &str) {
    if open(app) {
        close(app);
        return;
    }
    let mut card = Card {
        document: app.session.document_id.clone(),
        read: u64::MAX,
        reply: Ok(Value::Null),
        typed: HashMap::new(),
        asking: None,
        hovered: Vec::new(),
    };
    refresh(app, &mut card);
    CARD.with(|c| *c.borrow_mut() = Some(card));
}

/// Whether the card is open on the open design.
pub fn open(app: &SolveApp) -> bool {
    CARD.with(|c| c.borrow().as_ref().is_some_and(|k| k.document == app.session.document_id))
}

/// Closes the card.
pub fn close(_app: &mut SolveApp) {
    CARD.with(|c| *c.borrow_mut() = None);
}

fn refresh(app: &mut SolveApp, card: &mut Card) {
    if card.read == app.session.revision {
        return;
    }
    card.read = app.session.revision;
    card.reply = app.run(PRINT_ROWS, json!({})).map_err(|e| e.to_string());
}

/// Does the card light anything now?
pub(crate) fn lights(app: &SolveApp) -> bool {
    CARD.with(|c| c.borrow().as_ref().is_some_and(|k| k.document == app.session.document_id && !k.hovered.is_empty()))
}

/// The faces of the row under the pointer.
pub(crate) fn highlighted(app: &SolveApp) -> Vec<Sel> {
    CARD.with(|c| {
        c.borrow()
            .as_ref()
            .filter(|k| k.document == app.session.document_id && k.read == app.session.revision)
            .map_or_else(Vec::new, |k| k.hovered.clone())
    })
}

fn faces(size: &Value) -> Vec<Sel> {
    size["faces"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            Some(Sel::Face {
                body: f["body"].as_str()?.to_string(),
                index: usize::try_from(f["index"].as_u64()?).ok()?,
                point: Vec3::new(0.0, 0.0, 0.0),
            })
        })
        .collect()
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

/// What a click in the card asks for, run after the card is drawn.
enum Ask {
    Accept { plane: u64, row: Value },
    AcceptAll { plane: u64 },
    LeaveOff { plane: u64, number: u64 },
    ReadPrint,
}

/// The card; `false` once it is closed.
fn draw(app: &mut SolveApp, ctx: &egui::Context, card: &mut Card) -> bool {
    refresh(app, card);
    let unit = crate::length_input::unit(&app.session.doc).to_string();
    let len = |mm: f64| format_length(mm, &unit, PLACES);
    let title = tr!("cmd.print_rows").to_string();
    let (pivot, at) = crate::shell::floating_editor_anchor(app, ctx);
    let mut hovered: Vec<Sel> = Vec::new();
    let mut ask: Option<Ask> = None;
    let typed = &mut card.typed;
    let asking = &mut card.asking;
    let (closed, action) = ui_kit::Window::new(egui::Id::unique("sc_print_rows"), "measure", &title)
        .placed(pivot, at)
        .actions("", tr!("ui.close"), None)
        .show(ctx, true, |ui| {
            if ui_kit::button(ui, tr!("ui.print_rows.read"), ui_kit::Button::Enabled(true)).on_hover_text(tr!("ui.print_rows.read_tip")).clicked() {
                ask = Some(Ask::ReadPrint);
            }
            let reply = match &card.reply {
                Ok(v) => v,
                Err(e) => {
                    ui_kit::text(ui, e, ui_kit::Text::Error("print_rows_error"));
                    return;
                }
            };
            let prints = reply["prints"].as_array().cloned().unwrap_or_default();
            if prints.is_empty() {
                ui_kit::text(ui, tr!("ui.print_rows.none"), ui_kit::Text::Note("print_rows_none"));
                return;
            }
            for print in &prints {
                let Some(plane) = print["plane"].as_u64() else { continue };
                let name = print["name"].as_str().unwrap_or_default();
                ui_kit::section(ui, ("sc_print_rows_print", plane), name, true, |ui| {
                    let confirmed = print["confirmed"].as_u64().unwrap_or(0);
                    let label = tr!("ui.print_rows.accept_all", count = &confirmed.to_string());
                    if ui_kit::button(ui, label, ui_kit::Button::Enabled(confirmed > 0)).on_hover_text(tr!("ui.print_rows.accept_all_tip")).clicked()
                    {
                        ask = Some(Ask::AcceptAll { plane });
                    }
                    for row in print["rows"].as_array().into_iter().flatten() {
                        let Some(number) = row["number"].as_u64() else { continue };
                        let response = ui.horizontal_wrapped(|ui| {
                            ui_kit::text(ui, &format!("F{number}"), ui_kit::Text::Value("print_rows_balloon", true));
                            ui_kit::text(ui, row["text"].as_str().unwrap_or_default(), ui_kit::Text::Cell);
                            row_actions(ui, row, plane, number, &len, &unit, typed, asking, &mut ask);
                        });
                        if response.response.hovered() || ui.rect_contains_pointer(response.response.rect) {
                            hovered = row["sizes"].as_array().and_then(|s| s.first()).map(faces).unwrap_or_default();
                        }
                    }
                });
            }
        });
    let was = !card.hovered.is_empty();
    card.hovered = hovered;
    if was || !card.hovered.is_empty() {
        ctx.request_repaint();
    }
    if let Some(ask) = ask {
        run_ask(app, card, ask);
    }
    !(closed || action == ui_kit::Action::Cancel)
}

/// The row's state, and its buttons while it waits.
#[allow(clippy::too_many_arguments)]
fn row_actions(
    ui: &mut egui::Ui,
    row: &Value,
    plane: u64,
    number: u64,
    len: &dyn Fn(f64) -> String,
    unit: &str,
    typed: &mut HashMap<(u64, u64), String>,
    asking: &mut Option<(u64, u64, Option<usize>)>,
    ask: &mut Option<Ask>,
) {
    match row["state"].as_str() {
        Some("accepted") => {
            ui_kit::text(ui, tr!("ui.print_rows.accepted"), ui_kit::Text::Note("print_rows_accepted"));
            return;
        }
        Some("not_on_model") => {
            let why = row["why"].as_str().unwrap_or_default();
            ui_kit::text(ui, &tr!("ui.print_rows.not_on_model", why = why), ui_kit::Text::Note("print_rows_off"));
            // A row matched to the model (its note or dimension was deleted) can be accepted again.
            if row["sizes"].as_array().is_none_or(Vec::is_empty) {
                return;
            }
        }
        Some("left_off") => {
            ui_kit::text(ui, tr!("ui.print_rows.left_off"), ui_kit::Text::Note("print_rows_left_off"));
        }
        _ => {}
    }
    let sizes = row["sizes"].as_array().cloned().unwrap_or_default();
    let model = sizes.first().and_then(|s| s["model_mm"].as_f64());
    let status = row["status"].as_str().unwrap_or_default();
    let has_tolerance = row["tolerance_from"].is_string();
    let key = (plane, number);
    // A typed ± when the print gives none.
    let mut tolerance = None;
    if !has_tolerance && !sizes.is_empty() {
        let text = typed.entry(key).or_default();
        ui.allocate_ui(egui::vec2(80.0, ui.spacing().interact_size.y), |ui| {
            ui_kit::text_field_tip(ui, text, "±", tr!("ui.print_rows.typed_tip"));
        });
        tolerance = text.trim().trim_start_matches('±').parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0).map(|v| v / unit_scale(unit).0);
    }
    let mut accept = |pick: Option<usize>, outside_ok: bool| {
        let mut r = json!({"number": number, "outside_ok": outside_ok});
        if let Some(k) = pick {
            r["pick"] = json!(k);
        }
        if let Some(t) = tolerance {
            r["plus_mm"] = json!(t);
            r["minus_mm"] = json!(t);
        }
        *ask = Some(Ask::Accept { plane, row: r });
    };
    let ready = has_tolerance || tolerance.is_some();
    let print = row["print_mm"].as_f64();
    // Outside the print's limits: both values, and a second press "Accept anyway", sent alone.
    // True when "Accept anyway" is pressed.
    let mut outside = |ui: &mut egui::Ui, pick: Option<usize>, mm: Option<f64>, label: String| -> bool {
        let text = tr!("ui.print_rows.outside", model = &mm.map(len).unwrap_or_default(), print = &print.map(len).unwrap_or_default());
        ui_kit::text(ui, &text, ui_kit::Text::Report("print_rows_outside", true));
        if *asking == Some((plane, number, pick)) {
            if ui_kit::button(ui, tr!("ui.print_rows.accept_anyway"), ui_kit::Button::Enabled(ready))
                .on_hover_text(tr!("ui.print_rows.accept_anyway_tip"))
                .clicked()
            {
                *asking = None;
                return true;
            }
        } else if ui_kit::button(ui, label, ui_kit::Button::Enabled(ready)).clicked() {
            *asking = Some((plane, number, pick));
        }
        false
    };
    match status {
        "outside" => {
            if outside(ui, None, model, tr!("ui.print_rows.accept").to_string()) {
                accept(None, true);
            }
        }
        "several" => {
            ui_kit::text(ui, tr!("ui.print_rows.pick"), ui_kit::Text::Note("print_rows_pick"));
            let limits = match (print, row["upper_mm"].as_f64(), row["lower_mm"].as_f64()) {
                (Some(n), Some(u), Some(l)) => Some((n + l, n + u)),
                _ => None,
            };
            for (k, size) in sizes.iter().enumerate() {
                let Some(mm) = size["model_mm"].as_f64() else { continue };
                let label = tr!("ui.print_rows.use", size = &len(mm)).to_string();
                if limits.is_some_and(|(lo, hi)| mm < lo - LIMIT_SLACK_MM || mm > hi + LIMIT_SLACK_MM) {
                    if outside(ui, Some(k), Some(mm), label) {
                        accept(Some(k), true);
                    }
                } else if ui_kit::button(ui, label, ui_kit::Button::Enabled(ready)).clicked() {
                    accept(Some(k), false);
                }
            }
        }
        _ => {
            if let Some(m) = model {
                ui_kit::text(ui, &tr!("ui.print_rows.model", model = &len(m)), ui_kit::Text::Note("print_rows_model"));
            }
            if ui_kit::button(ui, tr!("ui.print_rows.accept"), ui_kit::Button::Enabled(ready && !sizes.is_empty())).clicked() {
                accept(None, false);
            }
        }
    }
    if row["state"].as_str() == Some("waiting") && ui_kit::button(ui, tr!("ui.print_rows.leave_off"), ui_kit::Button::Small).clicked() {
        *ask = Some(Ask::LeaveOff { plane, number });
    }
}

fn run_ask(app: &mut SolveApp, card: &mut Card, ask: Ask) {
    let reply = match ask {
        Ask::ReadPrint => {
            app.pick_file(tr!("ui.print_rows.read"), &["pdf"], |app, path| {
                if let Some(path) = path {
                    read_print(app, &path);
                }
            });
            return;
        }
        Ask::Accept { plane, row } => app.run(ACCEPT, json!({"plane": plane, "rows": [row]})),
        Ask::AcceptAll { plane } => app.run(ACCEPT, json!({"plane": plane, "confirmed": true})),
        Ask::LeaveOff { plane, number } => app.run(LEAVE_OFF, json!({"plane": plane, "rows": [number]})),
    };
    match reply {
        Err(e) => app.set_status(e, true),
        Ok(v) => {
            // A row that stayed as it was says why, in the status line.
            if let Some(left) = v["left"].as_array().and_then(|l| l.first()) {
                let text = tr!("ui.print_rows.not_done", number = &left["number"].to_string(), why = left["why"].as_str().unwrap_or_default());
                app.set_status(text, true);
            }
        }
    }
    card.read = u64::MAX;
    refresh(app, card);
}

/// Reads the print at `path` onto the model and says what came of it in the status line; the
/// card reads the list again on the next frame (the design changed).
fn read_print(app: &mut SolveApp, path: &str) {
    match app.run(READ, json!({ "path": path })) {
        Err(e) => app.set_status(e, true),
        Ok(v) => {
            let mut text = tr!(
                "ui.print_rows.read_done",
                file = v["file"].as_str().unwrap_or_default(),
                count = &v["callouts_read"].to_string(),
                waiting = &v["notes"].to_string()
            )
            .to_string();
            if v["scan_pages"].as_array().is_some_and(|p| !p.is_empty()) {
                text.push(' ');
                text.push_str(tr!("ui.print_rows.read_scan"));
            }
            // The text carries the file's name: shown as built.
            app.set_localized_status(text, false);
        }
    }
}

#[cfg(test)]
#[path = "manufacture_print_rows_tests.rs"]
mod tests;
