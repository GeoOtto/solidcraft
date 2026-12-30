//! The one-page operation form's own pieces (George, 2026-12-23, "everything on one page"): the
//! operation types as pictures in groups, the header, surface speed and chip load beside the
//! speed and feed, boxes side by side, and boxes beside the picture of the cut. The rows
//! themselves, their defaults and what is saved stay in `manufacture_operation_form`.

use egui::Rect;
use solidcraft_cam_library::linked::{Edited, Linked, per_rev_kind, relink};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind as ValueKind;
use solidcraft_engine::doc::manufacture::model::ToolKind;

use crate::length_input;
use crate::manufacture_cut_figure::{self as figure, Cut, CutDim, Scene};
use crate::manufacture_operation_form::{OperationForm, SpeedBox, StrategyChoice, tip, trim_number};
use crate::manufacture_page as page;
pub(crate) use crate::manufacture_page::watch;
use crate::manufacture_rows as rows;
use crate::manufacture_shop_feeds::ShopField;
use crate::ui_kit;

/// Whether the form shows the operation types instead of its boxes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Choosing {
    #[default]
    No,
    /// A new operation that has no type yet: nothing to save or draw a toolpath for.
    First,
    /// Change type was pressed; the form's boxes are kept.
    Change,
}

/// The picker's groups, in the order a job is usually programmed.
fn groups() -> [(&'static str, &'static str, &'static [StrategyChoice]); 4] {
    use StrategyChoice as S;
    [
        ("2d", tr!("ui.cam_op_group_2d"), &[S::Face, S::Adaptive, S::Pocket, S::Contour, S::Slot, S::Chamfer, S::Trace, S::Engrave]),
        ("holes", tr!("ui.cam_op_group_holes"), &[S::Drill, S::Bore, S::ThreadMill]),
        ("3d", tr!("ui.cam_op_group_3d"), &[S::Adaptive3d, S::Contour3d, S::Parallel, S::SteepShallow, S::Flow, S::Blend]),
        ("check", tr!("ui.cam_op_group_check"), &[S::Probe, S::ProbeGeometry]),
    ]
}

/// One line saying what a type does, with the other names it goes by: the find box looks here too.
fn about(s: StrategyChoice) -> &'static str {
    match s {
        StrategyChoice::Face => tr!("ui.cam_op_about_face"),
        StrategyChoice::Adaptive => tr!("ui.cam_op_about_adaptive"),
        StrategyChoice::Pocket => tr!("ui.cam_op_about_pocket"),
        StrategyChoice::Contour => tr!("ui.cam_op_about_contour"),
        StrategyChoice::Slot => tr!("ui.cam_op_about_slot"),
        StrategyChoice::Chamfer => tr!("ui.cam_op_about_chamfer"),
        StrategyChoice::Trace => tr!("ui.cam_op_about_trace"),
        StrategyChoice::Engrave => tr!("ui.cam_op_about_engrave"),
        StrategyChoice::Drill => tr!("ui.cam_op_about_drill"),
        StrategyChoice::Bore => tr!("ui.cam_op_about_bore"),
        StrategyChoice::ThreadMill => tr!("ui.cam_op_about_thread_mill"),
        StrategyChoice::Adaptive3d => tr!("ui.cam_op_about_adaptive3d"),
        StrategyChoice::Contour3d => tr!("ui.cam_op_about_contour3d"),
        StrategyChoice::Parallel => tr!("ui.cam_op_about_parallel"),
        StrategyChoice::SteepShallow => tr!("ui.cam_op_about_steep_shallow"),
        StrategyChoice::Flow => tr!("ui.cam_op_about_flow"),
        StrategyChoice::Blend => tr!("ui.cam_op_about_blend"),
        StrategyChoice::Probe => tr!("ui.cam_op_about_probe"),
        StrategyChoice::ProbeGeometry => tr!("ui.cam_op_about_probe_geometry"),
    }
}

/// The picture of a type, as the program tree and the ribbon show it.
pub(crate) fn picture(s: StrategyChoice) -> &'static str {
    match s {
        StrategyChoice::Probe => "cam_probe",
        StrategyChoice::ProbeGeometry => "cam_probe_geometry",
        StrategyChoice::Engrave => "cam_engrave",
        s => crate::manufacture_window::strategy_icon(s.model_word().unwrap_or("")),
    }
}

/// Whether the words typed in the find box are in the type's name or its line.
pub(crate) fn finds(s: StrategyChoice, find: &str) -> bool {
    let words = format!("{} {}", s.label(), about(s)).to_lowercase();
    find.to_lowercase().split_whitespace().all(|w| words.contains(w))
}

/// The operation types as pictures in groups; the one pressed. `now` is lit.
pub(crate) fn pick_type(ui: &mut egui::Ui, now: Option<StrategyChoice>, find: &mut String) -> Option<StrategyChoice> {
    let mut pressed = None;
    ui_kit::search_field(ui, egui::Id::unique("cam_op_find"), find, tr!("ui.cam_op_find_hint"));
    let mut any = false;
    for (key, heading, types) in groups() {
        let shown: Vec<StrategyChoice> = types.iter().copied().filter(|s| finds(*s, find)).collect();
        if shown.is_empty() {
            continue;
        }
        any = true;
        page::section(ui, heading);
        let list: Vec<page::Tile<'_>> = shown
            .iter()
            .map(|s| page::Tile {
                art: page::Art::Icon(picture(*s)),
                label: s.label(),
                about: about(*s),
                on: now == Some(*s),
                target: format!("cam:op-type:{}", picture(*s)),
            })
            .collect();
        if let Some(s) = page::tiles(ui, key, 6, &list).and_then(|i| shown.get(i)) {
            pressed = Some(*s);
        }
    }
    if !any {
        ui_kit::status_line(ui, tr!("ui.cam_op_find_none"), ui_kit::StatusTone::Dim);
    }
    pressed
}

/// The form's head: the operation's picture, its name to type over, its type and Change type.
/// True when that was pressed.
pub(crate) fn header(ui: &mut egui::Ui, form: &mut OperationForm) -> bool {
    page::head(ui, picture(form.strategy), |ui| {
        let help = tr!("ui.cam_op_tip_name");
        ui_kit::named_control(ui, tr!("ui.cam_op_name"), |ui| {
            ui.spacing_mut().text_edit_width = ui.available_width();
            ui_kit::text_field_tip(ui, &mut form.name, tr!("ui.cam_op_name_hint"), help)
        });
        let change = tr!("ui.cam_op_change_type");
        rows::words_button(ui, form.strategy.label(), change, tr!("ui.cam_op_tip_change_type"), "cam:op-change-type")
    })
}

/// A section of the form, under a band that folds it: whether it is open. `count` is said dim after
/// the title, and a mark on a folded one says that something in it `warns`.
pub(crate) fn band(ui: &mut egui::Ui, key: &str, title: &str, count: &str, warns: impl FnOnce() -> bool) -> bool {
    let title = rows::Band { title, detail: count, ..rows::Band::default() };
    head(ui, key, title, "", None, warns).0
}

/// The Tool section, with room at its band's end for a button: whether it is open, and where the
/// band is.
pub(crate) fn tool_band(ui: &mut egui::Ui, button: bool, warns: impl FnOnce() -> bool) -> (bool, Rect) {
    let title = rows::Band { title: tr!("ui.cam_op_section_tool"), end: if button { rows::end_room() } else { 0.0 }, ..rows::Band::default() };
    let (open, _, band) = head(ui, "tool", title, "", None, warns);
    (open, band)
}

/// The Depth section, with the button that shows or hides the drawing of the cut (George,
/// 2026-12-26: "keep the images as an option"): whether it is open, and whether the drawing shows.
pub(crate) fn depth_band(ui: &mut egui::Ui, help: &str, warns: impl FnOnce() -> bool) -> (bool, bool) {
    let drawing = rows::Switch { icon: "canvas", help: tr!("ui.cam_op_tip_drawing"), key: "cam:op-picture-switch" };
    let title = rows::Band { title: tr!("ui.cam_op_section_depths"), ..rows::Band::default() };
    let (open, shown, _) = head(ui, "depth", title, help, Some(&drawing), warns);
    (open, shown)
}

fn head(
    ui: &mut egui::Ui,
    key: &str,
    title: rows::Band<'_>,
    help: &str,
    switch: Option<&rows::Switch<'_>>,
    warns: impl FnOnce() -> bool,
) -> (bool, bool, Rect) {
    let known = format!("cam_op_{key}");
    let warns = rows::is_section_folded(ui.ctx(), &known) && warns();
    let icon = crate::manufacture_label_icons::for_label(title.title);
    rows::gap_after_open(ui);
    let drawn = rows::section(ui, rows::Band { key: &known, warns, tight: true, ..title }, icon, help, switch);
    rows::drawn_open(ui, drawn.0);
    crate::scenario::publish_target(&format!("cam:op-section:{}", title.title), drawn.2);
    drawn
}

/// The drawing of the cut over the boxes that size it; the one pointed at or typed in is lit.
pub(crate) fn depth_drawing(ui: &mut egui::Ui, form: &OperationForm, doc: &Document) {
    let size = egui::vec2(ui.available_width(), (ui.available_width() * 0.42).clamp(90.0, 170.0));
    let (pic, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    paint(ui, form, doc, pic, form.hot());
    crate::scenario::publish_target("cam:op-picture", pic);
}

fn scene(form: &OperationForm) -> Scene {
    match form.strategy {
        StrategyChoice::Drill => Scene::Hole,
        StrategyChoice::Face => Scene::Face,
        StrategyChoice::Contour if form.side == 0 => Scene::Wall,
        StrategyChoice::Contour if form.side == 1 => Scene::Pocket,
        StrategyChoice::Bore if !form.internal => Scene::Wall,
        StrategyChoice::Trace => Scene::Wall,
        s if s.is_3d() => Scene::Surface,
        _ => Scene::Pocket,
    }
}

fn paint(ui: &egui::Ui, form: &OperationForm, doc: &Document, pic: Rect, hot: Option<CutDim>) {
    let mm = |text: &str| length_input::eval(doc, text, ValueKind::Length).ok();
    let levels = match (mm(&form.top), mm(form.bottom_text()), mm(&form.stepdown)) {
        (Some(top), Some(bottom), Some(down)) if top > bottom && down > 0.0 => ((top - bottom) / down - 1e-6).ceil().clamp(1.0, 50.0) as usize,
        _ => 1,
    };
    let drill = form.strategy == StrategyChoice::Drill;
    let text = |d: CutDim| -> String {
        match d {
            // A drill's top and bottom are each hole's own.
            CutDim::Top | CutDim::Bottom if drill => "",
            CutDim::Top => form.top.trim(),
            CutDim::Bottom => form.bottom_text().trim(),
            CutDim::Stepdown => form.stepdown.trim(),
            CutDim::Stepover => form.spacing_text(),
            CutDim::WallStock => form.radial_stock.trim(),
            CutDim::FloorStock => form.axial_stock.trim(),
            CutDim::FeedHeight => form.drill_feed_height.trim(),
            CutDim::Peck => form.peck.trim(),
            CutDim::Through => form.break_through.trim(),
        }
        .to_string()
    };
    let ball = doc.manufacture.tool(&form.tool).is_some_and(|t| t.diameter > 0.0 && t.corner_radius >= t.diameter * 0.499);
    let cut =
        Cut { scene: scene(form), ball, levels, text: &text, top_word: tr!("ui.cam_op_figure_top"), bottom_word: tr!("ui.cam_op_figure_bottom") };
    figure::paint(ui.painter(), pic, &cut, hot);
}

/// Surface speed and chip load as shown beside the speed and feed they go with. Only the speed
/// (rpm) and feed are saved; these are worked out from them, and typing one works out the other
/// way (George, 2026-12-06).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SpeedLinks {
    pub(crate) surface: String,
    pub(crate) chip: String,
    /// The speed and tool `surface` was last worked out for, and the speed, feed and tool `chip` was.
    surface_for: Option<(String, ToolSize)>,
    chip_for: Option<(String, String, ToolSize)>,
    /// The chip load was typed last (mm a tooth or a turn): the feed keeps to it when the speed
    /// changes, until a feed is typed.
    held: Option<f64>,
    /// The surface speed box's label and words, and the chip load box's, while they don't read.
    pub(crate) unread: [Option<(&'static str, String)>; 2],
}

/// What of a tool its speeds go by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ToolSize {
    diameter: f64,
    flutes: u32,
    per_rev: bool,
    tap: bool,
    /// A tap's pitch, mm: the machine feeds one a turn, whatever feed is typed.
    pitch: Option<f64>,
}

/// The tool's size for the linked boxes; `None` with no tool or no diameter.
pub(crate) fn tool_size(doc: &Document, form: &OperationForm) -> Option<ToolSize> {
    let tool = doc.manufacture.tool(&form.tool).filter(|t| t.diameter.is_finite() && t.diameter > 0.0)?;
    let tap = tool.kind == ToolKind::Tap;
    let pitch = tool.thread_pitch.filter(|p| tap && p.is_finite() && *p > 0.0);
    Some(ToolSize { diameter: tool.diameter, flutes: tool.flutes, per_rev: per_rev_kind(tool.kind), tap, pitch })
}

impl SpeedLinks {
    /// mm for each shown length unit and m/min for each shown surface speed unit.
    fn scales(doc: &Document) -> (f64, f64) {
        if length_input::unit(doc) == "in" { (25.4, 0.3048) } else { (1.0, 1.0) }
    }
}

/// What a linked box says, math and all, as the speed and feed boxes read theirs: the surface
/// speed in its shown unit, the chip load in mm.
fn number(doc: &Document, text: &str, kind: ValueKind) -> Option<f64> {
    length_input::eval(doc, text, kind).ok().filter(|v| v.is_finite() && *v > 0.0)
}

/// A chip load as shown: to a tenth of a thousandth, and one figure more under a thousandth.
fn shown_chip(load: f64) -> String {
    let places = if load < 1e-3 { 1e5 } else { 1e4 };
    trim_number((load * places).round() / places)
}

/// A tap's pitch as shown: to a hundred-thousandth, so threads close to each other tell apart, and
/// never under four places, the way a pitch is written (0.0500).
fn shown_pitch(pitch: f64) -> String {
    let places = format!("{pitch:.5}");
    places.strip_suffix('0').map(str::to_owned).unwrap_or(places)
}

fn linked(form: &OperationForm, doc: &Document, size: ToolSize) -> Linked {
    let rpm = form.typed_rpm(doc);
    let feed = form.feed_value(doc).filter(|v| v.is_finite() && *v > 0.0);
    relink(Linked { rpm, feed, ..Linked::default() }, Edited::Feed, size.diameter, size.flutes)
}

/// Work surface speed and chip load out again where the speed, feed or tool changed, keeping the
/// feed to a typed chip load when the speed moved.
pub(crate) fn link_speeds(doc: &Document, form: &mut OperationForm) {
    let Some(size) = tool_size(doc, form) else {
        form.links = SpeedLinks::default();
        return;
    };
    let (len, surf) = SpeedLinks::scales(doc);
    // The feed typed over (or put back to the shop's), or another tool: the chip load follows.
    if let Some((_, feed, at)) = &form.links.chip_for
        && (feed != form.feed_text() || *at != size)
    {
        form.links.held = None;
    }
    if let Some(load) = form.links.held
        && form.links.chip_for.as_ref().is_some_and(|(rpm, ..)| *rpm != form.spindle_rpm)
    {
        // With no speed to work from yet, the typed chip load waits for one.
        if let Some(feed) = feed_for(load, form.typed_rpm(doc), size) {
            form.put_feed(doc, feed);
        }
        form.links.chip_for = Some((form.spindle_rpm.clone(), form.feed_text().to_string(), size));
    }
    let v = linked(form, doc, size);
    let surface_for = Some((form.spindle_rpm.clone(), size));
    if form.links.surface_for != surface_for {
        form.links.surface = v.surface_speed.map(|s| trim_number((s / surf).round())).unwrap_or_default();
        form.links.surface_for = surface_for;
    }
    let chip_for = Some((form.spindle_rpm.clone(), form.feed_text().to_string(), size));
    if form.links.chip_for != chip_for {
        let load = if size.per_rev { v.feed_per_rev } else { v.feed_per_tooth };
        form.links.chip = match size.pitch {
            Some(pitch) => shown_pitch(pitch / len),
            None => load.map(|l| shown_chip(l / len)).unwrap_or_default(),
        };
        form.links.chip_for = chip_for;
    }
}

/// The feed (mm/min) that takes `load` (mm a tooth, or a turn) at `rpm`.
fn feed_for(load: f64, rpm: Option<f64>, size: ToolSize) -> Option<f64> {
    let at = Linked { rpm, feed_per_tooth: Some(load), feed_per_rev: Some(load), ..Linked::default() };
    let edited = if size.per_rev { Edited::FeedPerRev } else { Edited::FeedPerTooth };
    relink(at, edited, size.diameter, size.flutes).feed
}

/// The surface speed box was typed in: the speed follows it.
fn take_surface(doc: &Document, form: &mut OperationForm, size: ToolSize) {
    let (_, surf) = SpeedLinks::scales(doc);
    let Some(speed) = number(doc, &form.links.surface, ValueKind::Unitless) else { return };
    let v = relink(Linked { surface_speed: Some(speed * surf), ..Linked::default() }, Edited::SurfaceSpeed, size.diameter, size.flutes);
    if let Some(rpm) = v.rpm {
        form.put_speed(doc, SpeedBox::Rpm, rpm);
        // The box being typed in keeps its words.
        form.links.surface_for = Some((form.spindle_rpm.clone(), size));
    }
}

/// The chip load box was typed in: the feed follows it.
fn take_chip(doc: &Document, form: &mut OperationForm, size: ToolSize) {
    let Some(load) = number(doc, &form.links.chip, ValueKind::Length) else { return };
    form.links.held = Some(load);
    if let Some(feed) = feed_for(load, form.typed_rpm(doc), size) {
        form.put_feed(doc, feed);
    }
    form.links.chip_for = Some((form.spindle_rpm.clone(), form.feed_text().to_string(), size));
}

/// What a type with no tool yet asks for.
pub(crate) fn no_tool_word(strategy: StrategyChoice) -> &'static str {
    match strategy {
        StrategyChoice::Drill => tr!("ui.cam_op_tool_none_drill"),
        StrategyChoice::ThreadMill => tr!("ui.cam_op_tool_none_thread_mill"),
        _ => tr!("ui.cam_op_tool_none"),
    }
}

/// The word in an empty box that a tool sets: George, 2026-12-23: "nothing is blank by default".
pub(crate) fn empty_word(doc: &Document, form: &OperationForm) -> &'static str {
    if doc.manufacture.tool(&form.tool).is_none() { no_tool_word(form.strategy) } else { tr!("ui.cam_op_no_value") }
}

/// What a speed that needs the tool's size says without it.
fn no_size_word(doc: &Document, form: &OperationForm) -> &'static str {
    if doc.manufacture.tool(&form.tool).is_none() { no_tool_word(form.strategy) } else { tr!("ui.cam_feeds_unavailable") }
}

/// A linked box, marked while it doesn't read. True while the keyboard is in it.
fn linked_box(ui: &mut egui::Ui, label: &str, help: &str, text: &mut String, reads: bool) -> bool {
    let flagged = !reads && !text.trim().is_empty();
    tip(ui, help, |ui| page::typed_in(ui, |ui| ui_kit::checked_expr_row(ui, label, text, tr!("ui.cam_op_no_value"), flagged)))
}

/// The surface speed box: SFM, or m/min in a metric design.
pub(crate) fn surface_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    // Without its box nothing is being typed: Save never stops on one nobody can see.
    form.links.unread[0] = None;
    let label = if length_input::unit(doc) == "in" { tr!("ui.cam_op_surface_sfm") } else { tr!("ui.cam_op_surface_m_min") };
    let Some(size) = tool_size(doc, form) else {
        ui_kit::value_row(ui, label, no_size_word(doc, form));
        return;
    };
    let reads = |text: &str| number(doc, text, ValueKind::Unitless).is_some();
    let before = form.links.surface.clone();
    let read = reads(&before);
    let typing = linked_box(ui, label, tr!("ui.cam_op_tip_surface"), &mut form.links.surface, read);
    if form.links.surface != before {
        take_surface(doc, form, size);
    }
    settle(form, 0, label, typing, reads);
}

/// What the chip load box is in: a tooth for mills, a turn for drills and the like. `None` where
/// the tool has no size or no flutes to work it out from.
pub(crate) fn chip_unit(doc: &Document, form: &OperationForm) -> Option<&'static str> {
    let size = tool_size(doc, form).filter(|s| s.per_rev || s.flutes > 0)?;
    Some(match (length_input::unit(doc) == "in", size.per_rev) {
        (true, false) => tr!("ui.cam_op_unit_ipt"),
        (true, true) => tr!("ui.cam_op_unit_ipr"),
        (false, false) => tr!("ui.cam_op_unit_mm_tooth"),
        (false, true) => tr!("ui.cam_op_unit_mm_rev"),
    })
}

/// The chip load box: a tooth for mills, a turn for drills and the like. A tap's is its pitch.
pub(crate) fn chip_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    form.links.unread[1] = None;
    let size = tool_size(doc, form);
    let per_rev = size.is_some_and(|s| s.per_rev);
    let label = match (length_input::unit(doc) == "in", per_rev) {
        (true, false) => tr!("ui.cam_op_chip_ipt"),
        (true, true) => tr!("ui.cam_op_chip_ipr"),
        (false, false) => tr!("ui.cam_op_chip_mm_tooth"),
        (false, true) => tr!("ui.cam_op_chip_mm_rev"),
    };
    let help = if per_rev { tr!("ui.cam_op_tip_chip_rev") } else { tr!("ui.cam_op_tip_chip_tooth") };
    let Some(size) = size.filter(|s| s.per_rev || s.flutes > 0) else {
        ui_kit::value_row(ui, label, no_size_word(doc, form));
        return;
    };
    if size.tap {
        tip(ui, help, |ui| ui_kit::value_row(ui, label, &form.links.chip));
        return;
    }
    let reads = |text: &str| number(doc, text, ValueKind::Length).is_some();
    let before = form.links.chip.clone();
    let read = reads(&before);
    let typing = linked_box(ui, label, help, &mut form.links.chip, read);
    if form.links.chip != before {
        take_chip(doc, form, size);
    }
    settle(form, 1, label, typing, reads);
}

/// Words that don't read are said by Save while the box (0 the surface speed, 1 the chip load) is
/// being typed in; when it is left it goes back to the number worked out from the speed and feed.
fn settle(form: &mut OperationForm, which: usize, label: &'static str, typing: bool, reads: impl Fn(&str) -> bool) {
    let links = &mut form.links;
    let text = if which == 0 { &links.surface } else { &links.chip };
    let unread = !reads(text);
    links.unread[which] = (unread && typing && !text.trim().is_empty()).then(|| (label, text.clone()));
    if unread && !typing {
        if which == 0 {
            links.surface_for = None;
        } else {
            links.chip_for = None;
            links.held = None;
        }
    }
}

/// What works itself out on the page, and what from: the boxes nobody typed in, by where their
/// numbers come from (George, 2026-12-23: "as much as is possible should be controlled by
/// parameters"). The shop's table marks its own boxes.
pub(crate) fn follows(doc: &Document, form: &OperationForm) -> String {
    let own = |text: &str, filled: &Option<String>| !text.trim().is_empty() && filled.as_deref() == Some(text);
    // A saved operation's filled boxes came from the shop's table, and with no size of tool there
    // is nothing to go by.
    let sized = tool_size(doc, form).is_some();
    let tooled = |i: usize, field: ShopField| {
        sized && !form.shop_as_saved && own(form.shop_text(field), &form.shop_filled[i]) && form.shop_value(doc, field).is_none()
    };
    let contour = form.strategy == StrategyChoice::Contour;
    let spacing = if matches!(form.strategy, StrategyChoice::Adaptive | StrategyChoice::Adaptive3d) {
        tr!("ui.cam_op_optimal_load")
    } else {
        tr!("ui.cam_op_stepover")
    };
    // A contour's stepdown is the whole cut, or what the tool's flutes reach where they are shorter.
    let depth = contour && own(&form.stepdown, &form.filled.stepdown);
    let fluted = depth && form.contour_passes(doc).is_some();
    let model = [
        (own(&form.top, &form.filled.top), tr!("ui.cam_op_top")),
        (own(&form.bottom, &form.filled.bottom), tr!("ui.cam_op_bottom")),
        (depth && !fluted, tr!("ui.cam_op_stepdown")),
    ];
    let tool = [
        (fluted, tr!("ui.cam_op_stepdown")),
        (!contour && !matches!(form.strategy, StrategyChoice::Bore) && tooled(3, ShopField::Stepdown), tr!("ui.cam_op_stepdown")),
        (form.strategy != StrategyChoice::Slot && tooled(4, ShopField::Stepover), spacing),
        (sized && form.strategy == StrategyChoice::Bore && own(&form.bore_pitch, &form.filled.bore_pitch), tr!("ui.cam_op_bore_pitch")),
        (
            sized && form.strategy == StrategyChoice::Bore && form.bores_past_the_end() && own(&form.bore_through, &form.filled.bore_through),
            tr!("ui.cam_op_break_through"),
        ),
        (sized && form.strategy == StrategyChoice::Face && form.face_ends.is_none(), tr!("ui.cam_op_face_ends")),
    ];
    let names = |rows: &[(bool, &'static str)]| rows.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect::<Vec<_>>().join(", ");
    let (model, tool) = (names(&model), names(&tool));
    let mut said = Vec::new();
    if !model.is_empty() {
        said.push(tr!("ui.cam_op_follows_model", boxes = &model).to_string());
    }
    if !tool.is_empty() {
        said.push(tr!("ui.cam_op_follows_tool", boxes = &tool).to_string());
    }
    said.join(" ")
}

#[cfg(test)]
#[path = "manufacture_operation_layout_tests.rs"]
mod tests;
