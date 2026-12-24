//! Words on the Manufacture forms' pictures. A picture shrinks with its panel, so each word goes
//! in the first of its places that is free and is left out where none is: the ".050" of a drill's
//! break through was drawn over the word "bottom" (George, 2026-12-24).

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect};

/// One place for a word: where, how it hangs there, and what it says there.
pub(crate) type Place = (Pos2, Align2, String);

/// The words drawn so far, and what no word may cover.
pub(crate) struct Words<'a> {
    p: &'a Painter,
    pic: Rect,
    font: FontId,
    taken: Vec<Rect>,
}

impl<'a> Words<'a> {
    pub(crate) fn new(p: &'a Painter, pic: Rect, font: FontId) -> Self {
        Self { p, pic, font, taken: Vec::new() }
    }

    /// Keep words off `rect`: the tool, or an arrow.
    pub(crate) fn keep_off(&mut self, rect: Rect) {
        self.taken.push(rect);
    }

    fn rect(&self, (at, align, text): &Place) -> Rect {
        let size = self.p.layout_no_wrap(text.clone(), self.font.clone(), Color32::WHITE).size();
        align.anchor_size(*at, size)
    }

    fn draw(&mut self, rect: Rect, text: &str, ink: Color32) {
        self.p.text(rect.min, Align2::LEFT_TOP, text, self.font.clone(), ink);
        self.taken.push(rect);
    }

    /// Draw the first of `places` that is inside the picture and free; false where none is.
    pub(crate) fn put(&mut self, places: &[Place], ink: Color32) -> bool {
        for place in places.iter().filter(|(.., text)| !text.is_empty()) {
            let rect = self.rect(place);
            if self.pic.expand(0.5).contains_rect(rect) && !self.taken.iter().any(|t| t.shrink(0.5).intersects(rect)) {
                self.draw(rect, &place.2, ink);
                return true;
            }
        }
        false
    }

    /// [`Self::put`] for the value of the box in use, which is never left out: with no free place
    /// it goes in its first, moved inside the picture.
    pub(crate) fn must(&mut self, places: &[Place], ink: Color32) {
        if !self.put(places, ink)
            && let Some(first) = places.first().filter(|(.., text)| !text.is_empty())
        {
            let rect = self.rect(first);
            let x = rect.left().min(self.pic.right() - rect.width()).max(self.pic.left());
            let y = rect.top().min(self.pic.bottom() - rect.height()).max(self.pic.top());
            self.draw(Rect::from_min_size(egui::pos2(x, y), rect.size()), &first.2, ink);
        }
    }
}
