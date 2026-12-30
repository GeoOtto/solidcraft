//! The toolpaths kept in the job file, so that a job opened again is ready to simulate and post
//! without making them again.
//!
//! They lie beside the design, in its plugin data under the reserved id [`STORE`], and nothing of
//! the design itself says they are there: a version that doesn't know them opens the job as before
//! and saves them back as they came. `index.json` lists them ([`Saved`]); each toolpath is a file of
//! its own, named by the SHA-256 of what it holds.
//!
//! Nothing here is trusted: a toolpath is taken only when everything it was made from has the very
//! print it had then ([`made_from`]), the toolpaths before it that it reads are the very ones it was
//! made after, and its file is what its name says. For anything in doubt it is made again.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::hash::{BuildHasher, Hash, Hasher};
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use solidcraft_doc::Document;
use solidcraft_doc::manufacture::model::{Operation, Toolpath};
use solidcraft_doc::manufacture_locked::sha256_hex;
use solidcraft_doc::plugin_data::{BLOBS, MAX_FILES};
use solidcraft_kernel::Body;

use super::manufacture_packed::{pack, unpack};
use super::manufacture_shape_print::shape_print;
use crate::{ModelState, Session};

/// The reserved plugin-data id the toolpaths are kept under. No plugin may use it.
pub(crate) const STORE: &str = "cam-made";
const INDEX: &str = "cam-made/index.json";
/// How they are kept. Another way gets another number, and is left alone here.
const FORMAT: u32 = 1;
/// The most kept in one file, all together, as they are read back: half of what a design file may
/// hold, so that they never leave the design itself without room. 128 MB unless a person raised it,
/// some two million moves. Past it the longest are made again on opening, and saving says which.
fn most_bytes() -> usize {
    #[cfg(test)]
    if let Some(most) = tests::MOST.get() {
        return most;
    }
    solidcraft_io::limits::max_design_bytes() / 2
}

/// The build of Millmold that is running. A toolpath another one made opens out of date: what makes
/// toolpaths changes from build to build, and not each change has a name (Verify Vera, 2026-12-30).
/// A program that doesn't know its own build takes only what it made itself.
fn build() -> &'static str {
    #[cfg(test)]
    if let Some(build) = tests::BUILD.get() {
        return build;
    }
    static BUILD: LazyLock<String> = LazyLock::new(|| match solidcraft_io::source_commit() {
        "unknown" => format!("unknown {:016x}", std::hash::RandomState::new().hash_one(std::process::id())),
        commit => commit.to_string(),
    });
    &BUILD
}

thread_local! {
    /// The toolpaths the save on this thread had no room for, by name ([`no_room`]).
    static NO_ROOM: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// What saving says when the file had no room for every toolpath made.
pub(crate) fn no_room() -> Option<String> {
    let names = NO_ROOM.take();
    let them = if names.len() == 1 { "it is" } else { "they are" };
    (!names.is_empty()).then(|| format!("no room in the file for the toolpath of {}: {them} made again when the job is opened", names.join(", ")))
}

#[derive(Default, Serialize, Deserialize)]
struct Index {
    format: u32,
    toolpaths: Vec<Saved>,
}

/// One toolpath: what it is of, where it is, and what it was made from.
#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    operation: String,
    /// The SHA-256 of its file, which is its name.
    moves: String,
    /// [`made_from`].
    from: String,
    /// The bodies it was made from, each with the print of its shape.
    bodies: Vec<(String, String)>,
    /// What its picks named on them ([`super::manufacture_same_part::Picks::print`]).
    picks: String,
    /// The toolpaths before it that it reads ([`earlier`]), each with its own `moves` then: it cuts
    /// what those left.
    after: Vec<(String, String)>,
}

impl Saved {
    /// Whether every toolpath it was made after is the one `moves` gives for that operation.
    fn follows<'a>(&self, moves: impl Fn(&str) -> Option<&'a str>) -> bool {
        self.after.iter().all(|(op, was)| moves(op) == Some(was.as_str()))
    }
}

fn is_ours(key: &str) -> bool {
    key.split_once('/').is_some_and(|(id, _)| id == STORE)
}

fn file_of(moves: &str) -> String {
    format!("{STORE}/{BLOBS}{moves}")
}

fn index_of(doc: &Document) -> Vec<Saved> {
    let index: Option<Index> = doc.plugin_data.get(INDEX).and_then(|b| serde_json::from_slice(b).ok());
    index.filter(|i| i.format == FORMAT).map(|i| i.toolpaths).unwrap_or_default()
}

/// A hash that is the same in every run of the app and on every computer.
#[derive(Default)]
struct Lasting(Sha256);

impl Hasher for Lasting {
    fn write(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    fn write_usize(&mut self, i: usize) {
        self.0.update((i as u64).to_le_bytes());
    }

    fn finish(&self) -> u64 {
        self.0.clone().finalize().iter().take(8).fold(0, |n, b| n << 8 | u64::from(*b))
    }
}

/// The operations whose toolpaths operation `op_id`'s goes by, sorted: those before it that it
/// takes its stock from. What is read from the design itself (typed by hand, imported) is in the
/// design's own print.
fn earlier(s: &Session, op_id: &str) -> Option<Vec<String>> {
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(op_id)?;
    let read = super::manufacture_toolpath::read_for(mfg, si, oi).1;
    let made = |o: &&&Operation| o.id != op_id && !o.suppressed && !super::manufacture_toolpath::is_in_the_design(o);
    let ids: BTreeSet<&str> = read.iter().filter(made).map(|o| o.id.as_str()).collect();
    Some(ids.into_iter().map(str::to_string).collect())
}

/// The print of all that operation `op_id`'s toolpath is made from but the bodies: what tells one
/// kept in this run from one out of date ([`super::manufacture_toolpath::feed_key`]), the build that
/// made it, and the fixes that its kind and those of the toolpaths it reads have in this version.
/// `None` where a fixture's file can't be read: that is no print of anything.
fn made_from(s: &Session, op_id: &str) -> Option<String> {
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(op_id)?;
    let (setups, operations) = super::manufacture_toolpath::read_for(mfg, si, oi);
    let mut h = Lasting::default();
    build().hash(&mut h);
    for op in &operations {
        super::manufacture_posted_from::fixes_of(op).hash(&mut h);
    }
    let files = super::manufacture_fixture_files::stamps_now(s);
    if let Some(files) = files.as_deref() {
        // Jaws the vise has and that aren't on it are read by nothing: with the folder out of reach
        // the design doesn't hold their file, and the toolpath is as good.
        for setup in &setups {
            let setup = &*super::manufacture_stock_joint::follow(s, setup);
            let mut used = super::manufacture_fixture_keepout::models_used(setup, None).into_iter();
            if used.any(|m| super::manufacture_new_plate::is_a_file(m) && files.told(&m.path).is_none()) {
                return None;
            }
        }
    }
    super::manufacture_toolpath::feed_key(s, mfg, op_id, (true, true), files.as_deref(), &mut h)?.hash(&mut h);
    Some(h.0.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn picks_print(s: &Session, st: &ModelState, op_id: &str, bodies: &[(String, String)]) -> Option<String> {
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(op_id)?;
    let (setups, operations) = super::manufacture_toolpath::read_for(mfg, si, oi);
    Some(super::manufacture_same_part::Picks::named(st, &setups, &operations, bodies.iter().map(|(n, _)| n.as_str())).print())
}

/// `design`, the file's copy of the design of `s`, with the toolpaths that are current now. One that
/// isn't keeps what the file had for it: Undo may bring that back, and opening tells whether it still
/// holds. Reads the shapes of bodies and packs the moves: not for the window's own thread.
pub(crate) fn kept_in(s: &Session, design: &mut Cow<'_, Document>) {
    NO_ROOM.take();
    if s.doc.manufacture.setups.is_empty() && !s.doc.plugin_data.keys().any(|k| is_ours(k)) {
        return;
    }
    let mut before: Vec<Saved> = index_of(&s.doc);
    before.retain(|b| s.doc.manufacture.find_operation(&b.operation).is_some() && s.doc.plugin_data.contains_key(&file_of(&b.moves)));
    let mut now: Vec<(Saved, Vec<u8>)> = Vec::new();
    if let Ok(st) = s.world_state() {
        for (op, raw, bodies) in super::manufacture_toolpath::made_for_saving(s, &st) {
            if let Some(saved) = keep(s, &st, &op, &raw, &bodies) {
                before.retain(|b| b.operation != op);
                now.push(saved);
            }
        }
        // Each is current, and so made after the others as they are now.
        let moves: BTreeMap<String, String> = now.iter().map(|(saved, _)| (saved.operation.clone(), saved.moves.clone())).collect();
        now.retain_mut(|(saved, _)| {
            let Some(ops) = earlier(s, &saved.operation) else { return false };
            let after = ops.into_iter().map(|op| moves.get(&op).map(|m| (op, m.clone()))).collect::<Option<Vec<_>>>();
            after.map(|after| saved.after = after).is_some()
        });
    }
    let old = before.into_iter().filter_map(|b| s.doc.plugin_data.get(&file_of(&b.moves)).map(|bytes| (b.clone(), bytes.to_vec())));
    let mut all: Vec<(Saved, Vec<u8>)> = now.into_iter().chain(old).collect();
    // One made after a toolpath that isn't kept with it would not be taken.
    only_with_theirs(&mut all);
    // The short ones first where they don't all fit.
    all.sort_by(|(a, x), (b, y)| x.len().cmp(&y.len()).then_with(|| a.operation.cmp(&b.operation)));
    let could: Vec<String> = all.iter().map(|(saved, _)| saved.operation.clone()).collect();
    let others = s.doc.plugin_data.keys().filter(|k| !is_ours(k)).count();
    all.truncate(MAX_FILES.saturating_sub(others + 1));
    let mut room = most_bytes();
    all.retain(|(_, bytes)| match room.checked_sub(bytes.len()) {
        Some(left) => {
            room = left;
            true
        }
        None => false,
    });
    only_with_theirs(&mut all);
    let left_out = could.iter().filter(|op| !all.iter().any(|(saved, _)| saved.operation == **op));
    let name = |op: &String| s.doc.manufacture.find_operation(op).map(|(si, oi)| s.doc.manufacture.setups[si].operations[oi].name.clone());
    NO_ROOM.set(left_out.filter_map(name).collect());
    let mut files = BTreeMap::new();
    let toolpaths: Vec<Saved> = all.iter().map(|(saved, _)| saved.clone()).collect();
    if !toolpaths.is_empty()
        && let Ok(index) = serde_json::to_vec(&Index { format: FORMAT, toolpaths })
    {
        files.insert(INDEX.to_string(), index);
        files.extend(all.into_iter().map(|(saved, bytes)| (file_of(&saved.moves), bytes)));
    }
    let same = files.iter().all(|(k, bytes)| design.plugin_data.get(k).is_some_and(|b| b.as_bytes() == bytes.as_slice()))
        && design.plugin_data.keys().filter(|k| is_ours(k)).all(|k| files.contains_key(k));
    if !same {
        let data = &mut design.to_mut().plugin_data;
        data.retain(|k, _| !is_ours(k));
        data.extend(files.into_iter().map(|(k, bytes)| (k, bytes.into())));
    }
}

/// `all` without those made after a toolpath that isn't in it as it was then.
fn only_with_theirs(all: &mut Vec<(Saved, Vec<u8>)>) {
    loop {
        let moves: BTreeMap<String, String> = all.iter().map(|(saved, _)| (saved.operation.clone(), saved.moves.clone())).collect();
        let before = all.len();
        all.retain(|(saved, _)| saved.follows(|op| moves.get(op).map(String::as_str)));
        if all.len() == before {
            return;
        }
    }
}

/// `design` without them: a file that has no room for them, plain JSON, is written as if none were made.
pub(crate) fn left_out_of(design: &mut Cow<'_, Document>) {
    NO_ROOM.take();
    if design.plugin_data.keys().any(|k| is_ours(k)) {
        design.to_mut().plugin_data.retain(|k, _| !is_ours(k));
    }
}

fn keep(s: &Session, st: &ModelState, op: &str, raw: &Toolpath, bodies: &[(String, Body)]) -> Option<(Saved, Vec<u8>)> {
    let from = made_from(s, op)?;
    let bodies = bodies.iter().map(|(n, b)| Some((n.clone(), shape_print(b)?))).collect::<Option<Vec<_>>>()?;
    let picks = picks_print(s, st, op, &bodies)?;
    let bytes = pack(raw)?;
    Some((Saved { operation: op.to_string(), moves: sha256_hex(&bytes), from, bodies, picks, after: Vec::new() }, bytes))
}

/// The toolpath the job file kept for operation `op_id`, with the bodies it was made from, when all
/// it was made from is the same now. Reads the shapes of bodies: not for the window's own thread.
pub(super) fn saved(s: &Session, st: &ModelState, op_id: &str) -> Option<(Toolpath, Vec<(String, Body)>)> {
    let index = index_of(&s.doc);
    let saved = index.iter().find(|x| x.operation == op_id)?;
    if made_from(s, op_id)? != saved.from || !saved.after.iter().map(|(op, _)| op).eq(earlier(s, op_id)?.iter()) {
        return None;
    }
    if !saved.follows(|op| index.iter().find(|x| x.operation == op).map(|x| x.moves.as_str())) {
        return None;
    }
    let mut bodies = Vec::with_capacity(saved.bodies.len());
    for (name, print) in &saved.bodies {
        let body = &st.body(name)?.body;
        if shape_print(body).as_ref() != Some(print) {
            return None;
        }
        bodies.push((name.clone(), body.clone()));
    }
    if picks_print(s, st, op_id, &saved.bodies)? != saved.picks {
        return None;
    }
    let bytes = s.doc.plugin_data.get(&file_of(&saved.moves))?;
    if sha256_hex(bytes) != saved.moves {
        return None;
    }
    Some((unpack(bytes)?, bodies))
}

/// Takes the job file's toolpaths in hand beside the window, making none: what a job just opened needs
/// with live updates off (with them on, making what is missing takes them by itself).
pub struct TakeUp {
    session: Session,
    operations: Vec<String>,
}

/// [`TakeUp`] for `s`; `None` when its file keeps none that isn't in hand.
pub fn begin_take_up(s: &Session) -> Option<TakeUp> {
    let missing = super::manufacture_toolpath::operations_without_toolpath(s);
    let operations: Vec<String> = index_of(&s.doc).into_iter().map(|x| x.operation).filter(|op| missing.contains(op)).collect();
    (!operations.is_empty()).then(|| TakeUp { session: s.scratch(), operations })
}

impl TakeUp {
    /// Takes those that still hold; the rest are out of date.
    pub fn run(self) {
        let Ok(st) = self.session.world_state() else { return };
        for op in &self.operations {
            super::manufacture_toolpath::take_saved(&self.session, &st, op);
        }
    }
}

#[cfg(test)]
#[path = "manufacture_saved_toolpaths_tests.rs"]
mod tests;
