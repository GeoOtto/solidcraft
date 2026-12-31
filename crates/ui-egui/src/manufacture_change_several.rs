//! Changing the tool, the speeds and feeds or the coolant of several picked toolpaths at once. A box
//! shows what they all have, or that they differ; only a box somebody changed is written, so the rest
//! of each toolpath stays its own. A tool a toolpath isn't run with leaves that one's tool, speeds and
//! feeds as they are, and the form says so. The whole change is one undo.
//!
//! What the change comes to is worked out on a copy of the design by the commands Save runs, so the
//! boxes, the refusals and the saved values can't disagree.

use serde_json::{Value, json};
use solidcraft_cam_library::linked::per_rev_kind;
use solidcraft_engine::Session;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind as ValueKind;
use solidcraft_engine::doc::manufacture::is_manual_nc;
use solidcraft_engine::doc::manufacture::model::{FeedField, FeedFrom, Operation, Tool, ToolKind};

use crate::SolveApp;
use crate::length_input;
use crate::manufacture_operation_form::{
    COOLANTS, EnterDoes, OperationForm, StrategyChoice, coolants, enter_does, enter_pressed, mm_per_min, shown_rpm, tool_label, trim_number,
};
use crate::manufacture_operation_layout::picture;
use crate::ui_kit;

const UPDATE: &str = "cam.operation.update";

/// What was typed or picked; `None` leaves each toolpath's own.
#[derive(Clone, Debug, Default, PartialEq)]
struct Typed {
    /// A tool of the job, by its id.
    tool: Option<String>,
    rpm: Option<String>,
    /// The surface speed: each toolpath's spindle speed is worked out from its own tool's size.
    surface: Option<String>,
    feed: Option<String>,
    /// The feed for each tooth, or for each turn of a drill.
    chip: Option<String>,
    plunge: Option<String>,
    coolant: Option<usize>,
}

/// One picked toolpath as the change leaves it.
#[derive(Clone, Debug, PartialEq)]
struct After {
    op: Operation,
    strategy: Option<StrategyChoice>,
    tool: Option<Tool>,
    /// Why it keeps its own tool, speeds and feeds.
    keeps: Option<String>,
    /// Its new tool has no speeds and feeds to bring, so it goes on with the ones it had.
    old_speeds: bool,
}

/// What Save runs, and what it comes to.
#[derive(Clone, Debug, Default)]
struct Outcome {
    steps: Vec<(&'static str, Value)>,
    after: Vec<After>,
    /// A box that can't be read, or a value that is refused.
    error: Option<String>,
}

/// The open form.
#[derive(Clone, Debug, Default)]
pub struct ChangeForm {
    ops: Vec<String>,
    typed: Typed,
    /// The design's revision and the boxes `outcome` was worked out for.
    asked: Option<(u64, Typed)>,
    outcome: Outcome,
    /// Where the form was last drawn, and what had the keyboard then: Enter saves only from its own boxes.
    area: Option<egui::Rect>,
    focus: Option<egui::Id>,
}

impl ChangeForm {
    pub(crate) fn new(ops: Vec<String>) -> Self {
        Self { ops, ..Self::default() }
    }

    /// The form without the toolpaths that are gone; `None` when none is left.
    pub(crate) fn kept(mut self, doc: &Document) -> Option<Self> {
        self.ops.retain(|id| doc.manufacture.find_operation(id).is_some());
        (!self.ops.is_empty()).then_some(self)
    }

    pub(crate) fn title(&self) -> String {
        tr!("ui.cam_several_title", count = &self.ops.len().to_string()).to_string()
    }

    fn work_out(&mut self, app: &SolveApp) {
        let asked = (app.session.work_revision(), self.typed.clone());
        if self.asked.as_ref() != Some(&asked) {
            self.outcome = outcome(&app.session, &self.ops, &self.typed, app.preferences.cam_tool_library.trim());
            self.asked = Some(asked);
        }
    }
}

/// mm for each shown length unit, and m/min for each shown surface speed unit.
fn scales(doc: &Document) -> (f64, f64) {
    if length_input::unit(doc) == "in" { (25.4, 0.3048) } else { (1.0, 1.0) }
}

fn find(doc: &Document, id: &str) -> Option<Operation> {
    let (si, oi) = doc.manufacture.find_operation(id)?;
    doc.manufacture.setups.get(si)?.operations.get(oi).cloned()
}

/// `text` as a number above zero, or what to say about the box.
fn number(doc: &Document, label: &str, text: &str, kind: ValueKind) -> Result<f64, String> {
    let bad = || tr!("ui.cam_op_bad_value", field = label, reason = text.trim()).to_string();
    length_input::eval(doc, text, kind).ok().filter(|v| v.is_finite() && *v > 0.0).ok_or_else(bad)
}

/// How the feed box goes with a toolpath: a drill is fed by its plunge feed, a tap by its pitch.
fn feed_of(after: &After) -> Option<f64> {
    if after.tool.as_ref().is_none_or(|t| t.kind == ToolKind::Tap) {
        return None;
    }
    Some(if after.strategy == Some(StrategyChoice::Drill) { after.op.plunge_feed } else { after.op.cutting_feed })
}

/// Whether the toolpath has speeds and feeds to change.
fn turns(after: &After) -> bool {
    after.strategy.is_some_and(|s| !s.is_probe()) && after.tool.is_some()
}

/// Runs a step on the copy; one that changes nothing is left out of `steps`.
fn step(copy: &mut Session, steps: &mut Vec<(&'static str, Value)>, params: Value) -> Result<(), String> {
    if params.as_object().is_none_or(|p| p.len() < 2) {
        return Ok(());
    }
    match copy.execute(UPDATE, &params) {
        Ok(_) => {
            steps.push((UPDATE, params));
            Ok(())
        }
        Err(e) => {
            let e = e.to_string();
            if e.contains("nothing to change") { Ok(()) } else { Err(crate::manufacture_window::shop_error(&e).to_owned()) }
        }
    }
}

/// The name a toolpath gets with its new tool, when the one it has is one the form made. `program` is
/// asked for once for all of them, and holds each new name for the next.
fn renamed(copy: &mut Session, program: &mut Option<Value>, op: &Operation, tool: &str) -> Option<String> {
    if program.is_none() {
        *program = Some(copy.execute("cam.program", &json!({})).ok()?["program"].take());
    }
    let program = program.as_mut()?;
    let mut form = OperationForm::edit(&copy.doc, program, &op.id)?;
    form.tool = tool.to_owned();
    form.read_dims(copy);
    form.name_by_default(&copy.doc, program);
    if form.name == op.name {
        return None;
    }
    let setups = program["setups"].as_array_mut().into_iter().flatten();
    let mut all = setups.filter_map(|s| s["operations"].as_array_mut()).flatten();
    if let Some(it) = all.find(|o| o["id"] == op.id.as_str()) {
        it["name"] = json!(form.name);
    }
    Some(form.name)
}

/// Whether all three of the toolpath's speeds and feeds are the app's own starting values: the shop
/// has no numbers for its tool and the tool none of its own. Not a tap's, whose feed goes by its pitch.
fn nothing_known(copy: &Session, id: &str) -> bool {
    let Some(now) = read(&copy.doc, id, None).filter(|now| now.tool.as_ref().is_some_and(|t| t.kind != ToolKind::Tap)) else { return false };
    let built_in = |field: FeedField| now.op.feeds_filled.iter().any(|f| f.field == field && matches!(f.from, FeedFrom::BuiltIn { .. }));
    [FeedField::SpindleRpm, FeedField::CuttingFeed, FeedField::PlungeFeed].into_iter().all(built_in)
}

/// Where the toolpath's `field` came from, as its own form says it: the picture of its mark, and the
/// words. `None` for a number somebody typed.
fn source(after: &After, field: FeedField) -> Option<(&'static str, String)> {
    let (icon, from, more) = match &after.op.feeds_filled.iter().find(|f| f.field == field)?.from {
        FeedFrom::ShopRow { row } => ("library", tr!("ui.cam_shop_feeds_table"), row.as_str()),
        FeedFrom::NearestDiameter { row, .. } => ("library", tr!("ui.cam_shop_feeds_nearest"), row.as_str()),
        FeedFrom::MaterialsFile { material } => ("library", tr!("ui.cam_shop_feeds_materials"), material.as_str()),
        FeedFrom::ToolPreset { name } => ("cam_tool", tr!("ui.cam_shop_feeds_preset"), name.as_str()),
        FeedFrom::BuiltIn { .. } => ("cam_tool", tr!("ui.cam_shop_feeds_built_in"), ""),
    };
    Some((icon, if more.trim().is_empty() { from.to_owned() } else { format!("{from}\n{more}") }))
}

fn outcome(session: &Session, ops: &[String], typed: &Typed, folder: &str) -> Outcome {
    let mut copy = session.scratch();
    let mut out = Outcome::default();
    let mut program = None;
    for id in ops {
        match one(&mut copy, &mut program, id, typed, folder, &mut out.steps) {
            Ok(after) => out.after.extend(after),
            Err(e) => {
                out.error.get_or_insert(e);
                // It is still listed, as it is.
                out.after.extend(read(&copy.doc, id, None));
            }
        }
    }
    out
}

fn read(doc: &Document, id: &str, keeps: Option<String>) -> Option<After> {
    let op = find(doc, id)?;
    let strategy = StrategyChoice::of_kind(&op.kind);
    let tool = doc.manufacture.tool(&op.tool).cloned();
    Some(After { op, strategy, tool, keeps, old_speeds: false })
}

/// Changes one toolpath on the copy, by the steps it adds to `steps`.
fn one(
    copy: &mut Session,
    program: &mut Option<Value>,
    id: &str,
    typed: &Typed,
    folder: &str,
    steps: &mut Vec<(&'static str, Value)>,
) -> Result<Option<After>, String> {
    let Some(was) = read(&copy.doc, id, None) else { return Ok(None) };
    if is_manual_nc(&was.op) {
        return Ok(Some(was));
    }
    let mut keeps = None;
    if let Some(new) = typed.tool.as_ref().filter(|t| **t != was.op.tool).and_then(|t| copy.doc.manufacture.tool(t)).cloned() {
        if was.strategy.is_some_and(|s| s.suits(&new)) {
            let mut p = json!({"operation": id, "tool": new.id});
            if let Some(name) = renamed(copy, program, &was.op, &new.id) {
                p["name"] = json!(name);
            }
            if !folder.is_empty() {
                p["feeds_folder"] = json!(folder);
                // The window never waits on the drive.
                p["feeds_folder_as_read"] = json!(true);
                p["fill"] = json!(["spindle_rpm", "cutting_feed", "plunge_feed"]);
            }
            let guessed = nothing_known(copy, id);
            keeps = step(copy, steps, p).err();
            if keeps.is_none() && !guessed && nothing_known(copy, id) {
                // A guess for the new tool is no better than what the toolpath was given. One that was
                // itself a guess went by the old tool's size, so there the new tool's own is the better.
                let own = json!({
                    "operation": id, "spindle_rpm": was.op.spindle_rpm, "cutting_feed": was.op.cutting_feed, "plunge_feed": was.op.plunge_feed,
                });
                step(copy, steps, own)?;
            }
        } else {
            let kind = was.strategy.map(StrategyChoice::label).unwrap_or_default();
            keeps = Some(tr!("ui.cam_several_not_run_with", kind = kind, tool = &tool_label(&copy.doc, &new)).to_string());
        }
    }
    let speeds_of = |op: &Operation| [op.spindle_rpm, op.cutting_feed, op.plunge_feed];
    let had = (was.op.tool.clone(), speeds_of(&was.op));
    let mut now = read(&copy.doc, id, keeps.clone()).unwrap_or(was);
    let old_speeds = turns(&now) && now.op.tool != had.0 && speeds_of(&now.op) == had.1 && typed.rpm.is_none() && typed.surface.is_none();
    let mut first = json!({"operation": id});
    if let Some(coolant) = typed.coolant.and_then(|i| COOLANTS.get(i)).filter(|_| turns(&now)) {
        first["coolant"] = json!(coolant);
    }
    // One the tool doesn't suit was run with other speeds and feeds than are typed for that tool.
    let speeds = keeps.is_none() && turns(&now);
    let (len, surf) = scales(&copy.doc);
    let diameter = now.tool.as_ref().map(|t| t.diameter).filter(|d| d.is_finite() && *d > 0.0);
    if let (Some(text), true) = (&typed.rpm, speeds) {
        first["spindle_rpm"] = json!(number(&copy.doc, tr!("ui.cam_op_spindle"), text, ValueKind::Unitless)?);
    } else if let (Some(text), true, Some(d)) = (&typed.surface, speeds, diameter) {
        let v = number(&copy.doc, tr!("ui.cam_op_row_speed"), text, ValueKind::Unitless)?;
        first["spindle_rpm"] = json!((v * surf * 1000.0 / (std::f64::consts::PI * d)).round());
    }
    step(copy, steps, first)?;
    now = read(&copy.doc, id, keeps.clone()).unwrap_or(now);
    // The feed for each tooth goes by the speed as it now is.
    let mut second = json!({"operation": id});
    if speeds && feed_of(&now).is_some() {
        let label = tr!("ui.cam_op_row_feed");
        let feed = if let Some(text) = &typed.feed {
            Some(number(&copy.doc, label, text, ValueKind::Unitless)? * len)
        } else if let Some(text) = &typed.chip {
            let load = number(&copy.doc, label, text, ValueKind::Unitless)? * len;
            teeth(&now).map(|teeth| load * teeth * now.op.spindle_rpm).filter(|f| *f > 0.0)
        } else {
            None
        };
        let drills = now.strategy == Some(StrategyChoice::Drill);
        if let Some(feed) = feed {
            second[if drills { "plunge_feed" } else { "cutting_feed" }] = json!(feed);
        }
        if let (Some(text), false) = (&typed.plunge, drills) {
            second["plunge_feed"] = json!(number(&copy.doc, tr!("ui.cam_op_row_plunge"), text, ValueKind::Unitless)? * len);
        }
    }
    step(copy, steps, second)?;
    Ok(read(&copy.doc, id, keeps).map(|after| After { old_speeds, ..after }))
}

/// How many chips a turn makes: one for a drill, whose feed is said for each turn.
fn teeth(after: &After) -> Option<f64> {
    let tool = after.tool.as_ref()?;
    if per_rev_kind(tool.kind) { Some(1.0) } else { (tool.flutes > 0).then(|| f64::from(tool.flutes)) }
}

/// What every one of `values` says, or nothing where they differ.
fn shared(mut values: impl Iterator<Item = String>) -> String {
    let Some(first) = values.next() else { return String::new() };
    if values.all(|v| v == first) { first } else { String::new() }
}

/// A box: what was typed in it, else what the toolpaths share. Typing in it sets `typed`; emptied, it
/// goes back to each one's own. `from` marks where its number came from. Whether it was changed now.
fn value_box(ui: &mut egui::Ui, label: &str, shares: String, typed: &mut Option<String>, from: Option<&(&'static str, String)>) -> bool {
    let shown = typed.clone().unwrap_or(shares);
    let mut text = shown.clone();
    let mark = from.map(|(icon, tip)| ui_kit::RowMark { icon, tip, button: false });
    ui_kit::marked_expr_row(ui, label, &mut text, tr!("ui.cam_several_differ"), mark);
    if text == shown {
        return false;
    }
    *typed = Some(text).filter(|t| !t.trim().is_empty());
    true
}

/// The Tool list: what they have now first, whatever is picked, so that it puts it back; then the
/// other tools that suit any of them, by number.
fn tool_choices<'d>(doc: &'d Document, f: &ChangeForm) -> (String, Vec<&'d Tool>) {
    let own = shared(f.ops.iter().filter_map(|id| find(doc, id)).map(|o| o.tool));
    let own = doc.manufacture.tool(&own);
    let fits = |t: &Tool| f.outcome.after.iter().any(|a| a.strategy.is_some_and(|s| s.suits(t)));
    let mut tools: Vec<&Tool> = doc.manufacture.tools.iter().filter(|t| own.is_none_or(|own| own.id != t.id) && fits(t)).collect();
    tools.sort_by_key(|t| t.number);
    (own.map_or_else(|| tr!("ui.cam_several_differ").to_string(), |t| tool_label(doc, t)), tools)
}

/// The Tool row: the job's tools that suit any of the picked toolpaths.
fn tool_row(ui: &mut egui::Ui, doc: &Document, f: &mut ChangeForm) {
    let (own, tools) = tool_choices(doc, f);
    let mut names = vec![own];
    names.extend(tools.iter().map(|t| tool_label(doc, t)));
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let was = f.typed.tool.as_ref().and_then(|id| tools.iter().position(|t| t.id == *id)).map_or(0, |i| i + 1);
    let mut pick = was;
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam_several_tip_tool"), |ui| {
        ui_kit::choice_row(ui, tr!("ui.cam_op_tool"), "cam_several_tool", &mut pick, &names);
    });
    if pick != was {
        // Another tool brings its own speeds and feeds.
        f.typed = Typed { tool: pick.checked_sub(1).and_then(|i| tools.get(i)).map(|t| t.id.clone()), coolant: f.typed.coolant, ..Typed::default() };
    }
}

fn speed_rows(ui: &mut egui::Ui, doc: &Document, f: &mut ChangeForm) {
    let inch = length_input::unit(doc) == "in";
    let (len, surf) = scales(doc);
    let with: Vec<&After> = f.outcome.after.iter().filter(|a| turns(a)).collect();
    if with.is_empty() {
        return;
    }
    let of = |say: &dyn Fn(&After) -> Option<String>| shared(with.iter().filter_map(|a| say(a)));
    let rpm = of(&|a| Some(shown_rpm(a.op.spindle_rpm)));
    let surface = of(&|a| {
        let d = a.tool.as_ref()?.diameter;
        Some(trim_number((std::f64::consts::PI * d * a.op.spindle_rpm / 1000.0 / surf).round()))
    });
    let feed = of(&|a| Some(mm_per_min(doc, feed_of(a)?)));
    let chip = of(&|a| {
        let load = feed_of(a)? / (teeth(a)? * a.op.spindle_rpm) / len;
        load.is_finite().then(|| trim_number((load * 1e4).round() / 1e4))
    });
    let plunge = of(&|a| (a.strategy != Some(StrategyChoice::Drill)).then(|| mm_per_min(doc, a.op.plunge_feed)));
    let drilled = |a: &&After| a.tool.as_ref().is_some_and(|t| per_rev_kind(t.kind));
    let fed: Vec<&After> = with.iter().copied().filter(|a| feed_of(a).is_some()).collect();
    let plunges = with.iter().any(|a| a.strategy != Some(StrategyChoice::Drill));
    // A tooth's feed and a turn's are not the same thing to type: with both kinds picked there is only
    // the feed a minute.
    let chip_unit = match (fed.iter().all(drilled), fed.iter().any(drilled)) {
        _ if fed.is_empty() => None,
        (true, _) => Some(if inch { tr!("ui.cam_op_unit_ipr") } else { tr!("ui.cam_op_unit_mm_rev") }),
        (_, false) => Some(if inch { tr!("ui.cam_op_unit_ipt") } else { tr!("ui.cam_op_unit_mm_tooth") }),
        _ => None,
    };
    let feeds = !fed.is_empty();
    // Beside a box, where its number came from, once that is the same for all of them.
    let from = |of: &[&After], field: &dyn Fn(&After) -> FeedField| {
        let mut all = of.iter().map(|a| source(a, field(a)));
        let first = all.next().flatten()?;
        all.all(|other| other.as_ref() == Some(&first)).then_some(first)
    };
    let drill_or = |a: &After, field: FeedField| if a.strategy == Some(StrategyChoice::Drill) { FeedField::PlungeFeed } else { field };
    let rpm_from = from(&with, &|_| FeedField::SpindleRpm);
    let feed_from = from(&fed, &|a| drill_or(a, FeedField::CuttingFeed));
    let not_drills: Vec<&After> = with.iter().copied().filter(|a| a.strategy != Some(StrategyChoice::Drill)).collect();
    let plunge_from = from(&not_drills, &|_| FeedField::PlungeFeed);
    let minute = if inch { tr!("ui.cam_op_unit_ipm") } else { tr!("ui.cam_op_unit_mm_min") };
    let around = if inch { tr!("ui.cam_op_unit_sfm") } else { tr!("ui.cam_op_unit_m_min") };
    let typed = &mut f.typed;
    // Of two boxes that say the same thing, the one typed in last is what counts.
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam_several_tip_speed"), |ui| {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_row_speed"), &[tr!("ui.cam_op_unit_rpm"), around], |ui, i| {
            if i == 0 {
                if value_box(ui, tr!("ui.cam_op_spindle"), rpm.clone(), &mut typed.rpm, rpm_from.as_ref()) {
                    typed.surface = None;
                }
            } else if value_box(ui, around, surface.clone(), &mut typed.surface, None) {
                typed.rpm = None;
            }
        });
    });
    if feeds {
        let units: Vec<&str> = std::iter::once(minute).chain(chip_unit).collect();
        ui_kit::boxes_row(ui, tr!("ui.cam_op_row_feed"), &units, |ui, i| {
            if i == 0 {
                if value_box(ui, tr!("ui.cam_op_row_feed"), feed.clone(), &mut typed.feed, feed_from.as_ref()) {
                    typed.chip = None;
                }
            } else if value_box(ui, chip_unit.unwrap_or_default(), chip.clone(), &mut typed.chip, None) {
                typed.feed = None;
            }
        });
    }
    if plunges {
        ui_kit::boxes_row(ui, tr!("ui.cam_op_row_plunge"), &[minute], |ui, _| {
            value_box(ui, tr!("ui.cam_op_row_plunge"), plunge.clone(), &mut typed.plunge, plunge_from.as_ref());
        });
    }
}

fn coolant_row(ui: &mut egui::Ui, f: &mut ChangeForm) {
    let mut has = f.outcome.after.iter().filter(|a| turns(a)).map(|a| COOLANTS.iter().position(|c| *c == a.op.coolant));
    let Some(first) = has.next() else { return };
    let all = first.filter(|_| has.all(|c| c == first));
    // While they differ the list starts with a line that leaves them so.
    let differ = all.is_none();
    let mut names: Vec<&str> = differ.then(|| tr!("ui.cam_several_differ")).into_iter().collect();
    names.extend(coolants());
    let was = all.unwrap_or(0);
    let mut pick = was;
    ui_kit::choice_row(ui, tr!("ui.cam_op_coolant"), "cam_several_coolant", &mut pick, &names);
    if pick != was {
        f.typed.coolant = Some(pick - usize::from(differ));
    }
}

/// `tools`, the change of a toolpath's tool, with whose speeds and feeds it then has: its own old ones,
/// the shop's, the new tool's or the app's starting ones. Nothing more where they were typed.
fn with_speeds(a: &After, tools: String) -> String {
    if a.old_speeds {
        return tr!("ui.cam_several_old_speeds", tool = &tools).to_string();
    }
    match a.op.feeds_filled.iter().find(|f| f.field == FeedField::SpindleRpm).map(|f| &f.from) {
        Some(FeedFrom::ShopRow { .. } | FeedFrom::NearestDiameter { .. } | FeedFrom::MaterialsFile { .. }) => {
            tr!("ui.cam_several_shop_speeds", tool = &tools).to_string()
        }
        Some(FeedFrom::ToolPreset { .. }) => tr!("ui.cam_several_tool_speeds", tool = &tools).to_string(),
        Some(FeedFrom::BuiltIn { .. }) => tr!("ui.cam_several_starting_speeds", tool = &tools).to_string(),
        None => tools,
    }
}

/// The picked toolpaths, each with the tool it ends up with.
fn list(ui: &mut egui::Ui, doc: &Document, f: &ChangeForm) {
    use egui::{FontId, Rect, Sense, pos2, vec2};
    let t = solidcraft_theme::Tokens::get();
    for a in &f.outcome.after {
        let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), ui_kit::row_height()), Sense::hover());
        let side = ui_kit::row_height() * 0.7;
        let icon = a.strategy.map_or("cam_program", picture);
        crate::icons::paint_icon(ui.painter(), Rect::from_min_size(pos2(rect.left(), rect.center().y - side / 2.0), vec2(side, side)), icon, 1.0);
        let number = a.tool.as_ref().map(|tool| format!("T{}", tool.number)).unwrap_or_default();
        let was = find(doc, &a.op.id).and_then(|o| doc.manufacture.tool(&o.tool).map(|t| t.number));
        let (said, ink) = match (&a.keeps, was, &a.tool) {
            (Some(_), ..) => (tr!("ui.cam_several_keeps", tool = &number).to_string(), t.error),
            (None, Some(was), Some(now)) if was != now.number => {
                let tools = format!("T{was} \u{2192} {number}");
                (with_speeds(a, tools), t.form_ink)
            }
            _ => (number, t.form_dim),
        };
        let left = rect.left() + side + t.space_8;
        let end = crate::manufacture_rows::words(ui, &said, FontId::proportional(t.font_small), ink, (rect.right() - left) * 0.5);
        let start = rect.right() - end.size().x;
        let name = crate::manufacture_rows::words(ui, &a.op.name, FontId::proportional(t.font_label), t.form_ink, start - left - t.space_8);
        ui.painter().galley(pos2(left, rect.center().y - name.size().y / 2.0), name, t.form_ink);
        ui.painter().galley(pos2(start, rect.center().y - end.size().y / 2.0), end, ink);
        // What each toolpath has, where the boxes can't say it for all of them.
        if let Some((_, tip)) = source(a, FeedField::SpindleRpm) {
            crate::manufacture_tools::list::tip(row.clone(), &tip);
        }
        row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{} {said}", a.op.name)));
    }
    for a in &f.outcome.after {
        if let Some(why) = &a.keeps {
            ui_kit::status_line(ui, &format!("{}: {why}", a.op.name), ui_kit::StatusTone::Error);
        }
    }
}

/// The form. False when it closes; `steps` is what Save asks for.
pub(crate) fn show(
    app: &SolveApp,
    ui: &mut egui::Ui,
    f: &mut ChangeForm,
    steps: &mut Option<Vec<(&'static str, Value)>>,
    error: &mut Option<String>,
) -> bool {
    f.work_out(app);
    let doc = &app.session.doc;
    let top = ui.next_widget_position();
    ui_kit::text(ui, &f.title(), ui_kit::Text::Heading("cam_several"));
    tool_row(ui, doc, f);
    speed_rows(ui, doc, f);
    coolant_row(ui, f);
    f.work_out(app);
    list(ui, doc, f);
    if let Some(why) = &f.outcome.error {
        ui_kit::status_line(ui, why, ui_kit::StatusTone::Error);
    }
    let enter = enter_does(ui, f.area, None, f.focus) == EnterDoes::Save && enter_pressed(ui);
    let mut pressed = None;
    let outcome = &f.outcome;
    let open = crate::manufacture_window::form_buttons_with(
        ui,
        true,
        || match &outcome.error {
            Some(why) => Err(why.clone()),
            None => Ok((UPDATE, Value::Null)),
        },
        &mut pressed,
        error,
    );
    if enter {
        match &outcome.error {
            Some(why) => *error = Some(why.clone()),
            None => pressed = Some((UPDATE, Value::Null)),
        }
    }
    *steps = pressed.map(|_| outcome.steps.clone());
    f.area = Some(egui::Rect::from_min_max(top, ui.min_rect().max));
    f.focus = ui.memory(|m| m.focused());
    open
}

#[cfg(test)]
#[path = "manufacture_change_several_tests.rs"]
mod tests;
