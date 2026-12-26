//! The lines the main Manufacture panel and the toolpath forms are built of, so both look alike
//! (George, 2026-12-26, "Can we cleanup the main mfg panel more"): the band over a setup or a
//! section, the round count of problems or warnings, and a folded thing's one line.

use egui::{Color32, FontId, Rect, Response, Sense, pos2, vec2};
use solidcraft_theme::Tokens;

use crate::ui_kit;

/// Height of a band, points.
pub(crate) const BAND: f32 = 32.0;
/// Height of a count.
const PILL: f32 = 17.0;

/// What a [`band`] says.
pub(crate) struct Band<'a> {
    /// Its name for the control channel and its place in the window's memory.
    pub key: &'a str,
    pub title: &'a str,
    /// Smaller and dim after the title.
    pub detail: &'a str,
    /// Its rows are shown; `None` for one that does not fold.
    pub open: Option<bool>,
    /// What the fold arrow does, for its hover.
    pub fold_help: &'a str,
    pub picked: bool,
    /// Room kept clear at its end for what the caller draws there, points.
    pub end: f32,
}

/// A drawn [`Band`]: the whole of it, and whether its arrow was pressed.
pub(crate) struct Banded {
    pub row: Response,
    pub folded: bool,
}

/// The heading band over a setup's toolpaths or a form's section: a shade lighter than the panel
/// and as wide, with a fold arrow, the title and a dim detail that is cut short first.
pub(crate) fn band(ui: &mut egui::Ui, band: &Band<'_>) -> Banded {
    let t = Tokens::get();
    ui.add_space(t.space_4);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAND), Sense::hover());
    let row = ui.interact(rect, ui.scope_id().with(band.key), Sense::click_and_drag());
    fill(ui, rect, if band.picked { t.selected_bg } else { t.control_fill.lerp_to_gamma(t.hover, 0.5) }, band.picked);
    let arrow = ui_kit::row_height() * 0.8;
    let mut left = rect.left();
    let mut folded = false;
    if let Some(open) = band.open {
        let at = Rect::from_min_size(pos2(left, rect.center().y - arrow / 2.0), vec2(arrow, arrow));
        let button = ui.push_id(("cam_fold", band.key), |ui| ui_kit::disclosure_button_at(ui, at, open, band.fold_help)).inner;
        solidcraft_ui_registry::publish_handle(&format!("cam:fold:{}", band.key), button.rect.center());
        folded = button.clicked();
        left = at.right() + t.space_4;
    }
    let ink = if band.picked { t.selected_ink } else { t.form_ink };
    let right = (rect.right() - band.end).max(left);
    let title = words(ui, band.title, ui_kit::type_face::semibold(t.font_button), ink, right - left);
    let after = left + title.size().x + t.space_8;
    ui.painter().galley(pos2(left, rect.center().y - title.size().y / 2.0), title, ink);
    if !band.detail.is_empty() && right - after > t.space_24 {
        let ink = if band.picked { t.selected_ink } else { t.form_dim };
        let detail = words(ui, band.detail, FontId::proportional(t.font_small), ink, right - after);
        ui.painter().galley(pos2(after, rect.center().y - detail.size().y / 2.0), detail, ink);
    }
    let said = if band.detail.is_empty() { band.title.to_string() } else { format!("{} · {}", band.title, band.detail) };
    row.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, band.picked, &said));
    ui.add_space(t.space_2);
    Banded { row, folded }
}

/// Fills a row from edge to edge of the panel; the picked one with a bar at its start.
pub(crate) fn fill(ui: &egui::Ui, row: Rect, colour: Color32, picked: bool) {
    let full = Rect::from_x_y_ranges(ui.clip_rect().x_range(), row.y_range());
    ui.painter().rect_filled(full, 0.0, colour);
    if picked {
        let t = Tokens::get();
        ui.painter().rect_filled(Rect::from_min_size(full.min, vec2(3.0, full.height())), 0.0, t.form_primary);
    }
}

/// `text` on one line of at most `width`, cut short with an ellipsis.
pub(crate) fn words(ui: &egui::Ui, text: &str, font: FontId, ink: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// The most a count says: more reads "99+", and the list has them all.
const MOST_COUNTED: usize = 99;

fn count_words(ui: &egui::Ui, count: usize) -> std::sync::Arc<egui::Galley> {
    let t = Tokens::get();
    let words = if count > MOST_COUNTED { format!("{MOST_COUNTED}+") } else { count.to_string() };
    ui.painter().layout_no_wrap(words, ui_kit::type_face::semibold(t.font_small), t.panel)
}

/// How wide [`pill`] draws `count`, points.
pub(crate) fn pill_width(ui: &egui::Ui, count: usize) -> f32 {
    (count_words(ui, count).size().x + 2.0 * Tokens::get().space_4).max(PILL + 1.0)
}

/// A count on a round spot of `colour` (red for problems, yellow for warnings), its right edge in
/// the middle of `right`; the place it takes.
pub(crate) fn pill(ui: &egui::Ui, right: egui::Pos2, count: usize, colour: Color32) -> Rect {
    let words = count_words(ui, count);
    let size = vec2(pill_width(ui, count), PILL);
    let at = Rect::from_min_size(pos2(right.x - size.x, right.y - size.y / 2.0), size);
    ui.painter().rect_filled(at, PILL / 2.0, colour);
    // The panel's own shade, dark in the dark theme: yellow is too light for white.
    ui.painter().galley(at.center() - words.size() / 2.0, words, Tokens::get().panel);
    at
}

/// Something that folds away to one [`line`], closed at first and kept as it was left; true while
/// it is open, for the caller to draw what is in it.
pub(crate) fn fold(ui: &mut egui::Ui, key: &str, icon: Option<&str>, name: &str, summary: &str) -> bool {
    let id = egui::Id::unique("sc_cam_line_open").with(key);
    let mut open = ui.data_mut(|d| *d.get_persisted_mut_or_default::<bool>(id));
    if line(ui, key, icon, name, summary, open).clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_persisted(id, open));
    }
    open
}

/// Something folded or finished on one line: its picture, its name, what it comes to, and an arrow
/// at its end. A press opens it.
pub(crate) fn line(ui: &mut egui::Ui, key: &str, icon: Option<&str>, name: &str, summary: &str, open: bool) -> Response {
    let t = Tokens::get();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAND), Sense::hover());
    let row = ui.interact(rect, ui.scope_id().with(key), Sense::click());
    if row.hovered() {
        fill(ui, rect, t.hover, false);
    }
    ui.painter().hline(ui.clip_rect().x_range(), rect.top(), egui::Stroke::new(1.0, t.border));
    let side = ui_kit::row_height() * 0.7;
    let mut left = rect.left();
    if let Some(icon) = icon {
        crate::icons::paint_icon(ui.painter(), Rect::from_min_size(pos2(left, rect.center().y - side / 2.0), vec2(side, side)), icon, 1.0);
        left += side + t.space_8;
    }
    let arrow = pos2(rect.right() - side / 2.0, rect.center().y);
    ui_kit::disclosure(ui.painter(), arrow, open, t.form_dim);
    let right = arrow.x - side / 2.0 - t.space_4;
    let short = words(ui, summary, FontId::proportional(t.font_small), t.form_dim, (right - left) * 0.6);
    let start = right - short.size().x;
    let name_shown = words(ui, name, FontId::proportional(t.font_label), t.form_ink, start - left - t.space_8);
    ui.painter().galley(pos2(left, rect.center().y - name_shown.size().y / 2.0), name_shown, t.form_ink);
    ui.painter().galley(pos2(start, rect.center().y - short.size().y / 2.0), short, t.form_dim);
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{name} {summary}")));
    crate::scenario::publish_target(&format!("cam:line:{key}"), rect);
    row
}
