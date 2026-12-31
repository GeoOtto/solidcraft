//! Layout elements for dense cards; see `docs/ui-kit.md` for tokens and usage.
use super::{
    metrics::*,
    text::{paint_text, paint_text_elided},
};
use crate::BackingTooltipExt as _;
use egui::{Response, RichText, Ui, vec2};
use solidcraft_theme::Tokens;

pub(super) const FORM: &str = "sc_dense_form";

pub(super) const LABEL: &str = "sc_form_label";
pub(super) const HANDLE: &str = "sc_form_handle";
pub(super) const FIXED_LABEL: &str = "sc_fixed_label_width";
pub(super) const ROWS_MEASURED: &str = "sc_rows_measured";
pub(super) const GROW_LABEL: &str = "sc_grow_label_column";
const LABEL_TOOLTIP: &str = "sc_row_label_tooltip";
const LABEL_ICONS: &str = "sc_label_icons";
const LABEL_ABOVE: &str = "sc_label_above";
const LABEL_ELSEWHERE: &str = "sc_label_elsewhere";
const BOX_UNIT: &str = "sc_box_unit";
const OWN_UNIT: &str = "sc_own_unit";
const ROOM: &str = "sc_control_room";
const MARK_PLACE: &str = "sc_mark_place";
/// The boxes of a [`boxes_row`] with less room beside their label than they want.
const TIGHT_BOXES: &str = "sc_tight_boxes";
/// The row whose label leaves its picture's place free: the row draws it once its boxes are.
const PICTURE_LATER: &str = "sc_picture_later";
/// How many characters of a value a box of a [`boxes_row`] shows beside its unit: "0.0029", "12000".
const BOX_CHARACTERS: usize = 6;
/// How many characters of a value the box of a [`listed_signed_row`] shows: "0.826772 in".
const LISTED_CHARACTERS: usize = 11;

/// What [`with_control_room`] keeps on the UI stack.
#[derive(Clone, Copy)]
pub(super) struct Room {
    /// The width the row's control wants.
    pub control: f32,
    /// The width kept free beside the row's label, for a mark.
    pub beside_label: f32,
    /// The label is read whole where the control still has its width, however wide a column is.
    pub whole_label: bool,
}

/// The room the row drawn here wants for its control.
pub(super) fn room_wanted(ui: &Ui) -> Option<Room> {
    ui.stack().iter().find_map(|node| node.tags().get_downcast::<Room>(ROOM)).copied()
}

/// Where a box of a [`boxes_row`] puts its mark: beside the row's label, or in a narrow row in the
/// place of the label's picture, and what clips the row.
#[derive(Clone)]
struct MarkPlace {
    at: egui::Rect,
    clip: egui::Rect,
    /// Set by a box that draws its mark there.
    taken: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

fn mark_place(ui: &Ui) -> Option<MarkPlace> {
    ui.stack().iter().find_map(|node| node.tags().get_downcast::<MarkPlace>(MARK_PLACE)).cloned()
}

/// Whether the box drawn here is in a narrow [`boxes_row`], so that its text starts nearer to its edge.
pub(super) fn tight_box(ui: &Ui) -> bool {
    ui.stack().iter().any(|node| node.tags().contains(TIGHT_BOXES))
}

/// The control of the row `add` draws gets `width`: where the form's label column leaves less, in a
/// narrow panel, the control starts nearer to its own label. Wide enough, the row lines up with the
/// others. Tokens: the enclosed row's tokens.
pub fn with_control_room<R>(ui: &mut Ui, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    with_room(ui, Room { control: width, beside_label: 0.0, whole_label: false }, add)
}

fn with_room<R>(ui: &mut Ui, room: Room, add: impl FnOnce(&mut Ui) -> R) -> R {
    let info = egui::UiStackInfo::default().with_tag_value(ROOM, room);
    ui.scope_builder(egui::UiBuilder::new().id_salt(ROOM).ui_stack_info(info), add).inner
}

/// What [`with_label_icons`] keeps on the UI stack.
#[derive(Clone, Copy)]
struct LabelIcons(fn(&str) -> Option<&'static str>);

/// Within `add`, a row's label or a section's heading whose (shown) text `icons` knows gets that
/// small picture in front of it, so a form reads at a glance and not only word by word. Rows and
/// headings `icons` does not know are drawn as before; the label column grows by the pictures'
/// room. Tokens: `form_icon_size, space_4`.
pub fn with_label_icons<R>(ui: &mut Ui, icons: fn(&str) -> Option<&'static str>, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(egui::UiBuilder::new().ui_stack_info(egui::UiStackInfo::default().with_tag_value(LABEL_ICONS, LabelIcons(icons))), add).inner
}

/// Marks the rows drawn inside [`with_steady_rows`], with where it counts their labels.
const STEADY_ROWS: &str = "sc_steady_rows";

/// Within `add`, a row's controls are known by the row's label and not by how many widgets were
/// drawn before them, so a line that comes and goes above a box (a progress line, a note, a
/// warning) does not take the cursor out of it. For forms whose rows change while someone types.
/// Two rows with one label are told apart by their order. Tokens: none.
pub fn with_steady_rows<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let seen = ui.scope_id().with(STEADY_ROWS);
    ui.data_mut(|data| data.insert_temp(seen, RowsSeen::new()));
    ui.scope_builder(egui::UiBuilder::new().ui_stack_info(egui::UiStackInfo::default().with_tag_value(STEADY_ROWS, seen)), add).inner
}

/// How many rows of each label have been drawn inside a [`with_steady_rows`] this pass.
type RowsSeen = std::collections::HashMap<egui::Id, usize>;

/// The id of the controls of the row labelled `text`, inside [`with_steady_rows`].
fn steady_row_id(ui: &Ui, text: &str) -> Option<egui::Id> {
    let seen = ui.stack().iter().find_map(|node| node.tags().get_downcast::<egui::Id>(STEADY_ROWS).copied())?;
    let row = ui.scope_id().with((STEADY_ROWS, text));
    let before = ui.data_mut(|data| {
        let count = data.get_temp_mut_or_default::<RowsSeen>(seen).entry(row).or_default();
        *count += 1;
        *count - 1
    });
    Some(row.with(before))
}

/// Within `add`, every labelled row stacks: its label is a small line over a control the full
/// width of the row, so two or more rows fit side by side in a narrow panel. Handles, label
/// pictures, tooltips and label dragging are the rows' own. Tokens: `row, font_small, space_16, space_4`.
pub fn with_labels_above<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(egui::UiBuilder::new().ui_stack_info(egui::UiStackInfo::default().with_tag(LABEL_ABOVE)), add).inner
}

/// Marks the rows of a [`pair_row`].
const HALF_ROW: &str = "sc_half_row";

/// Whether a row here is one of a [`pair_row`]'s two.
pub(super) fn half_row(ui: &Ui) -> bool {
    ui.stack().iter().any(|node| node.tags().contains(HALF_ROW))
}

/// One of the two rows of a [`pair_row`]: its label (empty for a check box, which has its own) and
/// the least width its control reads at.
pub struct Half<'a> {
    pub label: &'a str,
    pub needs: f32,
}

impl<'a> Half<'a> {
    /// A box for a value of `characters` with `unit` in its end. Tokens: `font_label, font_small, space_2/4`.
    pub fn typed(ui: &Ui, label: &'a str, characters: usize, unit: &str) -> Self {
        let t = Tokens::get();
        let value = wide(ui, &"0".repeat(characters), egui::FontId::monospace(t.font_label));
        let unit = if unit.is_empty() { 0.0 } else { wide(ui, unit, egui::FontId::proportional(t.font_small)) + t.space_2 };
        Self { label, needs: value + unit + 2.0 * t.space_4 + 1.0 }
    }

    /// A list that reads `picked`. Tokens: `font_label, form_icon_size, space_4/8/16`.
    pub fn list(ui: &Ui, label: &'a str, picked: &str) -> Self {
        let t = Tokens::get();
        let picture = if has_label_icons(ui) { label_icon_room() } else { 0.0 };
        Self { label, needs: wide(ui, picked, egui::FontId::proportional(t.font_label)) + picture + 2.0 * t.space_8 + t.space_16 }
    }

    /// A check box named `text`. Tokens: `font_label, form_icon_size, space_4/8/14`.
    pub fn check(ui: &Ui, text: &str) -> Self {
        let t = Tokens::get();
        let picture = if has_label_icons(ui) { label_icon_room() } else { 0.0 };
        Self { label: "", needs: wide(ui, text, egui::FontId::proportional(t.font_label)) + picture + t.space_14 + t.space_8 + t.space_4 }
    }
}

fn wide(ui: &Ui, text: &str, font: egui::FontId) -> f32 {
    ui.painter().layout_no_wrap(text.to_owned(), font, Tokens::get().form_dim).size().x.ceil()
}

/// Two short rows on one line, each with its own label and picture ("Plunge" and "Coolant"). `add`
/// draws each with an ordinary row function. Where the line is too narrow for both to read, they
/// stand under each other as two rows, and a box keeps the cursor either way. Tokens: `row,
/// space_4/6/8, form_icon_size, font_label`.
pub fn pair_row(ui: &mut Ui, halves: &[Half<'_>; 2], mut add: impl FnMut(&mut Ui, usize)) {
    let t = Tokens::get();
    let picture = if has_label_icons(ui) { label_icon_room() } else { 0.0 };
    let labels = [0, 1].map(|i| {
        halves.get(i).map_or(0.0, |half| if half.label.is_empty() { 0.0 } else { super::metrics::label_width(ui, half.label) + picture + 1.0 })
    });
    let needs = [0, 1].map(|i| halves.get(i).map_or(0.0, |half| half.needs));
    let all = ui.available_rect_before_wrap();
    let gaps = labels.map(|label| if label > 0.0 { t.space_6 } else { 0.0 });
    let taken: f32 = labels.iter().chain(&gaps).chain(&needs).sum::<f32>() + t.space_8;
    let spare = dimension(all.width()) - taken;
    let half = |ui: &mut Ui, i: usize, at: Option<egui::Rect>, add: &mut dyn FnMut(&mut Ui, usize)| {
        let mut info = egui::UiStackInfo::default();
        let mut new = egui::UiBuilder::new().id_salt((HALF_ROW, i));
        if let Some(at) = at {
            info = info.with_tag(HALF_ROW).with_tag(TIGHT_BOXES);
            if let Some(label) = labels.get(i).filter(|label| **label > 0.0) {
                info = info.with_tag_value(FIXED_LABEL, *label);
            }
            new = new.max_rect(at);
        }
        ui.scope_builder(new.ui_stack_info(info), |ui| add(ui, i)).response.rect
    };
    // One scope whichever way they stand, so a box stays the same box.
    ui.scope(|ui| {
        if spare < 0.0 {
            half(ui, 0, None, &mut add);
            half(ui, 1, None, &mut add);
            return;
        }
        // What is over goes to both alike.
        let first = labels[0] + gaps[0] + needs[0] + (spare / 2.0).floor();
        let mut rects = [
            egui::Rect::from_min_size(all.min, vec2(first, all.height())),
            egui::Rect::from_min_max(egui::pos2(all.left() + first + t.space_8, all.top()), all.max),
        ];
        // A check box alone on its line is lower than a row: beside one it stands at its middle.
        if labels.iter().any(|label| *label > 0.0) {
            for (rect, label) in rects.iter_mut().zip(&labels) {
                if *label == 0.0 {
                    rect.min.y += t.space_4;
                }
            }
        }
        let [left, right] = rects;
        half(ui, 0, Some(left), &mut add);
        half(ui, 1, Some(right), &mut add);
    });
}

/// One row of the form with a box for each of `units`, side by side and as wide as each other:
/// "Speed" with an rpm box and an SFM box. `add` draws each box with an ordinary row function,
/// whose label is then not drawn but stays the box's name for the reader, the handles and the
/// tests. The unit is dim in the box's right end. In a narrow panel the boxes start nearer to the
/// label, so a value of six characters keeps its unit; a longer one takes its room. A box's mark
/// ([`marked_expr_row`]) is beside the label, so a box stays as wide while it is typed in. In a panel
/// too narrow for that, the mark takes the place of the label's picture and the text starts nearer to
/// the box's edges.
/// Tokens: `row, space_2/4/6/24, font_small, font_label, form_inset, form_icon_size, form_dim`.
pub fn boxes_row(ui: &mut Ui, text: &str, units: &[&str], mut add: impl FnMut(&mut Ui, usize)) {
    boxes_with_marks(ui, text, units, 1, &mut add);
}

/// [`boxes_row`] of two boxes that can each have a mark at the same time: the marks have a place each
/// beside the label, in the order of their boxes. For a short label. Tokens: `boxes_row`.
pub fn two_mark_boxes_row(ui: &mut Ui, text: &str, units: &[&str; 2], mut add: impl FnMut(&mut Ui, usize)) {
    boxes_with_marks(ui, text, units, 2, &mut add);
}

/// A row whose label ends in its unit ("Feed per tooth (IPT)") and whose box never has a mark: in a
/// narrow panel the box gives way to the label, so the unit is still read. Tokens: `boxes_row`.
pub fn whole_label_row(ui: &mut Ui, text: &str, mut add: impl FnMut(&mut Ui)) {
    boxes_with_marks(ui, text, &[""], 0, &mut |ui, _| add(ui));
}

fn boxes_with_marks(ui: &mut Ui, text: &str, units: &[&str], marks: usize, add: &mut dyn FnMut(&mut Ui, usize)) {
    let t = Tokens::get();
    let (gap, count) = (t.space_6, units.len().max(1) as f32);
    let wide = |text: &str, font: egui::FontId| ui.painter().layout_no_wrap(text.to_owned(), font, t.form_dim).size().x.ceil();
    let unit = units.iter().map(|unit| wide(unit, egui::FontId::proportional(t.font_small))).fold(0.0, f32::max);
    let value = wide(&"0".repeat(BOX_CHARACTERS), egui::FontId::monospace(t.font_label));
    let all = |least: f32| least * count + gap * (count - 1.0);
    // Units of three letters differ by a pixel or two: rows under each other start in line.
    let control = all(2.0 * t.form_inset.round() + value + t.space_4 + unit.max(t.space_24) + 1.0);
    let (side, icon, row_width) = (label_icon_room(), label_icon(ui, text), dimension(ui.available_width()));
    let beside = side * marks as f32;
    let label = super::metrics::label_width(ui, text) + icon.map_or(0.0, |_| label_icon_room()) + t.space_4;
    let tight = half_row(ui) || (units.len() > 1 || marks == 0) && label + beside + super::metrics::label_gap(ui, row_width) + control > row_width;
    let (control, beside_label) = match tight {
        true => (all(2.0 * t.space_4 + value + t.space_2 + unit + 1.0), if icon.is_some() { (beside - side).max(0.0) } else { beside }),
        false => (control, beside),
    };
    let boxes = Boxes { units, side, marks, clip: ui.clip_rect(), tight, icon: icon.filter(|_| tight) };
    with_room(ui, Room { control, beside_label, whole_label: marks == 0 }, |ui| boxes_in_row(ui, text, &boxes, add));
}

/// How a [`boxes_row`] draws its boxes.
struct Boxes<'a> {
    units: &'a [&'a str],
    /// The side of a mark.
    side: f32,
    /// How many of them can have a mark at once, the last ones.
    marks: usize,
    clip: egui::Rect,
    tight: bool,
    /// The label's picture, where a mark can take its place.
    icon: Option<&'static str>,
}

fn boxes_in_row(ui: &mut Ui, text: &str, boxes: &Boxes<'_>, add: &mut dyn FnMut(&mut Ui, usize)) {
    let (row_width, side) = (dimension(ui.available_width()), boxes.side);
    let draw = |ui: &mut Ui| {
        let (all, t) = (ui.max_rect(), Tokens::get());
        let count = boxes.units.len().max(1) as f32;
        let label_end = all.left() - super::metrics::label_gap(ui, row_width);
        let picture = all.right() - row_width + t.form_icon_size / 2.0;
        // Places from the boxes to the left; in a tight row the first one is the label's picture.
        let places: Vec<MarkPlace> = (0..boxes.marks.max(1))
            .map(|n| {
                let left_of = (boxes.marks.max(1) - 1 - n) as f32;
                let middle = if n == 0 && boxes.icon.is_some() { picture } else { label_end - side * (left_of + 0.5) };
                let at = egui::Rect::from_center_size(egui::pos2(middle, all.center().y), egui::Vec2::splat(side));
                MarkPlace { at, clip: boxes.clip, taken: Default::default() }
            })
            .collect();
        let wide = ((all.width() - t.space_6 * (count - 1.0)) / count).max(0.0);
        for (i, unit) in boxes.units.iter().enumerate() {
            let left = all.left() + (wide + t.space_6) * i as f32;
            let at = egui::Rect::from_min_size(egui::pos2(left, all.top()), vec2(wide, all.height()));
            let mut info = egui::UiStackInfo::default().with_tag(LABEL_ELSEWHERE).with_tag_value(BOX_UNIT, (*unit).to_owned());
            if let Some(place) = places.get(i).or(places.last()) {
                info = info.with_tag_value(MARK_PLACE, place.clone());
            }
            if boxes.tight {
                info = info.with_tag(TIGHT_BOXES);
            }
            ui.scope_builder(egui::UiBuilder::new().id_salt(i).max_rect(at).ui_stack_info(info), |ui| add(ui, i));
        }
        let free = |place: &&MarkPlace| !place.taken.load(std::sync::atomic::Ordering::Relaxed);
        if let Some((icon, place)) = boxes.icon.zip(places.first().filter(free)) {
            let at = egui::Rect::from_center_size(place.at.center(), egui::Vec2::splat(t.form_icon_size));
            let mut painter = ui.painter().clone();
            painter.set_clip_rect(boxes.clip);
            crate::icons::paint_icon(&painter, at, icon, 1.0);
        }
    };
    // In a child of its own either way: a scroll bar that comes or goes while a box is typed in turns
    // a row narrow, and the box keeps the cursor.
    let later = if boxes.icon.is_some() { text } else { "" };
    let info = egui::UiStackInfo::default().with_tag_value(PICTURE_LATER, later.to_owned());
    ui.scope_builder(egui::UiBuilder::new().id_salt(PICTURE_LATER).ui_stack_info(info), |ui| row(ui, text, draw)).inner
}

/// One row of the form with a tick square and, while it is ticked, the box it turns on. `tick` is
/// what the square is called; `add` draws the box with an ordinary row function, whose label is
/// then not drawn but stays the box's name. Whether the square was pressed.
/// Tokens: `row, row_height, space_6`.
pub fn tick_box_row(ui: &mut Ui, text: &str, tick: &str, on: &mut bool, add: impl FnOnce(&mut Ui)) -> bool {
    row(ui, text, |ui| {
        let (all, t) = (ui.max_rect(), Tokens::get());
        let side = (all.height() * 0.6).round();
        let square = egui::Rect::from_min_size(egui::pos2(all.left(), all.center().y - side / 2.0), vec2(side, side));
        let pressed = super::checkbox_at(ui, square, tick, on).clicked();
        if *on {
            let at = egui::Rect::from_min_max(egui::pos2((square.right() + t.space_6).min(all.right()), all.top()), all.max);
            let info = egui::UiStackInfo::default().with_tag(LABEL_ELSEWHERE);
            ui.scope_builder(egui::UiBuilder::new().id_salt("tick_box").max_rect(at).ui_stack_info(info), add);
        }
        pressed
    })
}

/// The rows `add` draws keep their boxes in one column, under each other, however many sections
/// they are in: the column is as wide as the longest label, up to the usual limit, and a longer
/// label is cut short with its words in the hover. Tokens: the enclosed rows' tokens.
pub fn with_one_label_column<R>(ui: &mut Ui, key: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let info = egui::UiStackInfo::default().with_tag(FORM);
    ui.scope_builder(egui::UiBuilder::new().id_salt(key).ui_stack_info(info), add).inner
}

/// Whether a row here has its label over its control ([`with_labels_above`]).
fn label_above(ui: &Ui) -> bool {
    ui.stack().iter().any(|node| node.tags().contains(LABEL_ABOVE))
}

/// Whether a row here is a box of a [`boxes_row`], which has the label.
fn label_elsewhere(ui: &Ui) -> bool {
    ui.stack().iter().any(|node| node.tags().contains(LABEL_ELSEWHERE))
}

/// The unit [`boxes_row`] gives the box drawn here; empty for one without.
pub(super) fn box_unit(ui: &Ui) -> Option<&str> {
    ui.stack().iter().find_map(|node| node.tags().get_downcast::<String>(BOX_UNIT)).map(String::as_str)
}

/// The lengths in the rows `add` draws are in `unit` unless they say otherwise, so a box too narrow
/// for "0.0155 in" (and a [`boxes_row`]'s own word) leaves the "in" off. Tokens: the
/// enclosed rows' tokens.
pub fn with_own_unit<R>(ui: &mut Ui, unit: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let info = egui::UiStackInfo::default().with_tag_value(OWN_UNIT, unit.to_owned());
    ui.scope_builder(egui::UiBuilder::new().id_salt("sc_own_unit").ui_stack_info(info), add).inner
}

fn own_unit(ui: &Ui) -> Option<&str> {
    ui.stack().iter().find_map(|node| node.tags().get_downcast::<String>(OWN_UNIT)).map(String::as_str)
}

/// The boxes `add` draws say what the math in them comes to, by `values`' text: in gray at the
/// box's right end, or on hover where it has no room there. Tokens: the enclosed rows' tokens.
pub fn with_math_values<R>(ui: &mut Ui, values: MathValues, add: impl FnOnce(&mut Ui) -> R) -> R {
    let info = egui::UiStackInfo::default().with_tag_value(MATH_VALUES, values);
    ui.scope_builder(egui::UiBuilder::new().id_salt("sc_math_values").ui_stack_info(info), add).inner
}

/// What the math in a box comes to, by the box's text.
pub type MathValues = std::sync::Arc<std::collections::HashMap<String, String>>;

const MATH_VALUES: &str = "sc_math_values";

/// The boxes `add` draws hold a number worked out for them, when there is a `line` that says what it
/// goes by: the number is gray and the row's hover ends with the line. The rows keep their ids
/// either way, so a box that stops following while it is typed in keeps the keyboard. Tokens: `form_dim`.
pub fn with_following<R>(ui: &mut Ui, line: Option<&str>, add: impl FnOnce(&mut Ui) -> R) -> R {
    let info = egui::UiStackInfo::default().with_tag_value(FOLLOWING, line.unwrap_or_default().to_owned());
    ui.scope_builder(egui::UiBuilder::new().id_salt("sc_following").ui_stack_info(info), add).inner
}

const FOLLOWING: &str = "sc_following";

/// What the box drawn here goes by, in [`with_following`].
pub(super) fn following(ui: &Ui) -> Option<&str> {
    let line = ui.stack().iter().find_map(|node| node.tags().get_downcast::<String>(FOLLOWING))?;
    Some(line.as_str()).filter(|line| !line.is_empty())
}

/// What `text`, in the box drawn here, comes to; `None` outside [`with_math_values`].
pub(super) fn math_value<'a>(ui: &'a Ui, text: &str) -> Option<&'a str> {
    let values = ui.stack().iter().find_map(|node| node.tags().get_downcast::<MathValues>(MATH_VALUES))?;
    values.get(text).map(String::as_str)
}

/// Whether the row drawn here is in [`with_math_values`].
pub(super) fn says_math(ui: &Ui) -> bool {
    ui.stack().iter().any(|node| node.tags().contains(MATH_VALUES))
}

/// Whether the row drawn here is in [`with_own_unit`].
pub(super) fn has_own_unit(ui: &Ui) -> bool {
    own_unit(ui).is_some()
}

/// `value` without the unit of [`with_own_unit`] after its number; `None` for anything else.
pub(super) fn without_own_unit<'a>(ui: &Ui, value: &'a str) -> Option<&'a str> {
    let number = value.trim_end().strip_suffix(own_unit(ui)?)?.trim_end();
    number.parse::<f64>().is_ok().then_some(number)
}

/// Measure the rows `add` draws: [`rows_need`] then says how wide they have to be for no label or
/// check box name to be cut short, so a form can give them that room. The rows' controls are known
/// by `key`, so rows moved elsewhere in the form for that room keep the cursor; use a key once a
/// pass. Tokens: `font_label`.
pub fn with_rows_measured<R>(ui: &mut Ui, key: egui::Id, add: impl FnOnce(&mut Ui) -> R) -> R {
    let known_by = egui::UiBuilder::new().scope_id(key);
    ui.scope_builder(known_by.ui_stack_info(egui::UiStackInfo::default().with_tag_value(ROWS_MEASURED, key)), add).inner
}

/// The width the rows last drawn under `key` need ([`with_rows_measured`]); `None` before the
/// first time. It does not depend on the width they were given. Tokens: `none`.
pub fn rows_need(ui: &Ui, key: egui::Id) -> Option<f32> {
    ui.data(|d| d.get_temp::<(u64, f32)>(key)).map(|(_, width)| width)
}

/// Whether rows here are inside [`with_label_icons`].
pub(super) fn has_label_icons(ui: &Ui) -> bool {
    ui.stack().iter().any(|node| node.tags().contains(LABEL_ICONS))
}

/// The picture [`with_label_icons`] gives `text` here, if any.
pub(super) fn label_icon(ui: &Ui, text: &str) -> Option<&'static str> {
    if text.is_empty() {
        return None;
    }
    let icons = ui.stack().iter().find_map(|node| node.tags().get_downcast::<LabelIcons>(LABEL_ICONS).copied())?;
    (icons.0)(text.trim())
}

/// The room a label's picture takes before its words: the picture and a small gap.
pub(super) fn label_icon_room() -> f32 {
    let t = Tokens::get();
    t.form_icon_size + t.space_4
}

/// Paint `icon` at the left of `rect` (the right in a right-to-left row) and return the rest.
fn paint_label_icon(ui: &Ui, rect: egui::Rect, icon: &str, rtl: bool) -> egui::Rect {
    let t = Tokens::get();
    let side = t.form_icon_size.min(rect.height()).min(rect.width());
    let (at, rest) = if rtl {
        (
            egui::Rect::from_center_size(egui::pos2(rect.right() - side / 2.0, rect.center().y), vec2(side, side)),
            egui::Rect::from_min_max(rect.min, egui::pos2((rect.right() - label_icon_room()).max(rect.left()), rect.bottom())),
        )
    } else {
        (
            egui::Rect::from_center_size(egui::pos2(rect.left() + side / 2.0, rect.center().y), vec2(side, side)),
            egui::Rect::from_min_max(egui::pos2((rect.left() + label_icon_room()).min(rect.right()), rect.top()), rect.max),
        )
    };
    crate::icons::paint_icon(ui.painter(), at, icon, 1.0);
    rest
}

/// A form whose card widens so its widest label fits (#10620). Each pass the form publishes,
/// under `key`, the width its label column needs beyond the design's 1.6x cap; the card's
/// owner reads that before opening the card, so the card settles one frame later.
/// Tokens: `form_label_width, font_label, dialog_label, space_4`.
pub fn scope_grow<R>(ui: &mut Ui, key: egui::Id, add: impl FnOnce(&mut Ui) -> R) -> R {
    scope_inner(ui, Some(key), add)
}

/// A deliberate label grid for multi-column settings, inherited by the existing shared rows.
pub fn settings_form<R>(ui: &mut Ui, label_width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(egui::UiBuilder::new().ui_stack_info(egui::UiStackInfo::default().with_tag_value(FIXED_LABEL, dimension(label_width))), add)
        .inner
}

/// Mark a form without global state: children inherit this tag through their UI stack.
/// Inherited form styling and label-column identity. Tokens: `space_4/8, form_gap_y, control_height, font_label, accent, selected_bg, dialog_rule, control_fill/border/radius, text`.
pub fn scope<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    scope_inner(ui, None, add)
}

fn scope_inner<R>(ui: &mut Ui, grow: Option<egui::Id>, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut info = egui::UiStackInfo::default().with_tag(FORM);
    if let Some(key) = grow {
        info = info.with_tag_value(GROW_LABEL, key);
    }
    ui.scope_builder(egui::UiBuilder::new().ui_stack_info(info), |ui| {
        let t = Tokens::get();
        ui.spacing_mut().item_spacing = vec2(t.space_4, t.form_gap_y);
        ui.spacing_mut().interact_size.y = row_height();
        ui.spacing_mut().button_padding = vec2(t.space_8, t.space_4);
        ui.style_mut().text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(t.font_label));
        ui.style_mut().text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(t.font_label));
        ui.style_mut().text_styles.insert(egui::TextStyle::Monospace, egui::FontId::monospace(t.font_body));
        let visuals = ui.visuals_mut();
        visuals.weak_text_color = Some(t.form_dim);
        visuals.selection.stroke = egui::Stroke::new(1.0, selection_ink(&t));
        visuals.selection.bg_fill = t.selected_bg;
        visuals.widgets.noninteractive.bg_stroke = t.tertiary_border(t.dialog_rule);
        for state in [&mut visuals.widgets.inactive, &mut visuals.widgets.hovered, &mut visuals.widgets.active, &mut visuals.widgets.open] {
            state.bg_fill = t.control_fill;
            state.weak_bg_fill = t.control_fill;
            state.bg_stroke = t.control_border_stroke(t.control_border);
            state.corner_radius = t.control_radius.into();
            state.expansion = 0.0;
            state.fg_stroke.color = t.form_ink;
        }
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        add(ui)
    })
    .inner
}

/// The colour egui draws selected text, a selected button's label and a focused field's outline
/// in, on a form: the form's primary colour, unless it all but vanishes on `selected_bg` (below
/// 1.5:1), as in SolidCraft 95 and CGA where they are the same colour; then the theme's ink for
/// selected elements (#11804). Every other theme keeps its look. Tokens: `form_primary,
/// selected_bg, selected_ink`.
pub fn selection_ink(t: &Tokens) -> egui::Color32 {
    if solidcraft_theme::contrast_ratio(t.form_primary, t.selected_bg) >= SELECTION_INK_MIN_CONTRAST { t.form_primary } else { t.selected_ink }
}

/// The ink to draw on `fill`: `preferred` where it reads there (at least `floor`:1, 3 for icons,
/// bold labels and marks, 4.5 for body text), else whichever of the theme's selected and body
/// inks reads better. Themes whose own ink reads keep it; SolidCraft 95, CGA and the 1-bit pair,
/// whose primary colour is their selection colour, and themes whose primary sits too close to
/// it get an ink that reads. Tokens: `selected_ink, form_ink`.
pub fn ink_on(t: &Tokens, fill: egui::Color32, preferred: egui::Color32, floor: f64) -> egui::Color32 {
    use solidcraft_theme::contrast_ratio;
    if contrast_ratio(preferred, fill) >= floor {
        return preferred;
    }
    if contrast_ratio(t.selected_ink, fill) >= contrast_ratio(t.form_ink, fill) { t.selected_ink } else { t.form_ink }
}

/// Below this contrast with `selected_bg`, a form's primary colour counts as the selection's own
/// colour (`selection_ink`).
const SELECTION_INK_MIN_CONTRAST: f64 = 1.5;

/// Compact library cards share search, segment, chip and footer metrics.
pub fn catalog_scope<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(egui::UiBuilder::new().ui_stack_info(egui::UiStackInfo::default().with_tag("sc_catalog")), |ui| {
        ui.spacing_mut().item_spacing.y = Tokens::get().space_8;
        add(ui)
    })
    .inner
}

pub(super) fn in_catalog(ui: &Ui) -> bool {
    ui.stack().iter().any(|node| node.tags().contains("sc_catalog"))
}

/// One-line library footer with the shared information glyph.
pub fn catalog_footer_height(ui: &Ui) -> f32 {
    let t = Tokens::get();
    let line = ui.fonts_mut(|fonts| fonts.row_height(&egui::FontId::proportional(t.font_small)));
    (line + t.space_16).max(t.control_height)
}

/// Single-line catalog note. Attach further guidance to the returned response.
pub fn catalog_footer(ui: &mut Ui, text: &str) -> Response {
    let t = Tokens::get();
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), catalog_footer_height(ui)), egui::Sense::hover());
    t.secondary_hline(ui.painter(), rect.x_range(), rect.top(), t.dialog_rule);
    let icon =
        egui::Rect::from_center_size(egui::pos2(rect.left() + t.space_6, rect.top() + t.space_8 + t.font_small * 0.5), vec2(t.space_12, t.space_12));
    ui.painter().circle_stroke(icon.center(), t.space_4, t.control_border_stroke(t.form_dim));
    ui.painter().text(icon.center(), egui::Align2::CENTER_CENTER, "i", crate::type_face::semibold(t.font_badge), t.form_dim);
    let mut job =
        egui::text::LayoutJob::simple(text.to_owned(), egui::FontId::proportional(t.font_small), t.form_dim, (rect.width() - t.space_24).max(1.0));
    job.wrap.max_rows = 1;
    let galley = ui.painter().layout_job(job);
    ui.painter().galley(rect.left_top() + vec2(t.space_24, t.space_8), galley, t.form_dim);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), text));
    solidcraft_ui_registry::publish_rect("catalog:footer", rect);
    response
}

/// A short note with further guidance on its information icon and text.
pub fn catalog_footer_with_tip(ui: &mut Ui, text: &str, tip: &str) {
    catalog_footer(ui, text).backing_on_hover_text(tip);
}

/// A filling catalog body above a measured, bottom-anchored footer. Long detail
/// cards scroll independently so the body retains its requested minimum height.
pub struct CatalogLayout {
    id: egui::Id,
    key: String,
    bounds: egui::Rect,
    footer_height: f32,
    min_body_height: f32,
}

impl CatalogLayout {
    pub fn new(ui: &Ui, id: &str, min_rows: usize) -> Self {
        let key = id.to_owned();
        let id = ui.make_persistent_id(id);
        let t = Tokens::get();
        let min_body_height = min_rows as f32 * (t.control_height + t.space_10) + min_rows.saturating_sub(1) as f32 * ui.spacing().item_spacing.y;
        Self {
            id,
            key,
            bounds: ui.available_rect_before_wrap(),
            footer_height: ui.data(|data| data.get_temp::<f32>(id)).unwrap_or(0.0),
            min_body_height,
        }
    }

    pub fn body<R>(&self, ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
        let gap = ui.spacing().item_spacing.y;
        let height = (ui.available_height() - self.footer_height - gap).max(self.min_body_height).min(ui.available_height()).max(0.0);
        let scroll = egui::ScrollArea::vertical()
            .id_salt(self.id.with("body"))
            .max_height(height)
            .min_scrolled_height(0.0)
            .auto_shrink([false, false])
            .show(ui, add);
        solidcraft_ui_registry::publish_rect(&format!("{}:body", self.key), scroll.inner_rect);
        scroll.inner
    }

    pub fn footer(&self, ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
        let scroll = egui::ScrollArea::vertical()
            .id_salt(self.id.with("footer"))
            .max_height(ui.available_height().max(0.0))
            .min_scrolled_height(0.0)
            .auto_shrink([false, true])
            .show(ui, add);
        let height = scroll.content_size.y;
        ui.data_mut(|data| data.insert_temp(self.id, height));
        if (height - self.footer_height).abs() > 0.5 {
            ui.ctx().request_discard("catalog footer measurement changed");
        }
        solidcraft_ui_registry::publish_rect(&format!("{}:content", self.key), self.bounds);
        solidcraft_ui_registry::publish_rect(&format!("{}:footer", self.key), scroll.inner_rect);
    }
}

/// Read the enclosing row accessibility label. Tokens: `none`.
pub fn label(ui: &Ui) -> &str {
    ui.stack().iter().find_map(|node| node.tags().get_downcast::<String>(LABEL)).map(String::as_str).unwrap_or("")
}

fn handle_tag(ui: &Ui) -> Option<&str> {
    ui.stack().iter().find_map(|node| node.tags().get_downcast::<String>(HANDLE)).map(String::as_str)
}

/// Publish accessibility and scenario geometry. Tokens: `none`.
pub(super) fn publish(ui: &Ui, response: &Response, kind: egui::Role) {
    let t = Tokens::get();
    match kind {
        egui::Role::TextInput => {
            t.input_bevel(ui, response);
            if response.has_focus() {
                super::settings_search::note_key_sink(ui.ctx());
            }
        }
        egui::Role::ComboBox | egui::Role::Button => t.button_bevel(ui, response, false),
        _ => {}
    }
    let label = label(ui);
    response.widget_info(|| egui::WidgetInfo::labeled(kind, ui.is_enabled(), solidcraft_ui_text::tr_label(label)));
    publish_geometry(ui, response);
}

/// Aligned label/control row, 28 pt. Tokens: `control_height, form_label_width, font_label, dialog_label, space_8`.
pub fn row<R>(ui: &mut Ui, text: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    sized_row(ui, text, row_height(), control)
}

/// Explain everything drawn within `add` on hover: a row's label and picture, and its control. A
/// control with a tooltip of its own keeps it, and a box being typed in is not covered by one.
/// Tokens: the enclosed rows' tokens.
pub fn with_row_label_tooltip<R>(ui: &mut Ui, tip: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let tagged = egui::UiBuilder::new().ui_stack_info(egui::UiStackInfo::default().with_tag_value(LABEL_TOOLTIP, tip.to_owned()));
    let drawn = ui.scope_builder(tagged, add);
    let rect = drawn.response.rect;
    if !tip.is_empty() && rect.is_positive() {
        // Over what was drawn, not under it: a label that drags its value, a box and a check box
        // each stop the pointer before anything below them. It senses hovering only, so clicks and
        // drags still reach them, and their own tooltips, asked for first, win.
        let over = ui.interact(rect, drawn.response.id.with("sc_row_tip"), egui::Sense::hover());
        let pointer = ui.ctx().pointer_hover_pos();
        // Where the box was laid out, not `read_response`: working out a response takes the keyboard
        // from the box on a click elsewhere, one on its own number pad included.
        let typing = ui
            .ctx()
            .memory(|memory| memory.focused())
            .filter(|id| egui::TextEdit::load_state(ui.ctx(), *id).is_some())
            .and_then(|id| ui.ctx().viewport(|v| v.this_pass.widgets.get(id).or_else(|| v.prev_pass.widgets.get(id)).copied()))
            .is_some_and(|field| pointer.is_some_and(|at| field.rect.contains(at)));
        if !typing {
            match following(ui) {
                Some(line) => super::container::hover_text_and(&over, tip, Some(line)),
                // A long one opens clear of a dialog's Cancel and OK.
                None => {
                    over.backing_on_hover_help(tip);
                }
            }
        }
    }
    drawn.inner
}

/// Aligned label/value row for read-only text (what a sketch is on now): the value wraps in the
/// control column and the row grows to hold every line, so a long value is never clipped.
/// One line keeps the 28 pt row. Tokens: `row, font_label, form_ink, space_8`.
pub fn value_row(ui: &mut Ui, text: &str, value: &str) -> Response {
    if let Some(unit) = box_unit(ui).filter(|unit| !unit.is_empty()).map(str::to_owned) {
        return value_beside_boxes(ui, text, value, &unit);
    }
    let t = Tokens::get();
    let font = egui::FontId::proportional(t.font_label);
    let width = dimension(ui.available_width());
    let label_width = if label_elsewhere(ui) || label_above(ui) { 0.0 } else { label_column(ui, text, width) };
    let gutter = if label_width > 0.0 { label_gap(ui, width) } else { 0.0 };
    let value_width = (width - label_width - gutter).max(0.0);
    let lines = ui.painter().layout(value.to_owned(), font, t.form_ink, value_width).size().y;
    let height = row_height().max(lines + t.space_8);
    sized_row(ui, text, height, |ui| ui.add(egui::Label::new(RichText::new(value).size(t.font_label).color(t.form_ink)).wrap()))
}

/// A [`value_row`] in the place of one of a [`boxes_row`]'s boxes: the value and its unit stand where
/// the boxes have theirs, with no box, since it can't be typed. A long value in a narrow panel takes
/// the room a box would leave at its edges.
fn value_beside_boxes(ui: &mut Ui, text: &str, value: &str, unit: &str) -> Response {
    let t = Tokens::get();
    let (most, gap) = if tight_box(ui) { (t.space_4, t.space_2) } else { (t.form_inset.round(), t.space_4) };
    sized_row(ui, text, row_height(), |ui| {
        let (at, response) = ui.allocate_exact_size(vec2(ui.available_width(), row_height()), egui::Sense::hover());
        let words = ui.painter().layout_no_wrap(value.to_owned(), egui::FontId::monospace(t.font_label), t.form_ink);
        let named = ui.painter().layout_no_wrap(unit.to_owned(), egui::FontId::proportional(t.font_small), t.form_dim);
        let spare = at.width() - words.size().x - gap - named.size().x;
        let inset = (spare / 2.0).clamp(0.0, most);
        let unit_at = egui::pos2(at.right() - inset - named.size().x, at.center().y - named.size().y / 2.0);
        ui.painter().galley(egui::pos2(at.left() + inset, at.center().y - words.size().y / 2.0), words, t.form_ink);
        if spare >= 0.0 {
            ui.painter().galley(unit_at, named, t.form_dim);
        }
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{value} {unit}")));
        response
    })
}

/// Semantic ink for a form's explanatory message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusTone {
    Dim,
    Warning,
    Error,
}

/// Full-width, wrapping status or refusal text. Place directly in the form, outside a `row`:
/// rows clip their controls to one line. Tokens: `font_label, text_dim, warning, error`.
pub fn status_line(ui: &mut Ui, text: &str, tone: StatusTone) -> Response {
    status(ui, text, tone, egui::TextWrapMode::Wrap)
}

/// [`status_line`] on one line, for a strip of a fixed height: cut short where it does not fit,
/// with the whole of it on hover. Tokens: `font_label, text_dim, warning, error`.
pub fn status_line_short(ui: &mut Ui, text: &str, tone: StatusTone) -> Response {
    status(ui, text, tone, egui::TextWrapMode::Truncate)
}

fn status(ui: &mut Ui, text: &str, tone: StatusTone, wrap: egui::TextWrapMode) -> Response {
    let t = Tokens::get();
    let ink = match tone {
        StatusTone::Dim => t.text_dim,
        StatusTone::Warning => t.warning,
        StatusTone::Error => t.error,
    };
    let response = ui.add(egui::Label::new(RichText::new(solidcraft_ui_text::tr_label(text)).size(t.font_label).color(ink)).wrap_mode(wrap));
    solidcraft_ui_registry::publish_rect(&format!("dialog:status:{text}"), response.rect);
    response
}

/// Declarative expression row; retains the field's completion and accepted Enter. Tokens: `row, field`.
/// Dragging the label sideways changes a literal value (`fields::scrub`).
pub fn expr_row(ui: &mut Ui, label: &str, value: &mut String) -> bool {
    scrub_row(ui, label, |ui, scrub| {
        if let Some(scrub) = scrub {
            super::fields::scrub(ui, scrub, value, false);
        }
        super::field(ui, value)
    })
}

/// Expression row whose scenario/accessibility handles use `handle` instead of `label`, for
/// disambiguating rows that share a caption in the same dialog.
pub fn expr_row_as(ui: &mut Ui, label: &str, handle: &str, value: &mut String) -> bool {
    ui.scope_builder(egui::UiBuilder::new().ui_stack_info(egui::UiStackInfo::default().with_tag_value(HANDLE, handle.to_owned())), |ui| {
        expr_row(ui, label, value)
    })
    .inner
}

/// Expression row whose scrubbed value stops at zero (for physical dimensions like radius or thickness).
pub fn expr_row_positive(ui: &mut Ui, label: &str, value: &mut String) -> bool {
    scrub_row(ui, label, |ui, scrub| {
        if let Some(scrub) = scrub {
            super::fields::scrub(ui, scrub, value, true);
        }
        super::field(ui, value)
    })
}

/// Expression row with a checked field; preserves completion, Enter and label scrubbing.
/// Its scrubbed value stops at zero, as `expr_row_positive`'s does.
pub fn checked_expr_row(ui: &mut Ui, label: &str, value: &mut String, hint: &str, flagged: bool) -> bool {
    scrub_row(ui, label, |ui, scrub| {
        if let Some(scrub) = scrub {
            super::fields::scrub(ui, scrub, value, true);
        }
        super::checked_field(ui, value, hint, flagged).0
    })
}

/// Whole-number count row with step arrows; retains completion and accepted Enter. Tokens: `row, count_field`.
pub fn count_row(ui: &mut Ui, label: &str, value: &mut String, limits: &super::Count<'_>) -> bool {
    row(ui, label, |ui| super::count_field(ui, value, limits))
}

/// Expression row with an empty-value hint. Tokens: `row, hint_field`.
/// Its label scrubs a literal value as `expr_row`'s does.
pub fn hint_row(ui: &mut Ui, label: &str, value: &mut String, hint: &str) -> bool {
    scrub_row(ui, label, |ui, scrub| {
        if let Some(scrub) = scrub {
            super::fields::scrub(ui, scrub, value, false);
        }
        super::hint_field(ui, value, hint)
    })
}

/// Expression row with a hint whose scrubbed value stops at zero.
pub fn hint_row_positive(ui: &mut Ui, label: &str, value: &mut String, hint: &str) -> bool {
    scrub_row(ui, label, |ui, scrub| {
        if let Some(scrub) = scrub {
            super::fields::scrub(ui, scrub, value, true);
        }
        super::hint_field(ui, value, hint)
    })
}

/// What sits at the right end of a [`marked_expr_row`]: an icon saying where the value came from
/// (`button` false), or a button that puts a value back (`button` true). `tip` is its hover text.
#[derive(Clone, Copy, Debug)]
pub struct RowMark<'a> {
    pub icon: &'a str,
    pub tip: &'a str,
    pub button: bool,
}

/// [`hint_row_positive`] with a [`RowMark`] in a square at the right end of its control column.
/// Returns whether Enter was accepted in the field, and whether the mark's button was pressed.
/// Tokens: `row, hint_field, icon button, form_icon_inset, form_dim, space_4`.
pub fn marked_expr_row(ui: &mut Ui, label: &str, value: &mut String, hint: &str, mark: Option<RowMark<'_>>) -> (bool, bool) {
    marked_row(ui, label, value, hint, mark, true)
}

/// [`marked_expr_row`] for a value that may be below zero (a height). Tokens: `marked_expr_row`.
pub fn marked_signed_row(ui: &mut Ui, label: &str, value: &mut String, hint: &str, mark: Option<RowMark<'_>>) -> (bool, bool) {
    marked_row(ui, label, value, hint, mark, false)
}

fn marked_row(ui: &mut Ui, label: &str, value: &mut String, hint: &str, mark: Option<RowMark<'_>>, positive: bool) -> (bool, bool) {
    scrub_row(ui, label, |ui, scrub| {
        if let Some(scrub) = scrub {
            super::fields::scrub(ui, scrub, value, positive);
        }
        if !label_elsewhere(ui) {
            return marked_box(ui, label, value, hint, mark);
        }
        // A box beside others has no mark that only says something: its words are the
        // box's. The box is as deep in the form with a mark, without and with a button, so it keeps
        // the cursor when typing changes which it has.
        let (note, button) = match mark {
            Some(mark) if !mark.button => (Some(mark.tip), None),
            mark => (None, mark),
        };
        let help = ui.stack().iter().find_map(|node| node.tags().get_downcast::<String>(LABEL_TOOLTIP).filter(|tip| !tip.is_empty())).cloned();
        let said = [note, help.as_deref()].into_iter().flatten().collect::<Vec<_>>().join("\n\n");
        with_row_label_tooltip(ui, &said, |ui| marked_box(ui, label, value, hint, button))
    })
}

/// The box of a [`marked_row`], with its mark in a place of its own at the right end.
fn marked_box(ui: &mut Ui, label: &str, value: &mut String, hint: &str, mark: Option<RowMark<'_>>) -> (bool, bool) {
    let t = Tokens::get();
    let all = ui.max_rect();
    // In a child of its own with a mark or without, so a mark that arrives while the box is
    // being typed in leaves the cursor in it.
    let Some(mark) = mark else {
        return (ui.scope_builder(egui::UiBuilder::new().max_rect(all), |ui| super::hint_field(ui, value, hint)).inner, false);
    };
    let beside_label = mark_place(ui);
    let side = all.height().min(all.width());
    let end = egui::Rect::from_min_max(egui::pos2(all.right() - side, all.top()), all.max);
    let field = egui::Rect::from_min_max(all.min, egui::pos2((end.left() - t.space_4).max(all.left()), all.bottom()));
    let (end, field) = beside_label.as_ref().map_or((end, field), |place| (place.at, all));
    let accepted = ui.scope_builder(egui::UiBuilder::new().max_rect(field), |ui| super::hint_field(ui, value, hint)).inner;
    let row = handle_tag(ui).unwrap_or(label).to_owned();
    solidcraft_ui_registry::publish_rect(&format!("dialog:mark:{row}"), end);
    if let Some(place) = &beside_label {
        place.taken.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    if mark.button {
        // Drawn over the row's own room and not counted: the form is as wide with it as without.
        let mut over = ui.new_child(egui::UiBuilder::new().id_salt(("row_mark", label)).max_rect(end));
        if let Some(place) = &beside_label {
            over.set_clip_rect(place.clip);
        }
        let pressed = super::icon_button_at(&mut over, end, mark.icon, mark.tip).clicked();
        return (accepted, pressed);
    }
    let response = ui.interact(end, ui.make_persistent_id(("row_mark_note", label)), egui::Sense::hover());
    let mut painter = ui.painter().clone();
    if let Some(place) = &beside_label {
        painter.set_clip_rect(place.clip);
    }
    crate::icons::paint_ink(&painter, end.shrink(t.form_icon_inset), mark.icon, t.form_dim);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), mark.tip));
    response.backing_on_hover_text(mark.tip);
    (accepted, false)
}

/// What a [`listed_signed_row`]'s arrow opens.
pub struct RowList<'a> {
    /// The arrow's name and hover text.
    pub tip: &'a str,
    /// What the box reads while nobody types in it, for a value that comes from the list
    /// ("Stock top", "+0.1", the second empty when it is right there). The value itself comes back as
    /// the box takes the keyboard.
    pub says: Option<(&'a str, &'a str)>,
    /// Draws the list. It stays open for clicks inside, so it may hold a field: an entry that is
    /// picked closes it with `ui.close()`.
    pub add: &'a mut dyn FnMut(&mut Ui),
}

/// [`marked_signed_row`] whose box has an arrow in its right end that opens a list of what the value
/// can come from, all on the one row. In a narrow panel it starts nearer to its label, so a value
/// keeps its unit. Published as `dialog:list:{row}`. Tokens: `marked_expr_row,
/// input_fill, text_dim, form_ink, font_label, form_inset, control_radius; popup tokens`.
pub fn listed_signed_row(ui: &mut Ui, label: &str, value: &mut String, list: RowList<'_>, mark: Option<RowMark<'_>>) -> (bool, bool) {
    let t = Tokens::get();
    let value_wide = {
        let value = "0".repeat(LISTED_CHARACTERS);
        ui.painter().layout_no_wrap(value, egui::FontId::monospace(t.font_label), t.form_ink).size().x.ceil()
    };
    let list_and_mark = t.space_16 + t.space_4 + if mark.is_some() { t.control_height + t.space_4 } else { 0.0 };
    let room = 2.0 * t.form_inset.round() + value_wide + list_and_mark;
    with_control_room(ui, room, |ui| listed_in_row(ui, label, value, list, mark))
}

fn listed_in_row(ui: &mut Ui, label: &str, value: &mut String, list: RowList<'_>, mark: Option<RowMark<'_>>) -> (bool, bool) {
    scrub_row(ui, label, |ui, scrub| {
        if let Some(scrub) = scrub {
            super::fields::scrub(ui, scrub, value, false);
        }
        let t = Tokens::get();
        let all = ui.max_rect();
        let side = all.height().min(all.width());
        let end = egui::Rect::from_min_max(egui::pos2(all.right() - side, all.top()), all.max);
        let right = if mark.is_some() { (end.left() - t.space_4).max(all.left()) } else { all.right() };
        let field = egui::Rect::from_min_max(all.min, egui::pos2(right, all.bottom()));
        let accepted = ui.scope_builder(egui::UiBuilder::new().max_rect(field), |ui| super::fields::listed_field(ui, value, list)).inner;
        let row = handle_tag(ui).unwrap_or(label).to_owned();
        let pressed = mark.is_some_and(|mark| {
            solidcraft_ui_registry::publish_rect(&format!("dialog:mark:{row}"), end);
            ui.push_id(("row_mark", label), |ui| super::icon_button_at(ui, end, mark.icon, mark.tip).clicked()).inner
        });
        (accepted, pressed)
    })
}

/// Expression row with an empty-value hint and step arrows; `next` steps the text as
/// [`super::stepped_field`] describes, and `step` names the amount the arrows add. Its label
/// scrubs a literal value as `expr_row`'s does. Tokens: `row, stepped_field`.
pub fn step_row(ui: &mut Ui, label: &str, value: &mut String, hint: &str, step: &str, next: impl Fn(&str, i64) -> Option<String>) -> bool {
    scrub_row(ui, label, |ui, scrub| {
        if let Some(scrub) = scrub {
            super::fields::scrub(ui, scrub, value, false);
        }
        super::stepped_field(ui, value, hint, step, &next)
    })
}

/// Expression row with an empty-value hint whose value the form checks: with `warning`, the
/// field is outlined in the warning colour and the message sits under it in that colour, so the
/// colour is never the only cue. Returns accepted Enter and the field's response. Tokens: `row,
/// checked_field, warning_caption`.
pub fn checked_row(ui: &mut Ui, label: &str, value: &mut String, hint: &str, warning: Option<&str>) -> (bool, Response) {
    let out = row(ui, label, |ui| super::checked_field(ui, value, hint, warning.is_some()));
    if let Some(message) = warning {
        warning_caption(ui, label, message);
    }
    out
}

/// Plain text row; the caller retains Enter/change ownership. Tokens: `row, text_field`.
pub fn text_row(ui: &mut Ui, label: &str, value: &mut String, hint: &str) -> (bool, bool) {
    row(ui, label, |ui| super::text_field(ui, value, hint))
}

/// Indexed choice row with the caller's unchanged dropdown ID. Tokens: `row, dropdown`.
pub fn choice_row(ui: &mut Ui, label: &str, id: &str, selected: &mut usize, options: &[&str]) -> Response {
    row(ui, label, |ui| super::dropdown(ui, id, selected, options))
}

/// [`choice_row`] with a [`RowMark`] button in a square at the right end of its control column.
/// Returns whether the button was pressed. Published as `dialog:mark:{row}`. Tokens: `row, dropdown,
/// icon button, space_4`.
pub fn marked_choice_row(ui: &mut Ui, label: &str, id: &str, selected: &mut usize, options: &[&str], mark: Option<RowMark<'_>>) -> bool {
    row(ui, label, |ui| {
        let t = Tokens::get();
        let all = ui.max_rect();
        let side = all.height().min(all.width());
        let end = egui::Rect::from_min_max(egui::pos2(all.right() - side, all.top()), all.max);
        let right = if mark.is_some() { (end.left() - t.space_4).max(all.left()) } else { all.right() };
        let list = egui::Rect::from_min_max(all.min, egui::pos2(right, all.bottom()));
        ui.scope_builder(egui::UiBuilder::new().max_rect(list), |ui| super::dropdown(ui, id, selected, options));
        mark.is_some_and(|mark| {
            let row = handle_tag(ui).unwrap_or(label).to_owned();
            solidcraft_ui_registry::publish_rect(&format!("dialog:mark:{row}"), end);
            ui.push_id(("row_mark", label), |ui| super::icon_button_at(ui, end, mark.icon, mark.tip).clicked()).inner
        })
    })
}

/// A card row whose control is one action: the kit's [`super::button_at`] across the control
/// column, under an empty label column so it lines up with the rows' fields, its text the
/// catalog's for `label`. In a narrow panel a longer text takes what it needs of the empty label
/// column. Returns whether it was clicked. Published as `dialog:action:{key}`.
/// Tokens: `row, button, font_label`.
pub fn action_row(ui: &mut Ui, key: &str, label: &str) -> bool {
    let text = solidcraft_ui_text::tr_label(label);
    let t = Tokens::get();
    let words = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(t.font_label), t.text).size().x;
    let picture = if label_icon(ui, text).is_some() { super::actions::button_picture_room() } else { 0.0 };
    let needed = words + picture + 2.0 * (ui.spacing().button_padding.x + t.space_2);
    with_control_room(ui, needed, |ui| {
        row(ui, "", |ui| {
            let rect = ui.max_rect();
            let response = super::button_at(ui, &format!("action_row:{key}"), rect, text, super::Button::Normal);
            solidcraft_ui_registry::publish_target(&format!("dialog:action:{key}"), response.rect);
            response.clicked()
        })
    })
}

/// Internal form geometry for controls which need several lines (e.g. text areas).
pub fn sized_row<R>(ui: &mut Ui, text: &str, height: f32, control: impl FnOnce(&mut Ui) -> R) -> R {
    row_with(ui, text, height, false, |ui, _| control(ui))
}

/// A row whose label also senses a drag; the control gets that drag first (None while a
/// Preferences search hides the row). Tokens: `row`.
fn scrub_row<R>(ui: &mut Ui, text: &str, control: impl FnOnce(&mut Ui, Option<&Response>) -> R) -> R {
    row_with(ui, text, row_height(), true, control)
}

fn row_with<R>(ui: &mut Ui, text: &str, height: f32, scrub: bool, control: impl FnOnce(&mut Ui, Option<&Response>) -> R) -> R {
    let mut passthrough = false;
    if super::settings_search::querying(ui) {
        // A row with no label has no words to match; its controls supply them (#9265).
        let unlabelled = text.is_empty();
        if unlabelled {
            super::settings_search::set_unlabelled_control(ui);
        } else {
            super::settings_search::set_control(ui, text);
        }
        if !super::settings_search::visible(ui, &[text]) {
            if unlabelled {
                super::settings_search::push_unlabelled(ui);
            }
            let result = super::settings_search::run_hidden(ui, text, |ui| control(ui, None));
            if unlabelled {
                super::settings_search::pop_unlabelled(ui);
            }
            super::settings_search::recheck(ui, &[text]);
            return result;
        }
        super::settings_search::push_passthrough(ui);
        passthrough = true;
    }
    let result = sized_row_body(ui, text, height, scrub, control);
    if passthrough {
        super::settings_search::pop_passthrough(ui);
    }
    result
}

fn sized_row_body<R>(ui: &mut Ui, text: &str, height: f32, scrub: bool, control: impl FnOnce(&mut Ui, Option<&Response>) -> R) -> R {
    let t = Tokens::get();
    let width = dimension(ui.available_width());
    let elsewhere = label_elsewhere(ui);
    let above = !elsewhere && !text.trim().is_empty() && label_above(ui);
    let label_height = if above { t.space_16 + t.space_4 } else { height };
    let row_size = vec2(width, if above { label_height + height } else { height });
    let (rect, _) = ui.allocate_exact_size(row_size, egui::Sense::hover());
    super::settings_search::remember(ui, text, rect);
    super::settings_search::follow(ui, text, rect);
    // A nested row (`"  Of"`) lines up under the one above: the lookup uses the text without its
    // indent and the indent stays in front of the translation. The `LABEL` tag keeps the original.
    let shown = indented_label(text);
    // Measuring takes the original text and prepares it the same way, so column and row agree.
    let label_width = match (elsewhere, above) {
        (true, _) => 0.0,
        (_, true) => width,
        _ => label_column(ui, text, width),
    };
    let label_rect = egui::Rect::from_min_size(rect.min, vec2(label_width, label_height));
    let label_font = if above { t.font_small } else { t.font_label };
    let help = ui.stack().iter().find_map(|node| node.tags().get_downcast::<String>(super::preferences_small::ROW_HELP)).cloned();
    let tooltip = ui.stack().iter().find_map(|node| node.tags().get_downcast::<String>(LABEL_TOOLTIP).filter(|tip| !tip.is_empty())).cloned();
    let icon = label_icon(ui, text);
    let add_label = |ui: &mut Ui| {
        if let Some(icon) = icon {
            ui.spacing_mut().item_spacing.x = 0.0;
            let (at, _) = ui.allocate_exact_size(vec2(t.form_icon_size, t.form_icon_size), egui::Sense::hover());
            if !ui.stack().iter().any(|node| node.tags().get_downcast::<String>(PICTURE_LATER).is_some_and(|row| row == text)) {
                crate::icons::paint_icon(ui.painter(), at, icon, 1.0);
            }
            ui.add_space(t.space_4);
        }
        let response = ui.add(
            egui::Label::new(RichText::new(shown.clone()).size(label_font).color(t.dialog_label))
                .truncate()
                .show_tooltip_when_elided(tooltip.is_none()),
        );
        response.backing_on_hover_text(tooltip.as_deref().unwrap_or(&shown))
    };
    if label_width > 0.0 {
        ui.scope_builder(egui::UiBuilder::new().max_rect(label_rect).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
            // Left aligned in the label column, as in the design.
            if let Some(help) = &help {
                ui.spacing_mut().item_spacing.x = t.space_4;
                let width = (label_width - t.space_16 - t.space_4).max(0.0);
                let label = ui
                    .scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(egui::Rect::from_min_size(label_rect.min, vec2(width, label_height)))
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        add_label,
                    )
                    .inner;
                let help = super::help_icon(ui, help);
                solidcraft_ui_registry::publish_rect(&format!("dialog:row_label:{text}"), label.rect);
                solidcraft_ui_registry::publish_rect(&format!("dialog:row_help:{text}"), help.rect);
            } else {
                add_label(ui);
            }
        });
    }
    // Sensed after the label, so a drag on it reaches this rather than the label; a help icon
    // beside the label keeps its own hover and click.
    let scrub_width = if help.is_some() { (label_width - t.space_16 - t.space_4).max(0.0) } else { label_width };
    let scrub_rect = egui::Rect::from_min_size(label_rect.min, vec2(scrub_width, label_height));
    // Pointer-only scrub drag; keep labels out of keyboard Tab order.
    let drag = (scrub && scrub_width > 0.0).then(|| ui.interact(scrub_rect, ui.scope_id().with(("sc_row_scrub", text)), egui::Sense::DRAG));
    let gutter = if label_width > 0.0 { label_gap(ui, width) } else { 0.0 };
    let control_min = if above { label_rect.left_bottom() } else { egui::pos2((label_rect.right() + gutter).min(rect.right()), rect.top()) };
    let control_rect = egui::Rect::from_min_max(control_min, rect.max);
    let known_by = match steady_row_id(ui, text) {
        Some(id) => egui::UiBuilder::new().scope_id(id),
        None => egui::UiBuilder::new().id_salt(text),
    };
    let result = ui
        .scope_builder(
            known_by
                .max_rect(control_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center))
                .ui_stack_info(egui::UiStackInfo::default().with_tag_value(LABEL, text.to_string())),
            |ui| {
                ui.set_clip_rect(ui.clip_rect().intersect(control_rect));
                ui.spacing_mut().text_edit_width = control_rect.width();
                control(ui, drag.as_ref())
            },
        )
        .inner;
    let handle_key = handle_tag(ui).unwrap_or(text);
    solidcraft_ui_registry::publish_rect(&format!("dialog:row:{handle_key}"), rect);
    solidcraft_ui_registry::publish_rect(&format!("dialog:label:{handle_key}"), label_rect);
    solidcraft_ui_registry::publish_rect(&format!("dialog:control:{handle_key}"), control_rect);
    solidcraft_ui_registry::publish_handle(&format!("dialog:row:{handle_key}"), rect.center());
    result
}

/// A dim one-line caption in the control column of the row labelled `aligned_to`, directly under that
/// row's control. It says in words what a colour or an icon shows, so colour is never the only cue.
/// Dim helper beneath a row control. Tokens: `form_icon_size, font_small, text_dim, space_8; label-column tokens`.
pub fn caption(ui: &mut Ui, aligned_to: &str, text: &str) {
    caption_in(ui, aligned_to, text, Tokens::get().form_dim);
}

/// [`caption`] in the warning colour, for what is wrong with the row's value (a value the
/// operation would refuse). Tokens: `caption tokens, warning`.
pub fn warning_caption(ui: &mut Ui, aligned_to: &str, text: &str) {
    caption_in(ui, aligned_to, text, Tokens::get().warning);
}

fn caption_in(ui: &mut Ui, aligned_to: &str, text: &str, color: egui::Color32) {
    if super::settings_search::suppress_chrome(ui) {
        return;
    }
    let t = Tokens::get();
    let width = dimension(ui.available_width());
    let (rect, response) = ui.allocate_exact_size(vec2(width, t.form_icon_size), egui::Sense::hover());
    let left = (rect.left() + label_column(ui, aligned_to, width) + label_gap(ui, width)).min(rect.right());
    let text_rect = egui::Rect::from_min_max(egui::pos2(left, rect.top()), rect.max);
    // A caption cut to the row's width shows all of it on hover (#30209).
    if paint_text_elided(ui, text_rect, text, egui::FontId::proportional(t.font_small), color, false) {
        response.backing_on_hover_text(text);
    }
    solidcraft_ui_registry::publish_rect(&format!("dialog:caption:{aligned_to}"), text_rect);
}

/// Natural-height content aligned beneath an indexed row's control, bounded independently of the form.
pub fn below_row_control<R>(ui: &mut Ui, label: &str, width: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let available = dimension(ui.available_width());
    let inset = (label_column(ui, label, available) + label_gap(ui, available)).min(available);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(inset);
        ui.allocate_ui_with_layout(vec2(width.min((available - inset).max(0.0)), 0.0), egui::Layout::top_down(egui::Align::Min), add).inner
    })
    .inner
}

/// Where a [`figure_rows`] field went (in the order given): the field's rect, and whether it is
/// hovered or has the keyboard (its part of the figure lights up).
pub struct FigureSlot {
    pub rect: egui::Rect,
    pub hot: bool,
}

/// A figure in the label column beside a stack of expression fields, each under its own caption,
/// for a picture whose parts the fields size (the Hole dialog's section): the caller paints the
/// figure where the fields went, with leaders to them. At least four rows tall; the fields keep
/// their labels' handles and accessible names. Returns whether Enter was accepted in a field.
/// Tokens: `control_height, form_label_width, font_small, form_dim, space_2/4, label gap`.
pub fn figure_rows(ui: &mut Ui, id: &str, fields: &mut [(&str, &mut String)], paint: impl FnOnce(&egui::Painter, egui::Rect, &[FigureSlot])) -> bool {
    let t = Tokens::get();
    let width = dimension(ui.available_width());
    let slot = t.font_small + t.space_2 + row_height();
    let stack = fields.len() as f32 * slot + fields.len().saturating_sub(1) as f32 * t.space_4;
    let height = stack.max(row_height() * 4.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    let figure = egui::Rect::from_min_size(rect.min, vec2((t.form_label_width * 1.4).min(width * 0.45), height));
    let left = (figure.right() + label_gap(ui, width)).min(rect.right());
    let focused = ui.ctx().memory(|m| m.focused()).and_then(|f| ui.ctx().read_response(f)).map(|r| r.rect);
    let mut enter = false;
    let mut top = rect.top() + (height - stack) / 2.0;
    let mut slots = Vec::with_capacity(fields.len());
    for (label, value) in fields.iter_mut() {
        let caption = egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(rect.right(), top + t.font_small));
        paint_text(ui, caption, solidcraft_ui_text::tr_label(label), egui::FontId::proportional(t.font_small), t.form_dim, false);
        let field = egui::Rect::from_min_max(egui::pos2(left, caption.bottom() + t.space_2), egui::pos2(rect.right(), top + slot));
        enter |= ui
            .scope_builder(
                egui::UiBuilder::new()
                    .id_salt((id, *label))
                    .max_rect(field)
                    .layout(egui::Layout::left_to_right(egui::Align::Center))
                    .ui_stack_info(egui::UiStackInfo::default().with_tag_value(LABEL, label.to_string())),
                |ui| {
                    ui.spacing_mut().text_edit_width = field.width();
                    super::field(ui, value)
                },
            )
            .inner;
        let hot = ui.rect_contains_pointer(field) || focused.is_some_and(|f| field.contains_rect(f));
        slots.push(FigureSlot { rect: field, hot });
        top += slot + t.space_4;
    }
    paint(ui.painter(), figure, &slots);
    solidcraft_ui_registry::publish_rect(&format!("dialog:figure:{id}"), rect);
    solidcraft_ui_registry::publish_rect(&format!("dialog:figure_picture:{id}"), figure);
    enter
}

#[allow(dead_code, reason = "composed by the independent Preferences panels of #9863")]
/// Memory belongs to the enclosing dialog ID; animation is avoided so each row keeps its fixed height.
/// Persisted disclosure with a rule and uppercase title. Tokens: `control_height, space_2, radius_sm, hover, dialog_rule, form_section_icon_size, form_gap_y, font_caption, font_section_tracking, text_dim`.
/// Static section caption for a group that stays expanded.
pub fn section_heading(ui: &mut Ui, title: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(dimension(ui.available_width()), Tokens::get().space_16), egui::Sense::hover());
    paint_section_heading(ui, title, rect);
}

/// A static section caption with a trailing delete action on the same line.
pub fn removable_heading(ui: &mut Ui, title: &str, action_name: &str, tooltip: &str) -> Response {
    let t = Tokens::get();
    let size = t.control_height.min(dimension(ui.available_width()));
    let (rect, _) = ui.allocate_exact_size(vec2(dimension(ui.available_width()), t.control_height), egui::Sense::hover());
    let rtl = solidcraft_ui_text::bidi::has_rtl(solidcraft_ui_text::tr_label(title));
    let mut caption = rect;
    let mut action = rect;
    if rtl {
        action.max.x = action.left() + size;
        caption.min.x = (action.right() + t.space_4).min(rect.right());
    } else {
        action.min.x = action.right() - size;
        caption.max.x = (action.left() - t.space_4).max(rect.left());
    }
    paint_section_heading(ui, title, caption);
    ui.scope_builder(egui::UiBuilder::new().max_rect(action).layout(egui::Layout::left_to_right(egui::Align::Center)), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(action));
        named_control(ui, action_name, |ui| super::bin_button(ui, tooltip))
    })
    .inner
}

fn paint_section_heading(ui: &Ui, title: &str, rect: egui::Rect) {
    let t = Tokens::get();
    let rtl = solidcraft_ui_text::bidi::has_rtl(solidcraft_ui_text::tr_label(title));
    let rect = match label_icon(ui, title) {
        Some(icon) => paint_label_icon(ui, rect, icon, rtl),
        None => rect,
    };
    paint_text(ui, rect, &solidcraft_ui_text::tr_label(title).to_uppercase(), crate::type_face::semibold(t.font_caption), t.form_dim, true);
    solidcraft_ui_registry::publish_rect(&format!("dialog:heading:{title}"), rect);
}

pub fn section<R>(ui: &mut Ui, id: impl egui::AsIdSalt, title: &str, default_open: bool, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    section_count(ui, id, title, default_open, None::<usize>, add)
}

/// Bordered disclosure with a palette-colored summary icon when collapsed.
pub fn card_section<R>(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    title: &str,
    default_open: bool,
    summary_icon: Option<&str>,
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    card_section_with_hover(ui, id, title, default_open, summary_icon, |_| {}, add)
}

/// A card disclosure whose header hover can drive a preview outside the card.
pub fn card_section_with_hover<R>(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    title: &str,
    default_open: bool,
    summary_icon: Option<&str>,
    hover: impl FnOnce(bool),
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    card_section_with_trailing(ui, id, title, default_open, (summary_icon, None), hover, add)
}

/// An independent delete target in a disclosure header.
pub struct CardDelete<'a> {
    pub tooltip: &'a str,
    pub target: &'a str,
    pub clicked: &'a mut bool,
}

/// A card disclosure with an optional trailing delete action.
pub fn card_section_with_trailing<R>(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    title: &str,
    default_open: bool,
    (summary_icon, delete): (Option<&str>, Option<CardDelete<'_>>),
    hover: impl FnOnce(bool),
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let tokens = Tokens::get();
    let id = ui.make_persistent_id(id);
    let mut open = ui.ctx().data_mut(|data| data.get_persisted::<bool>(id)).unwrap_or(default_open);
    let card = egui::Frame::new()
        .inner_margin(egui::Margin::same(tokens.space_8 as i8))
        .corner_radius(tokens.control_radius)
        .stroke(tokens.control_border_stroke(tokens.dialog_rule))
        .show(ui, |ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(dimension(ui.available_width()), tokens.control_height), egui::Sense::hover());
            let rtl = solidcraft_ui_text::bidi::has_rtl(title) || ui.layout().main_dir() == egui::Direction::RightToLeft;
            let leading = tokens.form_section_icon_size.min(rect.width());
            let action_width = tokens.control_height.min((rect.width() - leading).max(0.0));
            let (mut heading_rect, mut action_rect) = (rect, rect);
            if delete.is_some() {
                if rtl {
                    action_rect.max.x = rect.left() + action_width;
                    heading_rect.min.x = action_rect.right();
                } else {
                    action_rect.min.x = rect.right() - action_width;
                    heading_rect.max.x = action_rect.left();
                }
            }
            let header = ui.interact(heading_rect, id.with("header"), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if header.clicked() {
                open = !open;
                header.request_focus();
                ui.ctx().data_mut(|data| data.insert_persisted(id, open));
            }
            let icon = summary_icon.filter(|_| !open && delete.is_none());
            let trailing = if icon.is_some() || delete.is_some() { action_width } else { 0.0 };
            let center = rect.center().y;
            let leading_x = if rtl { rect.right() - leading / 2.0 } else { rect.left() + leading / 2.0 };
            let chevron_rect = egui::Rect::from_center_size(egui::pos2(leading_x, center), vec2(leading, leading));
            let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
            if rtl && !open {
                crate::icons::paint_ink_mirrored(&painter, chevron_rect, "chevron_right", tokens.form_dim);
            } else {
                super::disclosure(&painter, chevron_rect.center(), open, tokens.form_dim);
            }
            let (text_left, text_right) = if rtl {
                let left = rect.left() + trailing;
                (left, (chevron_rect.left() - tokens.space_6).max(left))
            } else {
                let right = rect.right() - trailing;
                ((chevron_rect.right() + tokens.space_6).min(right), right)
            };
            let text = egui::Rect::from_min_max(egui::pos2(text_left, rect.top()), egui::pos2(text_right, rect.bottom()));
            paint_text(ui, text, title, crate::type_face::semibold(tokens.font_label), tokens.form_ink, false);
            if let Some(icon) = icon.filter(|_| trailing > 0.0) {
                let icon_x = if rtl { rect.left() + trailing / 2.0 } else { rect.right() - trailing / 2.0 };
                let area = egui::Rect::from_center_size(egui::pos2(icon_x, center), vec2(trailing, trailing));
                crate::icons::paint_icon(ui.painter(), area, icon, f32::from(tokens.icon.a()) / 255.0);
            }
            if let Some(action) = delete {
                let button = super::icon_button_colored(ui, action_rect, "delete", action.tooltip, Some(tokens.form_error));
                *action.clicked = button.clicked();
                let visible = button.rect.intersect(ui.clip_rect());
                solidcraft_ui_registry::publish_rect(action.target, button.rect);
                if visible.is_positive() {
                    solidcraft_ui_registry::publish_handle(action.target, visible.center());
                }
            }
            header.widget_info(|| egui::WidgetInfo::selected(egui::Role::DisclosureTriangle, ui.is_enabled(), open, title));
            ui.ctx().accesskit_node_builder(header.id, |node| node.set_expanded(open));
            solidcraft_ui_registry::publish_target(&format!("dialog:card_header:{title}"), heading_rect);
            hover(ui.rect_contains_pointer(rect));
            open.then(|| add(ui))
        });
    solidcraft_ui_registry::publish_rect(&format!("dialog:card:{title}"), card.response.rect);
    card.inner
}

/// Section with a renderer/method tag. Shares disclosure, typography and badge tokens with section_count.
pub fn section_method<R>(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    title: &str,
    default_open: bool,
    method: &str,
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    section_count(ui, id, title, default_open, Some(method), add)
}

/// Section heading with an optional count badge; disclosure state uses the same identity.
pub fn section_count<R>(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    title: &str,
    default_open: bool,
    count: Option<impl std::fmt::Display>,
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    section_with_badge(ui, id, title, default_open, (count.map(|count| count.to_string()), false, false), add)
}

/// Dense editor disclosure: 24 pt heading and 6 pt field gaps, with the same saved state and commands.
pub fn editor_section<R>(ui: &mut Ui, id: impl egui::AsIdSalt, title: &str, default_open: bool, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    section_with_badge(ui, id, title, default_open, (None, false, true), add)
}

/// Compact editor disclosure with a method badge. Unsupported content stays
/// inspectable and disabled; its translated reason remains visible when folded.
/// Uses the editor section's spacing, typography and semantic theme tokens.
pub fn method_section<R>(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    title: &str,
    method: &str,
    reason: Option<&str>,
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let result =
        section_with_badge(ui, id, title, false, (Some(method.to_owned()), false, true), |ui| ui.add_enabled_ui(reason.is_none(), add).inner);
    if let Some(reason) = reason {
        super::text(ui, reason, super::Text::Note("method_section_reason"));
    }
    result
}

/// A collapsed upcoming group with an inert disclosure and a trailing status chip.
#[cfg(any(test, feature = "test-support"))]
pub fn pending_section(ui: &mut Ui, id: impl egui::AsIdSalt, title: &str, badge: &str) {
    section_with_badge(ui, id, title, false, (Some(badge.to_owned()), true, true), |_| {});
}

fn section_with_badge<R>(
    ui: &mut Ui,
    id: impl egui::AsIdSalt,
    title: &str,
    default_open: bool,
    badge: (Option<String>, bool, bool),
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let key = ui.make_persistent_id(id);
    section_with_key_and_badge(ui, key, title, default_open, badge, add)
}

/// Present a section inside a nested field scope using the disclosure identity of its host.
pub fn section_with_key<R>(ui: &mut Ui, id: egui::Id, title: &str, default_open: bool, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    section_with_key_and_badge(ui, id, title, default_open, (None, false, false), add)
}

fn section_with_key_and_badge<R>(
    ui: &mut Ui,
    id: egui::Id,
    title: &str,
    default_open: bool,
    badge: (Option<String>, bool, bool),
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let (count, pending, compact) = badge;
    // A search still walks the body, so a setting inside a folded section can match, without
    // leaving the folded heading on screen for every query.
    if super::settings_search::querying(ui) && super::settings_search::suppress_chrome(ui) && !super::settings_search::texts_hit(ui, &[title]) {
        return Some(add(ui));
    }
    let searching = super::settings_search::querying(ui);
    let t = Tokens::get();
    ui.add_space(t.space_2);

    let mut open = !pending && (searching || ui.ctx().data_mut(|data| data.get_persisted::<bool>(id)).unwrap_or(default_open));
    let (rect, response) = ui.allocate_exact_size(
        vec2(
            dimension(ui.available_width()),
            if compact {
                t.control_height - t.space_4
            } else if super::settings_page_active(ui) {
                t.control_height + t.space_2
            } else {
                row_height()
            },
        ),
        egui::Sense::click(),
    );
    super::settings_search::follow(ui, title, rect);
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect.shrink2(vec2(0.0, 1.0)), t.radius_sm, t.hover);
    }
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + t.form_section_icon_size / 2.0, rect.center().y),
        vec2(t.form_section_icon_size, t.form_section_icon_size),
    );
    super::disclosure(ui.painter(), icon_rect.center(), open, t.form_dim);
    let text_rect = egui::Rect::from_min_max(egui::pos2((icon_rect.right() + t.form_gap_y).min(rect.right()), rect.top()), rect.max);
    // A heading [`with_label_icons`] knows shows its picture between the arrow and the words.
    let text_rect = match label_icon(ui, title) {
        Some(picture) => paint_label_icon(ui, text_rect, picture, false),
        None => text_rect,
    };
    let caption = solidcraft_ui_text::tr_label(title).to_uppercase();
    let badge_value = count;
    let badge_width = badge_value.as_ref().map_or(0.0, |value| label_width(ui, value) + t.space_12);
    let reserved = if badge_value.is_some() { badge_width + t.space_12 } else { 0.0 };
    let mut format = egui::TextFormat::simple(crate::type_face::semibold(t.font_caption), t.form_dim);
    format.extra_letter_spacing = t.font_caption * t.font_section_tracking;
    let title_width = ui
        .fonts_mut(|fonts| fonts.layout_job(egui::text::LayoutJob::single_section(caption.clone(), format)))
        .size()
        .x
        .ceil()
        .min((text_rect.width() - reserved).max(0.0));
    let title_rect = egui::Rect::from_min_max(text_rect.min, egui::pos2(text_rect.left() + title_width, text_rect.bottom()));
    paint_text(ui, title_rect, &caption, crate::type_face::semibold(t.font_caption), t.form_dim, true);
    let mut rule_left = title_rect.right() + t.space_12;
    let mut rule_right = rect.right();
    if let Some(value) = badge_value {
        let width = badge_width.min((rect.right() - rule_left).max(0.0));
        let left = if pending { rect.right() - width } else { rule_left.min(rect.right()) };
        let badge = egui::Rect::from_min_size(egui::pos2(left, rect.center().y - t.space_10), vec2(width, t.space_10 * 2.0));
        ui.painter().rect_filled(badge, t.radius_xl, t.dialog_footer);
        ui.painter().with_clip_rect(ui.clip_rect().intersect(badge)).text(
            badge.center(),
            egui::Align2::CENTER_CENTER,
            value,
            egui::FontId::proportional(t.font_small),
            t.form_dim,
        );
        solidcraft_ui_registry::publish_rect(&format!("dialog:section:{title}:count"), badge);
        if pending {
            rule_right = badge.left() - t.space_12;
        } else {
            rule_left = badge.right() + t.space_12;
        }
    }
    if rule_left < rule_right {
        t.secondary_hline(ui.painter(), rule_left..=rule_right, rect.center().y, t.dialog_rule);
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::DisclosureTriangle, ui.is_enabled(), open, solidcraft_ui_text::tr_label(title)));
    // A disclosure says whether it is open as expanded, as egui's own collapsing header does.
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_expanded(open));
    solidcraft_ui_registry::publish_handle(&format!("dialog:section:{title}"), response.rect.center());
    solidcraft_ui_registry::publish_rect(&format!("dialog:section:{title}"), rect);
    if response.clicked() && !pending && !searching {
        open = !open;
    }
    if !searching {
        ui.ctx().data_mut(|data| data.insert_persisted(id, open));
    }
    open.then(|| {
        ui.push_id(id, |ui| {
            if compact {
                ui.spacing_mut().item_spacing.y = t.space_6;
            }
            add(ui)
        })
        .inner
    })
}

/// Shortcut matches during Preferences search. Closed until opened, and closed again when the
/// query changes, so a short word does not lay out every command.
pub fn search_fold<R>(ui: &mut Ui, title: &str, count: usize, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let t = Tokens::get();
    let id = egui::Id::unique(("prefs_search_fold", title));
    let query = super::settings_search::query(ui);
    let mut open = ui.data(|data| data.get_temp::<bool>(id)).unwrap_or(false);
    let previous = ui.data(|data| data.get_temp::<String>(id.with("query"))).unwrap_or_default();
    if previous != query {
        open = false;
    }
    super::settings_search::reveal(ui);
    ui.add_space(t.space_2);
    let (rect, response) = ui.allocate_exact_size(vec2(dimension(ui.available_width()), row_height()), egui::Sense::click());
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect.shrink2(vec2(0.0, 1.0)), t.radius_sm, t.hover);
    }
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + t.form_section_icon_size / 2.0, rect.center().y),
        vec2(t.form_section_icon_size, t.form_section_icon_size),
    );
    super::disclosure(ui.painter(), icon_rect.center(), open, t.form_dim);
    let text_rect = egui::Rect::from_min_max(egui::pos2((icon_rect.right() + t.form_gap_y).min(rect.right()), rect.top()), rect.max);
    let caption = title.to_uppercase();
    let badge_value = count.to_string();
    let badge_width = label_width(ui, &badge_value) + t.space_12;
    let reserved = badge_width + t.space_12;
    let mut format = egui::TextFormat::simple(crate::type_face::semibold(t.font_caption), t.form_dim);
    format.extra_letter_spacing = t.font_caption * t.font_section_tracking;
    let title_width = ui
        .fonts_mut(|fonts| fonts.layout_job(egui::text::LayoutJob::single_section(caption.clone(), format)))
        .size()
        .x
        .ceil()
        .min((text_rect.width() - reserved).max(0.0));
    let title_rect = egui::Rect::from_min_max(text_rect.min, egui::pos2(text_rect.left() + title_width, text_rect.bottom()));
    paint_text(ui, title_rect, &caption, crate::type_face::semibold(t.font_caption), t.form_dim, true);
    let mut rule_left = title_rect.right() + t.space_12;
    let width = badge_width.min((rect.right() - rule_left).max(0.0));
    let badge = egui::Rect::from_min_size(egui::pos2(rule_left.min(rect.right()), rect.center().y - t.space_10), vec2(width, t.space_10 * 2.0));
    ui.painter().rect_filled(badge, t.radius_xl, t.dialog_footer);
    ui.painter().with_clip_rect(ui.clip_rect().intersect(badge)).text(
        badge.center(),
        egui::Align2::CENTER_CENTER,
        &badge_value,
        egui::FontId::proportional(t.font_small),
        t.form_dim,
    );
    rule_left = badge.right() + t.space_12;
    if rule_left < rect.right() {
        t.secondary_hline(ui.painter(), rule_left..=rect.right(), rect.center().y, t.dialog_rule);
    }
    let accessible = format!("{title} ({count})");
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::DisclosureTriangle, ui.is_enabled(), open, &accessible));
    // A disclosure says whether it is open as expanded, as egui's own collapsing header does.
    ui.ctx().accesskit_node_builder(response.id, |node| node.set_expanded(open));
    solidcraft_ui_registry::publish_rect("prefs:search:shortcuts", rect);
    solidcraft_ui_registry::publish_handle("prefs:search:shortcuts", response.rect.center());
    if response.clicked() {
        open = !open;
    }
    ui.data_mut(|data| {
        data.insert_temp(id.with("query"), query);
        data.insert_temp(id, open);
    });
    open.then(|| {
        super::settings_search::push_force(ui);
        let result = add(ui);
        super::settings_search::pop_force(ui);
        result
    })
}

/// Picked-item list entry with a remove action. Returns that action's Response, hovered while
/// the pointer is anywhere on the row (its item lights up in the view, #3683).
/// Tokens: control_height, space_8, font_label, text and icon-button tokens.
/// Picked-item row with a remove action. Tokens: `control_height, space_8, font_label, text; icon-button tokens`.
pub fn list_row(ui: &mut Ui, key: &str, text: &str) -> Response {
    list_row_inked(ui, key, text, Tokens::get().form_ink)
}

/// [`list_row`] with its text in `ink`: `form_error` for a saved pick that no longer finds its
/// geometry (#26245). Tokens: `control_height, space_8, font_label; icon-button tokens`.
pub fn list_row_inked(ui: &mut Ui, key: &str, text: &str, ink: egui::Color32) -> Response {
    let t = Tokens::get();
    let (rect, row) = ui.allocate_exact_size(vec2(dimension(ui.available_width()), row_height()), egui::Sense::hover());
    let remove = egui::Rect::from_min_max(egui::pos2((rect.right() - row_height()).max(rect.left()), rect.top()), rect.max);
    let label = egui::Rect::from_min_max(rect.min, egui::pos2((remove.left() - t.space_8).max(rect.left()), rect.bottom()));
    let elided = crate::text::paint_text_elided(ui, label, text, egui::FontId::proportional(t.font_label), ink, false);
    let row = if elided { row.backing_on_hover_text(text) } else { row };
    let response = ui.push_id(key, |ui| super::icon_button_at(ui, remove, "close", "Remove")).inner;
    solidcraft_ui_registry::publish_rect(&format!("dialog:list:{key}"), rect);
    solidcraft_ui_registry::publish_handle(&format!("dialog:list:{key}:remove"), remove.center());
    response.union(row)
}

/// [`list_row_inked`] for an item that carries structured secondary detail (such as a picked
/// feature's body count or a missing-body status). Shows `text · detail` on one line when it fits,
/// and breaks `detail` onto an indented continuation line linked with a subtle branch connector
/// when narrow, with the full combined text on hover.
/// Tokens: `control_height, space_8, space_12, font_label, form_ink, text_dim; icon-button tokens`.
pub fn list_row_with_detail(ui: &mut Ui, key: &str, text: &str, detail: &str, ink: egui::Color32) -> Response {
    let t = Tokens::get();
    let font = egui::FontId::proportional(t.font_label);
    let width = dimension(ui.available_width());
    let text_width = (width - row_height() - t.space_8).max(1.0);
    let combined = format!("{text} · {detail}");
    if ui.painter().layout_no_wrap(combined.clone(), font.clone(), ink).rect.width() <= text_width {
        return list_row_inked(ui, key, &combined, ink);
    }
    let indent = t.space_12 + 2.0;
    let sub_width = (text_width - indent).max(1.0);
    let head_galley = ui.painter().layout(text.to_owned(), font.clone(), ink, text_width);
    let tail_galley = ui.painter().layout(detail.to_owned(), font, ink, sub_width);
    let head_h = head_galley.rect.height();
    let tail_h = tail_galley.rect.height();
    let gap = 2.0_f32;
    let content_h = head_h + gap + tail_h;
    let height = row_height().max(content_h + t.space_8);
    let (rect, row) = ui.allocate_exact_size(vec2(width, height), egui::Sense::hover());
    let remove = egui::Rect::from_min_max(
        egui::pos2((rect.right() - row_height()).max(rect.left()), rect.top()),
        egui::pos2(rect.right(), rect.top() + row_height()),
    );
    let y0 = rect.top() + ((height - content_h) * 0.5).max(t.space_8 * 0.5);
    ui.painter().galley(egui::pos2(rect.left(), y0), head_galley, ink);
    let sub_y = y0 + head_h + gap;
    let first_line_h = tail_galley.rows.first().map_or(tail_h, |r| r.height());
    ui.painter().galley(egui::pos2(rect.left() + indent, sub_y), tail_galley, ink);
    let branch_color = if ink == t.form_ink { t.text_dim } else { ink.gamma_multiply(0.75) };
    let stroke = egui::Stroke::new(1.0, branch_color);
    let x_stem = rect.left() + 4.0;
    let y_top = y0 + head_h - 1.0;
    let y_mid = sub_y + first_line_h * 0.5;
    ui.painter().vline(x_stem, y_top..=y_mid, stroke);
    ui.painter().hline(x_stem..=(rect.left() + indent - 3.0), y_mid, stroke);
    let row = row.backing_on_hover_text(combined);
    let response = ui.push_id(key, |ui| super::icon_button_at(ui, remove, "close", "Remove")).inner;
    solidcraft_ui_registry::publish_rect(&format!("dialog:list:{key}"), rect);
    solidcraft_ui_registry::publish_handle(&format!("dialog:list:{key}:remove"), remove.center());
    response.union(row)
}

/// [`list_row_inked`] for an item with its own turn about itself, `turn` degrees: before the remove action, an
/// angle box (in `accent` when the turn is not 0) and a button that turns it another 90°. Returns the remove action's
/// Response and the turn when the box or the button changed it. Every row's box is named Turn, so its angle target is
/// shared; scripts reach a row's box by `dialog:list:{key}:turn_box` and its button by `dialog:list:{key}:turn`.
/// Tokens: `control_height, space_4, space_8, font_label, accent; icon-button tokens`.
pub fn list_row_turned(ui: &mut Ui, key: &str, text: &str, ink: egui::Color32, turn: f64) -> (Response, Option<f64>) {
    let t = Tokens::get();
    let h = row_height();
    let (rect, row) = ui.allocate_exact_size(vec2(dimension(ui.available_width()), h), egui::Sense::hover());
    let remove = egui::Rect::from_min_max(egui::pos2((rect.right() - h).max(rect.left()), rect.top()), rect.max);
    let spin = egui::Rect::from_min_max(egui::pos2((remove.left() - h).max(rect.left()), rect.top()), egui::pos2(remove.left(), rect.bottom()));
    let box_left = (spin.left() - t.space_4 - t.control_height * 2.5).max(rect.left());
    let field = egui::Rect::from_min_max(egui::pos2(box_left, rect.top()), egui::pos2((spin.left() - t.space_4).max(box_left), rect.bottom()));
    let label = egui::Rect::from_min_max(rect.min, egui::pos2((field.left() - t.space_8).max(rect.left()), rect.bottom()));
    let elided = crate::text::paint_text_elided(ui, label, text, egui::FontId::proportional(t.font_label), ink, false);
    let row = if elided { row.backing_on_hover_text(text) } else { row };
    let mut value = turn;
    let typed = ui
        .push_id((key, "turn"), |ui| {
            let mut boxed = ui.new_child(egui::UiBuilder::new().max_rect(field).layout(egui::Layout::left_to_right(egui::Align::Center)));
            if turn != 0.0 {
                boxed.visuals_mut().override_text_color = Some(t.accent);
            }
            named_control(&mut boxed, "Turn", |ui| super::angle_field(ui, &mut value)).changed()
        })
        .inner;
    let more = ui.push_id((key, "turn_more"), |ui| quarter_turn_button_at(ui, spin, "Turn another 90°")).inner;
    let response = ui.push_id(key, |ui| super::icon_button_at(ui, remove, "close", "Remove")).inner;
    solidcraft_ui_registry::publish_rect(&format!("dialog:list:{key}"), rect);
    solidcraft_ui_registry::publish_handle(&format!("dialog:list:{key}:remove"), remove.center());
    solidcraft_ui_registry::publish_handle(&format!("dialog:list:{key}:turn"), spin.center());
    solidcraft_ui_registry::publish_handle(&format!("dialog:list:{key}:turn_box"), field.center());
    let turned = if more.clicked() { Some((value + 90.0).rem_euclid(360.0)) } else { (typed && value.is_finite()).then_some(value) };
    (response.union(row), turned)
}

/// A button showing a clockwise quarter-turn arrow (↻), painted: no icon master stands for turning an item a quarter
/// turn (the `spin` master is View's Continuous Orbit). Tokens: `hover, control_radius, form_icon_inset, space_2,
/// form_ink, form_dim`.
fn quarter_turn_button_at(ui: &mut Ui, rect: egui::Rect, label: &str) -> Response {
    let t = Tokens::get();
    let response = ui.interact(rect, ui.scope_id().with("quarter_turn"), egui::Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, t.control_radius, t.hover);
    }
    let ink = if response.hovered() || response.has_focus() { t.form_ink } else { t.form_dim };
    let glyph = rect.shrink(t.form_icon_inset);
    let (c, r) = (glyph.center(), glyph.width().min(glyph.height()) * 0.36);
    // Clockwise on screen (y down) from upper right round to upper left, the arrow's head at its end.
    let (from, to) = (-50f32.to_radians(), 245f32.to_radians());
    let at = |a: f32| c + egui::vec2(a.cos(), a.sin()) * r;
    let points: Vec<egui::Pos2> = (0..=24).map(|k| at(from + (to - from) * k as f32 / 24.0)).collect();
    ui.painter().add(egui::Shape::line(points, egui::Stroke::new(t.space_2, ink)));
    let (end, along, out) = (at(to), egui::vec2(-to.sin(), to.cos()), egui::vec2(to.cos(), to.sin()));
    let head = r * 0.45;
    ui.painter().add(egui::Shape::convex_polygon(vec![end + along * head, end + out * head * 0.6, end - out * head * 0.6], ink, egui::Stroke::NONE));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), solidcraft_ui_text::tr_label(label)));
    response.on_hover_cursor(egui::CursorIcon::PointingHand).backing_on_hover_text(solidcraft_ui_text::tr_label(label))
}

/// Full-width rule; Tokens: dialog_rule. Use between groups without extra padding.
/// Full-width rule without extra padding. Tokens: `dialog_rule`.
pub fn divider(ui: &mut Ui, key: &str) {
    if super::settings_search::suppress_chrome(ui) {
        return;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(dimension(ui.available_width()), 1.0), egui::Sense::hover());
    Tokens::get().secondary_hline(ui.painter(), rect.x_range(), rect.top(), Tokens::get().dialog_rule);
    solidcraft_ui_registry::publish_rect(&format!("dialog:divider:{key}"), rect);
}

/// Give a compound row's subfield its accessible name without allocating layout space.
/// Name a subfield without allocating another row. Tokens: `none`.
pub fn named_control<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    // As a row's control: a line that comes and goes above it leaves the cursor in it.
    let known_by = match steady_row_id(ui, label) {
        Some(id) => egui::UiBuilder::new().scope_id(id),
        None => egui::UiBuilder::new().id_salt(label),
    };
    ui.scope_builder(known_by.ui_stack_info(egui::UiStackInfo::default().with_tag_value(LABEL, label.to_owned())), add).inner
}

/// Publish geometry without replacing native accessibility. Tokens: `none`.
pub(super) fn publish_geometry(ui: &Ui, response: &Response) {
    let handle = handle_tag(ui).unwrap_or_else(|| label(ui));
    solidcraft_ui_registry::publish_rect(&format!("dialog:widget:{handle}"), response.rect);
    // A click lands where the field shows: a field scrolled out of a dialog's field area, under
    // its footer, has no handle (a click at its centre would press the button over it).
    let shown = response.rect.intersect(ui.clip_rect());
    if shown.is_positive() {
        solidcraft_ui_registry::publish_handle(&format!("dialog:{handle}"), shown.center());
    }
}

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;

/// Large read-only licence/report with equal-height virtualized lines. Long lines elide;
/// hovering exposes the full line without introducing a horizontal scrollbar.
/// Tokens: font_small, text, control_height. Only visible lines are laid out.
pub fn text_lines(ui: &mut Ui, id: &str, text: &str) {
    let t = Tokens::get();
    let lines: Vec<_> = text.lines().collect();
    let font = egui::FontId::monospace(t.font_small);
    let height = ui.fonts_mut(|f| f.row_height(&font));
    let response = egui::ScrollArea::vertical().id_salt(id).max_height(t.control_height * 15.0).show_rows(ui, height, lines.len(), |ui, rows| {
        for line in lines.get(rows).unwrap_or_default() {
            ui.add(egui::Label::new(RichText::new(*line).font(font.clone()).color(t.form_ink)).truncate()).backing_on_hover_text(*line);
        }
    });
    solidcraft_ui_registry::publish_rect(&format!("dialog:lines:{id}"), response.inner_rect);
}

/// Read-only text variants retain their original wrapping, allocation and scenario identities.
pub enum Text<'a> {
    Hint(&'a str),
    Note(&'a str),
    MonoNote(&'a str),
    Report(&'a str, bool),
    SuccessReport(&'a str),
    Error(&'a str),
    Heading(&'a str),
    Inline,
    MonoInline,
    Cell,
    NameCell(bool),
    SelectedNameCell,
    MonoCell,
    Value(&'a str, bool),
}

fn note_galley(ui: &Ui, text: &str) -> std::sync::Arc<egui::Galley> {
    let t = Tokens::get();
    ui.painter().layout(text.to_owned(), egui::FontId::proportional(t.font_small), t.form_dim, dimension(ui.available_width()))
}

/// Reserve the actual wrapped note height when budgeting a bounded card's scroll area.
#[cfg(any(test, feature = "test-support"))]
pub fn note_height(ui: &Ui, text: &str) -> f32 {
    note_galley(ui, text).size().y + Tokens::get().space_4 * 2.0
}

/// Take the room [`text`] would take in the `Text::Hint` style at the current width: the same
/// allocation [`text`] would make, so the rows under a hint whose words are only shown some of the
/// time stay where they are while the words are hidden. Nothing is painted, and no handle or
/// widget info is published: the row is not there to be found.
pub fn hint_space(ui: &mut Ui, text: &str) {
    let t = Tokens::get();
    let width = dimension(ui.available_width());
    let galley = ui.painter().layout(text.to_owned(), egui::FontId::proportional(t.font_body), t.form_dim, width);
    ui.allocate_exact_size(vec2(width, galley.size().y), egui::Sense::hover());
}

enum CellTooltip<'a> {
    Own,
    Hint(&'a str),
    Exact(&'a str),
}

pub fn text(ui: &mut Ui, text: &str, style: Text<'_>) -> Response {
    // A heading [`with_label_icons`] knows carries its picture, as section headings do.
    let icon = if matches!(style, Text::Heading(_)) { label_icon(ui, text) } else { None };
    if let Some(icon) = icon {
        let t = Tokens::get();
        return ui
            .horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = t.space_4;
                let (at, _) = ui.allocate_exact_size(vec2(t.form_icon_size, t.form_icon_size), egui::Sense::hover());
                crate::icons::paint_icon(ui.painter(), at, icon, 1.0);
                text_impl(ui, text, style, CellTooltip::Own)
            })
            .inner;
    }
    text_impl(ui, text, style, CellTooltip::Own)
}

/// One name-cell tooltip: the action hint, with the full name only if the cell clips it.
pub fn name_cell_with_hint(ui: &mut Ui, name: &str, strong: bool, hint: &str) -> Response {
    text_impl(ui, name, Text::NameCell(strong), CellTooltip::Hint(hint))
}

/// One value-cell tooltip: shows `tooltip` (such as a value with its unit) without stacking a
/// second hover box over the cell's own text (#25751).
pub fn value_cell_with_tooltip(ui: &mut Ui, text: &str, key: &str, error: bool, tooltip: &str) -> Response {
    text_impl(ui, text, Text::Value(key, error), CellTooltip::Exact(tooltip))
}

/// A value cell that puts its text on the clipboard when clicked (the Properties card's values,
/// #12218), in the monospaced cell font when `mono`. Its tooltip is `hint`, with the whole value
/// only if the cell clips it; `name` is what it reads as, the value with what it is ("Mass:
/// 12.500 g"). True on the click that copied.
pub fn copy_cell(ui: &mut Ui, value: &str, name: &str, mono: bool, hint: &str) -> bool {
    let response = text_impl(ui, value, if mono { Text::MonoCell } else { Text::Cell }, CellTooltip::Hint(hint));
    let response = if ui.stack().iter().any(|node| node.tags().contains(super::table::CELL_SELECTION)) {
        response.interact(egui::Sense::click())
    } else {
        response
    };
    // A copy control rather than a label: it reads as a button, and keyboard focus shows a ring
    // (Enter or Space copies, as a click does).
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), name));
    if response.has_focus() {
        let t = Tokens::get();
        ui.painter().rect_stroke(response.rect, t.radius_sm, egui::Stroke::new(1.0, t.form_primary), egui::StrokeKind::Inside);
    }
    let copied = response.clicked();
    if copied {
        ui.ctx().copy_text(value.to_owned());
    }
    copied
}

fn text_impl(ui: &mut Ui, text: &str, style: Text<'_>, hover_tooltip: CellTooltip<'_>) -> Response {
    if super::settings_search::querying(ui) {
        let heading = matches!(style, Text::Heading(_));
        if heading {
            let hit = super::settings_search::texts_hit(ui, &[text]);
            super::settings_search::set_heading_open(ui, hit);
            if hit {
                super::settings_search::reveal(ui);
            } else if super::settings_search::suppress_chrome(ui) {
                return super::settings_search::hidden_response(ui);
            }
        } else if super::settings_search::suppress_chrome(ui) && !super::settings_search::texts_hit(ui, &[text]) {
            return super::settings_search::hidden_response(ui);
        } else if super::settings_search::texts_hit(ui, &[text]) && !super::settings_search::shows_all(ui) {
            super::settings_search::reveal(ui);
        }
    }
    let t = Tokens::get();
    let fixed = matches!(style, Text::Cell | Text::NameCell(_) | Text::SelectedNameCell | Text::MonoCell | Text::Value(_, _));
    let ink = match style {
        Text::Hint(_) | Text::Note(_) | Text::MonoNote(_) => t.form_dim,
        Text::Inline | Text::MonoInline if in_catalog(ui) => t.form_dim,
        Text::Report(_, true) | Text::Value(_, true) | Text::Error(_) => t.form_error,
        Text::SuccessReport(_) => t.form_success,
        Text::SelectedNameCell => t.selected_ink,
        _ => t.form_ink,
    };
    let font = match style {
        Text::Inline if in_catalog(ui) => crate::type_face::semibold(t.font_small),
        Text::NameCell(true) | Text::SelectedNameCell => crate::type_face::semibold(t.font_label),
        Text::NameCell(false) => crate::type_face::medium(t.font_label),
        Text::Heading(_) => crate::type_face::semibold(t.font_button),
        Text::SuccessReport(_) => crate::type_face::bold(t.font_label),
        Text::MonoCell | Text::MonoInline | Text::Value(_, _) => egui::FontId::monospace(t.font_body),
        Text::MonoNote(_) => egui::FontId::monospace(t.font_small),
        Text::Hint(_) | Text::Error(_) => egui::FontId::proportional(t.font_body),
        Text::Note(_) => egui::FontId::proportional(t.font_small),
        _ => egui::FontId::proportional(t.font_label),
    };
    let response = if fixed {
        let (rect, response) = ui.allocate_exact_size(
            vec2(dimension(ui.available_width()), row_height()),
            if matches!(style, Text::Value(_, _)) || ui.stack().iter().any(|node| node.tags().contains(super::table::CELL_SELECTION)) {
                egui::Sense::hover()
            } else {
                egui::Sense::click()
            },
        );
        // Keep the full cell interactive. Only its text needs to clear the grid's inside focus stroke.
        let text_rect = if ui.stack().iter().any(|node| node.tags().contains(super::grid::GRID_CELL)) {
            rect.shrink2(vec2(super::table::cell_inset(ui).min(rect.width() * 0.5), 0.0))
        } else {
            rect
        };
        let elided = super::text::paint_text_elided(ui, text_rect, text, font, ink, false);
        let tooltip = match hover_tooltip {
            CellTooltip::Own => (!text.is_empty()).then(|| text.to_owned()),
            CellTooltip::Exact(tip) => (!tip.is_empty()).then(|| tip.to_owned()),
            CellTooltip::Hint(hint) => Some(if elided { format!("{text}\n{hint}") } else { hint.to_owned() }),
        };
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), text));
        match tooltip {
            Some(tip) => response.backing_on_hover_text(tip),
            None => response,
        }
    } else if matches!(style, Text::Error(_)) {
        crate::Container::show_backing(
            ui,
            egui::Frame::NONE
                .fill(t.form_error_fill)
                .corner_radius(t.control_radius)
                .inner_margin(egui::Margin::symmetric(t.form_inset as i8, t.space_6 as i8)),
            |ui| {
                ui.set_min_width(dimension(ui.available_width()));
                ui.add(egui::Label::new(RichText::new(text).font(font).color(ink)).wrap())
            },
        )
        .inner
    } else if matches!(style, Text::Hint(_) | Text::Note(_) | Text::MonoNote(_)) {
        let width = dimension(ui.available_width());
        let galley = if matches!(style, Text::Note(_)) { note_galley(ui, text) } else { ui.painter().layout(text.to_owned(), font, ink, width) };
        let padding = if matches!(style, Text::Note(_) | Text::MonoNote(_)) { t.space_4 } else { 0.0 };
        let (rect, response) = ui.allocate_exact_size(vec2(width, galley.size().y + padding * 2.0), egui::Sense::hover());
        ui.painter().galley(egui::pos2(rect.left(), rect.top() + padding), galley, ink);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), text));
        response
    } else {
        let label = egui::Label::new(RichText::new(text).font(font).color(ink));
        ui.add(if matches!(style, Text::Inline | Text::MonoInline) { label.truncate() } else { label.wrap() })
    };
    let response = if matches!(style, Text::Hint(_)) { response.backing_on_hover_text(text) } else { response };
    let (kind, key) = match style {
        Text::Hint(key) => ("hint", key),
        Text::Note(key) | Text::MonoNote(key) => ("note", key),
        Text::Report(key, _) | Text::SuccessReport(key) | Text::Value(key, _) | Text::Error(key) | Text::Heading(key) => ("report", key),
        Text::Inline | Text::MonoInline => ("inline", text),
        Text::Cell | Text::MonoCell | Text::NameCell(_) | Text::SelectedNameCell => ("cell", text),
    };
    let id = format!("dialog:{kind}:{key}");
    solidcraft_ui_registry::publish_rect(&id, response.rect);
    if matches!(style, Text::Heading(_)) {
        super::settings_search::remember(ui, text, response.rect);
        super::settings_search::follow(ui, text, response.rect);
    }
    if !matches!(style, Text::Note(_) | Text::MonoNote(_)) {
        solidcraft_ui_registry::publish_handle(&id, response.rect.center());
    }
    response
}
