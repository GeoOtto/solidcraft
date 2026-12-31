//! The operation form's Tool row: one list with the job's tools, then every tool in the shop's
//! libraries, the setup's machine's first, and a find box over all of them. Nobody imports a tool
//! or picks a library before a toolpath; a shop tool joins the job when it is picked (George,
//! 2026-12-23).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde_json::Value;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::manufacture::Manufacture;
use solidcraft_engine::doc::manufacture::model::{Machine, Tool};

use crate::manufacture_operation_form::{OperationForm, StrategyChoice, is_code, starting_tool, tool_apart, tool_label, tools_for};
use crate::manufacture_tool_shelf::{self as shelf, ShopTool};
use crate::manufacture_tools::list;
use crate::ui_kit;

/// The most shop tools listed at once: the find box reaches the rest.
const LISTED: usize = 80;

/// What was picked in the row.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Picked {
    /// One of the job's tools, by id.
    Job(String),
    /// A shop tool that is not in the job, linked to its library.
    Shop(Value),
    /// One of those, to take and open in its own form.
    Edit(Box<Picked>),
}

/// The row's list, as typed and shown.
#[derive(Clone, Debug, Default)]
pub(crate) struct ToolRow {
    pub(crate) find: String,
    /// Whether the list was open last frame: the find box takes the keyboard as it opens.
    open: bool,
    /// How many lines the open list had last frame: it is measured again when more come in.
    lines: usize,
    /// Whether the find box is to have the keyboard, until it has it in a list on screen.
    focus: bool,
    /// The shop tools found last, kept until something they depend on changes.
    found: Option<Found>,
}

/// The shop tools the open list shows: looking through every library each frame is slow on a
/// laptop.
#[derive(Clone, Debug)]
struct Found {
    /// What was looked through and for.
    shop: Arc<Vec<ShopTool>>,
    find: String,
    unit: String,
    strategy: StrategyChoice,
    machine: Option<String>,
    job: Vec<String>,
    /// The drill cart's library, whose tools come first; empty: none.
    cart: String,
    /// The first [`LISTED`], with their [`shelf::rank`], and how many more there are.
    tools: Vec<(u8, ShopTool)>,
    left: usize,
}

impl Found {
    fn look(
        shop: &Arc<Vec<ShopTool>>,
        find: &str,
        doc: &Document,
        p: &Manufacture,
        machine: Option<&Machine>,
        strategy: StrategyChoice,
        cart: &str,
    ) -> Found {
        let mut all = offered(shop, p, machine, strategy, |t| found(doc, t, find));
        all.sort_by_key(|(_, t)| !in_cart(t, cart));
        all.sort_by_key(|(_, t)| !is_code(doc, &t.tool, find));
        Found {
            left: all.len().saturating_sub(LISTED),
            tools: all.into_iter().take(LISTED).map(|(rank, t)| (rank, t.clone())).collect(),
            shop: Arc::clone(shop),
            find: find.to_string(),
            unit: crate::length_input::unit(doc).to_string(),
            strategy,
            machine: machine.map(|m| m.id.clone()),
            job: p.tools.iter().map(|t| t.id.clone()).collect(),
            cart: cart.to_string(),
        }
    }

    /// Whether looking again would find the same.
    fn holds(
        &self,
        shop: &Arc<Vec<ShopTool>>,
        find: &str,
        doc: &Document,
        p: &Manufacture,
        machine: Option<&Machine>,
        strategy: StrategyChoice,
    ) -> bool {
        Arc::ptr_eq(&self.shop, shop)
            && self.find == find
            && self.unit == crate::length_input::unit(doc)
            && self.strategy == strategy
            && self.machine.as_deref() == machine.map(|m| m.id.as_str())
            && self.job.iter().map(String::as_str).eq(p.tools.iter().map(|t| t.id.as_str()))
    }
}

/// Whether the tool is on the drill cart, the library `cart`.
pub(crate) fn in_cart(t: &ShopTool, cart: &str) -> bool {
    !cart.is_empty() && t.library == cart
}

/// Whether the find box's words are in the shop tool, or are its code.
fn found(doc: &Document, t: &ShopTool, find: &str) -> bool {
    list::finds(doc, &t.record, find) || is_code(doc, &t.tool, find)
}

/// The tool's label, with what tells it from the others where `alike` has more than one of it.
fn told_apart(doc: &Document, tool: &Tool, alike: &BTreeMap<String, usize>) -> String {
    let label = tool_label(doc, tool);
    let more = if alike.get(&label).is_some_and(|n| *n > 1) { tool_apart(doc, tool) } else { String::new() };
    if more.is_empty() { label } else { format!("{label}  {more}") }
}

/// The shop tools `strategy` may use that are not in the job, with their [`shelf::rank`]: the
/// setup's machine's first, in each the ones suited to the strategy first, then by T number. A
/// tool copied to a second library is there once.
pub(crate) fn offered<'a>(
    shop: &'a [ShopTool],
    job: &Manufacture,
    machine: Option<&Machine>,
    strategy: StrategyChoice,
    keep: impl Fn(&ShopTool) -> bool,
) -> Vec<(u8, &'a ShopTool)> {
    let mut out: Vec<(u8, &ShopTool)> = shop
        .iter()
        .filter(|t| strategy.takes_tool(&t.tool) && job.tool(&t.tool.id).is_none() && keep(t))
        .map(|t| (shelf::rank(&t.library, machine), t))
        .collect();
    out.sort_by_key(|(rank, t)| (*rank == shelf::OTHER, !strategy.suits(&t.tool), *rank, t.tool.number));
    let mut seen = BTreeSet::new();
    out.retain(|(_, t)| seen.insert(t.tool.id.as_str()));
    out
}

/// The Tool row; what was picked in it. With no tool yet, the job's first suited one is taken, so
/// the form opens filled in; a job with none it can start on says to pick one.
pub(crate) fn row(ui: &mut egui::Ui, doc: &Document, p: &Manufacture, form: &mut OperationForm, strategy: StrategyChoice) -> Option<Picked> {
    let (suited, others) = tools_for(p, &form.setup, strategy);
    let current = suited.iter().chain(&others).find(|t| t.id == form.tool);
    let shown = current.map_or_else(|| crate::manufacture_operation_layout::no_tool_word(strategy).to_string(), |t| tool_label(doc, t));
    // Both of its units read in a narrow panel too: the box starts nearer to its label there.
    let beside = ui_kit::row_height() + solidcraft_theme::Tokens::get().space_8;
    let room = ui_kit::ContentWidth::dropdown(ui, &[&shown]) + if current.is_some() { beside } else { 0.0 };
    ui_kit::with_control_room(ui, room, |ui| tool_box(ui, doc, p, form, strategy, current.copied(), &shown, (&suited, &others)))
}

/// A tool's label without its size in the other unit, which stands in brackets.
fn own_size(label: &str) -> String {
    match label.split_once(" [").and_then(|(before, rest)| Some((before, rest.split_once(']')?.1))) {
        Some((before, after)) => format!("{before}{after}"),
        None => label.to_owned(),
    }
}

#[allow(clippy::too_many_arguments)]
fn tool_box(
    ui: &mut egui::Ui,
    doc: &Document,
    p: &Manufacture,
    form: &mut OperationForm,
    strategy: StrategyChoice,
    current: Option<&Tool>,
    shown: &str,
    (suited, others): (&[&Tool], &[&Tool]),
) -> Option<Picked> {
    let machine = crate::manufacture_start_tool::machine_of(p, &form.setup);
    let (tools, reading) = (form.library.tools.clone(), form.library.reading());
    let cart = if strategy == StrategyChoice::Drill { form.shop.as_ref().map(|s| s.drill_cart.clone()).unwrap_or_default() } else { String::new() };
    let mut state = std::mem::take(&mut form.tool_row);
    let was_open = std::mem::take(&mut state.open);
    let lines_before = std::mem::take(&mut state.lines);
    let mut picked = None;
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam_op_tip_tool"), |ui| {
        ui_kit::row(ui, tr!("ui.cam_op_tool"), |ui| {
            // Beside the box, the pencil of the tool in it: its own form, without opening the list.
            if let Some(tool) = current {
                let room = ui.available_rect_before_wrap();
                let side = ui_kit::row_height();
                let at = egui::Rect::from_min_size(egui::pos2(room.right() - side, room.center().y - side / 2.0), egui::Vec2::splat(side));
                let pencil = ui.push_id("cam_op_tool_row_edit", |ui| ui_kit::quiet_icon_button_at(ui, at, "edit", tr!("ui.cam_op_tool_edit"))).inner;
                solidcraft_ui_registry::publish_target("cam:op-tool-edit", pencil.rect);
                if pencil.clicked() {
                    picked = Some(Picked::Edit(Box::new(Picked::Job(tool.id.clone()))));
                }
                list::tip(pencil, tr!("ui.cam_op_tip_tool_edit"));
                ui.set_max_width((room.width() - side - solidcraft_theme::Tokens::get().space_8).max(side));
            }
            // Too narrow for both sizes: the tool's own one whole, never half a number.
            let own = current.filter(|_| ui.available_width() < ui_kit::ContentWidth::dropdown(ui, &[shown])).map(|_| own_size(shown));
            let words = own.as_deref().unwrap_or(shown);
            let combo = ui_kit::dropdown_menu_with_close_behavior(ui, "cam_op_tool", words, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                state.open = true;
                if !was_open {
                    state.find.clear();
                    state.focus = true;
                }
                let find = ui_kit::menu_search(ui, egui::Id::unique("cam_op_tool_find"), &mut state.find, tr!("ui.cam_tools_find_hint"));
                if state.focus {
                    // Measuring the list takes the keyboard from it.
                    if find.has_focus() && !ui.is_sizing_pass() {
                        state.focus = false;
                    } else {
                        find.request_focus();
                        ui.ctx().request_repaint();
                    }
                }
                // Enter in the find box takes the first tool found; the form behind doesn't save.
                let enter = crate::manufacture_operation_form::enter_pressed(ui) && !state.find.trim().is_empty();
                let mut first = None;
                let mut lines = 0;
                let mut group = |ui: &mut egui::Ui, heading: &str, id: &str, rows: Vec<(&Tool, String, Option<String>, Picked)>| {
                    if rows.is_empty() {
                        return;
                    }
                    ui_kit::text(ui, heading, ui_kit::Text::Note(id));
                    lines += rows.len();
                    for (tool, label, hover, what) in rows {
                        let (response, pencil) = crate::manufacture_operation_form::tool_choice(ui, tool.id == form.tool, tool, label);
                        let clicked = response.clicked();
                        if let Some(words) = hover {
                            list::tip(response, &words);
                        }
                        first.get_or_insert_with(|| what.clone());
                        let edit = pencil.clicked();
                        list::tip(pencil, tr!("ui.cam_op_tip_tool_edit"));
                        if edit {
                            picked = Some(Picked::Edit(Box::new(what)));
                        } else if clicked {
                            picked = Some(what);
                        }
                    }
                };
                let kept = state.found.take().filter(|f| f.cart == cart && f.holds(&tools, &state.find, doc, p, machine, strategy));
                let shop = kept.unwrap_or_else(|| Found::look(&tools, &state.find, doc, p, machine, strategy, &cart));
                // The same number and code more than once: each says what tells it apart.
                let mut alike: BTreeMap<String, usize> = BTreeMap::new();
                for t in suited.iter().chain(others).copied().chain(shop.tools.iter().map(|(_, t)| &t.tool)) {
                    *alike.entry(tool_label(doc, t)).or_default() += 1;
                }
                let its = |t: &Tool| is_code(doc, t, &state.find) || serde_json::to_value(t).is_ok_and(|v| list::finds(doc, &v, &state.find));
                for (heading, id, tools) in
                    [(tr!("ui.cam_op_tools_suited"), "cam_op_tools_suited", suited), (tr!("ui.cam_op_tools_other"), "cam_op_tools_other", others)]
                {
                    let mut shown: Vec<&Tool> = tools.iter().copied().filter(|t| its(t)).collect();
                    shown.sort_by_key(|t| !is_code(doc, t, &state.find));
                    let row = |t: &'_ Tool| (told_apart(doc, t, &alike), Picked::Job(t.id.clone()));
                    let rows = shown.into_iter().map(|t| (t, row(t))).map(|(t, (label, what))| (t, label, None, what)).collect();
                    group(ui, heading, id, rows);
                }
                let left = shop.left;
                let (on_cart, others): (Vec<_>, Vec<_>) = shop.tools.iter().partition(|(_, t)| in_cart(t, &cart));
                let (its, rest): (Vec<_>, Vec<_>) = others.into_iter().partition(|(rank, _)| *rank != shelf::OTHER);
                let rows = |tools: Vec<&(u8, ShopTool)>| {
                    let row = |(_, t): &(u8, ShopTool)| {
                        let hover = format!("{}\n{}", list::name_of(&t.record), t.shown);
                        let linked = crate::manufacture_tool_picker::linked(&t.record, &t.library);
                        (t.tool.clone(), format!("{}  ({})", told_apart(doc, &t.tool, &alike), t.shown), hover, linked)
                    };
                    tools.into_iter().map(row).collect::<Vec<_>>()
                };
                let machines = machine
                    .map(|m| tr!("ui.cam_op_tools_machine", machine = solidcraft_engine::cmd::machine_shown_name(&m.id, &m.name)).to_string())
                    .unwrap_or_default();
                for (heading, id, tools) in [
                    (tr!("ui.cam_op_tools_cart"), "cam_op_tools_cart", rows(on_cart)),
                    (machines.as_str(), "cam_op_tools_machine", rows(its)),
                    (tr!("ui.cam_op_tools_shop"), "cam_op_tools_shop", rows(rest)),
                ] {
                    let rows = tools.iter().map(|(t, label, hover, v)| (t, label.clone(), Some(hover.clone()), Picked::Shop(v.clone()))).collect();
                    group(ui, heading, id, rows);
                }
                state.found = Some(shop);
                if left > 0 {
                    ui_kit::text(ui, &tr!("ui.cam_op_tools_more", count = &left.to_string()), ui_kit::Text::Note("cam_op_tools_more"));
                }
                state.lines = lines;
                if first.is_none() || reading {
                    let words = match (reading, state.find.trim().is_empty()) {
                        (true, _) => tr!("ui.cam_tools_pick_reading"),
                        (false, false) => tr!("ui.cam_op_tools_none_found"),
                        (false, true) if strategy.is_probe() => tr!("ui.cam_op_no_probes"),
                        (false, true) => tr!("ui.cam_op_tools_none"),
                    };
                    ui_kit::text(ui, words, ui_kit::Text::Note("cam_op_tools_none"));
                }
                if enter {
                    picked = picked.take().or(first);
                }
                if picked.is_some() {
                    ui.close();
                }
            });
            // The libraries came in, or less is asked for: a list that was short grows.
            if was_open && state.open && state.lines > lines_before {
                ui_kit::measure_dropdown_again(ui, "cam_op_tool");
                state.focus = true;
            }
            solidcraft_ui_registry::publish_target("cam:op-tool", combo.rect);
            if own.is_some() { list::tip(combo, shown) } else { combo }
        })
    });
    form.tool_row = state;
    match picked {
        Some(Picked::Job(id)) if id == form.tool => None,
        None if current.is_none() => starting_tool(strategy, suited, others).map(|t| Picked::Job(t.id.clone())),
        other => other,
    }
}

#[cfg(test)]
#[path = "manufacture_tool_choice_tests.rs"]
mod tests;
