//! The one-page operation form's own pieces (George, 2026-12-23, "everything on one page"): the
//! operation types as pictures in groups, the header, surface speed and chip load beside the
//! speed and feed, boxes side by side, and boxes beside the picture of the cut. The rows
//! themselves, their defaults and what is saved stay in `manufacture_operation_form`.

use egui::{FontId, Rect, pos2, vec2};
use solidcraft_cam_library::linked::{Edited, Linked, per_rev_kind, relink};
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind as ValueKind;
use solidcraft_engine::doc::manufacture::model::ToolKind;
use solidcraft_theme::Tokens;

use crate::length_input;
use crate::manufacture_cut_figure::{self as figure, Cut, CutDim, Scene};
use crate::manufacture_operation_form::{OperationForm, StrategyChoice, eval_feed, mm_per_min, shown_rpm, tip, trim_number};
use crate::manufacture_shop_feeds::ShopField;
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;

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
        ("check", tr!("ui.cam_op_group_check"), &[S::Probe]),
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
    }
}

/// The picture of a type, as the program tree and the ribbon show it.
pub(crate) fn picture(s: StrategyChoice) -> &'static str {
    match s {
        StrategyChoice::Probe => "cam_probe",
        StrategyChoice::Engrave => "cam_engrave",
        s => crate::manufacture_window::strategy_icon(s.model_word().unwrap_or("")),
    }
}

/// Whether the words typed in the find box are in the type's name or its line.
pub(crate) fn finds(s: StrategyChoice, find: &str) -> bool {
    let words = format!("{} {}", s.label(), about(s)).to_lowercase();
    find.to_lowercase().split_whitespace().all(|w| words.contains(w))
}

/// Narrowest a type's picture button gets, points.
const TILE: f32 = 70.0;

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
        section(ui, heading);
        let gap = ui.spacing().item_spacing.x;
        let across = (((ui.available_width() + gap) / (TILE + gap)).floor() as usize).clamp(2, 6);
        for (n, line) in shown.chunks(across).enumerate() {
            ui.push_id((key, n), |ui| {
                ui.columns(across, |cells| {
                    for (cell, s) in cells.iter_mut().zip(line) {
                        if tile(cell, *s, now == Some(*s)) {
                            pressed = Some(*s);
                        }
                    }
                });
            });
        }
    }
    if !any {
        ui_kit::status_line(ui, tr!("ui.cam_op_find_none"), ui_kit::StatusTone::Dim);
    }
    pressed
}

/// A type's button: its picture over its name.
fn tile(ui: &mut egui::Ui, s: StrategyChoice, on: bool) -> bool {
    let t = Tokens::get();
    let icon = t.space_24 + t.space_16;
    let size = vec2(ui.available_width(), icon + t.font_small * 2.0 + t.space_12);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if on {
        t.selected_bg
    } else if response.hovered() {
        t.hover
    } else {
        t.control_fill
    };
    let line = if on || response.has_focus() { t.form_primary } else { t.control_border };
    ui.painter().rect(rect, t.control_radius, fill, t.control_border_stroke(line), egui::StrokeKind::Inside);
    let at = Rect::from_center_size(pos2(rect.center().x, rect.top() + t.space_6 + icon / 2.0), vec2(icon, icon));
    solidcraft_ui_kit::tint::icon(ui.painter(), at, picture(s), 1.0);
    let words = Rect::from_min_max(pos2(rect.left() + t.space_2, at.bottom()), rect.right_bottom() - vec2(t.space_2, t.space_2));
    let ink = if on { t.selected_ink } else { t.form_ink };
    // One line where it fits, else two smaller ones.
    let plain = ui.painter().layout_no_wrap(s.label().to_owned(), FontId::proportional(t.font_label), ink);
    let label = if plain.size().x <= words.width() {
        plain
    } else {
        let mut job = egui::text::LayoutJob::simple(s.label().to_owned(), FontId::proportional(t.font_small), ink, words.width());
        job.wrap.max_rows = 2;
        ui.painter().layout_job(job)
    };
    let corner = words.center() - label.size() / 2.0;
    ui.painter().with_clip_rect(words.intersect(ui.clip_rect())).galley(corner, label, ink);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), on, s.label()));
    crate::scenario::publish_target(&format!("cam:op-type:{}", picture(s)), rect);
    response.backing_on_hover_text(about(s)).clicked()
}

/// The form's head: the operation's picture, its name to type over, its type and Change type.
/// True when that was pressed.
pub(crate) fn header(ui: &mut egui::Ui, form: &mut OperationForm) -> bool {
    let t = Tokens::get();
    let side = ui_kit::row_height() * 2.0;
    let mut pressed = false;
    ui.horizontal_top(|ui| {
        let (at, _) = ui.allocate_exact_size(vec2(side * 0.8, side), egui::Sense::hover());
        let shown = Rect::from_center_size(at.center(), vec2(side * 0.75, side * 0.75));
        solidcraft_ui_kit::tint::icon(ui.painter(), shown, picture(form.strategy), 1.0);
        ui.vertical(|ui| {
            let help = tr!("ui.cam_op_tip_name");
            // Known by its name, not by what is drawn above it, so it keeps the cursor as a row does.
            let known_by = egui::UiBuilder::new().scope_id(ui.scope_id().with("cam_op_name"));
            ui.scope_builder(known_by, |ui| {
                ui_kit::named_control(ui, tr!("ui.cam_op_name"), |ui| {
                    ui.spacing_mut().text_edit_width = ui.available_width();
                    ui_kit::text_field_tip(ui, &mut form.name, tr!("ui.cam_op_name_hint"), help)
                })
            });
            ui.horizontal(|ui| {
                ui_kit::text(ui, form.strategy.label(), ui_kit::Text::Inline);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let change = ui_kit::icon_label_button(ui, tr!("ui.cam_op_change_type"), "swap", true, false);
                    crate::scenario::publish_target("cam:op-change-type", change.rect);
                    pressed = change.backing_on_hover_text(tr!("ui.cam_op_tip_change_type")).clicked();
                });
            });
        });
    });
    ui.add_space(t.space_2);
    pressed
}

/// A section's heading, set off from the rows above it.
pub(crate) fn section(ui: &mut egui::Ui, words: &str) {
    ui.add_space(Tokens::get().space_8);
    let at = ui.scope(|ui| ui_kit::section_heading(ui, words)).response.rect;
    crate::scenario::publish_target(&format!("cam:op-section:{words}"), at);
}

/// Two boxes side by side, each label over its box.
pub(crate) fn pair<T>(ui: &mut egui::Ui, ctx: &mut T, left: impl FnOnce(&mut egui::Ui, &mut T), right: impl FnOnce(&mut egui::Ui, &mut T)) {
    ui_kit::with_labels_above(ui, |ui| {
        ui.columns(2, |cells| {
            if let [a, b] = cells {
                left(a, ctx);
                right(b, ctx);
            }
        });
    });
}

/// Draw `row` and note `dim` as the lit one while the pointer is on it or its box has the keyboard.
pub(crate) fn watch<R>(ui: &mut egui::Ui, hot: &mut Option<CutDim>, dim: CutDim, row: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let drawn = ui.scope(row);
    let rect = drawn.response.rect;
    let typing = ui.ctx().memory(|m| m.focused()).and_then(|f| ui.ctx().read_response(f)).is_some_and(|r| rect.contains(r.rect.center()));
    // The box being typed in stays lit while the pointer rests on another.
    if typing || (hot.is_none() && ui.rect_contains_pointer(rect)) {
        *hot = Some(dim);
    }
    drawn.inner
}

/// The narrowest form that has the picture beside its boxes; a narrower one has it over them.
const BESIDE: f32 = 330.0;

/// The boxes `add` draws beside the picture of the cut they size.
pub(crate) fn beside_picture<R>(
    ui: &mut egui::Ui,
    form: &mut OperationForm,
    doc: &Document,
    add: impl FnOnce(&mut egui::Ui, &mut OperationForm, &mut Option<CutDim>) -> R,
) -> R {
    let t = Tokens::get();
    let mut hot = None;
    let width = ui.available_width();
    let (pic, out) = if width >= BESIDE {
        let wide = (width * 0.34).min(190.0);
        let top = ui.next_widget_position();
        let area = Rect::from_min_max(pos2(top.x + wide + t.space_8, top.y), pos2(top.x + width, f32::INFINITY));
        let drawn = ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| add(ui, form, &mut hot));
        let tall = drawn.response.rect.height().clamp(ui_kit::row_height() * 4.0, 230.0);
        let bottom = drawn.response.rect.bottom().max(top.y + tall);
        ui.advance_cursor_after_rect(Rect::from_min_max(top, pos2(top.x + width, bottom)));
        (Rect::from_min_size(top, vec2(wide, tall)), drawn.inner)
    } else {
        let (pic, _) = ui.allocate_exact_size(vec2(width, ui_kit::row_height() * 4.0), egui::Sense::hover());
        (pic, add(ui, form, &mut hot))
    };
    paint(ui, form, doc, pic, hot);
    out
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
    let levels = match (mm(&form.top), mm(&form.bottom), mm(&form.stepdown)) {
        (Some(top), Some(bottom), Some(down)) if top > bottom && down > 0.0 => ((top - bottom) / down - 1e-6).ceil().clamp(1.0, 50.0) as usize,
        _ => 1,
    };
    let drill = form.strategy == StrategyChoice::Drill;
    let text = |d: CutDim| -> String {
        match d {
            // A drill's top and bottom are each hole's own.
            CutDim::Top | CutDim::Bottom if drill => "",
            CutDim::Top => form.top.trim(),
            CutDim::Bottom => form.bottom.trim(),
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
    crate::scenario::publish_target("cam:op-picture", pic);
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
}

/// What of a tool its speeds go by.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ToolSize {
    diameter: f64,
    flutes: u32,
    per_rev: bool,
    tap: bool,
}

/// The tool's size for the linked boxes; `None` with no tool or no diameter.
pub(crate) fn tool_size(doc: &Document, form: &OperationForm) -> Option<ToolSize> {
    let tool = doc.manufacture.tool(&form.tool).filter(|t| t.diameter.is_finite() && t.diameter > 0.0)?;
    Some(ToolSize { diameter: tool.diameter, flutes: tool.flutes, per_rev: per_rev_kind(tool.kind), tap: tool.kind == ToolKind::Tap })
}

impl SpeedLinks {
    /// mm for each shown length unit and m/min for each shown surface speed unit.
    fn scales(doc: &Document) -> (f64, f64) {
        if length_input::unit(doc) == "in" { (25.4, 0.3048) } else { (1.0, 1.0) }
    }
}

fn number(text: &str) -> Option<f64> {
    text.trim().parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0)
}

fn linked(form: &OperationForm, doc: &Document, size: ToolSize) -> Linked {
    let rpm = form.typed_rpm(doc);
    let feed = eval_feed(doc, form.feed_text()).ok().filter(|v| v.is_finite() && *v > 0.0);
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
        && let Some(feed) = feed_for(load, form.typed_rpm(doc), size)
    {
        form.set_feed_text(mm_per_min(doc, feed));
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
        form.links.chip = load.map(|l| trim_number(((l / len) * 1e4).round() / 1e4)).unwrap_or_default();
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
    let Some(speed) = number(&form.links.surface) else { return };
    let v = relink(Linked { surface_speed: Some(speed * surf), ..Linked::default() }, Edited::SurfaceSpeed, size.diameter, size.flutes);
    if let Some(rpm) = v.rpm {
        form.spindle_rpm = shown_rpm(rpm);
        // The box being typed in keeps its words.
        form.links.surface_for = Some((form.spindle_rpm.clone(), size));
    }
}

/// The chip load box was typed in: the feed follows it.
fn take_chip(doc: &Document, form: &mut OperationForm, size: ToolSize) {
    let (len, _) = SpeedLinks::scales(doc);
    let Some(load) = number(&form.links.chip).map(|v| v * len) else { return };
    if let Some(feed) = feed_for(load, form.typed_rpm(doc), size) {
        form.set_feed_text(mm_per_min(doc, feed));
        form.links.held = Some(load);
        form.links.chip_for = Some((form.spindle_rpm.clone(), form.feed_text().to_string(), size));
    }
}

/// The surface speed box: SFM, or m/min in a metric design.
pub(crate) fn surface_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
    let label = if length_input::unit(doc) == "in" { tr!("ui.cam_op_surface_sfm") } else { tr!("ui.cam_op_surface_m_min") };
    let Some(size) = tool_size(doc, form) else {
        ui_kit::value_row(ui, label, tr!("ui.cam_feeds_unavailable"));
        return;
    };
    let before = form.links.surface.clone();
    tip(ui, tr!("ui.cam_op_tip_surface"), |ui| ui_kit::expr_row_positive(ui, label, &mut form.links.surface));
    if form.links.surface != before {
        take_surface(doc, form, size);
    }
}

/// The chip load box: a tooth for mills, a turn for drills and the like. A tap's is its pitch.
pub(crate) fn chip_row(doc: &Document, ui: &mut egui::Ui, form: &mut OperationForm) {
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
        ui_kit::value_row(ui, label, tr!("ui.cam_feeds_unavailable"));
        return;
    };
    if size.tap {
        tip(ui, help, |ui| ui_kit::value_row(ui, label, &form.links.chip));
        return;
    }
    let before = form.links.chip.clone();
    tip(ui, help, |ui| ui_kit::expr_row_positive(ui, label, &mut form.links.chip));
    if form.links.chip != before {
        take_chip(doc, form, size);
    }
}

/// A row of picture buttons for a short choice, a dropdown where they don't fit.
pub(crate) fn picture_choice(ui: &mut egui::Ui, label: &str, options: &[&str], icons: &[&str], at: &mut usize) {
    // The label over the pictures, so three fit in a narrow panel.
    ui_kit::with_labels_above(ui, |ui| {
        ui_kit::row(ui, label, |ui| ui_kit::segmented(ui, at, options, ui_kit::Segments { icons, proportional: false, ..Default::default() }));
    });
}

/// What works itself out on the page, and what from: the boxes nobody typed in, by where their
/// numbers come from (George, 2026-12-23: "as much as is possible should be controlled by
/// parameters"). The shop's table marks its own boxes.
pub(crate) fn follow_line(doc: &Document, ui: &mut egui::Ui, form: &OperationForm) {
    let words = follows(doc, form);
    if !words.is_empty() {
        ui_kit::status_line(ui, &words, ui_kit::StatusTone::Dim);
    }
}

pub(crate) fn follows(doc: &Document, form: &OperationForm) -> String {
    let own = |text: &str, filled: &Option<String>| !text.trim().is_empty() && filled.as_deref() == Some(text);
    let tooled = |i: usize, field: ShopField| own(form.shop_text(field), &form.shop_filled[i]) && form.shop_value(doc, field).is_none();
    let contour = form.strategy == StrategyChoice::Contour;
    let spacing = if matches!(form.strategy, StrategyChoice::Adaptive | StrategyChoice::Adaptive3d) {
        tr!("ui.cam_op_optimal_load")
    } else {
        tr!("ui.cam_op_stepover")
    };
    let model = [
        (own(&form.top, &form.filled.top), tr!("ui.cam_op_top")),
        (own(&form.bottom, &form.filled.bottom), tr!("ui.cam_op_bottom")),
        (contour && own(&form.stepdown, &form.filled.stepdown), tr!("ui.cam_op_stepdown")),
    ];
    let tool = [
        (!contour && !matches!(form.strategy, StrategyChoice::Bore) && tooled(3, ShopField::Stepdown), tr!("ui.cam_op_stepdown")),
        (form.strategy != StrategyChoice::Slot && tooled(4, ShopField::Stepover), spacing),
        (form.strategy == StrategyChoice::Bore && own(&form.bore_pitch, &form.filled.bore_pitch), tr!("ui.cam_op_bore_pitch")),
        (form.strategy == StrategyChoice::Face && form.face_ends.is_none(), tr!("ui.cam_op_face_ends")),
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

/// The closed More fold's line: the settings most often looked for in it, with their values.
pub(crate) fn more_line(form: &OperationForm) -> String {
    if !form.strategy.has_passes() {
        return tr!("ui.cam_op_tip_more").to_string();
    }
    let ramp = if form.ramp { form.ramp_angle.trim() } else { tr!("ui.cam_op_shop_off") };
    [
        (tr!("ui.cam_op_lead_radius"), form.lead_radius.trim()),
        (tr!("ui.cam_op_ramp"), ramp),
        (tr!("ui.cam_op_retract"), form.retract.trim()),
        (tr!("ui.cam_op_clearance"), form.clearance.trim()),
    ]
    .iter()
    .map(|(label, value)| format!("{label} {value}"))
    .collect::<Vec<_>>()
    .join(" · ")
}

#[cfg(test)]
#[path = "manufacture_operation_layout_tests.rs"]
mod tests;
