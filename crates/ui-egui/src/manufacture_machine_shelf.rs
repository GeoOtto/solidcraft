//! The shop's machine list as this PC has it: read from its folder beside the window, looked at
//! again now and then, and handed to the session the forms and commands ask. The folder is on a
//! shared drive that can be slow or away, so the window never waits for it, and the list read last
//! is kept on this PC for when it is.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use solidcraft_engine::cmd::manufacture_machine_library::{ShopList, file_in};

use crate::SolveApp;

/// The shop's own folder, used when Preferences has none and this PC reaches it.
const SHOP_FOLDER: &str = "K:\\Machines";
/// How old a reading may get before the folder is looked at again, beside the window.
const FRESH: Duration = Duration::from_secs(60);

/// What a look at the folder found.
#[derive(Clone, Default)]
struct Read {
    folder: String,
    list: Option<Arc<ShopList>>,
    /// Why the folder itself could not be read: `list` is then the copy kept on this PC.
    away: Option<String>,
    /// More is on its way: this is the copy kept on this PC, shown meanwhile.
    meanwhile: bool,
}

type Slot = Arc<Mutex<Option<Read>>>;

/// The list as shown now.
#[derive(Clone, Default)]
pub(crate) struct Shelf {
    /// The folder in Preferences it was read for.
    asked_for: String,
    /// The folder it is read from; empty for none.
    pub(crate) folder: String,
    list: Option<Arc<ShopList>>,
    /// Why the folder can't be read now.
    pub(crate) away: Option<String>,
    at: Option<web_time::Instant>,
    waiting: Option<Slot>,
}

impl Shelf {
    /// Whether the first reading is still on its way.
    pub(crate) fn reading(&self) -> bool {
        self.waiting.is_some() && self.at.is_none() && self.list.is_none()
    }
}

fn shelf_id() -> egui::Id {
    egui::Id::unique("sc_cam_machine_shelf")
}

pub(crate) fn shelf(ctx: &egui::Context) -> Shelf {
    ctx.data(|d| d.get_temp::<Shelf>(shelf_id())).unwrap_or_default()
}

fn put(ctx: &egui::Context, shelf: Shelf) {
    ctx.data_mut(|d| d.insert_temp(shelf_id(), shelf));
}

/// Each frame of Manufacture: takes what a look at the folder found, starts another when the last
/// one is old, and gives the session the list.
pub(crate) fn tick(app: &mut SolveApp, ctx: &egui::Context) {
    let mut shelf = shelf(ctx);
    let wanted = app.preferences.cam_machine_library.trim();
    let mut changed = false;
    if shelf.asked_for != wanted {
        shelf = Shelf { asked_for: wanted.to_string(), ..Shelf::default() };
        changed = true;
    }
    let found = shelf.waiting.as_ref().and_then(|slot| slot.lock().ok()?.take());
    if let Some(found) = found {
        if !found.meanwhile {
            (shelf.waiting, shelf.at) = (None, Some(web_time::Instant::now()));
        }
        // A list read before the drive went away stays rather than an older copy of it.
        if found.away.is_none() || shelf.list.is_none() {
            shelf.list = found.list;
        }
        (shelf.folder, shelf.away) = (found.folder, found.away);
        changed = true;
    }
    if shelf.waiting.is_none() && shelf.at.is_none_or(|at| at.elapsed() > FRESH) && (!wanted.is_empty() || has_shop_folder()) {
        shelf.waiting = Some(start(ctx, wanted.to_string()));
        changed = true;
    }
    let same = match (&app.session.cam_machines, &shelf.list) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
        (None, None) => true,
        _ => false,
    };
    if !same {
        app.session.cam_machines.clone_from(&shelf.list);
        crate::manufacture_tool_shelf::machines_are(shelf.list.as_ref());
    } else if let (Some(a), Some(b)) = (&app.session.cam_machines, &shelf.list)
        && !Arc::ptr_eq(a, b)
    {
        // Read again and unchanged: the one in use, so the two aren't compared whole each frame.
        shelf.list = Some(Arc::clone(a));
        changed = true;
    }
    if changed {
        put(ctx, shelf);
    }
}

/// The session's list was just read or saved by a command: it is the newest there is, also against
/// a look at the folder that began before it.
pub(crate) fn took(app: &SolveApp, ctx: &egui::Context) {
    let mut shelf = shelf(ctx);
    shelf.list.clone_from(&app.session.cam_machines);
    crate::manufacture_tool_shelf::machines_are(shelf.list.as_ref());
    (shelf.waiting, shelf.away, shelf.at) = (None, None, Some(web_time::Instant::now()));
    put(ctx, shelf);
}

/// Look at the folder now, whatever was read last.
pub(crate) fn look_again(ctx: &egui::Context) {
    let mut shelf = shelf(ctx);
    if shelf.waiting.is_none() {
        shelf.at = None;
        put(ctx, shelf);
    }
}

fn has_shop_folder() -> bool {
    cfg!(all(windows, feature = "shop-build"))
}

fn start(ctx: &egui::Context, wanted: String) -> Slot {
    let slot = Slot::default();
    let (theirs, wake, again) = (Arc::clone(&slot), ctx.clone(), wanted.clone());
    let kept = kept_path();
    let work = move |wanted: String| {
        let give = |read: Read| {
            if let Ok(mut slot) = theirs.lock() {
                *slot = Some(read);
            }
            wake.request_repaint();
        };
        look(&wanted, kept.as_deref(), &give);
    };
    let there = work.clone();
    if crate::worker::spawn("machine list", move || there(wanted)).is_err() {
        // No threads (the browser): there is no shop drive to wait for either.
        work(again);
    }
    slot
}

/// The copy kept on this PC first, then what the folder holds.
fn look(wanted: &str, kept: Option<&Path>, give: &dyn Fn(Read)) {
    let last = kept.and_then(kept_copy);
    let folder = if wanted.is_empty() { SHOP_FOLDER } else { wanted };
    let last = last.filter(|(of, _)| of == folder).map(|(_, list)| Arc::new(list));
    if last.is_some() {
        give(Read { folder: folder.to_string(), list: last.clone(), away: None, meanwhile: true });
    }
    let found = file_in(folder).and_then(|bytes| {
        let list = bytes.as_deref().map_or_else(|| Ok(ShopList::built_in()), ShopList::from_bytes)?;
        Ok((bytes, list))
    });
    give(match found {
        Ok((bytes, list)) => {
            if let Some(path) = kept {
                keep(path, folder, bytes.as_deref());
            }
            Read { folder: folder.to_string(), list: Some(Arc::new(list)), ..Read::default() }
        }
        // Never at the shop: this PC has the machines the app comes with, and nothing is wrong.
        Err(_) if wanted.is_empty() && last.is_none() => Read::default(),
        Err(why) => Read { folder: folder.to_string(), list: last, away: Some(why), meanwhile: false },
    });
}

/// Where the last list is kept on this PC; tests keep nothing in the user's folder.
fn kept_path() -> Option<std::path::PathBuf> {
    if cfg!(test) { None } else { Some(solidcraft_engine::recovery::cache_dir()?.join("cam-machines.json")) }
}

/// The folder the copy at `path` is of, and its list.
fn kept_copy(path: &Path) -> Option<(String, ShopList)> {
    let bytes = std::fs::read(path).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let list = match v["file"].as_str() {
        Some(text) => ShopList::from_bytes(text.as_bytes()).ok()?,
        None => ShopList::built_in(),
    };
    Some((v["folder"].as_str()?.to_string(), list))
}

fn keep(path: &Path, folder: &str, file: Option<&[u8]>) {
    let file = file.map(String::from_utf8_lossy);
    let text = serde_json::json!({ "folder": folder, "file": file }).to_string();
    if std::fs::read(path).is_ok_and(|was| was == text.as_bytes()) {
        return;
    }
    let made = path.parent().map_or(Ok(()), std::fs::create_dir_all);
    if let Err(e) = made.and_then(|()| solidcraft_engine::io::write_atomic(path, text.as_bytes(), false)) {
        log::warn!("the machine list could not be kept at {}: {e}", path.display());
    }
}

#[cfg(test)]
#[path = "manufacture_machine_shelf_tests.rs"]
mod tests;
