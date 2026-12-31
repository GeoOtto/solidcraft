//! The Tools panel's list: the job's tools, one line a tool (George, 2026-12-22: "give the tool
//! menu more attention and make it better like you did with the print menu"). The chips over the
//! list pick which tools show, the box finds one by name, size or T number, and a click on a line
//! opens the rest of it under the line: the tool drawn to size, its speeds and feeds, the
//! operations that use it, what its library has different, then Edit, Copy and Remove. A wider
//! panel shows more columns.

use super::*;
use crate::manufacture_tool_figure::{ToolSize, end_of};
use solidcraft_theme::Tokens;

use crate::manufacture_stick_out::OfTool;

/// A column of the job's tool list. Each one sorts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ToolColumn {
    #[default]
    Number,
    Description,
    Kind,
    Diameter,
    CornerRadius,
    FluteLength,
    StickOut,
    /// The shortest it can stick out and still clear in every toolpath that has it.
    Shortest,
    Holder,
    /// How many of the program's operations use the tool.
    Uses,
}

/// Which tools the list shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Mills,
    Holes,
    NotUsed,
    Differs,
}

fn makes_holes(kind: ToolKind) -> bool {
    matches!(
        kind,
        ToolKind::Drill
            | ToolKind::SpotDrill
            | ToolKind::CenterDrill
            | ToolKind::CounterSink
            | ToolKind::CounterBore
            | ToolKind::Reamer
            | ToolKind::BoringBar
            | ToolKind::Tap
    )
}

impl Filter {
    pub const ALL: [Self; 5] = [Self::All, Self::Mills, Self::Holes, Self::NotUsed, Self::Differs];

    /// Whether the list shows a tool of `kind` that `used` operations use, and whose library
    /// `differs` from it.
    pub fn has(self, kind: ToolKind, used: usize, differs: bool) -> bool {
        match self {
            Self::All => true,
            Self::Mills => !makes_holes(kind) && !matches!(kind, ToolKind::Probe | ToolKind::Other),
            Self::Holes => makes_holes(kind),
            Self::NotUsed => used == 0,
            Self::Differs => differs,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::All => "cam_tools_all",
            Self::Mills => "cam_tools_mills",
            Self::Holes => "cam_tools_holes",
            Self::NotUsed => "cam_tools_not_used",
            Self::Differs => "cam_tools_differs",
        }
    }

    fn label(self, count: usize) -> String {
        let count = &count.to_string();
        match self {
            Self::All => tr!("ui.cam_tools_show_all", count = count),
            Self::Mills => tr!("ui.cam_tools_show_mills", count = count),
            Self::Holes => tr!("ui.cam_tools_show_holes", count = count),
            Self::NotUsed => tr!("ui.cam_tools_show_not_used", count = count),
            Self::Differs => tr!("ui.cam_tools_show_differs", count = count),
        }
        .to_string()
    }

    fn help(self) -> &'static str {
        match self {
            Self::All => tr!("ui.cam_tools_show_all_help"),
            Self::Mills => tr!("ui.cam_tools_show_mills_help"),
            Self::Holes => tr!("ui.cam_tools_show_holes_help"),
            Self::NotUsed => tr!("ui.cam_tools_show_not_used_help"),
            Self::Differs => tr!("ui.cam_tools_show_differs_help"),
        }
    }
}

pub(crate) fn tip(response: egui::Response, text: &str) -> egui::Response {
    ui_kit::BackingTooltipExt::backing_on_hover_text(response, text)
}

pub(crate) fn kind_of(t: &Value) -> ToolKind {
    serde_json::from_value::<ToolKind>(t["kind"].clone()).unwrap_or(ToolKind::Other)
}

/// The columns a list `width` points wide shows, left to right: the number and the name always,
/// the diameter and stick-out next, then the rest as the panel is dragged wider.
pub fn columns_for(width: f32) -> Vec<ToolColumn> {
    let mut out = vec![ToolColumn::Number, ToolColumn::Description, ToolColumn::Diameter];
    for (from, column) in [
        (320.0, ToolColumn::StickOut),
        (460.0, ToolColumn::Shortest),
        (560.0, ToolColumn::FluteLength),
        (640.0, ToolColumn::CornerRadius),
        (780.0, ToolColumn::Holder),
        (380.0, ToolColumn::Uses),
    ] {
        if width >= from {
            out.push(column);
        }
    }
    out
}

/// How much wider than a short name's room the names of `tools` are, up to a long one's: the other
/// columns give way to them before they are cut to a few letters (the pilot part's own tool list,
/// 2026-12-25).
fn names_past(ui: &egui::Ui, tools: &[Value], side: f32) -> f32 {
    let (font, ink) = (egui::FontId::proportional(Tokens::get().font_label), Tokens::get().form_ink);
    let width = |t: &Value| ui.painter().layout_no_wrap(name_of(t), font.clone(), ink).size().x;
    let widest = tools.iter().map(width).fold(0.0, f32::max);
    // The type's picture and the space round it, less the room a short name has.
    (widest + side * 1.5 - side * 4.0).clamp(0.0, side * 7.0)
}

fn column_label(column: ToolColumn) -> &'static str {
    match column {
        ToolColumn::Number => tr!("ui.cam_tools_column_t"),
        ToolColumn::Description => tr!("ui.cam_tools_column_name"),
        ToolColumn::Kind => tr!("ui.cam_tool_kind"),
        ToolColumn::Diameter => tr!("ui.cam_tools_column_diameter"),
        ToolColumn::CornerRadius => tr!("ui.cam_tools_column_corner"),
        ToolColumn::FluteLength => tr!("ui.cam_tools_column_flutes"),
        ToolColumn::StickOut => tr!("ui.cam_tools_column_stick_out"),
        ToolColumn::Shortest => tr!("ui.cam_tools_column_shortest"),
        ToolColumn::Holder => tr!("ui.cam_tools_column_holder"),
        ToolColumn::Uses => tr!("ui.cam_tools_column_used_by"),
    }
}

/// The diameter column's heading with the design's unit: "Dia. (in)". A size in the other unit
/// says its own.
pub(crate) fn diameter_heading(doc: &Document) -> String {
    format!("{} ({})", column_label(ToolColumn::Diameter), length_input::unit(doc))
}

/// A length for a list, without its unit (the panel is in the shop's one unit); blank when not
/// known (0).
pub(crate) fn size_text(doc: &Document, v: &Value) -> String {
    let mm = num(v);
    if mm > 0.0 {
        let text = crate::manufacture_window::tool_size(doc, mm);
        text.trim_end_matches(length_input::unit(doc)).trim().to_string()
    } else {
        String::new()
    }
}

/// A tool's diameter in both units, its own first (`5mm [.1969]`); with `named`, a drill's
/// fraction, letter or number before it.
pub(crate) fn across_text(doc: &Document, t: &Value, named: bool) -> String {
    use crate::manufacture_tool_dual as dual;
    let mm = num(&t["diameter"]);
    if mm <= 0.0 {
        return String::new();
    }
    let made = dual::read(doc, kind_of(t), mm, t["description"].as_str().unwrap_or_default());
    if named { dual::both(doc, &made, mm) } else { format!("{} {}", dual::across(doc, &made, mm), dual::other(&made, mm)) }
}

/// A tool's name in a list: what it is called in the library, else what it is.
pub(crate) fn name_of(t: &Value) -> String {
    match t["description"].as_str().map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => d.to_string(),
        None => kind_label(kind_of(t)).to_string(),
    }
}

/// The tool type's picture, then `name`, cut short to leave room for `mark` at the cell's right
/// end (its text and colour). With `dot`, a dot in that colour stands in for the text where
/// the name needs the room.
pub(crate) fn name_cell(ui: &mut egui::Ui, kind: ToolKind, name: &str, strong: bool, mark: Option<(&str, egui::Color32)>, dot: bool) {
    let t = Tokens::get();
    let rect = ui.available_rect_before_wrap();
    let side = rect.height().min(ui_kit::row_height());
    let icon = egui::Rect::from_center_size(egui::pos2(rect.left() + side / 2.0, rect.center().y), egui::vec2(side, side));
    solidcraft_ui_kit::tint::icon(ui.painter(), icon.shrink(side * 0.12), kind_icon(kind), 1.0);
    let mut words = egui::Rect::from_min_max(egui::pos2(icon.right() + t.space_4, rect.top()), rect.max);
    let width_of = |text: &str, size: f32| ui.painter().layout_no_wrap(text.to_owned(), egui::FontId::proportional(size), t.form_ink).size().x.ceil();
    let fits = |text: &str| width_of(name, t.font_label) + t.space_4 + width_of(text, t.font_small) <= words.width();
    if let Some((_, colour)) = mark.filter(|(text, _)| dot && !fits(text)) {
        let radius = side * 0.24;
        let at = egui::pos2(words.right() - radius, words.center().y);
        ui.painter().circle_filled(at, radius, colour);
        ui.painter().text(at, egui::Align2::CENTER_CENTER, "!", egui::FontId::proportional(t.font_small), t.panel);
        words.max.x = at.x - radius - t.space_4;
    } else if let Some((text, colour)) = mark {
        let font = egui::FontId::proportional(t.font_small);
        let width = width_of(text, t.font_small);
        // The mark never takes more than half the name's room.
        let left = (words.right() - width).max(words.center().x);
        ui_kit::paint_text(ui, egui::Rect::from_min_max(egui::pos2(left, words.top()), words.max), text, font, colour, false);
        words.max.x = left - t.space_4;
    }
    let ink = if strong { t.selected_ink } else { t.form_ink };
    ui_kit::paint_text(ui, words, name, egui::FontId::proportional(t.font_label), ink, false);
}

/// The offsets that are not the tool's T number, said in red, and the button that sets them to it.
fn offsets_box(ui: &mut egui::Ui, tool: &Value, run: &mut Option<(&'static str, Value)>) {
    if crate::manufacture_tool_offsets::apart(tool).is_none() {
        return;
    }
    let t = Tokens::get();
    ui.add_space(t.space_4);
    let frame = egui::Frame::NONE
        .inner_margin(egui::Margin::same(t.space_8 as i8))
        .corner_radius(t.control_radius)
        .stroke(egui::Stroke::new(1.0, t.form_error));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        if crate::manufacture_tool_offsets::note(ui, tool) {
            let mut fixed = tool.clone();
            crate::manufacture_tool_offsets::follow(&mut fixed);
            *run = Some(("cam.tools.add", json!({ "tools": [fixed] })));
        }
    });
}

/// What the list's clicks asked for besides a command.
enum Press {
    Edit,
    Copy,
}

pub(super) fn body(app: &mut crate::SolveApp, ui: &mut egui::Ui, w: &mut ToolsWindow, pass: &mut Pass) {
    buttons(app, ui, w, pass);
    let side = ui_kit::row_height();
    let shown_columns = columns_for(ui.available_width() - names_past(ui, &pass.tools, side));
    if !shown_columns.contains(&pass.order.column) {
        // Sorted by a column this width leaves out: nothing would say why, so by T number.
        sort_tools(&mut pass.tools, ToolOrder::default(), &pass.used, &pass.stick_outs);
    }
    let differs = |id: &str| w.drift.as_ref().and_then(|(_, d)| d.get(id)).and_then(drift_mark);
    // The list's tools with what the filters and the marks need, worked out once.
    let all: Vec<(&Value, &str, ToolKind, usize, Option<(String, bool)>)> = pass
        .tools
        .iter()
        .map(|t| {
            let id = t["id"].as_str().unwrap_or_default();
            (t, id, kind_of(t), pass.used.get(id).map_or(0, Vec::len), differs(id))
        })
        .collect();
    if !all.is_empty() {
        ui_kit::search_field(ui, egui::Id::unique("cam_tools_find"), &mut w.find, tr!("ui.cam_tools_find_hint"));
        ui.horizontal_wrapped(|ui| {
            for filter in Filter::ALL {
                let count = all.iter().filter(|(_, _, kind, used, mark)| filter.has(*kind, *used, mark.is_some())).count();
                // An empty kind is left out, but never the one showing.
                if (count > 0 || filter == w.filter || filter == Filter::All)
                    && tip(ui_kit::choice_chip(ui, filter.key(), &filter.label(count), filter == w.filter), filter.help()).clicked()
                {
                    w.filter = filter;
                }
            }
        });
    }
    let shown: Vec<_> =
        all.iter().filter(|(t, _, kind, used, mark)| w.filter.has(*kind, *used, mark.is_some()) && finds(&app.session.doc, t, &w.find)).collect();
    let diameter = diameter_heading(&app.session.doc);
    let columns: Vec<ui_kit::Column<'_>> = shown_columns
        .iter()
        .map(|c| match c {
            ToolColumn::Description => ui_kit::Column::new(column_label(*c), 1.0).flex().min_content_width(side * 3.0),
            ToolColumn::Holder => ui_kit::Column::new(column_label(*c), 0.5).flex().min_content_width(side * 3.0),
            // Room for the heading and its sort arrow.
            ToolColumn::Number => ui_kit::Column::new(column_label(*c), 0.1).min_content_width(side * 1.2),
            ToolColumn::Diameter => ui_kit::Column::new(&diameter, 0.1).min_content_width(side * 3.6),
            ToolColumn::FluteLength => ui_kit::Column::new(column_label(*c), 0.1).min_content_width(side * 3.1),
            _ => ui_kit::Column::new(column_label(*c), 0.1).min_content_width(side * 2.5),
        })
        .collect();
    let empty = if all.is_empty() { tr!("ui.cam_tools_none_yet") } else { tr!("ui.cam_tools_none_found") };
    let mut pick = w.pick.clone();
    let mut press = None;
    let mut order = pass.order;
    let mut run = None;
    egui::ScrollArea::vertical().id_salt("cam_tools_list").auto_shrink([false, false]).show(ui, |ui| {
        ui_kit::table_fitted(ui, "cam_tools", &columns, empty, |ui, table| {
            table.headers(ui, |ui, index| {
                let Some(column) = shown_columns.get(index).copied() else { return false };
                let mut sort = if order.column == column { order.sort } else { ui_kit::Sort::Listed };
                let before = sort;
                let heading = if column == ToolColumn::Diameter { diameter.as_str() } else { column_label(column) };
                let response = ui_kit::sort_header(ui, heading, &mut sort);
                solidcraft_ui_registry::publish_handle(&format!("cam:tools:sort:{column:?}"), response.rect.center());
                if sort != before {
                    order = ToolOrder { column, sort };
                }
                true
            });
            for (t, id, kind, used, mark) in shown {
                let open = pick.as_deref() == Some(*id);
                let doc = &app.session.doc;
                let apart = crate::manufacture_tool_offsets::apart(t);
                let short = short_mark(apart.as_deref(), mark.is_some());
                let shortest = pass.stick_outs.get(*id);
                let line = table.row(ui, id, open, |cells| {
                    for column in &shown_columns {
                        cells.cell(|ui| cell(ui, doc, t, *kind, (*used, shortest), open, short, *column));
                    }
                });
                solidcraft_ui_registry::publish_handle(&format!("cam:tool:{id}"), line.rect.center());
                let mut hover = format!("{} ({})", name_of(t), kind_label(*kind));
                if let Some(words) = crate::manufacture_tool_offsets::words(t) {
                    hover = format!("{hover}\n{words}");
                }
                if let Some((m, _)) = mark {
                    hover = format!("{hover}\n{m}");
                }
                // What the names left no room for.
                let no_room = |c: &ToolColumn| !shown_columns.contains(c) && (*c != ToolColumn::Shortest || *used > 0);
                for column in [ToolColumn::StickOut, ToolColumn::Shortest, ToolColumn::Uses].into_iter().filter(no_room) {
                    let label = if column == ToolColumn::Shortest { tr!("ui.cam_tools_shortest_stick_out") } else { column_label(column) };
                    hover = format!("{hover}\n{label}: {}", words(doc, t, *kind, (*used, shortest), column));
                }
                let line = tip(line, &hover);
                if line.double_clicked() {
                    pick = Some((*id).to_string());
                    press = Some(((*t).clone(), Press::Edit));
                } else if line.clicked() {
                    pick = if open { None } else { Some((*id).to_string()) };
                }
                if open {
                    let under = egui::Margin { left: 14, right: 12, top: 6, bottom: 12 };
                    egui::Frame::NONE.inner_margin(under).show(ui, |ui| {
                        ui.push_id(("cam_tools_more", *id), |ui| {
                            if let Some(p) = more(app, ui, w, t, id, *kind, pass.used.get(*id).map_or(&[], Vec::as_slice), &mut run) {
                                press = Some(((*t).clone(), p));
                            }
                        });
                    });
                }
            }
        });
    });
    w.pick = pick;
    pass.order = order;
    if run.is_some() {
        pass.run = run;
    }
    let doc = &app.session.doc;
    match press {
        Some((t, Press::Edit)) => w.form = Some(Box::new(ToolForm::edit(doc, &t))),
        Some((t, Press::Copy)) => w.form = Some(Box::new(ToolForm::copy_of(doc, &pass.program, &t))),
        None => {}
    }
}

/// The job's own tools above the library picker: how many, a few lines of them where the panel is
/// tall enough, and the way back to the whole list. Pressed, it is that way back: `Some` with the
/// tool whose line was pressed.
pub(super) fn strip(app: &crate::SolveApp, ui: &mut egui::Ui, w: &ToolsWindow, pass: &Pass) -> Option<Option<String>> {
    let t = Tokens::get();
    let mut pressed = None;
    let side = ui_kit::row_height();
    // The library below keeps at least a dozen rows; on a short screen the strip gives way first.
    let room_for = (ui.available_height() - side * 12.0).min(side * 5.5);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), t.control_height.max(side)),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            let show = ui_kit::icon_label_button(ui, tr!("ui.cam_tools_strip_open"), "list", true, false);
            if tip(show, tr!("ui.cam_tools_strip_open_help")).clicked() {
                pressed = Some(None);
            }
            let words = tr!("ui.cam_tools_strip_heading", count = &pass.tools.len().to_string());
            let room = ui.available_rect_before_wrap();
            ui_kit::paint_text(ui, room, &words, egui::FontId::proportional(t.font_label), t.form_ink, false);
        },
    );
    if room_for < side * 2.0 || pass.tools.is_empty() {
        return pressed;
    }
    let doc = &app.session.doc;
    let diameter = diameter_heading(doc);
    let columns = [
        ui_kit::Column::new(column_label(ToolColumn::Number), 0.1).min_content_width(side * 1.2),
        ui_kit::Column::new(column_label(ToolColumn::Description), 1.0).flex().min_content_width(side * 3.0),
        ui_kit::Column::new(&diameter, 0.1).min_content_width(side * 3.6),
    ];
    egui::ScrollArea::vertical().id_salt("cam_tools_strip").max_height(room_for).auto_shrink([false, true]).show(ui, |ui| {
        ui_kit::table_fitted(ui, "cam_tools_strip", &columns, "", |ui, table| {
            for tool in &pass.tools {
                let id = tool["id"].as_str().unwrap_or_default();
                let kind = kind_of(tool);
                let apart = crate::manufacture_tool_offsets::apart(tool);
                let differs = w.drift.as_ref().and_then(|(_, d)| d.get(id)).and_then(drift_mark);
                let short = short_mark(apart.as_deref(), differs.is_some());
                let line = table.row(ui, id, false, |cells| {
                    for column in [ToolColumn::Number, ToolColumn::Description, ToolColumn::Diameter] {
                        cells.cell(|ui| cell(ui, doc, tool, kind, (1, None), false, short, column));
                    }
                });
                if tip(line, &format!("{} ({})", name_of(tool), kind_label(kind))).clicked() {
                    pressed = Some(Some(id.to_string()));
                }
            }
        });
    });
    pressed
}

/// The mark on a tool's line: a wrong offset is said before a difference from the library.
fn short_mark(apart: Option<&str>, differs: bool) -> Option<(&str, egui::Color32)> {
    match apart {
        Some(words) => Some((words, Tokens::get().form_error)),
        None => differs.then(|| (tr!("ui.cam_tools_mark_differs"), Tokens::get().warning)),
    }
}

/// Add from library, New tool, and the rest behind the dots.
fn buttons(app: &crate::SolveApp, ui: &mut egui::Ui, w: &mut ToolsWindow, pass: &mut Pass) {
    ui.horizontal_wrapped(|ui| {
        let add = ui_kit::icon_label_action(ui, tr!("ui.cam_tools_pick_open"), Some("library"), true, true);
        if tip(add, tr!("ui.cam_tools_pick_open_help")).clicked() {
            pass.open_picker = true;
        }
        let new = ui_kit::icon_label_action(ui, tr!("ui.cam_tool_new"), Some("new"), true, false);
        if tip(new, tr!("ui.cam_tool_new_help")).clicked() {
            w.form = Some(Box::new(ToolForm::new(&app.session.doc, &pass.program)));
        }
        let more = ui_kit::icon_action(ui, tr!("ui.cam_tools_more"), "dots", true, false);
        let mut import = ui_kit::Item::action("cam_tools_import", tr!("ui.cam.import_tools"), "import");
        import.tip = Some(tr!("ui.cam_tools_import_help").to_string());
        let mut check = ui_kit::Item::action("cam_tools_check", tr!("ui.cam_tools_check_libraries"), "refresh");
        check.tip = Some(tr!("ui.cam_tools_check_libraries_help").to_string());
        match ui_kit::Menu::button_items(&more, &[check, import]).map(|i| i.id).as_deref() {
            Some("cam_tools_check") => w.check_libraries(),
            Some(_) => pass.import = true,
            None => {}
        }
    });
}

/// Whether the words typed in the find box are in the tool's name, type, T number or diameter.
pub fn finds(doc: &Document, t: &Value, find: &str) -> bool {
    let find = find.trim().to_lowercase();
    if find.is_empty() {
        return true;
    }
    let size = size_text(doc, &t["diameter"]);
    // `.5` finds a tool shown as 0.5.
    let short = size.strip_prefix('0').unwrap_or(&size);
    let both = across_text(doc, t, true).replace(['[', ']'], "");
    let words = format!("t{} {} {} {size} {short} {both}", t["number"], name_of(t), kind_label(kind_of(t))).to_lowercase();
    find.split_whitespace().all(|w| words.contains(w))
}

#[allow(clippy::too_many_arguments)]
fn cell(
    ui: &mut egui::Ui,
    doc: &Document,
    t: &Value,
    kind: ToolKind,
    (used, shortest): (usize, Option<&OfTool>),
    open: bool,
    mark: Option<(&str, egui::Color32)>,
    column: ToolColumn,
) {
    if column == ToolColumn::Description {
        return name_cell(ui, kind, &name_of(t), open, mark, true);
    }
    let tokens = Tokens::get();
    let words = words(doc, t, kind, (used, shortest), column);
    let ink = match column {
        ToolColumn::StickOut | ToolColumn::Shortest if shortest.is_some_and(|s| s.too_short) => tokens.error,
        ToolColumn::Uses | ToolColumn::Shortest if used == 0 => tokens.form_dim,
        _ if open => tokens.selected_ink,
        ToolColumn::Shortest if shortest.is_some_and(|s| s.shortest().is_none()) => tokens.form_dim,
        _ => tokens.form_ink,
    };
    let rect = ui.available_rect_before_wrap();
    ui_kit::paint_text(ui, rect, &words, egui::FontId::proportional(tokens.font_label), ink, false);
}

/// What `column` says of a tool.
fn words(doc: &Document, t: &Value, kind: ToolKind, (used, shortest): (usize, Option<&OfTool>), column: ToolColumn) -> String {
    match column {
        ToolColumn::Number => format!("T{}", t["number"]),
        ToolColumn::Description => name_of(t),
        ToolColumn::Kind => kind_label(kind).to_string(),
        ToolColumn::Diameter => across_text(doc, t, false),
        ToolColumn::CornerRadius => size_text(doc, &t["corner_radius"]),
        ToolColumn::FluteLength => size_text(doc, &t["flute_length"]),
        ToolColumn::StickOut => size_text(doc, &t["body_length"]),
        ToolColumn::Shortest if used == 0 => tr!("ui.cam_tools_not_used").to_string(),
        ToolColumn::Shortest => shortest.map(|all| crate::manufacture_stick_out::shortest_words(doc, all)).unwrap_or_default(),
        ToolColumn::Holder => holder_name(t).to_string(),
        ToolColumn::Uses => uses_text(used),
    }
}

/// How many operations use a tool, in words.
fn uses_text(used: usize) -> String {
    match used {
        0 => tr!("ui.cam_tools_not_used").to_string(),
        1 => tr!("ui.cam_tools_one_op").to_string(),
        n => tr!("ui.cam_tools_ops", count = &n.to_string()).to_string(),
    }
}

/// A tool's speed and its feed, each with the number a machinist checks it by (surface speed;
/// feed per tooth, or per turn for a hole tool). A part that is not known is left out.
pub fn speeds(doc: &Document, t: &Value) -> (String, String) {
    let kind = kind_of(t);
    let mut feeds = ToolForm::edit(doc, t).feeds;
    let pitch = if kind == ToolKind::Tap { t["thread_pitch"].as_f64() } else { None };
    let flutes = t["flutes"].as_u64().and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
    let tool = crate::manufacture_feeds::FeedTool { diameter: num(&t["diameter"]), flutes, tap_pitch: pitch };
    crate::manufacture_feeds::sync(doc, &mut feeds, &mut Seen::default(), tool);
    let inch = length_input::unit(doc) == "in";
    let per_rev = solidcraft_cam_library::linked::per_rev_kind(kind);
    let rpm = tr!("ui.cam_tools_rpm", value = &feeds.rpm).to_string();
    let (surface, feed) = if inch {
        (tr!("ui.cam_tools_sfm", value = &feeds.surface_speed).to_string(), tr!("ui.cam_tools_ipm", value = &feeds.feed).to_string())
    } else {
        (tr!("ui.cam_tools_m_min", value = &feeds.surface_speed).to_string(), tr!("ui.cam_tools_mm_min", value = &feeds.feed).to_string())
    };
    let chip = if per_rev { &feeds.feed_per_rev } else { &feeds.feed_per_tooth };
    let load = match (per_rev, inch) {
        (true, true) => tr!("ui.cam_tools_ipr", value = chip),
        (true, false) => tr!("ui.cam_tools_mm_rev", value = chip),
        (false, true) => tr!("ui.cam_tools_ipt", value = chip),
        (false, false) => tr!("ui.cam_tools_mm_tooth", value = chip),
    }
    .to_string();
    let join =
        |parts: [(&String, String); 2]| parts.into_iter().filter(|(v, _)| !v.trim().is_empty()).map(|(_, s)| s).collect::<Vec<_>>().join(" · ");
    (join([(&feeds.rpm, rpm), (&feeds.surface_speed, surface)]), join([(&feeds.feed, feed), (chip, load)]))
}

/// The rest of a tool, under its line.
#[allow(clippy::too_many_arguments)]
fn more(
    app: &crate::SolveApp,
    ui: &mut egui::Ui,
    w: &ToolsWindow,
    t: &Value,
    id: &str,
    kind: ToolKind,
    ops: &[String],
    run: &mut Option<(&'static str, Value)>,
) -> Option<Press> {
    let doc = &app.session.doc;
    offsets_box(ui, t, run);
    let shortest = (!ops.is_empty()).then(|| crate::manufacture_stick_out::of_tool(app, id)).filter(|all| all.used > 0);
    sizes(ui, doc, t, kind, shortest.map(|all| crate::manufacture_stick_out::shortest_words(doc, &all)));
    let (speed, feed) = speeds(doc, t);
    let line = |ui: &mut egui::Ui, label: &str, value: &str| {
        if !value.is_empty() {
            ui_kit::value_row(ui, label, value);
        }
    };
    line(ui, tr!("ui.cam_tools_speed"), &speed);
    line(ui, tr!("ui.cam_tools_feed"), &feed);
    line(ui, tr!("ui.cam_tools_column_holder"), holder_name(t));
    line(ui, tr!("ui.cam_tools_column_used_by"), &if ops.is_empty() { uses_text(0) } else { ops.join(", ") });
    let folder = app.preferences.cam_tool_library.trim().to_string();
    if let Some(entry) = w.drift.as_ref().and_then(|(_, d)| d.get(id)) {
        library_box(ui, entry, &folder, id, run);
    }
    let mut press = None;
    ui.add_space(Tokens::get().space_4);
    ui.horizontal_wrapped(|ui| {
        if tip(ui_kit::icon_label_action(ui, tr!("ui.cam.edit"), Some("edit"), true, false), tr!("ui.cam_tools_edit_help")).clicked() {
            press = Some(Press::Edit);
        }
        if tip(ui_kit::icon_label_action(ui, tr!("ui.cam_tools_copy"), Some("copy"), true, false), tr!("ui.cam_tools_copy_tool_help")).clicked() {
            press = Some(Press::Copy);
        }
        // A tool not linked to a library can be saved into one, and is then linked to it.
        if t.get("source").is_none_or(Value::is_null) && !w.libraries.is_empty() {
            let save = tip(ui_kit::icon_label_action(ui, tr!("ui.cam_tools_save"), Some("export"), true, false), tr!("ui.cam_tools_save_help"));
            let items: Vec<_> = w.libraries.iter().map(|name| ui_kit::Item::action(&format!("cam_tools_save:{name}"), name, "library")).collect();
            if let Some(to) = ui_kit::Menu::button_items(&save, &items).and_then(|i| i.id.strip_prefix("cam_tools_save:").map(str::to_string)) {
                *run = Some(("cam.tools.library_copy", json!({ "folder": folder, "to": to, "tools": [id] })));
            }
        }
        // The engine keeps a tool its operations use: say so before the press.
        let free = ops.is_empty();
        let why = if free { tr!("ui.cam_tools_remove_help") } else { tr!("ui.cam_tools_remove_used") };
        let remove = ui_kit::icon_label_button(ui, tr!("ui.cam_tools_remove"), "delete", free, true);
        let clicked = remove.clicked();
        if free {
            tip(remove, why);
        } else {
            ui_kit::BackingTooltipExt::backing_on_disabled_hover_text(remove, why);
        }
        if clicked && free {
            *run = Some(("cam.tool.remove", json!({ "tool": id })));
        }
    });
    press
}

/// A tool's sizes in words, each with the size its drawing lights up. `shortest` is what is known of the
/// shortest it can stick out: at the panel's usual width the list has no column for it.
pub(crate) fn size_lines(doc: &Document, t: &Value, kind: ToolKind, shortest: Option<String>) -> Vec<(Option<ToolDim>, &'static str, String)> {
    let mut lines: Vec<(Option<ToolDim>, &'static str, String)> = figure_dims(kind)
        .into_iter()
        .map(|d| {
            let len = |key: &str| size_text(doc, &t[key]);
            let (label, value) = match d {
                ToolDim::Diameter => (tr!("ui.cam_tool_diameter"), across_text(doc, t, true)),
                ToolDim::CornerRadius => (tr!("ui.cam_tools_corner_radius"), len("corner_radius")),
                ToolDim::TipAngle => {
                    let angle =
                        t["tip_angle"].as_f64().map(|a| format!("{}°", trim_number((a.to_degrees() * 1e3).round() / 1e3))).unwrap_or_default();
                    (tr!("ui.cam_tool_tip_angle"), angle)
                }
                ToolDim::TipDiameter => (tr!("ui.cam_tools_tip_diameter"), len("tip_diameter")),
                ToolDim::ThreadPitch => (tr!("ui.cam_tool_thread_pitch"), len("thread_pitch")),
                ToolDim::FluteLength => (tr!("ui.cam_tool_flute_length"), len("flute_length")),
                ToolDim::StickOut => (tr!("ui.cam_tools_column_stick_out"), len("body_length")),
                ToolDim::ShankDiameter => (tr!("ui.cam_tool_shank_diameter"), len("shaft_diameter")),
            };
            (Some(d), label, value)
        })
        .filter(|(_, _, v)| !v.is_empty())
        .collect();
    if let Some(shortest) = shortest {
        let at = lines.iter().position(|(d, ..)| *d == Some(ToolDim::StickOut)).map_or(lines.len(), |i| i + 1);
        lines.insert(at, (None, tr!("ui.cam_tools_shortest_stick_out"), shortest));
    }
    if let Some(n) = t["flutes"].as_u64().filter(|n| *n > 0) {
        lines.push((None, tr!("ui.cam_tool_flutes"), n.to_string()));
    }
    lines
}

/// The tool drawn to its sizes, and the sizes beside it; the one pointed at lights up.
fn sizes(ui: &mut egui::Ui, doc: &Document, t: &Value, kind: ToolKind, shortest: Option<String>) {
    let tokens = Tokens::get();
    let lines = size_lines(doc, t, kind, shortest);
    let step = tokens.font_label + tokens.space_8;
    let height = (lines.len() as f32 * step).max(ui_kit::row_height() * 5.0);
    // On a wide panel the numbers stay near their names.
    let width = ui.available_width().min(tokens.form_label_width * 6.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    let picture = egui::Rect::from_min_size(rect.min, egui::vec2((rect.width() * 0.4).min(150.0), height));
    let left = picture.right() + tokens.space_12;
    let mut slots = Vec::new();
    let mut top = rect.top() + (height - lines.len() as f32 * step) / 2.0;
    for (dim, label, value) in &lines {
        let row = egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(rect.right(), top + step));
        let hot = dim.is_some() && ui.rect_contains_pointer(row);
        let (name, number) = row.split_left_right_at_fraction(0.62);
        let font = egui::FontId::proportional(tokens.font_label);
        ui_kit::paint_text(ui, name, label, font.clone(), if hot { tokens.form_primary } else { tokens.form_dim }, false);
        ui_kit::paint_text(ui, number, value, font, if hot { tokens.form_primary } else { tokens.form_ink }, false);
        if let Some(dim) = dim {
            tip(ui.interact(row, ui.scope_id().with(("cam_tools_size", *label)), egui::Sense::hover()), dim_help(Some(*dim)));
            slots.push((*dim, row, hot));
        }
        top += step;
    }
    let size = ToolSize {
        diameter: num(&t["diameter"]),
        corner_radius: num(&t["corner_radius"]),
        tip_angle: num(&t["tip_angle"]),
        tip_diameter: num(&t["tip_diameter"]),
        flute_length: num(&t["flute_length"]),
        stick_out: num(&t["body_length"]),
        shank_diameter: num(&t["shaft_diameter"]),
    };
    crate::manufacture_tool_figure::paint(ui.painter(), picture, end_of(kind), &size, &slots);
}

/// What a linked tool and its library have different, and the person's pick of which way it goes.
/// Nothing is drawn for a tool that matches.
fn library_box(ui: &mut egui::Ui, entry: &Value, folder: &str, id: &str, run: &mut Option<(&'static str, Value)>) {
    let (lines, take, send) = drift_lines(entry);
    if lines.is_empty() {
        return;
    }
    let t = Tokens::get();
    ui.add_space(t.space_4);
    let frame =
        egui::Frame::NONE.inner_margin(egui::Margin::same(t.space_8 as i8)).corner_radius(t.control_radius).stroke(egui::Stroke::new(1.0, t.warning));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        for line in &lines {
            ui.add(egui::Label::new(egui::RichText::new(line).color(t.form_ink)).wrap());
        }
        ui.horizontal_wrapped(|ui| {
            // A setting changed on both sides takes the library's: say whose change goes before
            // the press.
            let has = |k: &str| entry[k].as_array().is_some_and(|a| !a.is_empty());
            let take_help = if has("conflict") {
                tr!("ui.cam_tools_link_take_replaces", fields = &settings(&entry["conflict"])).to_string()
            } else {
                tr!("ui.cam_tools_link_take_help").to_string()
            };
            if take && tip(ui_kit::icon_label_action(ui, tr!("ui.cam_tools_link_take"), Some("import"), true, false), &take_help).clicked() {
                *run = Some(("cam.tools.take_master", json!({ "folder": folder, "tool": id })));
            }
            if has("job") && !library_unreadable(entry) {
                let button = ui_kit::icon_label_action(ui, tr!("ui.cam_tools_link_send"), Some("export"), send, false);
                if send && button.clicked() {
                    *run = Some(("cam.tools.send_master", json!({ "folder": folder, "tool": id })));
                }
                if send {
                    tip(button, tr!("ui.cam_tools_link_send_help"));
                } else {
                    ui_kit::BackingTooltipExt::backing_on_disabled_hover_text(button, tr!("ui.cam_tools_link_send_clash"));
                }
            }
        });
    });
}
