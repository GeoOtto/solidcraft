//! The setup form's two pictures: the part in its stock, seen from the front, with the size of the
//! box in use lit; and the stock seen from above, with a dot to press for each corner, side and
//! middle zero can be on. Sketches, not to scale. Our own drawings, in the style of the operation
//! form's picture (George, 2026-12-23: "Yes, build it like this").

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use solidcraft_theme::Tokens;

use crate::manufacture_figure_words::Words;
use crate::manufacture_stock::StockType;
use crate::manufacture_tool_figure::dimension;
use crate::ui_kit::BackingTooltipExt as _;

fn stock_color_id() -> egui::Id {
    egui::Id::unique("manufacture_setup_figure.stock_color")
}

/// Keep the color the view draws the stock in ([`crate::prefs::cam_stock_colour`]) for the form's
/// pictures, so the two are always the same.
pub(crate) fn set_stock_color(ctx: &egui::Context, color: Color32) {
    ctx.data_mut(|d| d.insert_temp(stock_color_id(), color));
}

/// The stock's color for a picture.
pub(crate) fn stock_color(ctx: &egui::Context) -> Color32 {
    ctx.data(|d| d.get_temp(stock_color_id())).unwrap_or(Tokens::view().cam_stock)
}

/// A box beside the stock's picture, as drawn on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StockDim {
    Side,
    Top,
    Bottom,
    /// A fixed box's X and Y, or a round one's diameter: the picture has one width for them.
    Across,
    Depth,
    Height,
    Inner,
}

/// What the stock's picture shows.
pub(crate) struct Shown<'a> {
    pub kind: StockType,
    /// The words on a size: its box's text as typed.
    pub text: &'a dyn Fn(StockDim) -> String,
    pub part_word: &'a str,
    pub stock_word: &'a str,
}

/// Draw the stock and its part into `pic`; `hot` is the box under the pointer or with the keyboard.
pub(crate) fn paint_stock(p: &Painter, pic: Rect, shown: &Shown<'_>, hot: Option<StockDim>) {
    let t = Tokens::get();
    let yellow = stock_color(p.ctx());
    let p = &p.with_clip_rect(p.clip_rect().intersect(pic));
    let font = FontId::proportional(t.font_small);
    let line = t.font_small + 4.0;
    // Sizes stand left of the stock and under it.
    // Room for the longest size standing left of the stock.
    let wide = |d: StockDim| p.layout_no_wrap((shown.text)(d), font.clone(), t.form_dim).size().x;
    let left = if shown.kind.relative() { wide(StockDim::Top).max(wide(StockDim::Bottom)) } else { wide(StockDim::Height).max(wide(StockDim::Top)) };
    let side_room = (pic.width() * 0.2).max(left + 16.0).min(pic.width() * 0.45);
    let stock = Rect::from_min_max(pos2(pic.left() + side_room, pic.top() + line * 0.6), pos2(pic.right() - 6.0, pic.bottom() - line * 1.7));
    let part = Rect::from_min_max(
        stock.min + vec2(stock.width() * 0.13, stock.height() * 0.24),
        stock.max - vec2(stock.width() * 0.13, stock.height() * 0.16),
    );
    p.rect(stock, 0.0, yellow.gamma_multiply(0.3), Stroke::new(1.5, yellow), egui::StrokeKind::Inside);
    p.rect(part, 0.0, t.form_dim.gamma_multiply(0.6), Stroke::new(1.0, t.form_ink), egui::StrokeKind::Inside);
    let thin = Stroke::new(0.8, t.form_dim);
    if matches!(shown.kind, StockType::RelativeTube | StockType::FixedTube) {
        for x in [part.left() + part.width() * 0.34, part.right() - part.width() * 0.34] {
            p.extend(Shape::dashed_line(&[pos2(x, stock.top()), pos2(x, stock.bottom())], thin, 3.0, 3.0));
        }
    }
    if shown.kind.dovetail() {
        // The tenon under the part, inside the stock's height.
        let (mid, top) = (stock.center().x, part.bottom());
        let (r, low) = (stock.width() * 0.2, stock.bottom());
        let tenon = vec![pos2(mid - r, top), pos2(mid + r, top), pos2(mid + r * 1.35, low), pos2(mid - r * 1.35, low)];
        p.add(Shape::convex_polygon(tenon, yellow.gamma_multiply(0.7), Stroke::new(1.0, yellow)));
    }
    let mut words = Words::new(p, pic, font.clone());

    let mut size = |d: StockDim, a: Pos2, b: Pos2, at: Pos2, align: Align2| {
        let lit = hot == Some(d);
        let stroke = if lit { Stroke::new(2.0, t.form_primary) } else { Stroke::new(1.0, t.form_dim) };
        dimension(p, a, b, stroke);
        let place = (at, align, (shown.text)(d));
        if lit {
            words.must(&[place], t.form_primary);
        } else {
            words.put(&[place], t.form_dim);
        }
    };
    // The lines the sizes run between.
    let out = |a: Pos2, b: Pos2| p.extend(Shape::dashed_line(&[a, b], thin, 3.0, 3.0));
    let x = stock.left() - 7.0;
    let word_x = x - 5.0;
    out(pos2(x, stock.top()), stock.left_top());
    let under = stock.bottom() + 8.0;
    if shown.kind.relative() {
        out(pos2(x, part.top()), part.left_top());
        out(pos2(x, part.bottom()), part.left_bottom());
        out(pos2(x, stock.bottom()), stock.left_bottom());
        out(part.right_bottom(), pos2(part.right(), under));
        out(stock.right_bottom(), pos2(stock.right(), under));
        let mid = |a: f32, b: f32| (a + b) / 2.0;
        size(StockDim::Top, pos2(x, stock.top()), pos2(x, part.top()), pos2(word_x, mid(stock.top(), part.top())), Align2::RIGHT_CENTER);
        size(
            StockDim::Bottom,
            pos2(x, part.bottom()),
            pos2(x, stock.bottom()),
            pos2(word_x, mid(part.bottom(), stock.bottom())),
            Align2::RIGHT_CENTER,
        );
        size(StockDim::Side, pos2(part.right(), under), pos2(stock.right(), under), pos2(stock.right(), under + 5.0), Align2::RIGHT_TOP);
    } else {
        out(pos2(x, stock.bottom()), stock.left_bottom());
        // The top line's box is lit in place of the whole height while it is in use.
        if hot == Some(StockDim::Top) {
            out(pos2(x, part.top()), part.left_top());
            let mid = (stock.top() + part.top()) / 2.0;
            size(StockDim::Top, pos2(x, stock.top()), pos2(x, part.top()), pos2(word_x, mid), Align2::RIGHT_CENTER);
        } else {
            size(StockDim::Height, pos2(x, stock.top()), pos2(x, stock.bottom()), pos2(word_x, stock.center().y), Align2::RIGHT_CENTER);
        }
        // One width in the picture: Y shows on it while its box is in use.
        let across = if hot == Some(StockDim::Depth) { StockDim::Depth } else { StockDim::Across };
        let at = pos2(stock.center().x, under + 5.0);
        size(across, pos2(stock.left(), under), pos2(stock.right(), under), at, Align2::CENTER_TOP);
    }
    if hot == Some(StockDim::Inner) {
        let r = part.width() * 0.16;
        let y = part.top() + part.height() * 0.2;
        size(StockDim::Inner, pos2(part.center().x - r, y), pos2(part.center().x + r, y), pos2(part.center().x, y + 5.0), Align2::CENTER_TOP);
    }
    // The names give way to the sizes.
    let part_word = |y: f32| (pos2(part.center().x, y), Align2::CENTER_CENTER, shown.part_word.to_string());
    words.put(&[part_word(part.center().y), part_word(part.bottom() - line * 0.6)], t.form_ink);
    let strip = pos2(stock.center().x, (stock.top() + part.top()) / 2.0);
    words.put(&[(strip, Align2::CENTER_CENTER, shown.stock_word.to_string())], t.form_ink);
}

/// Where zero is, seen from above: `[x, y]`, each 0 the left or front, 1 the middle, 2 the right
/// or back.
pub(crate) type Spot = [usize; 2];

/// The stock from above, with X and Y drawn at `now` and a dot to press for every other place;
/// the one pressed. `size` is the stock's X and Y, for the picture's shape. `names` are the
/// places' words, left to right, then front to back.
pub(crate) fn zero_dots(ui: &egui::Ui, pic: Rect, now: Option<Spot>, size: Option<[f64; 2]>, names: [[&str; 3]; 2], caption: &str) -> Option<Spot> {
    let t = Tokens::get();
    let yellow = stock_color(ui.ctx());
    // On two lines where the picture is narrower than the words.
    let mut job = egui::text::LayoutJob::simple(caption.to_owned(), FontId::proportional(t.font_small), t.form_dim, pic.width());
    job.halign = egui::Align::Center;
    let said = ui.painter().layout_job(job);
    let room = Rect::from_min_max(pic.min + vec2(12.0, 12.0), pic.max - vec2(12.0, 14.0 + said.size().y));
    // Never a sliver: a long bar still has room for three dots across it.
    let shape = size.filter(|[x, y]| *x > 0.0 && *y > 0.0).map_or(1.4, |[x, y]| (x / y) as f32).clamp(0.6, 2.6);
    let wide = room.width().min(room.height() * shape);
    let stock = Rect::from_center_size(room.center(), vec2(wide, wide / shape));
    let p = ui.painter().clone();
    p.rect(stock, 0.0, yellow.gamma_multiply(0.3), Stroke::new(1.5, yellow), egui::StrokeKind::Inside);
    p.rect_filled(stock.shrink2(stock.size() * 0.09), 0.0, t.form_dim.gamma_multiply(0.35));
    p.galley(pos2(pic.center().x, pic.bottom() - said.size().y), said, t.form_dim);
    let place = |[x, y]: Spot| pos2(stock.left() + stock.width() * x as f32 / 2.0, stock.bottom() - stock.height() * y as f32 / 2.0);
    let mut pressed = None;
    for y in 0..3 {
        for x in 0..3 {
            let at = place([x, y]);
            let on = now == Some([x, y]);
            let near = Rect::from_center_size(at, stock.size().min(vec2(48.0, 48.0)) * 0.48);
            let response = ui.interact(near, ui.scope_id().with(("cam_zero_dot", x, y)), egui::Sense::click());
            let [xs, ys] = names;
            let words = format!("{}, {}", ys[y], xs[x]);
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), on, &words));
            crate::scenario::publish_target(&format!("cam:zero-dot:{x}{y}"), near);
            let lit = response.hovered() || response.has_focus();
            let (r, fill, line) = if on {
                (6.5, t.form_primary, t.form_ink)
            } else if lit {
                (6.0, t.hover, t.form_primary)
            } else {
                (4.5, t.control_fill, t.form_dim)
            };
            p.circle(at, r, fill, Stroke::new(1.5, line));
            if response.backing_on_hover_text(words).clicked() {
                pressed = Some([x, y]);
            }
        }
    }
    if let Some(at) = now.map(place) {
        let long = (stock.height() * 0.42).clamp(16.0, 30.0);
        for (way, ink) in [(vec2(1.0, 0.0), t.axis_x), (vec2(0.0, -1.0), t.axis_y)] {
            p.arrow(at + way * 7.0, way * long, Stroke::new(2.0, ink));
        }
    }
    pressed
}
