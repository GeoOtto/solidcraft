//! A fixture's picture on hover, in the lists fixtures are picked from (George, 2026-12-24: "It might
//! be useful to just have the picture as something you hover over to see, so it takes up less
//! space"). Each picture is drawn once, off the window's thread, and kept while the app runs.

use std::cell::RefCell;
use std::collections::HashMap;

use solidcraft_engine::cmd::manufacture_jaw_versions::picture_key;
use solidcraft_engine::doc::manufacture::model::FixtureDef;

use crate::ui_kit;

/// How wide a picture is shown, points.
const WIDTH: f32 = 320.0;

/// The most pictures kept: the oldest go first.
const KEPT: usize = 48;

enum Picture {
    #[cfg(not(target_arch = "wasm32"))]
    Drawing(crate::starting::Worker<Option<egui::ColorImage>>),
    Drawn(egui::TextureHandle),
    /// Its model can't be read or shows nothing.
    None,
}

thread_local! {
    static PICTURES: RefCell<(HashMap<String, Picture>, Vec<String>)> = RefCell::new((HashMap::new(), Vec::new()));
}

/// What there is to show of a picture now.
enum Now {
    Drawing,
    Drawn(egui::load::SizedTexture),
    None,
}

/// Shows the picture of `def`, a fixture of the library in `folder`, while the pointer is on `on`:
/// beside the list, so the fixtures under it still show.
pub(crate) fn show(ui: &egui::Ui, on: &egui::Response, folder: &str, def: &FixtureDef) {
    let ctx = ui.ctx().clone();
    let mut tooltip = egui::Tooltip::for_enabled(on);
    let list = egui::Rect::from_x_y_ranges(ui.clip_rect().x_range(), on.rect.y_range());
    tooltip.popup = tooltip.popup.anchor(list).align(egui::RectAlign::LEFT_START).align_alternatives(&[egui::RectAlign::RIGHT_START]).width(WIDTH);
    ui_kit::Container::show_tooltip(on.id, tooltip, |ui| {
        ui.set_max_width(WIDTH);
        match picture(&ctx, folder, def) {
            Now::Drawing => {
                ui_kit::text(ui, tr!("ui.cam.fix_picture_drawing"), ui_kit::Text::Note("cam_fix_picture_drawing"));
            }
            Now::Drawn(texture) => {
                ui.add(egui::Image::new(texture).max_width(WIDTH));
                ui_kit::text(ui, &def.name, ui_kit::Text::Note("cam_fix_picture_name"));
            }
            Now::None => {
                ui_kit::text(ui, tr!("ui.cam.fix_picture_none"), ui_kit::Text::Note("cam_fix_picture_none"));
            }
        }
    });
}

fn picture(ctx: &egui::Context, folder: &str, def: &FixtureDef) -> Now {
    let key = format!("{folder}|{}", picture_key(def, None));
    PICTURES.with_borrow_mut(|(pictures, order)| {
        if !pictures.contains_key(&key) {
            pictures.insert(key.clone(), start(ctx, folder, def));
            order.push(key.clone());
            if order.len() > KEPT {
                pictures.remove(&order.remove(0));
            }
        }
        let Some(kept) = pictures.get_mut(&key) else { return Now::None };
        #[cfg(not(target_arch = "wasm32"))]
        if let Picture::Drawing(worker) = kept {
            match worker.poll() {
                crate::starting::Poll::Running => return Now::Drawing,
                crate::starting::Poll::Done(Some(image)) => {
                    *kept = Picture::Drawn(ctx.load_texture("cam_fixture_picture", image, egui::TextureOptions::LINEAR));
                }
                _ => *kept = Picture::None,
            }
        }
        match kept {
            Picture::Drawn(texture) => Now::Drawn(egui::load::SizedTexture::from_handle(texture)),
            _ => Now::None,
        }
    })
}

#[cfg(target_arch = "wasm32")]
fn start(_: &egui::Context, _: &str, _: &FixtureDef) -> Picture {
    Picture::None
}

#[cfg(not(target_arch = "wasm32"))]
fn start(ctx: &egui::Context, folder: &str, def: &FixtureDef) -> Picture {
    let (folder, def) = (std::path::PathBuf::from(folder), def.clone());
    let draw = move || {
        let png = solidcraft_engine::cmd::manufacture_jaw_versions::jaw_version_picture(&folder, &def, None).ok()??;
        let image = image::load_from_memory(&png).ok()?.to_rgba8();
        let size = [image.width() as usize, image.height() as usize];
        Some(egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()))
    };
    crate::starting::Worker::spawn("fixture picture", ctx.clone(), draw).map_or(Picture::None, Picture::Drawing)
}
