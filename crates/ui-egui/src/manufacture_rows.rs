//! The lines the main Manufacture panel and the toolpath forms are built of, so both look alike
//! (George, 2026-12-26, "Can we cleanup the main mfg panel more"): the band over a setup or a
//! section, the round count of problems or warnings, and a folded thing's one line.

use egui::{Color32, FontId, Rect, Response, Sense, pos2, vec2};
use solidcraft_theme::Tokens;

use crate::ui_kit::BackingTooltipExt as _;
use crate::{tr, ui_kit};

/// Height of a band, points.
pub(crate) const BAND: f32 = 32.0;
/// Height of a count.
const PILL: f32 = 17.0;

/// What a [`band`] says.
#[derive(Clone, Copy, Debug, Default)]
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
    /// Something in it is in orange or red: a folded one has a mark.
    pub warns: bool,
    /// As high as a [`line`], with a hairline over it and no room round it: a form's sections and
    /// lines under each other are evenly spaced.
    pub tight: bool,
}

/// A drawn [`Band`]: the whole of it, and whether its arrow was pressed.
pub(crate) struct Banded {
    pub row: Response,
    pub folded: bool,
}

/// The heading band over a setup's toolpaths or a form's section: a shade lighter than the panel
/// and as wide, with a fold arrow, the title and a dim detail that is cut short first.
pub(crate) fn band(ui: &mut egui::Ui, band: &Band<'_>) -> Banded {
    band_with(ui, band, None)
}

/// [`band`] with a picture before its title (George, 2026-12-26: "you lost a lot of the icons").
pub(crate) fn band_with(ui: &mut egui::Ui, band: &Band<'_>, icon: Option<&str>) -> Banded {
    let t = Tokens::get();
    if !band.tight {
        ui.add_space(t.space_4);
    }
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAND), Sense::hover());
    let row = ui.interact(rect, ui.scope_id().with(band.key), Sense::click_and_drag());
    fill(ui, rect, if band.picked { t.selected_bg } else { t.control_fill.lerp_to_gamma(t.hover, 0.5) }, band.picked);
    if band.tight {
        ui.painter().hline(ui.clip_rect().x_range(), rect.top(), egui::Stroke::new(1.0, t.border));
    }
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
    if let Some(icon) = icon {
        let side = ui_kit::row_height() * 0.7;
        crate::icons::paint_icon(ui.painter(), Rect::from_min_size(pos2(left, rect.center().y - side / 2.0), vec2(side, side)), icon, 1.0);
        left += side + t.space_8;
    }
    let ink = if band.picked { t.selected_ink } else { t.form_ink };
    let mut right = (rect.right() - band.end).max(left);
    let warns = band.warns && band.open == Some(false);
    if warns {
        right = (warn_mark(ui, pos2(right, rect.center().y)) - t.space_4).max(left);
    }
    let title = words(ui, band.title, ui_kit::type_face::semibold(t.font_button), ink, right - left);
    let after = left + title.size().x + t.space_8;
    ui.painter().galley(pos2(left, rect.center().y - title.size().y / 2.0), title, ink);
    if !band.detail.is_empty() && right - after > t.space_24 {
        let ink = if band.picked { t.selected_ink } else { t.form_dim };
        let detail = words(ui, band.detail, FontId::proportional(t.font_small), ink, right - after);
        ui.painter().galley(pos2(after, rect.center().y - detail.size().y / 2.0), detail, ink);
    }
    let said = if band.detail.is_empty() { band.title.to_string() } else { format!("{} · {}", band.title, band.detail) };
    let said = if warns { format!("{said} · {}", tr!("ui.cam_op_folded_warns")) } else { said };
    row.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, band.picked, &said));
    if !band.tight {
        ui.add_space(t.space_2);
    }
    Banded { row, folded }
}

/// How wide a folding [`band_with`] is with its `title` and `detail` in full, without its end.
pub(crate) fn band_width(ui: &egui::Ui, title: &str, detail: &str, icon: Option<&str>) -> f32 {
    let t = Tokens::get();
    let wide = |text: &str, font| ui.painter().layout_no_wrap(text.to_owned(), font, t.form_ink).size().x;
    let arrow = ui_kit::row_height() * 0.8 + t.space_4;
    let icon = icon.map_or(0.0, |_| ui_kit::row_height() * 0.7 + t.space_8);
    let title = wide(title, ui_kit::type_face::semibold(t.font_button));
    arrow + icon + title + if detail.is_empty() { 0.0 } else { t.space_8 + wide(detail, FontId::proportional(t.font_small)) }
}

/// The mark of something folded away that warns, its right edge in the middle of `right`; where it
/// starts.
fn warn_mark(ui: &egui::Ui, right: egui::Pos2) -> f32 {
    let side = ui_kit::row_height() * 0.6;
    let at = Rect::from_min_size(pos2(right.x - side, right.y - side / 2.0), vec2(side, side));
    crate::icons::paint_icon(ui.painter(), at, "warning", 1.0);
    at.left()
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

/// `text` on a round spot of `colour`, its left edge in the middle of `left`; the place it takes.
fn pill_of(ui: &egui::Ui, left: egui::Pos2, text: &str, colour: Color32, ink: Color32) -> Rect {
    let t = Tokens::get();
    let words = ui.painter().layout_no_wrap(text.to_owned(), ui_kit::type_face::semibold(t.font_small), ink);
    let size = vec2((words.size().x + 2.0 * t.space_4).max(PILL + 1.0), PILL);
    let at = Rect::from_min_size(pos2(left.x, left.y - size.y / 2.0), size);
    ui.painter().rect_filled(at, PILL / 2.0, colour);
    ui.painter().galley(at.center() - words.size() / 2.0, words, ink);
    at
}

/// Something that folds away to one [`line`], closed at first and kept as it was left; true while
/// it is open, for the caller to draw what is in it.
pub(crate) fn fold(ui: &mut egui::Ui, key: &str, icon: Option<&str>, name: &str, summary: &str, warns: bool) -> bool {
    let id = egui::Id::unique("sc_cam_line_open").with(key);
    let mut open = !is_folded(ui.ctx(), key);
    let row = line(ui, key, icon, name, summary, open, warns);
    if row.clicked() {
        open = !open;
        ui.data_mut(|d| {
            d.insert_persisted(id, open);
            d.get_temp_mut_or_default::<OpenedOnce>(opened_once()).0.remove(key);
        });
    }
    if warns && !open {
        row.on_hover_text(tr!("ui.cam_op_folded_warns"));
    }
    open
}

/// Whether the [`fold`] `key` is closed.
pub(crate) fn is_folded(ctx: &egui::Context, key: &str) -> bool {
    let id = egui::Id::unique("sc_cam_line_open").with(key);
    let once = |d: &mut egui::util::IdTypeMap| d.get_temp::<OpenedOnce>(opened_once()).is_some_and(|o| o.0.contains(key));
    ctx.data_mut(|d| !(*d.get_persisted_mut_or_default::<bool>(id) || once(d)))
}

/// Whether the band of the [`section`] `key` is folded.
pub(crate) fn is_section_folded(ctx: &egui::Context, key: &str) -> bool {
    ctx.data_mut(|d| *d.get_persisted_mut_or_default::<bool>(egui::Id::unique("sc_cam_band_folded").with(key)))
}

/// The folds open for the form in sight and no other.
#[derive(Clone, Default)]
struct OpenedOnce(std::collections::BTreeSet<String>);

fn opened_once() -> egui::Id {
    egui::Id::unique("sc_cam_lines_opened_once")
}

/// Opens the [`fold`] `key` for something in it that has to be seen, until [`fold_once_opened`]: a
/// person who didn't open it finds it closed on the next form.
pub(crate) fn unfold_once(ctx: &egui::Context, key: &str) {
    ctx.data_mut(|d| d.get_temp_mut_or_default::<OpenedOnce>(opened_once()).0.insert(key.to_owned()));
}

/// Another form is in sight: what [`unfold_once`] opened is as the person left it.
pub(crate) fn fold_once_opened(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<OpenedOnce>(opened_once()));
}

/// Something folded or finished on one line: an arrow in front, as a [`band`]'s, then its picture
/// and its name, and at its end what it comes to, with a mark while it is closed and something in
/// it `warns`. A press opens it.
fn line(ui: &mut egui::Ui, key: &str, icon: Option<&str>, name: &str, summary: &str, open: bool, warns: bool) -> Response {
    let t = Tokens::get();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), BAND), Sense::hover());
    let row = ui.interact(rect, ui.scope_id().with(key), Sense::click());
    if row.hovered() {
        fill(ui, rect, t.hover, false);
    }
    ui.painter().hline(ui.clip_rect().x_range(), rect.top(), egui::Stroke::new(1.0, t.border));
    let arrow = ui_kit::row_height() * 0.8;
    ui_kit::disclosure(ui.painter(), pos2(rect.left() + arrow / 2.0, rect.center().y), open, t.form_dim);
    let mut left = rect.left() + arrow + t.space_4;
    if let Some(icon) = icon {
        let side = ui_kit::row_height() * 0.7;
        crate::icons::paint_icon(ui.painter(), Rect::from_min_size(pos2(left, rect.center().y - side / 2.0), vec2(side, side)), icon, 1.0);
        left += side + t.space_8;
    }
    let mut right = rect.right() - t.space_4;
    if warns && !open {
        right = warn_mark(ui, pos2(right, rect.center().y)) - t.space_4;
    }
    let short = words(ui, summary, FontId::proportional(t.font_small), t.form_dim, (right - left) * 0.6);
    let start = right - short.size().x;
    let name_shown = words(ui, name, FontId::proportional(t.font_label), t.form_ink, start - left - t.space_8);
    ui.painter().galley(pos2(left, rect.center().y - name_shown.size().y / 2.0), name_shown, t.form_ink);
    ui.painter().galley(pos2(start, rect.center().y - short.size().y / 2.0), short, t.form_dim);
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{name} {summary}")));
    crate::scenario::publish_target(&format!("cam:line:{key}"), rect);
    row
}

/// What a [`section`]'s band has at its end: a small picture button that switches something.
pub(crate) struct Switch<'a> {
    pub icon: &'a str,
    /// What it does, for its hover.
    pub help: &'a str,
    /// Its name for the control channel and for remembering it.
    pub key: &'a str,
}

/// A form's section: its [`band`], open at first and kept as it was left, which a press anywhere
/// on it folds. Whether it is open, whether its `switch` is on (on at first, kept too), and where
/// the band is, for what the caller draws at its [`Band::end`]. `said` is the band's hover.
pub(crate) fn section(ui: &mut egui::Ui, title: Band<'_>, icon: Option<&str>, said: &str, switch: Option<&Switch<'_>>) -> (bool, bool, Rect) {
    let id = egui::Id::unique("sc_cam_band_folded").with(title.key);
    let mut folded = is_section_folded(ui.ctx(), title.key);
    let end = if switch.is_some() { end_room() } else { title.end };
    let drawn = band_with(ui, &Band { open: Some(!folded), end, ..title }, icon);
    let band = drawn.row.rect;
    let pressed = drawn.folded || drawn.row.clicked();
    if !said.is_empty() {
        drawn.row.on_hover_text(said);
    }
    if pressed {
        folded = !folded;
        ui.data_mut(|d| d.insert_persisted(id, folded));
    }
    let shown = switch.is_none_or(|switch| switched(ui, end_button(band), switch));
    (!folded, shown, band)
}

/// The room a small button at the end of a [`section`]'s band takes, points.
pub(crate) fn end_room() -> f32 {
    ui_kit::row_height() * 0.9 + Tokens::get().space_4
}

/// Where that button is in `band`.
pub(crate) fn end_button(band: Rect) -> Rect {
    let side = ui_kit::row_height() * 0.9;
    Rect::from_min_size(pos2(band.right() - side, band.center().y - side / 2.0), vec2(side, side))
}

fn after_open() -> egui::Id {
    egui::Id::unique("sc_cam_after_open_section")
}

/// Before a form's first section: nothing is open over it.
pub(crate) fn first_section(ctx: &egui::Context) {
    ctx.data_mut(|d| d.remove::<bool>(after_open()));
}

/// Room under the rows of an open section or line before the next one; closed ones stand under each
/// other with none.
pub(crate) fn gap_after_open(ui: &mut egui::Ui) {
    if ui.data(|d| d.get_temp::<bool>(after_open())).unwrap_or_default() {
        ui.add_space(Tokens::get().space_8);
    }
}

/// Whether the section or line just drawn is `open`, for [`gap_after_open`].
pub(crate) fn drawn_open(ui: &egui::Ui, open: bool) {
    ui.data_mut(|d| d.insert_temp(after_open(), open));
}

/// The button of a [`Switch`] in `at`; whether it is on.
fn switched(ui: &mut egui::Ui, at: Rect, switch: &Switch<'_>) -> bool {
    let t = Tokens::get();
    let id = egui::Id::unique("sc_cam_switched_off").with(switch.key);
    let mut off = ui.data_mut(|d| *d.get_persisted_mut_or_default::<bool>(id));
    if !off {
        ui.painter().rect_filled(at, t.control_radius, t.selected_bg);
    }
    let ink = (!off).then_some(t.selected_ink);
    let button = ui.push_id(("cam_switch", switch.key), |ui| ui_kit::icon_button_colored(ui, at, switch.icon, switch.help, ink)).inner;
    crate::scenario::publish_target(switch.key, at);
    if button.clicked() {
        off = !off;
        ui.data_mut(|d| d.insert_persisted(id, off));
    }
    !off
}

/// Whether the row `key` is left out now. `idle`: what it holds can change nothing and nobody chose it.
/// A row in sight goes only once no box has the cursor and no button is down, so nothing leaves while
/// the "1" of a "12" is typed or a press is on its way.
pub(crate) fn left_out(ui: &egui::Ui, key: &str, idle: bool) -> bool {
    let (id, pass) = (egui::Id::unique("sc_cam_idle_row").with(key), ui.ctx().cumulative_pass_nr());
    let seen: Option<(u64, bool)> = ui.data(|d| d.get_temp(id));
    let in_sight = seen.is_some_and(|(at, shown)| shown && at.saturating_add(1) >= pass);
    let busy = ui.memory(|m| m.focused().is_some()) || ui.input(|i| i.pointer.any_down());
    let out = idle && !(in_sight && busy);
    ui.data_mut(|d| d.insert_temp(id, (pass, !out)));
    out
}

/// Opens the [`fold`] `key` and leaves it open, for the tests.
#[cfg(test)]
pub(crate) fn unfold(ctx: &egui::Context, key: &str) {
    ctx.data_mut(|d| d.insert_persisted(egui::Id::unique("sc_cam_line_open").with(key), true));
}

/// Dim words that open a list, with its arrow: "2D Contour" under a toolpath's name. `name` is what
/// the press is called. True when it was pressed.
pub(crate) fn words_button(ui: &mut egui::Ui, shown: &str, name: &str, help: &str, target: &str) -> bool {
    let t = Tokens::get();
    let side = t.font_label;
    let line = words(ui, shown, FontId::proportional(t.font_label), t.form_dim, ui.available_width() - side - t.space_4);
    let size = vec2(line.size().x + t.space_4 + side, ui_kit::row_height() * 0.8);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let button = ui.interact(rect, ui.scope_id().with(target), Sense::click());
    let ink = if button.hovered() || button.has_focus() { t.form_ink } else { t.form_dim };
    let at = pos2(rect.left(), rect.center().y - line.size().y / 2.0);
    ui.painter().galley_with_override_text_color(at, line, ink);
    ui_kit::dropdown_indicator(ui.painter(), Rect::from_center_size(pos2(rect.right() - side / 2.0, rect.center().y), vec2(side, side)), ink);
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    crate::scenario::publish_target(target, rect);
    button.on_hover_cursor(egui::CursorIcon::PointingHand).backing_on_hover_text(help).clicked()
}

/// One picked thing on a line of its own: its words, and an x at the end that takes it off.
pub(crate) struct Picked {
    pub removed: bool,
    pub pointed: bool,
    /// Its choice was pressed, also on what it was on.
    pub chosen: bool,
}

/// What stands before the words of a [`Picked`] line.
#[derive(Clone, Copy, Hash, Debug)]
pub(crate) enum Front<'a> {
    /// Its number, on a round spot.
    Number(usize),
    /// A picture of what it is.
    Picture(&'a str),
}

/// Draws one [`Picked`] line; lit while the pointer is on it, as the thing is on the part.
pub(crate) fn picked(ui: &mut egui::Ui, icon: &str, label: &str, remove: &str) -> Picked {
    picked_with(ui, Front::Picture(icon), false, label, label, remove, None)
}

/// [`picked`] with what stands in front, lit too while the pointer is on the thing
/// itself (`lit`), with `said` as its hover and, before the x, a
/// choice of its own: its options and the one on, which a press changes.
pub(crate) fn picked_with(
    ui: &mut egui::Ui,
    front: Front<'_>,
    lit: bool,
    label: &str,
    said: &str,
    remove: &str,
    choice: Option<(&[&str], &mut usize)>,
) -> Picked {
    let t = Tokens::get();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), ui_kit::row_height()), Sense::hover());
    let row = ui.interact(rect, ui.scope_id().with(("cam_picked", front, label)), Sense::hover());
    let pointed = lit || ui.rect_contains_pointer(rect);
    if pointed {
        fill(ui, rect, t.selected_bg, true);
    }
    let side = rect.height().min(rect.width());
    let end = Rect::from_min_size(pos2(rect.right() - side, rect.top()), vec2(side, side));
    let ink = if pointed { t.selected_ink } else { t.form_ink };
    let mut left = rect.left() + t.space_4;
    match front {
        Front::Number(number) => {
            let spot = pill_of(ui, pos2(left, rect.center().y), &number.to_string(), t.control_fill, ink);
            left = spot.right() + t.space_8;
        }
        Front::Picture(icon) => {
            let side = t.form_icon_size;
            let at = Rect::from_center_size(pos2(left + side / 2.0, rect.center().y), vec2(side, side));
            crate::icons::paint_icon(ui.painter(), at, icon, 1.0);
            left = at.right() + t.space_8;
        }
    }
    let mut chosen = false;
    // Its choice takes half the line at most, so the words before it stay readable.
    let wide = if choice.is_some() { ((end.left() - left) * 0.68).min(ui_kit::row_height() * 7.0) } else { 0.0 };
    let line = words(ui, label, FontId::proportional(t.font_label), ink, end.left() - left - wide - t.space_4);
    ui.painter().galley(pos2(left, rect.center().y - line.size().y / 2.0), line, ink);
    if let Some((options, on)) = choice {
        let at = Rect::from_min_max(pos2(end.left() - wide, rect.top()), pos2(end.left(), rect.bottom()));
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(("cam_picked_choice", front, label)).max_rect(at));
        chosen = ui_kit::segmented(&mut ui, on, options, ui_kit::Segments::default());
    }
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, said));
    if said != label {
        row.on_hover_text(said);
    }
    // Children beside the line, not under it: they take no room of their own below it.
    let mut x = ui.new_child(egui::UiBuilder::new().id_salt(("cam_picked_x", front, label)).max_rect(end));
    let bin = ui_kit::icon_button_colored(&mut x, end, "close", remove, None);
    Picked { removed: bin.clicked(), pointed, chosen }
}
