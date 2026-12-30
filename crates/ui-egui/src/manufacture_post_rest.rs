//! Posting a part of a setup while the rest is programmed: the rough goes to the machine, and the
//! toolpaths made while it runs are posted as a try of their own (Post the Rest), or one or a few
//! of them (Post Just This One). The file that may be running is never written again by itself
//! (George, 2026-12-27).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use serde_json::json;
use solidcraft_engine::cmd::manufacture_nc_program::first_program;
use solidcraft_engine::cmd::manufacture_try_files::{InFolder, by_hand, next_name, short_name, try_letter};
use solidcraft_engine::doc::manufacture::model::Operation;
use solidcraft_engine::doc::manufacture_program::NcProgram;

use crate::manufacture_nc_program::{ProgramForm, find, first_asked};
use crate::ui_kit::Item;
use crate::{SolveApp, manufacture_post_where as post_where, tr};

/// Which toolpaths of a setup are posted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// The ones no program has yet, as a try.
    Rest,
    /// All of them, as the setup's program.
    Whole,
    /// Only these, by id, as a try.
    Only(Vec<String>),
    /// This one, by id, and every one below it, as a try: the part a stopped program left on the
    /// machine goes on there.
    From(String),
}

/// What a press of Post does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Press {
    /// It asks which toolpaths, in a menu.
    Asks,
    /// Every toolpath went out in a try: the whole setup, as one program.
    Whole,
    /// The setup's program again, or its form.
    Again,
}

fn its<'a>(app: &'a SolveApp, setup: &'a str) -> impl Iterator<Item = &'a NcProgram> {
    app.session.doc.manufacture.nc_programs.iter().filter(move |p| p.setup == setup)
}

/// `setup`'s toolpaths that cut.
fn cutting<'a>(app: &'a SolveApp, setup: &str) -> impl Iterator<Item = &'a Operation> {
    app.session.doc.manufacture.setup(setup).into_iter().flat_map(|s| &s.operations).filter(|o| !o.suppressed)
}

/// Whether `program` has all of its setup's toolpaths.
pub(crate) fn holds_all(app: &SolveApp, program: &NcProgram) -> bool {
    cutting(app, &program.setup).all(|o| program.takes(&o.id))
}

/// The toolpaths of `setup` that none of its programs has: made since they were posted, or left out.
pub(crate) fn new_toolpaths(app: &SolveApp, setup: &str) -> Vec<String> {
    cutting(app, setup).filter(|o| !its(app, setup).any(|p| p.takes(&o.id))).map(|o| o.id.clone()).collect()
}

/// The folder picked for one of `setup`'s programs; with no job's folder, also the one Save As
/// put its first program in.
fn typed_folder(app: &SolveApp, setup: &str) -> Option<String> {
    let picked = its(app, setup).find_map(|p| p.folder.clone());
    let saved = || its(app, setup).find_map(post_where::posted_folder).map(|d| d.to_string_lossy().into_owned());
    picked.or_else(|| app.session.cam_job.sheet_folder.is_none().then(saved).flatten())
}

/// The folder `setup`'s tries go to; with none they have no name.
fn folder(app: &SolveApp, setup: &str) -> Option<String> {
    typed_folder(app, setup).or_else(|| first_program(&app.session, setup).folder).filter(|_| can_have_tries(app, setup))
}

/// Whether a part of `setup` can be posted as a try: they are named by what is in the folder.
pub(crate) fn can_have_tries(app: &SolveApp, setup: &str) -> bool {
    app.session.cam_job.sheet_folder.is_some() || typed_folder(app, setup).is_some()
}

/// What Post does for `setup` now. One saved and not posted yet goes first.
pub(crate) fn press(app: &SolveApp, setup: &str) -> Press {
    if !can_have_tries(app, setup) || its(app, setup).next().is_none() || its(app, setup).any(|p| p.last_post.is_none()) {
        return Press::Again;
    }
    if !new_toolpaths(app, setup).is_empty() {
        return Press::Asks;
    }
    let tries = its(app, setup).filter(|p| p.try_as.is_some()).count();
    if tries == 0 || its(app, setup).any(|p| holds_all(app, p)) {
        return Press::Again;
    }
    // One that went out as the setup's program holds a part of it: only asked is it written over.
    if tries == its(app, setup).count() { Press::Whole } else { Press::Asks }
}

/// The menu under Post for `setup`, while it [asks](Press::Asks): with a name beside each once the
/// folder is read, and the `picked` program again when one is.
pub(crate) fn menu(app: &mut SolveApp, ctx: &egui::Context, setup: &str, picked: Option<&str>) -> Vec<Item> {
    let mut items = Vec::new();
    let new = new_toolpaths(app, setup);
    if !new.is_empty() {
        let letter = letter_of(app, setup, &new);
        let name = next_short(app, ctx, setup, Some(letter));
        items.push(Item::action("cam:post_rest", tr!("ui.cam.nc.post_rest"), "cam_program").key(&name).off_because(not_here(app, setup)));
    }
    items.push(Item::action("cam:post_whole", tr!("ui.cam.nc.post_whole"), "cam_post").key(&next_short(app, ctx, setup, None)));
    if let Some(last) = picked.and_then(|id| find(app, id)).filter(|p| p.setup == setup).and_then(|p| p.last_post.as_ref()) {
        items.push(Item::action("cam:post_again", &tr!("ui.cam.nc.post_again", name = &short_name(&last.name)), "cam_generate"));
    }
    items
}

/// The item on a toolpath's menu that posts it, or the ones picked with it.
pub(crate) fn only_item(app: &mut SolveApp, ctx: &egui::Context, setup: &str, operations: &[String]) -> Item {
    let can = crate::manufacture_actions::can_post(app, setup)
        && can_have_tries(app, setup)
        && cutting(app, setup).any(|o| operations.contains(&o.id))
        && operations.iter().all(|id| app.session.doc.manufacture.setup(setup).is_some_and(|s| s.operations.iter().any(|o| o.id == *id)));
    let label = if operations.len() == 1 {
        tr!("ui.cam.nc.post_only").to_string()
    } else {
        tr!("ui.cam.nc.post_only_several", count = &operations.len().to_string()).to_string()
    };
    let name = if can { next_short(app, ctx, setup, Some(letter_of(app, setup, operations))) } else { String::new() };
    Item::action("cam:post_only", &label, "cam_program").on(can).key(&name).off_because(not_here(app, setup).or_else(|| no_folder(app, setup)))
}

/// The item on a toolpath's menu that goes on from it with a part a stopped program left on the
/// machine. None on the first one, or with only lines typed by hand above it: that is the whole setup.
pub(crate) fn from_item(app: &mut SolveApp, ctx: &egui::Context, setup: &str, operation: &str) -> Option<Item> {
    let from = from_here(app, setup, operation);
    if from.is_empty() || cutting(app, setup).filter(|o| !by_hand(o)).all(|o| from.contains(&o.id)) {
        return None;
    }
    let can = crate::manufacture_actions::can_post(app, setup) && can_have_tries(app, setup);
    let name = if can { next_short(app, ctx, setup, Some(letter_of(app, setup, &from))) } else { String::new() };
    Some(
        Item::action("cam:post_from", tr!("ui.cam.nc.post_from"), "cam_program")
            .on(can)
            .key(&name)
            .off_because(not_here(app, setup).or_else(|| part_by_part(app, setup)).or_else(|| no_folder(app, setup))),
    )
}

/// Why a part of `setup` can't be posted by itself with nothing that says where its files go.
fn no_folder(app: &SolveApp, setup: &str) -> Option<String> {
    (!can_have_tries(app, setup)).then(|| tr!("ui.cam.nc.post_part_folder").to_string())
}

/// Why `setup` can't go on partway: stopped in one vise, the ones after it are still raw.
fn part_by_part(app: &SolveApp, setup: &str) -> Option<String> {
    let setup = app.session.doc.manufacture.setup(setup)?;
    solidcraft_engine::cmd::manufacture_try_files::by_part(setup).then(|| tr!("ui.cam.nc.post_from_by_part").to_string())
}

/// `operation` and the toolpaths of `setup` below it, those that cut; none when it doesn't.
fn from_here(app: &SolveApp, setup: &str, operation: &str) -> Vec<String> {
    cutting(app, setup).skip_while(|o| o.id != operation).map(|o| o.id.clone()).collect()
}

/// Why a part of `setup` can't be posted by itself on its machine: the Mazak post doesn't say yet
/// what has to run before it, or turn by an angle probed in another program.
fn not_here(app: &SolveApp, setup: &str) -> Option<String> {
    (crate::manufacture_actions::program_ext(app, setup) == "eia").then(|| tr!("ui.cam.nc.post_part_mazak").to_string())
}

fn letter_of(app: &SolveApp, setup: &str, operations: &[String]) -> char {
    try_letter(cutting(app, setup).filter(|o| operations.contains(&o.id)))
}

/// Posts `part` of `setup`: saved as a program, which is posted right away. Given back is the form
/// to open in place of that, and why.
pub(crate) fn post(app: &mut SolveApp, setup: &str, part: &Part) -> Option<(ProgramForm, Option<String>)> {
    let id = match save(app, setup, part) {
        Ok(id) => id,
        Err(why) => return Some((ProgramForm::first(app, setup), Some(why))),
    };
    let asked = first_asked(app, setup, Some(&id), Some(&id), None);
    if asked.is_none() {
        crate::manufacture_actions::post_program(app, &id, None);
    }
    asked
}

/// The saved program that posts `part` of `setup`: the one there is for the same toolpaths, which
/// then goes out as its next try, else a new one.
fn save(app: &mut SolveApp, setup: &str, part: &Part) -> Result<String, String> {
    let ids = match part {
        Part::Whole => None,
        Part::Rest => Some(new_toolpaths(app, setup)),
        Part::Only(ids) => Some(ids.clone()),
        Part::From(id) => Some(from_here(app, setup, id)),
    };
    let restart = matches!(part, Part::From(_));
    let (command, params) = match ids {
        None => {
            // The first of them that is no try is the setup's own; it takes what was made since.
            let all: Vec<&str> = app.session.doc.manufacture.setup(setup).into_iter().flat_map(|s| &s.operations).map(|o| o.id.as_str()).collect();
            let whole = || its(app, setup).filter(|p| p.try_as.is_none());
            match whole().find(|p| holds_all(app, p)).or_else(|| whole().next()) {
                Some(p) if holds_all(app, p) => return Ok(p.id.clone()),
                Some(p) => ("cam.program.update", json!({ "program": p.id, "operations": all })),
                None => ("cam.program.create", json!({ "setup": setup })),
            }
        }
        Some(ids) => {
            let same =
                |p: &&NcProgram| p.try_as.is_some() && p.restart == restart && cutting(app, setup).all(|o| p.takes(&o.id) == ids.contains(&o.id));
            if let Some(p) = its(app, setup).find(same) {
                return Ok(p.id.clone());
            }
            let letter = letter_of(app, setup, &ids).to_string();
            ("cam.program.create", json!({ "setup": setup, "operations": ids, "try_as": letter, "restart": restart }))
        }
    };
    let mut params = params;
    if command == "cam.program.create" {
        // The folder its first post went to: with no job behind it, nothing else says where.
        if let Some(folder) = typed_folder(app, setup) {
            params["folder"] = json!(folder);
        }
        // Where the setup's posts go was picked at its first one.
        let last = its(app, setup).last();
        for (key, to) in [("try_to", last.and_then(|p| p.try_to)), ("proven_to", last.and_then(|p| p.proven_to))] {
            if let Some(to) = to {
                params[key] = json!(to);
            }
        }
    }
    let made = app.run(command, params)?;
    made["program"].as_str().map(str::to_string).ok_or_else(|| tr!("ui.cam.no_setup").to_string())
}

/// The files the next names go by, read beside the window: the folder can be on a slow drive.
#[derive(Default)]
pub(crate) struct Names {
    of: PathBuf,
    read: Arc<OnceLock<Option<InFolder>>>,
    /// The one read before, whose names stay while it is read once more.
    last: Option<InFolder>,
    /// When they were last asked for, in the window's seconds; `None` before the first time.
    asked: Option<f64>,
}

/// Names not asked for this long are read again: the menu or form was closed meanwhile.
const CLOSED_FOR: f64 = 1.0;

impl Names {
    /// Something was posted: what was read doesn't hold any more.
    pub(crate) fn forget(&mut self) {
        *self = Names::default();
    }

    /// The files of `folder` as last read, which starts now when it was not, or not for a while.
    fn of(&mut self, ctx: &egui::Context, folder: &Path) -> Option<&InFolder> {
        let now = ctx.input(|i| i.time);
        let open = self.asked.is_some_and(|at| now - at < CLOSED_FOR);
        if self.of != folder {
            self.forget();
            self.of = folder.to_path_buf();
        }
        // One still being read is waited for: a drive that doesn't answer gets no second reader.
        let reading = self.asked.is_some() && self.read.get().is_none();
        if self.asked.is_none() || !open && !reading {
            self.last = self.read.get().cloned().flatten().or(self.last.take());
            self.read = Arc::default();
            start(ctx, folder, &self.read);
        }
        self.asked = Some(now);
        match self.read.get() {
            Some(read) => read.as_ref(),
            None => self.last.as_ref(),
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn start(ctx: &egui::Context, folder: &Path, into: &Arc<OnceLock<Option<InFolder>>>) {
    let (ctx, folder, slot) = (ctx.clone(), folder.to_path_buf(), into.clone());
    let started = std::thread::Builder::new().name("program folder".into()).spawn(move || {
        let _ = slot.set(InFolder::read(&folder).ok());
        ctx.request_repaint();
    });
    if started.is_err() {
        let _ = into.set(None);
    }
}

/// No threads and no drive in the browser.
#[cfg(target_arch = "wasm32")]
fn start(_: &egui::Context, _: &Path, into: &Arc<OnceLock<Option<InFolder>>>) {
    let _ = into.set(None);
}

/// The name the next post of `setup` gets, with the part's: a try of `letter`, or the setup's
/// program. `None` until its folder is read, and while it can't be.
pub(crate) fn next_full(app: &mut SolveApp, ctx: &egui::Context, setup: &str, letter: Option<char>, folder: &str) -> Option<String> {
    let SolveApp { session, manufacture_actions, .. } = app;
    next_name(session, setup, letter, manufacture_actions.names.of(ctx, Path::new(folder))?)
}

/// [`next_full`] without the part's number, in the setup's own folder: `OP50T1`, or nothing.
fn next_short(app: &mut SolveApp, ctx: &egui::Context, setup: &str, letter: Option<char>) -> String {
    let Some(folder) = folder(app, setup) else { return String::new() };
    next_full(app, ctx, setup, letter, &folder).map(|name| short_name(&name)).unwrap_or_default()
}

#[cfg(test)]
#[path = "manufacture_post_rest_tests.rs"]
mod tests;
