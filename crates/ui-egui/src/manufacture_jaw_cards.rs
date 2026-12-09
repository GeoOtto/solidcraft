//! The setup form's jaw picker: one small picture card per jaw version of a vise (George
//! 2026-12-09: "an easy way to choose between one vise's configurations, like the version with
//! the soft jaws or with the DT jaws"). Automatic comes first and says what it would fit, then
//! the plain jaws, then each version in the library's order. A version that does not fit the
//! stock is still picked on a click: it carries a mark and says why on hover.
//! Plan `Plan - Jaw versions of a vise (2026-12-09).md`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::Value;
use solidcraft_engine::cmd::manufacture_jaw_versions::{JawVersions, jaw_version_picture, jaw_versions, picture_key};
use solidcraft_engine::doc::manufacture::model::FixtureDef;

use crate::SolveApp;
use crate::manufacture_workholding::{UseFields, WorkholdingFields};
use crate::ui_kit;
use solidcraft_ui_text::tr;

/// `UseFields::jaw_set` for Automatic: the vise fits gripper or dovetail jaws by itself.
pub const JAWS_AUTO: usize = 0;
/// `UseFields::jaw_set` for the plain jaws on purpose (no version fitted, even on a tenon).
pub const JAWS_PLAIN: usize = 1;
/// `UseFields::jaw_set` of the vise's first jaw version; version `i` is `JAWS_FIRST + i`.
pub const JAWS_FIRST: usize = 2;

/// The answers for one state of the form: what they were worked out from, and each fixture
/// use's versions (by use id).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct JawCache {
    key: String,
    versions: HashMap<String, Result<JawVersions, String>>,
}

impl JawCache {
    /// The versions of fixture use `use_id`, as last worked out.
    pub fn of(&self, use_id: &str) -> Option<&Result<JawVersions, String>> {
        self.versions.get(use_id)
    }
}

/// Works out again, when the form or the design changed, the jaw versions of every fixture use
/// that has any. `params` are the setup form's parameters as Save would send them; with none
/// (a field can't be read yet) the last answers stay.
pub fn refresh(app: &SolveApp, f: &mut WorkholdingFields, params: Option<&Value>) {
    let Some(params) = params else { return };
    if !f.uses.iter().any(|u| !u.def.jaw_sets.is_empty()) {
        f.jaws = JawCache::default();
        return;
    }
    let key = format!("{}:{}:{params}", app.session.uid, app.session.doc_revision());
    if f.jaws.key == key {
        return;
    }
    let mut versions = HashMap::new();
    for u in f.uses.iter().filter(|u| !u.def.jaw_sets.is_empty()) {
        let id = u.use_id().to_string();
        versions.insert(id.clone(), jaw_versions(&app.session, params, &id));
    }
    f.jaws = JawCache { key, versions };
}

/// The Jaws row of fixture use `u`: the picture cards. A click picks one. `folder` is the fixture
/// library folder the pictures are read from.
pub fn cards(ui: &mut egui::Ui, folder: &str, u: &mut UseFields, versions: Option<&Result<JawVersions, String>>) {
    let found = versions.and_then(|r| r.as_ref().ok());
    ui_kit::text(ui, tr!("ui.cam.fix_jaws"), ui_kit::Text::Inline);
    let auto = match found.and_then(|v| v.picked_auto.as_deref()) {
        Some(set) => tr!("ui.cam.fix_jaws_auto_picks", set = set).to_string(),
        None => tr!("ui.cam.fix_jaws_auto_plain").to_string(),
    };
    let key = |n: &str| format!("cam_fix_jaws:{}:{n}", u.use_id());
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        let auto_set = found.and_then(|v| v.picked_auto.clone());
        let auto_picture = picture(ui.ctx(), folder, &u.def, auto_set.as_deref());
        let r = ui_kit::thumbnail_choice(
            ui,
            &key("auto"),
            &auto,
            ui_kit::ThumbnailChoice { texture: auto_picture, selected: u.jaw_set == JAWS_AUTO, ..Default::default() },
        );
        solidcraft_ui_registry::publish_handle(&format!("cam:jaws:{}:auto", u.use_id()), r.rect.center());
        if r.clicked() {
            clicked = Some(JAWS_AUTO);
        }
        let plain = picture(ui.ctx(), folder, &u.def, None);
        let r = ui_kit::thumbnail_choice(
            ui,
            &key("plain"),
            tr!("ui.cam.fix_jaws_plain"),
            ui_kit::ThumbnailChoice { texture: plain, selected: u.jaw_set == JAWS_PLAIN, ..Default::default() },
        )
        .on_hover_text(tr!("ui.cam.fix_jaws_plain_tip"));
        solidcraft_ui_registry::publish_handle(&format!("cam:jaws:{}:plain", u.use_id()), r.rect.center());
        if r.clicked() {
            clicked = Some(JAWS_PLAIN);
        }
        for (i, set) in u.def.jaw_sets.iter().enumerate() {
            let answer = found.and_then(|v| v.versions.iter().find(|x| x.name == set.name));
            let fits = answer.is_none_or(|a| a.fits);
            let texture = picture(ui.ctx(), folder, &u.def, Some(&set.name));
            let mut r = ui_kit::thumbnail_choice(
                ui,
                &key(&set.name),
                &set.name,
                ui_kit::ThumbnailChoice { texture, selected: u.jaw_set == JAWS_FIRST + i, modified: !fits, ..Default::default() },
            );
            if let Some(why) = answer.and_then(|a| a.why.as_deref()) {
                r = r.on_hover_text(tr!("ui.cam.fix_jaws_does_not_fit", why = why));
            }
            solidcraft_ui_registry::publish_handle(&format!("cam:jaws:{}:{}", u.use_id(), set.name), r.rect.center());
            if r.clicked() {
                clicked = Some(JAWS_FIRST + i);
            }
        }
    });
    if let Some(Err(e)) = versions {
        ui_kit::text(ui, e, ui_kit::Text::Note("cam_fix_jaws_error"));
    }
    if let Some(k) = clicked {
        u.jaw_set = k;
    }
}

/// A card's picture, by its key.
enum Picture {
    /// Being made on its thread.
    Working,
    /// Made: its pixels, waiting to go to the GPU (`None`: nothing to draw).
    Pixels(Option<egui::ColorImage>),
    /// On the GPU (`None`: nothing to draw).
    Shown(Option<egui::TextureHandle>),
}

/// Every card picture made or being made, by [`picture_key`] and library folder.
static PICTURES: Mutex<Option<HashMap<String, Picture>>> = Mutex::new(None);

/// Whether a picture is being made now: one at a time, so a vise with many versions doesn't read
/// its models on many threads at once; the next one starts on a later frame.
static MAKING: AtomicBool = AtomicBool::new(false);

/// The texture of the card picture of `def` with jaw set `set` fitted (`None`: the jaws the model
/// shows), started on a thread when it is not made yet; `None` until it is, and for a picture
/// that has nothing to draw.
fn picture(ctx: &egui::Context, folder: &str, def: &FixtureDef, set: Option<&str>) -> Option<egui::TextureId> {
    if folder.is_empty() {
        return None;
    }
    let key = format!("{folder}\n{}", picture_key(def, set));
    let mut all = PICTURES.lock().ok()?;
    let all = all.get_or_insert_with(HashMap::new);
    match all.get_mut(&key) {
        Some(Picture::Shown(t)) => return t.as_ref().map(egui::TextureHandle::id),
        Some(Picture::Working) => return None,
        Some(p @ Picture::Pixels(_)) => {
            let Picture::Pixels(pixels) = std::mem::replace(p, Picture::Shown(None)) else { return None };
            let texture = pixels.map(|img| ctx.load_texture(format!("cam_jaws:{key}"), img, egui::TextureOptions::LINEAR));
            let id = texture.as_ref().map(egui::TextureHandle::id);
            *p = Picture::Shown(texture);
            return id;
        }
        None => {}
    }
    if MAKING.swap(true, Ordering::AcqRel) {
        return None;
    }
    all.insert(key.clone(), Picture::Working);
    let (dir, def, set) = (PathBuf::from(folder), def.clone(), set.map(str::to_string));
    let work = move || {
        let png = jaw_version_picture(&dir, &def, set.as_deref()).ok().flatten();
        png.and_then(|b| decode(&b))
    };
    let store = move |pixels: Option<egui::ColorImage>| {
        if let Ok(mut all) = PICTURES.lock()
            && let Some(all) = all.as_mut()
        {
            all.insert(key, Picture::Pixels(pixels));
        }
        MAKING.store(false, Ordering::Release);
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new().name("jaw version picture".into()).spawn(move || {
            store(work());
            ctx.request_repaint();
        });
        if spawned.is_err() {
            MAKING.store(false, Ordering::Release);
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        drop(all);
        store(work());
        ctx.request_repaint();
    }
    None
}

/// A PNG's pixels; `None` when it can't be read.
fn decode(png: &[u8]) -> Option<egui::ColorImage> {
    let rgba = image::load_from_memory(png).ok()?.into_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
}
