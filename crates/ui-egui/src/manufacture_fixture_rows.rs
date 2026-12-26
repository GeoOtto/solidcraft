//! Fixtures as the lists show them, by their picture first (George, 2026-12-24: "I usually look at
//! them by the picture, what they look like, and less by the name of them"): tiles, two across or
//! as many as fit, or one line each with a smaller picture and more words. Which of the two is a
//! switch beside the list's search box (George, 2026-12-26: "Both, with a switch").

use egui::{FontId, Rect, Response, Sense, pos2, vec2};
use solidcraft_theme::Tokens;

use crate::manufacture_fixture_hover::{self as pictures, What};
use crate::manufacture_rows as rows;
use crate::ui_kit;

/// The least a tile is wide, points: two fit the library's panel as it opens.
const TILE: f32 = 100.0;
/// The same where a setup picks its fixtures: three across (George, 2026-12-26).
const SMALL_TILE: f32 = 60.0;
/// A tile's picture, as a part of its width.
const TALL: f32 = 0.62;
/// A line's height and its picture's width, points.
const LINE: f32 = 52.0;
const LINE_PICTURE: f32 = 70.0;
/// The side of the dots button and of the star, points.
const DOTS: f32 = 24.0;
const STAR: f32 = 14.0;

/// One fixture of a list.
pub(crate) struct Fixture<'a> {
    pub what: What<'a>,
    /// The kind's own drawing, shown while the picture is drawn.
    pub stand_in: fn(&egui::Painter, Rect),
    /// Its name in the control channel, after the list's own (`cam:fixture:`).
    pub key: &'a str,
    /// What the shop calls it.
    pub name: &'a str,
    /// Its part number, when it is called something else.
    pub part: &'a str,
    /// What else a line has room for: how far it opens, how many joint points.
    pub detail: String,
    /// Shown first where a fixture is picked.
    pub starred: bool,
    /// What its dots and a right-click offer; none: no dots.
    pub menu: Vec<ui_kit::Item>,
}

/// How a list is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    Pictures,
    /// Pictures with only the name under them, smaller.
    SmallPictures,
    Lines,
}

/// The box a list is searched with, and beside it the switch between its pictures and its lines.
pub(crate) fn find_row(ui: &mut egui::Ui, id: &str, find: &mut String, pictures: &mut bool) {
    let t = Tokens::get();
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), ui_kit::row_height().max(t.control_height)), Sense::hover());
    let switch = Rect::from_min_max(pos2(row.right() - 2.0 * row.height(), row.top()), row.max);
    let find_at = Rect::from_min_max(row.min, pos2(switch.left() - t.space_8, row.bottom()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(find_at), |ui| {
        ui_kit::search_field(ui, egui::Id::unique(id), find, tr!("ui.cam.fix_find_hint"));
    });
    ui.scope_builder(egui::UiBuilder::new().max_rect(switch), |ui| {
        let looks = [
            ui_kit::IconSegment { key: "pictures", icon: "grid", tip: tr!("ui.cam.fixlib_as_pictures").to_string() },
            ui_kit::IconSegment { key: "list", icon: "list", tip: tr!("ui.cam.fixlib_as_list").to_string() },
        ];
        let mut look = usize::from(!*pictures);
        if ui_kit::segmented_icons(ui, &mut look, &looks, &[]) {
            *pictures = look == 0;
        }
    });
}

/// What a press on fixture `.0` of a list asked for.
pub(crate) enum Asked {
    Open(usize),
    Menu(usize, String),
}

/// Draws `list`, of the library in `folder`, as tiles or lines (`look`). `target` is the list's
/// name in the control channel, as `cam:fixture`. `under` draws what belongs to a fixture below its
/// row, a name being typed.
pub(crate) fn show(
    ui: &mut egui::Ui,
    (folder, target): (&str, &str),
    look: Look,
    list: &[Fixture<'_>],
    mut under: impl FnMut(&mut egui::Ui, usize),
) -> Option<Asked> {
    let t = Tokens::get();
    let big = look != Look::Lines;
    let small = look == Look::SmallPictures;
    let (least, gap, edge) = if small { (SMALL_TILE, t.space_4, t.space_4) } else { (TILE, t.space_8, t.space_8) };
    let wide = ui.available_width();
    let across = if big { (((wide + gap) / (least + gap)).floor() as usize).max(1) } else { 1 };
    let each = (wide - gap * (across - 1) as f32) / across as f32;
    let mut asked = None;
    if big {
        ui.add_space(t.space_4);
    }
    for (row, some) in list.chunks(across).enumerate() {
        let first = row * across;
        let texts: Vec<Words> = if big { some.iter().map(|f| words(ui, f, each - 2.0 * edge, small)).collect() } else { Vec::new() };
        let picture = each * TALL;
        let height = if big { texts.iter().map(Words::height).fold(0.0, f32::max) + picture + 2.0 * edge } else { LINE };
        let (area, _) = ui.allocate_exact_size(vec2(wide, height), Sense::hover());
        for (k, f) in some.iter().enumerate() {
            let at = Rect::from_min_size(pos2(area.left() + k as f32 * (each + gap), area.top()), vec2(each, height));
            // By the fixture, not its place: a search moves the rows under an open menu.
            let response = ui.interact(at, ui.scope_id().with(("cam_fixture", f.key)), Sense::click());
            match texts.get(k) {
                Some(said) => tile(ui, folder, f, (at, edge), picture, said, &response),
                None => line(ui, folder, f, at, &response),
            }
            asked = asks(ui, (folder, target), f, at, &response, first + k, big).or(asked);
        }
        for k in first..first + some.len() {
            under(ui, k);
        }
        if big {
            ui.add_space((gap - ui.spacing().item_spacing.y).max(0.0));
        }
    }
    asked
}

/// A tile's words, laid out: the name on two lines at most and, on a large one, the part number
/// under it.
struct Words {
    name: std::sync::Arc<egui::Galley>,
    part: Option<std::sync::Arc<egui::Galley>>,
}

impl Words {
    fn height(&self) -> f32 {
        self.name.size().y + self.part.as_ref().map_or(0.0, |p| p.size().y)
    }
}

fn words(ui: &egui::Ui, f: &Fixture<'_>, width: f32, small: bool) -> Words {
    let t = Tokens::get();
    let font = if small { FontId::proportional(t.font_small) } else { ui_kit::type_face::semibold(t.font_label) };
    let mut job = egui::text::LayoutJob::single_section(f.name.to_owned(), egui::TextFormat::simple(font, t.form_ink));
    job.wrap = egui::text::TextWrapping { max_width: width.max(0.0), max_rows: 2, ..Default::default() };
    if small {
        job.halign = egui::Align::Center;
        return Words { name: ui.painter().layout_job(job), part: None };
    }
    let second = if f.part.is_empty() { &f.detail } else { f.part };
    let room = if f.starred { STAR + t.space_4 } else { 0.0 };
    let part = rows::words(ui, second, FontId::proportional(t.font_small), t.form_dim, width - room);
    Words { name: ui.painter().layout_job(job), part: Some(part) }
}

fn tile(ui: &egui::Ui, folder: &str, f: &Fixture<'_>, (at, edge): (Rect, f32), picture: f32, said: &Words, response: &Response) {
    let t = Tokens::get();
    let fill = if response.hovered() { t.hover } else { t.control_fill };
    ui.painter().rect(at, t.control_radius, fill, egui::Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
    let inner = at.shrink(edge);
    pictures::paint(ui, Rect::from_min_size(inner.min, vec2(inner.width(), picture - t.space_4)), folder, f.what, f.stand_in);
    let top = inner.top() + picture;
    // A small tile's name is laid out about its middle.
    let left = if said.part.is_none() { inner.center().x } else { inner.left() };
    ui.painter().galley(pos2(left, top), said.name.clone(), t.form_ink);
    let Some(part) = &said.part else { return };
    let below = top + said.name.size().y;
    ui.painter().galley(pos2(inner.left(), below), part.clone(), t.form_dim);
    if f.starred {
        star(ui, pos2(inner.left() + part.size().x + if part.is_empty() { 0.0 } else { t.space_4 }, below + part.size().y / 2.0));
    }
}

fn line(ui: &egui::Ui, folder: &str, f: &Fixture<'_>, at: Rect, response: &Response) {
    let t = Tokens::get();
    if response.hovered() {
        rows::fill(ui, at, t.hover, false);
    }
    let picture = Rect::from_min_size(at.min, vec2(LINE_PICTURE, LINE)).shrink2(vec2(0.0, t.space_2));
    pictures::paint(ui, picture, folder, f.what, f.stand_in);
    let left = picture.right() + t.space_8;
    let mut right = at.right() - if f.menu.is_empty() { 0.0 } else { DOTS + t.space_4 };
    if f.starred {
        right -= STAR;
        star(ui, pos2(right, at.center().y));
        right -= t.space_4;
    }
    let name = rows::words(ui, f.name, ui_kit::type_face::semibold(t.font_label), t.form_ink, right - left);
    let second: Vec<&str> = [f.part, &f.detail].into_iter().filter(|s| !s.is_empty()).collect();
    let second = rows::words(ui, &second.join(" · "), FontId::proportional(t.font_small), t.form_dim, right - left);
    let top = at.center().y - (name.size().y + second.size().y) / 2.0;
    let below = top + name.size().y;
    ui.painter().galley(pos2(left, top), name, t.form_ink);
    ui.painter().galley(pos2(left, below), second, t.form_dim);
}

/// The star of the fixture shown first when one is picked, its left edge in the middle of `left`.
fn star(ui: &egui::Ui, left: egui::Pos2) {
    let at = Rect::from_min_size(pos2(left.x, left.y - STAR / 2.0), vec2(STAR, STAR));
    ui_kit::icons::paint_ink(ui.painter(), at, "star", Tokens::get().warning);
}

/// The dots, the menus and the big picture of a drawn fixture; what a press on it asked for.
fn asks(ui: &mut egui::Ui, (folder, target): (&str, &str), f: &Fixture<'_>, at: Rect, response: &Response, k: usize, big: bool) -> Option<Asked> {
    let t = Tokens::get();
    let said: Vec<&str> =
        [f.name, f.part, &f.detail, if f.starred { tr!("ui.cam.fixlib_starred") } else { "" }].into_iter().filter(|s| !s.is_empty()).collect();
    let said = said.join(", ");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &said));
    crate::scenario::publish_target(&format!("{target}:{}", f.key), at);
    let mut picked = None;
    let mut open = false;
    if !f.menu.is_empty() {
        let middle = if big { at.top() + t.space_2 + DOTS / 2.0 } else { at.center().y };
        let spot = Rect::from_center_size(pos2(at.right() - t.space_2 - DOTS / 2.0, middle), vec2(DOTS, DOTS));
        let dots = ui.push_id(("cam_fixture_dots", f.key), |ui| ui_kit::icon_button_at(ui, spot, "dots", tr!("ui.cam.fixlib_more_heading"))).inner;
        crate::scenario::publish_target(&format!("{target}-menu:{}", f.key), spot);
        picked = ui_kit::Menu::button_items(&dots, &f.menu).or_else(|| ui_kit::Menu::context_items(response, &f.menu));
        open = ui_kit::Menu::context_active(&dots) || ui_kit::Menu::context_active(response);
    }
    if !open {
        pictures::show(ui, response, folder, f.what, &said);
    }
    match picked {
        Some(item) => Some(Asked::Menu(k, item.id)),
        None => response.clicked().then_some(Asked::Open(k)),
    }
}
