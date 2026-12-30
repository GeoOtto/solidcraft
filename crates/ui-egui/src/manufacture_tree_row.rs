//! A toolpath's row in the main Manufacture panel: its picture and name, then its tool, its cut
//! time and its marks in columns that line up from row to row. Two looks to
//! pick from: one line each, or two with the tool, the
//! kind of toolpath and the time under the name.

use egui::{FontId, Rect, Response, Sense, pos2, vec2};
use solidcraft_theme::Tokens;

use crate::manufacture_rows as rows;
use crate::ui_kit;

/// The room the marks column takes when they need less, points.
pub(crate) const MARKS: f32 = 24.0;

/// What a [`toolpath`] row says.
pub(crate) struct Row<'a> {
    /// The toolpath's id: its handles for the control channel are `cam:{key}` and so on.
    pub key: &'a str,
    pub icon: &'a str,
    pub name: &'a str,
    /// Its tool, as `T3`; empty for one with none.
    pub tool: &'a str,
    /// Its length or diameter offset is not its T number: the number is red.
    pub tool_wrong: bool,
    /// What kind of toolpath it is, for the second line.
    pub kind: &'a str,
    /// How long it cuts for; empty while that is not known.
    pub time: &'a str,
    /// Has a note to the operator: a small sheet stands after its name.
    pub note: bool,
    pub picked: bool,
    /// The simulation is cutting it now: lit, with a play mark before its picture.
    pub cutting: bool,
    /// Turned off: faded.
    pub dim: bool,
    /// Room for its marks at its end, points.
    pub marks: f32,
    pub two_lines: bool,
    /// Whether its toolpath can be hidden: one still being made in its form can't.
    pub eye: bool,
}

/// How far a toolpath's row starts from its setup's, points. A drag from here picks rows.
pub(crate) fn indent() -> f32 {
    Tokens::get().space_12
}

/// How high a row is.
pub(crate) fn height(two_lines: bool) -> f32 {
    ui_kit::row_height() * if two_lines { 1.5 } else { 1.0 }
}

/// Draws a toolpath's row. Its eye shows on the row the pointer is on, in the tool's place, and
/// stays while the toolpath is hidden. The whole row, and the part its picture and name take, where
/// a drag moves the toolpath.
pub(crate) fn toolpath(ui: &mut egui::Ui, row: &Row<'_>, shown: &mut bool) -> (Response, Rect) {
    let t = Tokens::get();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height(row.two_lines)), Sense::hover());
    let response = ui.interact(rect, ui.scope_id().with(row.key), Sense::click_and_drag());
    let under_pointer = ui.rect_contains_pointer(rect);
    if row.picked {
        rows::fill(ui, rect, t.selected_bg, true);
    } else if row.cutting {
        rows::fill(ui, rect, t.accent.gamma_multiply(0.25), false);
    } else if under_pointer {
        rows::fill(ui, rect, t.hover, false);
    }
    if row.cutting {
        let at = pos2(rect.left() + indent() / 2.0, rect.center().y);
        ui_kit::icons::glyphs::transport_glyph(ui.painter(), at, "play", t.accent);
    }
    let side = ui_kit::row_height();
    let picture = side * if row.two_lines { 1.05 } else { 0.8 };
    let left = rect.left() + indent();
    let at = Rect::from_min_size(pos2(left, rect.center().y - picture / 2.0), vec2(picture, picture));
    crate::icons::paint_icon(ui.painter(), at, row.icon, if row.dim { 0.45 } else { 1.0 });
    let (ink, soft) = match (row.picked, row.dim) {
        (true, _) => (t.selected_ink, t.selected_ink),
        (_, true) => (t.form_dim, t.form_dim),
        _ => (t.form_ink, t.form_dim),
    };
    let label = FontId::proportional(t.font_label);
    let wide = |text: &str| ui.painter().layout_no_wrap(text.to_owned(), label.clone(), ink).size().x;
    let start = at.right() + t.space_8;
    let font = ui_kit::type_face::semibold(t.font_label);
    let font_width = |text: &str| ui.painter().layout_no_wrap(text.to_owned(), font.clone(), ink).size().x;
    // From the end: the marks, the time, then the tool or the eye.
    let mut right = rect.right() - row.marks.max(MARKS);
    // A name with no room beside the columns gets what the time and the tool don't need of them.
    let columns = wide("00:00").max(wide(row.time)) + side.max(wide(row.tool)) + 2.0 * t.space_4;
    let tight = !row.two_lines && font_width(row.name) > right - columns - start;
    if !row.two_lines {
        ui.painter().text(pos2(right, rect.center().y), egui::Align2::RIGHT_CENTER, row.time, label.clone(), ink);
        right -= if tight { wide(row.time) } else { wide("00:00").max(wide(row.time)) } + t.space_4;
    }
    let eye_shows = row.eye && (under_pointer || !*shown);
    // The tool gives way to a name it would cut short: it is still said on hover.
    let tool_shows = !tight || font_width(row.name) <= right - wide(row.tool) - t.space_4 - start;
    let slot = Rect::from_min_max(pos2(right - side, rect.center().y - side / 2.0), pos2(right, rect.center().y + side / 2.0));
    if !row.two_lines {
        if !eye_shows && tool_shows {
            ui.painter().text(
                pos2(right, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                row.tool,
                label.clone(),
                if row.tool_wrong { t.error } else { soft },
            );
        }
        right -= match (tight, eye_shows) {
            (false, _) => side.max(wide(row.tool)),
            (true, true) => side,
            (true, false) if tool_shows => wide(row.tool),
            (true, false) => 0.0,
        };
    } else if eye_shows {
        right -= side;
    }
    // The sheet gives way to a name it would cut short: the note is still said on hover.
    let sheet = side * 0.6;
    let sheet_shows = row.note && font_width(row.name) + t.space_4 + sheet <= right - t.space_4 - start;
    let name = rows::words(ui, row.name, font, ink, right - t.space_4 - start);
    let after_name = start + name.size().x + t.space_4;
    let cut_short = name.elided;
    let taken = Rect::from_min_max(pos2(left, rect.top()), pos2(start + name.size().x, rect.bottom()));
    if row.two_lines {
        let room = (right - t.space_4 - start).max(0.0);
        let small = |text: &str| ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(t.font_small), soft).size().x;
        // The kind of toolpath gives way first: the time it cuts is always whole.
        let others: f32 = [row.tool, row.time].into_iter().filter(|w| !w.is_empty()).map(|w| small(w) + small(" · ")).sum();
        let kind = shortened(row.kind, |k| small(k) + others <= room);
        let mut detail = egui::text::LayoutJob { wrap: egui::text::TextWrapping::truncate_at_width(room), ..Default::default() };
        for (words, ink) in [(row.tool, if row.tool_wrong { t.error } else { soft }), (kind.as_str(), soft), (row.time, soft)] {
            let format = |ink| egui::TextFormat::simple(FontId::proportional(t.font_small), ink);
            if !words.is_empty() && !detail.is_empty() {
                detail.append(" · ", 0.0, format(soft));
            }
            detail.append(words, 0.0, format(ink));
        }
        let detail = ui.painter().layout_job(detail);
        let top = rect.center().y - (name.size().y + detail.size().y) / 2.0;
        ui.painter().galley(pos2(start, top + name.size().y), detail, soft);
        let middle = top + name.size().y / 2.0;
        ui.painter().galley(pos2(start, top), name, ink);
        note_sheet(ui, sheet_shows, pos2(after_name, middle), sheet);
    } else {
        ui.painter().galley(pos2(start, rect.center().y - name.size().y / 2.0), name, ink);
        note_sheet(ui, sheet_shows, pos2(after_name, rect.center().y), sheet);
    }
    let said = [row.name, row.tool, row.time].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" · ");
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, row.picked, &said));
    let key = row.key;
    solidcraft_ui_registry::publish_handle(&format!("cam:{key}"), taken.center());
    solidcraft_ui_registry::publish_handle(&format!("cam:{key}:beside"), pos2(rect.left() + indent() / 2.0, rect.center().y));
    if eye_shows {
        eye(ui, slot, key, shown);
    }
    solidcraft_ui_registry::publish_handle(&format!("cam:{key}:eye"), slot.center());
    let whole = if tool_shows { row.name } else { said.as_str() };
    (if cut_short || !tool_shows { response.on_hover_text(whole) } else { response }, taken)
}

/// What an [`add`] row makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Adds {
    Setup,
    Toolpath,
}

/// The row that makes the next setup or toolpath, last in its list and always there: its picture
/// with a plus on it, and `name`, each where the rows over it have theirs. A dashed line round it
/// and dim words tell it from a setup or toolpath that is there; pointed at, the words brighten.
pub(crate) fn add(ui: &mut egui::Ui, key: &str, adds: Adds, name: &str) -> Response {
    let t = Tokens::get();
    let side = ui_kit::row_height();
    let (high, picture, icon, before, after) = match adds {
        Adds::Setup => (rows::BAND, side * 0.7, "cam_setup", side * 0.8 + t.space_4, t.space_8),
        Adds::Toolpath => (height(false), side * 0.8, "cam_tool_flat_end_mill", indent(), t.space_8),
    };
    if adds == Adds::Setup {
        ui.add_space(t.space_4);
    }
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), high), Sense::hover());
    let response = ui.interact(rect, ui.scope_id().with(key), Sense::click());
    let pointed = response.hovered() || response.has_focus();
    let left = if adds == Adds::Setup { rect.left() + t.space_4 } else { rect.left() + before - t.space_6 };
    let edge = Rect::from_min_max(pos2(left, rect.top() + t.space_2), pos2(rect.right() - t.space_4, rect.bottom() - t.space_2));
    if pointed {
        rows::fill(ui, edge, t.hover, false);
    }
    let ink = if pointed { t.form_ink } else { t.form_dim };
    let round = [edge.left_top(), edge.right_top(), edge.right_bottom(), edge.left_bottom(), edge.left_top()];
    ui.painter().extend(egui::Shape::dashed_line(&round, egui::Stroke::new(1.0, ink.gamma_multiply(0.6)), t.space_4, t.space_4));
    let at = Rect::from_min_size(pos2(rect.left() + before, rect.center().y - picture / 2.0), vec2(picture, picture));
    crate::icons::paint_icon(ui.painter(), at, icon, 1.0);
    let spot = side * 0.24;
    let plus = at.right_bottom() - vec2(spot * 0.3, spot * 0.3);
    ui.painter().circle(plus, spot, t.form_success, egui::Stroke::new(1.0, t.panel));
    let arm = egui::Stroke::new(1.6, t.panel);
    ui.painter().hline(egui::Rangef::point(plus.x).expand(spot * 0.6), plus.y, arm);
    ui.painter().vline(plus.x, egui::Rangef::point(plus.y).expand(spot * 0.6), arm);
    let start = at.right() + after;
    let words = rows::words(ui, name, FontId::proportional(t.font_label), ink, edge.right() - t.space_4 - start);
    let cut_short = words.elided;
    ui.painter().galley(pos2(start, rect.center().y - words.size().y / 2.0), words, ink);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    crate::scenario::publish_target(key, rect);
    if cut_short { response.on_hover_text(name) } else { response }
}

/// The small sheet after the name of a toolpath with a note, from the middle of its left side.
fn note_sheet(ui: &egui::Ui, shows: bool, at: egui::Pos2, side: f32) {
    if shows {
        crate::icons::paint_icon(ui.painter(), Rect::from_min_size(pos2(at.x, at.y - side / 2.0), vec2(side, side)), "drawing_note", 1.0);
    }
}

/// `words`, or as much of their start as `fits` with an ellipsis after it; empty when none does.
fn shortened(words: &str, fits: impl Fn(&str) -> bool) -> String {
    if fits(words) {
        return words.to_string();
    }
    let starts = words.char_indices().map(|(at, _)| words[..at].trim_end()).rev();
    starts.filter(|s| !s.is_empty()).map(|s| format!("{s}…")).find(|s| fits(s)).unwrap_or_default()
}

/// The eye of a toolpath or a setup in `at`: shows and hides its lines in the view.
pub(crate) fn eye(ui: &mut egui::Ui, at: Rect, key: &str, shown: &mut bool) {
    let (icon, label) = if *shown { ("eye", tr!("ui.cam.hide_toolpaths")) } else { ("suppress", tr!("ui.cam.show_toolpaths")) };
    // Drawn over the row, in no line of its own: it comes and goes with the pointer, and the rows stay put.
    let mut over = ui.new_child(egui::UiBuilder::new().id_salt(("cam_eye", key)).max_rect(at));
    if ui_kit::icon_button_at(&mut over, at, icon, label).clicked() {
        *shown = !*shown;
    }
    solidcraft_ui_registry::publish_handle(&format!("cam:{key}:eye"), at.center());
}
