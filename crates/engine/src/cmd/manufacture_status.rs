//! What the design has for each toolpath, worked out in one walk of the store and read by all that
//! ask: the view, live updates, the check. What is being done about one (waiting, being made,
//! stopped) and what a check found in it are kept elsewhere; this is only what is there.
//!
//! There are two readings, apart by type. For drawing ([`statuses`]) the fixture files are taken
//! as held, so a window never waits for a drive. For posting ([`statuses_to_post`]) they are read
//! now, and nothing that writes a program can be handed the drawing one.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use super::*;

/// What the design has for one toolpath.
#[derive(Clone, Debug, PartialEq)]
pub enum Has {
    /// Suppressed: it is not in the program.
    Off,
    /// Never made in this session.
    None,
    /// Made, and nothing it was made from has changed since. `made`: which toolpath it is
    /// (another number each time it is made).
    Current { made: u64 },
    /// Made as the design is now, and nothing could be cut: why.
    Nothing { made: u64, why: Arc<FindingKind> },
    /// Something it was made from has changed. `last`: the one drawn faded meanwhile, while kept.
    OutOfDate { last: Option<u64> },
    /// Made, and let go of since to make room (only so many are kept), with nothing it was made
    /// from changed: made again when it is asked for, and no reason to make it by itself. On a job
    /// with more toolpaths than are kept each would push out the next for good.
    LetGo,
    /// A Manual NC entry: nothing is cut, so it is never what a setup waits for. `made`: once its
    /// lines for the program are.
    Entry { made: Option<u64> },
    /// Imported with its moves, which are never worked out here. `made`: once they are read.
    Locked { made: Option<u64> },
}

impl Has {
    /// The number of the toolpath it has as the design is now, one that cuts nothing included.
    pub fn made(&self) -> Option<u64> {
        match self {
            Has::Current { made } | Has::Nothing { made, .. } => Some(*made),
            Has::Entry { made } | Has::Locked { made } => *made,
            Has::Off | Has::None | Has::OutOfDate { .. } | Has::LetGo => None,
        }
    }

    /// Whether live updates have to make it.
    pub fn due(&self) -> bool {
        match self {
            Has::None | Has::OutOfDate { .. } => true,
            Has::Entry { made } | Has::Locked { made } => made.is_none(),
            Has::Off | Has::LetGo | Has::Current { .. } | Has::Nothing { .. } => false,
        }
    }
}

/// One toolpath of the program and what the design has for it.
#[derive(Clone, Debug)]
pub struct Status {
    pub operation: String,
    pub setup: String,
    pub has: Has,
}

/// Every toolpath of the program, in its order, as the design is now.
#[derive(Default)]
pub struct Statuses {
    list: Vec<Status>,
    current: Vec<ShownToolpath>,
    faded: Vec<ShownToolpath>,
    made: Vec<(String, Arc<Toolpath>)>,
}

impl Statuses {
    /// Each toolpath of the program, in its order.
    pub fn iter(&self) -> impl Iterator<Item = &Status> {
        self.list.iter()
    }

    /// What the design has for `operation`; `None` when it is not in the program.
    pub fn of(&self, operation: &str) -> Option<&Has> {
        self.list.iter().find(|o| o.operation == operation).map(|o| &o.has)
    }

    /// The current ones, to draw.
    pub fn current(&self) -> &[ShownToolpath] {
        &self.current
    }

    /// The toolpath the design has now for each operation, by its id.
    pub(in crate::cmd) fn made(&self) -> &[(String, Arc<Toolpath>)] {
        &self.made
    }

    /// The last one made of each that is out of date, drawn faded while its new one is made.
    /// One made for an open form's unsaved
    /// values is never among them: it was not the saved operation's.
    pub fn faded(&self) -> &[ShownToolpath] {
        &self.faded
    }
}

/// [`Statuses`] with the fixture files read for the design as it is now, for what is posted or
/// checked. There is no way from the drawing one to this.
pub struct ToPost(Arc<Statuses>);

impl ToPost {
    /// The toolpaths, as read.
    pub fn statuses(&self) -> &Statuses {
        &self.0
    }
}

/// The statuses for drawing: the fixture files as held. The same `Arc` is given until something it
/// was worked out from changes, so it is cheap to ask each frame.
pub fn statuses(s: &Session) -> Arc<Statuses> {
    of(s, &Files::held(s))
}

/// The statuses for posting: the fixture files read for the design as it is now. A Post, a Generate
/// and a Simulate read them again as they start (`manufacture_fixture_files::read_again`).
pub fn statuses_to_post(s: &Session) -> ToPost {
    ToPost(of(s, &Files::now(s)))
}

/// Statuses as last worked out for a design, with what they were worked out from.
struct Kept {
    session: u64,
    from: Checked,
    /// The store's count of changes then ([`STORE_CHANGES`]).
    store: u64,
    /// The fixture files had been read for the design as it was, not only held.
    read: bool,
    statuses: Arc<Statuses>,
}

/// The last ones worked out, the newest at the end.
static KEPT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

/// How many answers are kept, for every open design together: two readings of the fixture files each.
const MOST_KEPT: usize = 8;

fn kept() -> std::sync::MutexGuard<'static, Vec<Kept>> {
    KEPT.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Lets go of the statuses kept, with the paths they hold for drawing (a computer nearly out of
/// memory).
pub(super) fn forget() {
    kept().clear();
}

/// Lets go of the statuses of session `uid`, and of what is remembered of its toolpaths let go of,
/// with the bodies they were made from.
pub(super) fn design_closed(uid: u64) {
    kept().retain(|k| k.session != uid);
    let_go().retain(|w| w.session != uid);
}

/// Compares the design's bodies with those its kept toolpaths were made from, each pair once
/// ([`same_part`] remembers it), with the store free meanwhile.
fn compare_bodies(s: &Session, st: &ModelState) {
    let mut pairs: Vec<(Body, Body)> = Vec::new();
    for e in store().iter().filter(|e| e.session == s.uid) {
        for (name, was) in &e.bodies {
            let Some(is) = st.body(name).map(|b| &b.body).filter(|is| !is.same_shape(was)) else { continue };
            if !pairs.iter().any(|(a, b)| a.same_shape(is) && b.same_shape(was)) {
                pairs.push((is.clone(), was.clone()));
            }
        }
    }
    for (is, was) in &pairs {
        same_part(is, was);
    }
}

fn of(s: &Session, files: &Files) -> Arc<Statuses> {
    // The view asks in every frame, and a design without any must not have its bodies placed for
    // that (a dragged joint moves them on the GPU).
    if !has_toolpaths(s) {
        return Arc::default();
    }
    let changes = STORE_CHANGES.load(Ordering::Acquire);
    let same = |k: &&Kept| k.session == s.uid && k.store == changes && (k.read || !files.read) && k.from.holds(s, &files.stamps);
    if let Some(k) = kept().iter().find(same) {
        return k.statuses.clone();
    }
    let st = s.world_state().ok();
    // The keys before the store is held: a Generate holds it to keep what it made, and the window
    // waits for it.
    let asked: Vec<(&Operation, &str)> = s.doc.manufacture.setups.iter().flat_map(|su| su.operations.iter().map(|o| (o, su.id.as_str()))).collect();
    for (op, _) in asked.iter().filter(|(o, _)| !o.suppressed) {
        key_kept(s, &op.id, files);
    }
    // The bodies likewise, compared the first time they are others than those kept.
    if let Some(st) = &st {
        compare_bodies(s, st);
    }
    let from = Checked::now(s, files.stamps.clone());
    let (statuses, changes) = {
        let mut store = store();
        let changes = STORE_CHANGES.load(Ordering::Acquire);
        (walk(s, st.as_deref(), &asked, files, &mut store), changes)
    };
    let statuses = Arc::new(statuses);
    // One whose model isn't there yet, and a draft's own session, are asked afresh.
    if st.is_some() && !is_draft(s) {
        let mut kept = kept();
        kept.retain(|k| !(k.session == s.uid && (k.store != changes || same_files(&k.from.stamps, &from.stamps))));
        if kept.len() >= MOST_KEPT {
            kept.remove(0);
        }
        kept.push(Kept { session: s.uid, from, store: changes, read: files.read, statuses: statuses.clone() });
    }
    statuses
}

/// The one walk of the store: what it has for each of the operations `asked` about.
fn walk(s: &Session, st: Option<&ModelState>, asked: &[(&Operation, &str)], files: &Files, store: &mut [Entry]) -> Statuses {
    let mut out = Statuses::default();
    for (op, setup) in asked {
        let has = if op.suppressed {
            Has::Off
        } else {
            let mine = |e: &Entry| e.session == s.uid && e.operation == op.id;
            let now = store.iter_mut().filter(|e| mine(e)).find_map(|e| current(s, st, e, files).then_some(&*e));
            match now {
                Some(e) => {
                    out.current.push(shown_of(s, e));
                    out.made.push((op.id.clone(), e.toolpath.clone()));
                    has_now(op, e)
                }
                None => {
                    // A draft's is not the saved operation's.
                    let last = store.iter().filter(|e| mine(e) && !e.draft).max_by_key(|e| e.made);
                    out.faded.extend(last.map(|e| shown_of(s, e)));
                    match last {
                        _ if solidcraft_doc::manufacture::is_manual_nc(op) => Has::Entry { made: None },
                        _ if solidcraft_doc::manufacture_locked::locked_of(&op.kind).is_some() => Has::Locked { made: None },
                        Some(e) => Has::OutOfDate { last: Some(e.made) },
                        None => was_let_go(s, st, op, files),
                    }
                }
            }
        };
        out.list.push(Status { operation: op.id.clone(), setup: setup.to_string(), has });
    }
    out
}

/// What the design has in `e`, a toolpath of `op` made as the design is now.
fn has_now(op: &Operation, e: &Entry) -> Has {
    let made = e.made;
    if let Some(f) = e.toolpath.findings.iter().find(|f| matches!(f.kind, FindingKind::NotMade { .. })) {
        return Has::Nothing { made, why: Arc::new(f.kind.clone()) };
    }
    if solidcraft_doc::manufacture::is_manual_nc(op) {
        Has::Entry { made: Some(made) }
    } else if solidcraft_doc::manufacture_locked::locked_of(&op.kind).is_some() {
        Has::Locked { made: Some(made) }
    } else {
        Has::Current { made }
    }
}

/// What a toolpath let go of to make room for others was made from.
struct LetGoOf {
    session: u64,
    operation: String,
    setup: String,
    key: u64,
    edits: u64,
    bodies: Vec<(String, Body)>,
    picks: Picks,
}

/// The toolpaths let go of ([`make_room`]), the oldest first.
static LET_GO: Mutex<Vec<LetGoOf>> = Mutex::new(Vec::new());

/// How many of those are remembered; one forgotten reads as never made.
const MOST_LET_GO: usize = 4096;

fn let_go() -> std::sync::MutexGuard<'static, Vec<LetGoOf>> {
    LET_GO.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// An operation with nothing kept: let go of, or never made.
fn was_let_go(s: &Session, st: Option<&ModelState>, op: &Operation, files: &Files) -> Has {
    let list = let_go();
    let Some(was) = list.iter().find(|w| w.session == s.uid && w.operation == op.id) else { return Has::None };
    let key = key_kept(s, &op.id, files).is_some_and(|(k, setup)| k == was.key && setup == was.setup);
    if key && edits_of(s, &op.id) == Some(was.edits) && st.is_some_and(|st| bodies_unchanged(st, &was.bodies, &was.picks)) {
        Has::LetGo
    } else {
        Has::OutOfDate { last: None }
    }
}

/// The job file's toolpath for `op_id` no longer holds: out of date from here on, as one changed
/// since it was made, and not one never made.
pub(super) fn file_one_changed(s: &Session, op_id: &str) {
    let Some(edits) = edits_of(s, op_id) else { return };
    let mut list = let_go();
    list.retain(|w| !(w.session == s.uid && w.operation == op_id));
    if list.len() >= MOST_LET_GO {
        list.remove(0);
    }
    // Of no setup there is: nothing the design becomes makes it hold again.
    let (setup, key) = (String::new(), 0);
    list.push(LetGoOf { session: s.uid, operation: op_id.to_string(), setup, key, edits, bodies: Vec::new(), picks: Picks::default() });
    drop(list);
    STORE_CHANGES.fetch_add(1, Ordering::Release);
}

/// Makes room in the store for `op_id`'s new toolpath (`draft`: an open form's), at most `most`
/// kept: first the older ones of operations that have a newer one, then the oldest, which are
/// remembered as let go of. A form's is no newer one of the saved one, which is what Cancel goes
/// back to.
pub(super) fn make_room(store: &mut Vec<Entry>, session: u64, op_id: &str, draft: bool, most: usize) {
    let_go().retain(|w| !(w.session == session && w.operation == op_id));
    while store.len() >= most.max(1) {
        let newer = |i: usize, e: &Entry| {
            let takes_over = |by_draft: bool| e.draft || !by_draft;
            (e.session == session && e.operation == op_id && takes_over(draft))
                || store.iter().skip(i + 1).any(|o| o.session == e.session && o.operation == e.operation && takes_over(o.draft))
        };
        if let Some(i) = store.iter().enumerate().position(|(i, e)| newer(i, e)) {
            store.remove(i);
            continue;
        }
        let e = store.remove(0);
        if e.draft {
            continue;
        }
        let mut list = let_go();
        if list.len() >= MOST_LET_GO {
            list.remove(0);
        }
        list.push(LetGoOf {
            session: e.session,
            operation: e.operation,
            setup: e.setup,
            key: e.key,
            edits: e.edits,
            bodies: e.bodies,
            picks: e.picks,
        });
    }
}

/// What one toolpath is made from, as the design was when it was asked: another once its values, its
/// setup, its hand edits, the toolpaths it reads, a fixture or the model has changed. It says
/// whether a Stop, or a reason it couldn't be made, still holds. It is asked before the toolpath is
/// made, so which bodies it reads isn't known yet: any body changed counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MadeFrom {
    key: Option<(u64, String)>,
    own: Option<u64>,
    edits: Option<u64>,
    model: u64,
    off: bool,
}

impl MadeFrom {
    /// Whether the toolpath is suppressed.
    pub fn off(&self) -> bool {
        self.off
    }

    /// Whether the toolpath's own values, its tool, its setup, its hand edits and the model are the
    /// same in both, whatever it reads of other toolpaths.
    pub fn same_values(&self, other: &Self) -> bool {
        self.own.is_some() && (self.own, self.edits, self.model, self.off) == (other.own, other.edits, other.model, other.off)
    }
}

/// [`MadeFrom`] for each toolpath of the program, in its order.
pub type MadeFromAll = Vec<(String, MadeFrom)>;

/// [`MadeFrom`] for each toolpath as the design is now, by the fixture files as held. The same `Arc`
/// is given until the design, its model or those files change, so it is cheap to ask each frame.
pub fn made_from(s: &Session) -> Arc<MadeFromAll> {
    static LAST: Mutex<Vec<(u64, Checked, Arc<MadeFromAll>)>> = Mutex::new(Vec::new());
    if !has_toolpaths(s) {
        return Arc::default();
    }
    let files = Files::held(s);
    let last = || LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((.., all)) = last().iter().find(|(uid, from, _)| *uid == s.uid && from.holds(s, &files.stamps)) {
        return all.clone();
    }
    let model = model_number(s);
    let ops = s.doc.manufacture.setups.iter().flat_map(|su| &su.operations);
    let one =
        |o: &Operation| MadeFrom { key: key_kept(s, &o.id, &files), own: own_values(s, &o.id), edits: edits_of(s, &o.id), model, off: o.suppressed };
    let all: Arc<MadeFromAll> = Arc::new(ops.map(|o| (o.id.clone(), one(o))).collect());
    let mut last = last();
    last.retain(|(uid, ..)| *uid != s.uid);
    if last.len() >= MOST_KEPT {
        last.remove(0);
    }
    last.push((s.uid, Checked::now(s, files.stamps.clone()), all.clone()));
    all
}

/// A design's bodies as last numbered.
struct Numbered {
    session: u64,
    state: std::sync::Weak<ModelState>,
    bodies: Vec<(String, Body)>,
    number: u64,
}

/// The number of `s`'s bodies: the same while each is the same shape. A rebuild that gives the same
/// shapes, or a change to the document that touches none, keeps it.
fn model_number(s: &Session) -> u64 {
    static LAST: Mutex<(u64, Vec<Numbered>)> = Mutex::new((0, Vec::new()));
    let Ok(st) = s.world_state() else { return 0 };
    let mut last = LAST.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let (count, list) = &mut *last;
    let at = list.iter().position(|n| n.session == s.uid);
    if let Some(n) = at.and_then(|i| list.get(i)).filter(|n| std::ptr::eq(n.state.as_ptr(), Arc::as_ptr(&st))) {
        return n.number;
    }
    // A vise that is just as it came from the library is no news to a toolpath of another setup, nor is a
    // jaw that only moved in the design: what a toolpath reads of its own fixtures is in its key. One a
    // setup or toolpath names itself is: the plate that is the part of another setup.
    let mut fixtures = crate::cmd::manufacture_fixture_left_out::as_they_came(s);
    if !fixtures.is_empty() {
        for name in crate::cmd::manufacture_same_part::named_in(&s.doc.manufacture.setups) {
            fixtures.remove(&name);
        }
    }
    let news = st.bodies.iter().filter(|b| !fixtures.contains(&b.name));
    let bodies: Vec<(String, Body)> = news.map(|b| (b.name.clone(), b.body.clone())).collect();
    let was = at.map(|i| list.remove(i));
    let same = was.filter(|n| n.bodies.len() == bodies.len() && n.bodies.iter().zip(&bodies).all(|((a, x), (b, y))| a == b && same_part(x, y)));
    let number = same.map_or_else(
        || {
            *count += 1;
            *count
        },
        |n| n.number,
    );
    if list.len() >= MOST_KEPT {
        list.remove(0);
    }
    list.push(Numbered { session: s.uid, state: Arc::downgrade(&st), bodies, number });
    number
}

#[cfg(test)]
#[path = "manufacture_status_tests.rs"]
mod tests;
