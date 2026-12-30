//! Pictures of the fixture library's fixtures, for the lists they are picked from (George,
//! 2026-12-24: "I usually look at them by the picture, what they look like"): one fixture as its
//! model shows it, or a fixture saved from several standing as they were put together. Each is
//! drawn once and kept in the person's cache folder, so a list shows them at once the next time.
//! Read only: no design and no library changes. Slow the first time: call it off the window's
//! thread.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use solidcraft_doc::manufacture::model::{FixtureDef, Frame, Setup, Stock, Wcs, WorkOffset};

use super::manufacture_fixture_solids::sha256_hex;
use super::manufacture_fixture_view::shown_fixtures;
use super::manufacture_jaw_versions::{jaw_version_picture, picture_key};

/// Changes when the pictures are drawn another way, so the kept ones are drawn again.
const DRAWN: &str = "1";
/// The most a kept picture may hold.
const MAX_BYTES: u64 = 1 << 20;
/// A kept picture nobody looked at for this long goes.
const KEEP: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// Fixture `def` of the library `folder` as its model shows it, or with jaw set `jaws` on, as PNG.
/// `None` when its model can't be read or shows nothing.
pub fn fixture(folder: &Path, def: &FixtureDef, jaws: Option<&str>) -> Option<Vec<u8>> {
    let key = picture_key(def, jaws);
    kept(cache().as_deref(), &key, || jaw_version_picture(folder, def, jaws).ok().flatten())
}

/// Built fixture `id` of the library `folder`, its pieces as they stand on each other, as PNG.
/// `None` when a piece can't be read or placed: part of it would look like another fixture.
pub fn built(folder: &str, id: &str) -> Option<Vec<u8>> {
    let mut uses = super::manufacture_built_fixtures::pieces(folder, id).ok()?;
    // Its soft jaws as they come: there is no part here to cut them to.
    uses.iter_mut().for_each(|u| u.config.cut = None);
    let key = serde_json::to_string(&uses).ok()?;
    let first = uses.first_mut()?;
    // On the table, holding nothing: a picture of the fixture alone.
    first.idle = false;
    first.at = Some(Frame { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    let setup = Setup {
        id: "picture".into(),
        name: String::new(),
        op_number: None,
        machine: None,
        wcs: Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 },
        zero_from: None,
        made_by: None,
        offset_place: None,
        run_on: Vec::new(),
        run_order: Default::default(),
        // Vises stand open as far as a block of this size needs.
        stock: Stock::Box { min: [-50.0, -50.0, 0.0], max: [50.0, 50.0, 25.0], tenon: None },
        stock_rule: None,
        fixture_bodies: Vec::new(),
        workholding: uses,
        fixture_links: Vec::new(),
        stock_piece: None,
        stock_typed: None,
        copy_of: None,
        fixture_avoid: None,
        part_bodies: Vec::new(),
        operations: Vec::new(),
        material: None,
        material_text: None,
        findings: Vec::new(),
    };
    kept(cache().as_deref(), &key, || {
        let shown = shown_fixtures(&setup, Some(Path::new(folder)), None, &|| false).ok()?;
        if shown.cut_short || !shown.unchecked.is_empty() {
            return None;
        }
        let meshes = shown.meshes.into_iter().zip(shown.looks).map(|((_, mesh), look)| look.pictured(mesh)).collect();
        crate::thumbnail::encode(&crate::thumbnail::render_meshes(meshes, |_, _| true)?)
    })
}

/// Where the pictures are kept.
fn cache() -> Option<PathBuf> {
    // Tests never touch the person's own folder.
    if cfg!(test) { None } else { Some(crate::recovery::cache_dir()?.join("fixture-pictures")) }
}

/// The picture kept under `key` in `dir`, or drawn now and kept.
fn kept(dir: Option<&Path>, key: &str, draw: impl FnOnce() -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    let Some(dir) = dir else { return draw() };
    let name = sha256_hex(format!("{DRAWN}|{key}").as_bytes());
    let file = dir.join(format!("{name}.png"));
    if let Some(png) = crate::slicer_icon::read_capped(&file, MAX_BYTES).filter(|b| b.starts_with(b"\x89PNG")) {
        // One still looked at is not old: the sweep goes by this time.
        let _ = std::fs::File::options().write(true).open(&file).and_then(|f| f.set_modified(SystemTime::now()));
        return Some(png);
    }
    let png = draw()?;
    // Not kept is only drawn again. Written beside and renamed, so no reader meets half of one.
    let beside = dir.join(format!("{name}.{}.tmp", std::process::id()));
    if std::fs::create_dir_all(dir).is_ok() {
        // The browser has no folder to keep them in, and no sweep.
        #[cfg(not(target_arch = "wasm32"))]
        crate::slicer_files::sweep(dir, SystemTime::now(), KEEP);
        if std::fs::write(&beside, &png).and_then(|()| std::fs::rename(&beside, &file)).is_err() {
            let _ = std::fs::remove_file(&beside);
        }
    }
    Some(png)
}

#[cfg(test)]
#[path = "manufacture_fixture_pictures_tests.rs"]
mod tests;
