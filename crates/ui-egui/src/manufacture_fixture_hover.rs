//! The fixtures' pictures in the lists they are picked from: small in each row or tile, and big on
//! hover (George, 2026-12-24: "It might be useful to just have the picture as something you hover
//! over to see, so it takes up less space"; 2026-12-26: big pictures in the library's list). Each
//! picture is drawn once, off the window's thread, and kept while the app runs; the engine keeps it
//! on disk as well.

use std::cell::RefCell;
use std::collections::HashMap;

use solidcraft_engine::cmd::manufacture_jaw_versions::picture_key;
use solidcraft_engine::doc::manufacture::model::FixtureDef;
use solidcraft_theme::Tokens;

use crate::ui_kit;

/// How wide a picture is shown on hover, points.
const WIDTH: f32 = 320.0;
/// The most a row's or tile's picture is across, pixels: enough for a tile on a sharp screen.
const SMALL: u32 = 320;
/// The most big pictures kept: the oldest go first.
const KEPT: usize = 48;
/// The most small ones, over a long list's worth.
const KEPT_SMALL: usize = 300;
/// The most small pictures drawn at once: each reads a whole model.
const AT_ONCE: usize = 2;

/// A fixture as the lists know it.
#[derive(Clone, Copy)]
pub(crate) enum What<'a> {
    Library(&'a FixtureDef),
    /// A vise with one of its jaw sets on.
    Jaws(&'a FixtureDef, &'a str),
    /// One saved from several pieces: its id, and what [`saved_pictures`] gave.
    Saved {
        id: &'a str,
        picture: u64,
    },
    /// A machine: its kind's drawing is all there is to show.
    Machine,
}

impl What<'_> {
    fn key(self, folder: &str) -> String {
        match self {
            What::Library(def) => format!("{folder}|{}", picture_key(def, None)),
            What::Jaws(def, set) => format!("{folder}|{}", picture_key(def, Some(set))),
            What::Saved { id, picture } => format!("{folder}|{id}|{picture:x}"),
            What::Machine => String::new(),
        }
    }
}

/// What the pictures of the fixtures saved from several pieces are kept under: a change of any
/// fixture of the `library`, or of any saved one in the `answer` of `cam.fixtures.built`, may show
/// in each of them. Those it doesn't show in come back from the disk.
pub(crate) fn saved_pictures<'a>(library: impl Iterator<Item = &'a FixtureDef>, answer: &serde_json::Value) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut key = std::hash::DefaultHasher::new();
    library.for_each(|def| format!("{def:?}").hash(&mut key));
    answer["hashes"].to_string().hash(&mut key);
    key.finish()
}

enum Picture {
    #[cfg(not(target_arch = "wasm32"))]
    Drawing(crate::starting::Worker<Option<egui::ColorImage>>),
    Drawn(egui::TextureHandle),
    /// Its model can't be read or shows nothing.
    None,
}

/// Pictures by their key, and the keys in the order they came.
#[derive(Default)]
struct Pictures {
    by_key: HashMap<String, Picture>,
    order: Vec<String>,
}

thread_local! {
    static BIG: RefCell<Pictures> = RefCell::default();
    static LITTLE: RefCell<Pictures> = RefCell::default();
}

/// What there is to show of a picture now.
enum Now {
    Drawing,
    Drawn(egui::load::SizedTexture),
    None,
}

/// Shows the picture of `what`, called `name`, a fixture of the library in `folder`, while the
/// pointer is on `on`: beside the list, so the fixtures under it still show.
pub(crate) fn show(ui: &egui::Ui, on: &egui::Response, folder: &str, what: What<'_>, name: &str) {
    if matches!(what, What::Machine) {
        return;
    }
    let ctx = ui.ctx().clone();
    let mut tooltip = egui::Tooltip::for_enabled(on);
    let list = egui::Rect::from_x_y_ranges(ui.clip_rect().x_range(), on.rect.y_range());
    tooltip.popup = tooltip.popup.anchor(list).align(egui::RectAlign::LEFT_START).align_alternatives(&[egui::RectAlign::RIGHT_START]).width(WIDTH);
    ui_kit::Container::show_tooltip(on.id, tooltip, |ui| {
        ui.set_max_width(WIDTH);
        match BIG.with_borrow_mut(|p| p.look(&ctx, folder, what, None)) {
            Now::Drawing => {
                ui_kit::text(ui, tr!("ui.cam.fix_picture_drawing"), ui_kit::Text::Note("cam_fix_picture_drawing"));
            }
            Now::Drawn(texture) => {
                ui.add(egui::Image::new(texture).max_width(WIDTH));
                ui_kit::text(ui, name, ui_kit::Text::Note("cam_fix_picture_name"));
            }
            Now::None => {
                ui_kit::text(ui, tr!("ui.cam.fix_picture_none"), ui_kit::Text::Note("cam_fix_picture_none"));
            }
        }
    });
}

/// Paints `what`'s picture as large as it goes into `area`, or `stand_in`, its kind's drawing,
/// while there is none. Drawn only for a row in sight.
pub(crate) fn paint(ui: &egui::Ui, area: egui::Rect, folder: &str, what: What<'_>, stand_in: fn(&egui::Painter, egui::Rect)) {
    if !ui.is_rect_visible(area) {
        return;
    }
    if matches!(what, What::Machine) {
        return stand_in(ui.painter(), area.shrink(area.height() * 0.06));
    }
    let now = LITTLE.with_borrow_mut(|p| p.look(ui.ctx(), folder, what, Some(SMALL)));
    let Now::Drawn(texture) = now else {
        stand_in(ui.painter(), area.shrink2(area.size() * 0.2));
        return;
    };
    // Never larger than drawn: a small picture blown up only blurs.
    let scale = (area.width() / texture.size.x).min(area.height() / texture.size.y).min(1.0);
    let at = egui::Rect::from_center_size(area.center(), texture.size * scale);
    let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    ui.painter().image(texture.id, at, whole, Tokens::get().figure_white);
}

impl Pictures {
    /// The picture of `what` as it stands, started when it is new. A small one (`side`: its most
    /// pixels across) waits for its turn.
    fn look(&mut self, ctx: &egui::Context, folder: &str, what: What<'_>, side: Option<u32>) -> Now {
        let drawing = self.settle(ctx);
        let key = what.key(folder);
        if !self.by_key.contains_key(&key) {
            // A finished one draws the window again, and the next is started then.
            if side.is_some() && drawing >= AT_ONCE {
                return Now::Drawing;
            }
            self.by_key.insert(key.clone(), start(ctx, folder, what, side));
            self.order.push(key.clone());
            if self.order.len() > if side.is_some() { KEPT_SMALL } else { KEPT } {
                self.by_key.remove(&self.order.remove(0));
            }
        }
        match self.by_key.get(&key) {
            Some(Picture::Drawn(texture)) => Now::Drawn(egui::load::SizedTexture::from_handle(texture)),
            #[cfg(not(target_arch = "wasm32"))]
            Some(Picture::Drawing(_)) => Now::Drawing,
            _ => Now::None,
        }
    }

    /// Takes in the pictures that are done, also those scrolled out of sight; how many are still
    /// being drawn.
    #[cfg(not(target_arch = "wasm32"))]
    fn settle(&mut self, ctx: &egui::Context) -> usize {
        let mut drawing = 0;
        for kept in self.by_key.values_mut() {
            let Picture::Drawing(worker) = kept else { continue };
            match worker.poll() {
                crate::starting::Poll::Running => drawing += 1,
                crate::starting::Poll::Done(Some(image)) => {
                    *kept = Picture::Drawn(ctx.load_texture("cam_fixture_picture", image, egui::TextureOptions::LINEAR));
                }
                _ => *kept = Picture::None,
            }
        }
        drawing
    }

    #[cfg(target_arch = "wasm32")]
    fn settle(&mut self, _: &egui::Context) -> usize {
        0
    }
}

#[cfg(target_arch = "wasm32")]
fn start(_: &egui::Context, _: &str, _: What<'_>, _: Option<u32>) -> Picture {
    Picture::None
}

#[cfg(not(target_arch = "wasm32"))]
fn start(ctx: &egui::Context, folder: &str, what: What<'_>, side: Option<u32>) -> Picture {
    use solidcraft_engine::cmd::manufacture_fixture_pictures as pictures;
    let folder = folder.to_string();
    let draw: Box<dyn FnOnce() -> Option<Vec<u8>> + Send> = match what {
        What::Library(def) => {
            let def = def.clone();
            Box::new(move || pictures::fixture(std::path::Path::new(&folder), &def, None))
        }
        What::Jaws(def, set) => {
            let (def, set) = (def.clone(), set.to_string());
            Box::new(move || pictures::fixture(std::path::Path::new(&folder), &def, Some(&set)))
        }
        What::Saved { id, .. } => {
            let id = id.to_string();
            Box::new(move || pictures::built(&folder, &id))
        }
        What::Machine => return Picture::None,
    };
    let work = move || {
        let mut image = image::load_from_memory(&draw()?).ok()?.to_rgba8();
        if let Some(side) = side {
            image = trimmed(&image, side)?;
        }
        let size = [image.width() as usize, image.height() as usize];
        Some(egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()))
    };
    crate::starting::Worker::spawn("fixture picture", ctx.clone(), work).map_or(Picture::None, Picture::Drawing)
}

/// `image` without the clear margin round what it shows, and at most `side` pixels across. `None`
/// when it shows nothing.
#[cfg(not(target_arch = "wasm32"))]
fn trimmed(image: &image::RgbaImage, side: u32) -> Option<image::RgbaImage> {
    let drawn = || image.enumerate_pixels().filter(|(_, _, p)| p.0[3] > 0);
    let (left, right) = (drawn().map(|(x, _, _)| x).min()?, drawn().map(|(x, _, _)| x).max()?);
    let (top, bottom) = (drawn().map(|(_, y, _)| y).min()?, drawn().map(|(_, y, _)| y).max()?);
    let (wide, tall) = (right - left + 1, bottom - top + 1);
    let cut = image::imageops::crop_imm(image, left, top, wide, tall).to_image();
    let most = wide.max(tall);
    if most <= side {
        return Some(cut);
    }
    let fit = |length: u32| (length * side / most).max(1);
    Some(image::imageops::thumbnail(&cut, fit(wide), fit(tall)))
}

#[cfg(test)]
#[path = "manufacture_fixture_hover_tests.rs"]
mod tests;
