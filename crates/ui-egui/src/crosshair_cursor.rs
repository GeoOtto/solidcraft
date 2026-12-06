//! The crosshair cursor: with Preferences > Navigation "Crosshair cursor" on, two thin lines span
//! the whole 3D view, one level and one upright, and cross at the pointer in place of the system
//! arrow, so a point can be lined up by eye with others across the screen. It shows where a click
//! would reach the model (the same place the tool badge shows: not over a panel, a dialog or a
//! menu, and not while the view moves); elsewhere the arrow is back. A cursor something else asked
//! for this frame (a resize or grab hand) stays, with the lines drawn through it.
//! It is UI only: drawing it runs no command and changes nothing in the design.

use egui::{CursorIcon, Pos2, Rect, Stroke, pos2};

use crate::SolveApp;
use solidcraft_theme::Tokens;

/// How strongly the lines are drawn: the view's text colour, a little faded so the model shows
/// through where they cross it.
const STRENGTH: f32 = 0.75;

/// Draw the crosshair through `at` (the pointer, where a click reaches the model) across `view`.
pub(crate) fn show(app: &SolveApp, painter: &egui::Painter, view: Rect, at: Option<Pos2>) {
    if !app.preferences.crosshair_cursor {
        return;
    }
    let Some(at) = at.filter(|p| p.is_finite() && view.contains(*p)) else { return };
    let ctx = painter.ctx();
    if ctx.output(|o| o.cursor_icon) == CursorIcon::Default {
        ctx.set_cursor_icon(CursorIcon::None);
    }
    let stroke = Stroke::new(1.0, Tokens::view().text.gamma_multiply(STRENGTH));
    let (x, y) = (painter.round_to_pixel_center(at.x), painter.round_to_pixel_center(at.y));
    painter.hline(view.x_range(), y, stroke);
    painter.vline(x, view.y_range(), stroke);
    crate::scenario::publish_rect("viewport:crosshair_level", Rect::from_min_max(pos2(view.left(), y), pos2(view.right(), y)));
    crate::scenario::publish_rect("viewport:crosshair_upright", Rect::from_min_max(pos2(x, view.top()), pos2(x, view.bottom())));
}

#[cfg(test)]
mod tests {
    use crate::scenario::{Harness, rect_of};
    use serde_json::json;

    /// Rest the pointer at a point of the viewport; the two lines drawn, if any.
    fn hover(h: &mut Harness, at: egui::Pos2) -> (Option<egui::Rect>, Option<egui::Rect>) {
        h.step(&json!({"move": [at.x, at.y]})).unwrap();
        h.frames(2);
        (rect_of("viewport:crosshair_level"), rect_of("viewport:crosshair_upright"))
    }

    #[test]
    fn crosshair_spans_the_view_through_the_pointer_only_when_turned_on() {
        let mut h = Harness::new();
        h.app.home.open = false;
        h.frames(2);
        let view = h.app.viewport.rect.unwrap();
        let at = view.center() + egui::vec2(37.0, -21.0);
        assert_eq!(hover(&mut h, at), (None, None), "off by default: the system arrow, no lines");

        h.call("ui.prefs", json!({"crosshair_cursor": true}));
        let (level, upright) = hover(&mut h, at);
        let (level, upright) = (level.expect("a level line"), upright.expect("an upright line"));
        assert!((level.left() - view.left()).abs() < 1.0 && (level.right() - view.right()).abs() < 1.0, "{level:?} spans {view:?}");
        assert!((upright.top() - view.top()).abs() < 1.0 && (upright.bottom() - view.bottom()).abs() < 1.0, "{upright:?} spans {view:?}");
        assert!((level.center().y - at.y).abs() <= 1.0 && (upright.center().x - at.x).abs() <= 1.0, "they cross at the pointer {at:?}");

        h.call("ui.prefs", json!({"crosshair_cursor": false}));
        assert_eq!(hover(&mut h, at), (None, None), "turned off again");
    }

    #[test]
    fn crosshair_is_a_navigation_preference_with_a_checkbox() {
        let mut h = Harness::new();
        h.app.home.open = false;
        h.call("ui.prefs", json!({"open":"Navigation"}));
        h.frames(4);
        crate::prefs::reveal_preference(&mut h, "prefs:crosshair_cursor");
        h.step(&json!({"click":{"handle":"prefs:crosshair_cursor"}})).unwrap();
        assert!(h.app.preferences.crosshair_cursor);
        h.call("ui.prefs", json!({"button":"defaults"}));
        assert!(!h.app.preferences.crosshair_cursor, "Defaults on the Navigation page turns it off");
        h.call("ui.prefs", json!({"button":"cancel"}));
    }
}
