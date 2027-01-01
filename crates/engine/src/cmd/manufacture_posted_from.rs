//! What a posted program was made from, thing by thing, and which of them have changed since: a
//! design opened again has none of its toolpaths and none of the bodies they were made from, so
//! each is kept with the program as one number of a kind that never changes by itself.
//!
//! There is one list ([`Reads`]) of what a setup's toolpaths and their program read. What is posted
//! keeps it, what is looked at later is held against it, and `every_body_a_toolpath_reads_is_in_the_list`
//! holds the list against what each kind of toolpath really read.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use serde_json::Value;
use solidcraft_cam_sheet::filing::Spelled;
use solidcraft_cam_sheet::naming;
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{FixtureUse, Operation, Setup, Tool, Toolpath};
use solidcraft_doc::manufacture_program::{LastPost, NcProgram, PostedFrom};

use super::manufacture_fixture_files::{Stamps, models_of, stamps_now};
use super::manufacture_shape_print::{moves_print, shape_print, text_print};
use crate::Session;

/// The kinds of thing a program is made from, as [`PostedFrom::what`] has them.
mod what {
    pub const TOOLPATH: &str = "toolpath";
    pub const MOVES: &str = "moves";
    /// A toolpath of the setup that isn't in the program, which one in it goes by.
    pub const EARLIER: &str = "earlier";
    pub const ORDER: &str = "order";
    pub const TOOL: &str = "tool";
    pub const MACHINE: &str = "machine";
    pub const ZERO: &str = "zero";
    pub const STOCK: &str = "stock";
    pub const SETUP: &str = "setup";
    pub const FIXTURE: &str = "fixture";
    /// The model files of a library fixture; with no print where one can't be read, which tells nothing.
    pub const FIXTURE_FILES: &str = "fixture_files";
    pub const FIXTURE_BODY: &str = "fixture_body";
    pub const BODY: &str = "body";
    pub const SKETCH: &str = "sketch";
    pub const PICKS: &str = "picks";
    pub const BEFORE: &str = "before";
    /// As `FIXTURE_FILES`, of all the library fixtures of an earlier setup.
    pub const BEFORE_FILES: &str = "before_files";
    pub const FIXES: &str = "fixes";
}

/// Named fixes, by the kind of toolpath, that make one from before them not to be trusted: it could
/// have gouged, crashed or left stock. Whoever makes such a fix adds a name here for every kind it
/// touches, and never takes one away. A program posted from a toolpath without one says so.
const FIXES: &[(&str, &[&str])] = &[
    ("steep_shallow3d", &["last_pass_at_a_sharp_edge", "and_at_one_that_climbs"]),
    (
        "adaptive3d",
        &[
            "comes_in_past_the_holder",
            "tight_hole_all_round",
            "skin_over_the_flutes",
            "crumb_after_its_floor",
            "middle_of_a_near_ring",
            "skin_off_where_the_shank_goes",
            "radius_by_another_body",
        ],
    ),
    // A slot of the floor that runs out to the wall was left standing.
    ("pocket2d", &["slots_out_to_the_wall"]),
    ("adaptive2d", &["slots_out_to_the_wall", "tight_hole_all_round", "crumb_after_its_floor", "middle_of_a_near_ring"]),
    // A cutter with a corner radius left strips standing between its passes.
    ("face", &["flat_of_the_cutter"]),
    // A side, corner or angle of a changed stock was probed where it had been cut away.
    // So was the top a side skimmed in an earlier setup makes, with nothing said of it, and a clamp
    // or stock at another vise of the setup was not kept clear of.
    ("probe", &["side_of_a_changed_stock", "top_that_was_skimmed", "clear_in_every_vise"]),
];

/// The same for what writes the program itself.
const POST_FIXES: &[&str] = &["feed_at_every_start", "flat_plane_before_comp"];

/// Why a posted program is not what the design makes now.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Since {
    /// A toolpath, by its name.
    Toolpath(String),
    /// Which toolpaths are in it, or their order.
    Toolpaths,
    /// A tool, by its number.
    Tool(u32),
    Machine,
    Zero,
    Stock,
    Setup,
    /// What holds the part, by its name.
    Fixture(String),
    Part,
    Sketch,
    /// A setup its stock comes from, by its name.
    Before(String),
    /// Made before a fix in what makes it.
    Fix,
}

/// The toolpaths made as the design is now, by their operation.
type Made = [(String, Arc<Toolpath>)];

/// Everything setup `setup` (as its program posts it: only the program's own toolpaths) reads, each
/// with its print. The shapes of bodies are read here: not for the window's own thread.
struct Reads<'a> {
    s: &'a Session,
    st: &'a ModelState,
    setup: &'a Setup,
    files: Option<Arc<Stamps>>,
    out: Vec<PostedFrom>,
}

/// The list for a program just posted, with the moves `made` that went in it.
pub(super) fn posted_from(s: &Session, setup: &Setup, made: &Made) -> Vec<PostedFrom> {
    s.world_state().map(|st| reads(s, &st, setup, made)).unwrap_or_default()
}

fn reads(s: &Session, st: &ModelState, setup: &Setup, made: &Made) -> Vec<PostedFrom> {
    // Its vises where the points they are joined to are now, and its pieces that are components of
    // the design as they are there.
    let setup = &*super::manufacture_stock_joint::follow(s, setup);
    let mut r = Reads { s, st, setup, files: stamps_now(s), out: Vec::new() };
    r.toolpaths(made);
    r.setup();
    r.fixtures();
    r.bodies();
    r.before();
    r.out
}

/// The text of anything that can be written as JSON, every number exactly.
fn typed(value: &impl serde::Serialize) -> Option<String> {
    serde_json::to_vec(value).ok().map(|t| text_print(&t))
}

/// `tool` with only what it cuts with and what the program says of it: its library link and the copy
/// of its master there do neither.
fn as_cut(tool: &Tool) -> Tool {
    Tool { source: None, ..tool.clone() }
}

/// `op` as it reaches the program: how its feeds were found, what was picked to fill it and the math
/// typed in its boxes do not. The numbers that math gave are in it.
fn as_posted(op: &Operation) -> Operation {
    let mut op = op.clone();
    op.preset = None;
    op.feeds_source = Default::default();
    op.feeds_filled.clear();
    op.formulas.clear();
    op.auto.clear();
    op.same_size = None;
    op
}

/// `op` as what it leaves of the stock goes: speeds, feeds and its note leave the same.
fn as_cutting(op: &Operation) -> Operation {
    Operation { spindle_rpm: 0.0, cutting_feed: 0.0, plunge_feed: 0.0, note: String::new(), ..as_posted(op) }
}

/// The names of the fixes the toolpaths of `op`'s kind have in this version.
pub(super) fn fixes_of(op: &Operation) -> String {
    let kind = serde_json::to_value(&op.kind).ok();
    let named =
        kind.as_ref().and_then(|k| k.get("strategy").and_then(Value::as_str).or_else(|| k.get("kind").and_then(Value::as_str))).unwrap_or_default();
    FIXES.iter().filter(|(k, _)| *k == named).flat_map(|(_, names)| names.iter().copied()).collect::<Vec<_>>().join(",")
}

/// Every text in `v`.
fn texts(v: &Value, out: &mut BTreeSet<String>) {
    match v {
        Value::String(t) => {
            out.insert(t.clone());
        }
        Value::Array(items) => items.iter().for_each(|v| texts(v, out)),
        Value::Object(fields) => fields.values().for_each(|v| texts(v, out)),
        _ => {}
    }
}

/// The bodies `value` names, alone or as the owner of a face, edge or corner (`Body::name`), of
/// those `is` one.
fn bodies_named(value: &impl serde::Serialize, is: impl Fn(&str) -> bool) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    if let Ok(v) = serde_json::to_value(value) {
        texts(&v, &mut found);
    }
    let owners = found.iter().filter_map(|t| t.rsplit_once("::").map(|(of, _)| of.to_string())).collect::<Vec<_>>();
    found.into_iter().chain(owners).filter(|n| is(n)).collect()
}

/// `setup` without what holds it, its stock's own component and the setup it is a copy of: a fixture
/// is told by itself ([`uses_text`]), and the bodies of one that is a component of the design are not
/// among the bodies the setup names.
///
/// [`uses_text`]: super::manufacture_fixture_piece::uses_text
fn without_fixtures(setup: &Setup) -> Setup {
    Setup { workholding: Vec::new(), findings: Vec::new(), stock_piece: None, copy_of: None, ..setup.clone() }
}

/// A setup's own name: it holds no toolpath of this program and reads nothing.
fn bare(setup: &Setup) -> Setup {
    Setup { operations: Vec::new(), findings: Vec::new(), name: String::new(), ..setup.clone() }
}

impl Reads<'_> {
    fn add(&mut self, what: &str, id: impl Into<String>, print: Option<String>) {
        self.out.push(PostedFrom { what: what.to_string(), id: id.into(), print: print.unwrap_or_default() });
    }

    fn program(&self) -> &Manufacture {
        &self.s.doc.manufacture
    }

    fn toolpaths(&mut self, made: &Made) {
        let setup = self.setup;
        let live: Vec<&Operation> = setup.operations.iter().filter(|o| !o.suppressed).collect();
        self.add(what::ORDER, "", typed(&live.iter().map(|o| &o.id).collect::<Vec<_>>()));
        for op in &live {
            self.add(what::TOOLPATH, &op.id, typed(&as_posted(op)));
            if let Some((_, t)) = made.iter().find(|(id, _)| *id == op.id) {
                self.add(what::MOVES, &op.id, moves_of(t));
            }
            self.add(what::FIXES, &op.id, Some(text_print(fixes_of(op).as_bytes())));
            let curves = super::manufacture_trace::sketch_print(self.s, op);
            let imported = super::manufacture_scribe::curve_print(self.s, op);
            for print in [curves, imported].into_iter().flatten() {
                self.add(what::SKETCH, &op.id, print);
            }
        }
        self.earlier(&live);
        self.add(what::FIXES, "", Some(text_print(POST_FIXES.join(",").as_bytes())));
        let used: Vec<Tool> = self.program().tools.iter().filter(|t| live.iter().any(|o| o.tool == t.id)).map(as_cut).collect();
        for t in &used {
            self.add(what::TOOL, &t.id, typed(t));
        }
    }

    /// The toolpaths before those of a program of a part of the setup that these go by and that aren't
    /// in it: with one of them changed, the stock these were made for is another.
    fn earlier(&mut self, live: &[&Operation]) {
        let (s, st) = (self.s, self.st);
        let mfg = &s.doc.manufacture;
        let Some((si, whole)) = mfg.setups.iter().enumerate().find(|(_, x)| x.id == self.setup.id).map(|(i, x)| (i, &x.operations)) else { return };
        let read: BTreeSet<&str> = live
            .iter()
            .filter_map(|op| whole.iter().position(|o| o.id == op.id))
            .flat_map(|oi| super::manufacture_toolpath::read_for(mfg, si, oi).1)
            .map(|o| o.id.as_str())
            .collect();
        for op in whole.iter().filter(|o| !o.suppressed && read.contains(o.id.as_str()) && !live.iter().any(|l| l.id == o.id)) {
            let its = typed(&(as_cutting(op), mfg.tool(&op.tool).map(as_cut), fixes_of(op)));
            let bodies: Vec<Option<String>> = bodies_named(op, |n| st.body(n).is_some()).iter().map(|n| body_print(st, n)).collect();
            let all: Option<Vec<String>> = std::iter::once(its).chain(bodies).collect();
            self.add(what::EARLIER, &op.id, all.map(|parts| text_print(parts.join(" ").as_bytes())));
        }
    }

    fn setup(&mut self) {
        let setup = self.setup;
        let machine = self.program().machines.iter().find(|m| Some(&m.id) == setup.machine.as_ref()).cloned();
        self.add(what::MACHINE, "", typed(&(&setup.machine, &machine)));
        // A zero taken from an earlier setup's moves with that one's.
        let from = super::manufacture_zero::setups_named(setup.zero_from.as_deref().unwrap_or_default());
        let named: Vec<_> = from.into_iter().map(|id| self.program().setup(id).map(|o| o.wcs.origin)).collect();
        self.add(what::ZERO, "", typed(&(&setup.wcs, &setup.zero_from, &setup.offset_place, named)));
        self.add(what::STOCK, "", typed(&(&setup.stock, &setup.stock_rule)));
        // Of its name only what the program's own is made of.
        let (mut name, _) = naming::setup_program("", setup.op_number.unwrap_or(0), &setup.name, false);
        name.spelled = Spelled { stage: true, rev: true };
        let rest = serde_json::to_value(bare(&without_fixtures(setup))).ok().map(|mut v| {
            if let Some(fields) = v.as_object_mut() {
                for its_own in ["machine", "wcs", "zero_from", "offset_place", "stock", "stock_rule", "workholding", "fixture_bodies", "part_bodies"]
                {
                    fields.remove(its_own);
                }
            }
            v
        });
        self.add(what::SETUP, "", rest.and_then(|rest| typed(&(name.to_string(), rest))));
    }

    fn fixtures(&mut self) {
        for u in &self.setup.workholding {
            let its_own = super::manufacture_fixture_piece::uses_text(std::slice::from_ref(u));
            self.add(what::FIXTURE, u.use_id().to_string(), Some(text_print(&its_own)));
            self.files_of(what::FIXTURE_FILES, u.use_id(), std::slice::from_ref(u));
        }
    }

    /// What the model files of `uses` hold, where they have any. Apart from the fixtures themselves:
    /// with the shop's folder out of reach nothing can be said of the files, and only of them.
    fn files_of(&mut self, what: &str, id: &str, uses: &[FixtureUse]) {
        let models: BTreeSet<&str> = uses.iter().flat_map(models_of).map(|m| m.path.as_str()).collect();
        if models.is_empty() {
            return;
        }
        let files = self.files.clone();
        let held = models.iter().map(|m| files.as_deref().and_then(|f| f.told(m))).collect::<Option<Vec<_>>>();
        self.add(what, id, held.map(|held| text_print(held.join(" ").as_bytes())));
    }

    /// The bodies of the design it names anywhere: the part, the stock, the fixtures, a toolpath's own
    /// model, a boundary's or a height's face.
    fn bodies(&mut self) {
        let (st, setup) = (self.st, self.setup);
        let outright = |n: &str| setup.part_bodies.iter().chain(&setup.fixture_bodies).chain(&setup.stock.bodies()).any(|b| b == n);
        let own = without_fixtures(setup);
        let named = bodies_named(&own, |n| outright(n) || st.body(n).is_some());
        for name in &named {
            let what = if setup.fixture_bodies.contains(name) { what::FIXTURE_BODY } else { what::BODY };
            self.add(what, name, body_print(st, name));
        }
        let live: Vec<&Operation> = setup.operations.iter().filter(|o| !o.suppressed).collect();
        let picks = super::manufacture_same_part::Picks::named(st, &[&own], &live, named.iter().map(String::as_str));
        self.add(what::PICKS, "", Some(picks.print()));
    }

    /// The setups its stock comes from, each as one: what a person changes there is told by its name.
    fn before(&mut self) {
        let (s, st) = (self.s, self.st);
        let before = super::manufacture_toolpath::setups_before(&s.doc.manufacture, self.setup);
        let before: Vec<Setup> = before.into_iter().map(|x| super::manufacture_stock_joint::follow(s, x).into_owned()).collect();
        for setup in &before {
            let ops: Vec<Operation> = setup.operations.iter().filter(|o| !o.suppressed).map(as_cutting).collect();
            let tools: Vec<Tool> = ops.iter().filter_map(|o| self.program().tool(&o.tool)).map(as_cut).collect();
            let fixes: Vec<String> = ops.iter().map(fixes_of).collect();
            let own = without_fixtures(setup);
            let held = text_print(&super::manufacture_fixture_piece::uses_text(&setup.workholding));
            let mut parts = vec![held, typed(&(bare(&own), ops, tools, fixes)).unwrap_or_default()];
            parts.extend(bodies_named(&own, |n| st.body(n).is_some()).iter().map(|n| body_print(st, n).unwrap_or_default()));
            let whole = parts.iter().all(|p| !p.is_empty()).then(|| text_print(parts.join(" ").as_bytes()));
            self.add(what::BEFORE, &setup.id, whole);
            self.files_of(what::BEFORE_FILES, &setup.id, &setup.workholding);
        }
    }
}

/// The print of a toolpath's moves, worked out once: a million of them take a tenth of a second.
fn moves_of(toolpath: &Arc<Toolpath>) -> Option<String> {
    /// The toolpaths of a few big jobs.
    const MOST: usize = 256;
    static KEPT: Mutex<Vec<(Weak<Toolpath>, Option<String>)>> = Mutex::new(Vec::new());
    let kept = || KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, print)) = kept().iter().find(|(t, _)| std::ptr::eq(t.as_ptr(), Arc::as_ptr(toolpath))) {
        return print.clone();
    }
    let print = moves_print(toolpath);
    let mut kept = kept();
    kept.retain(|(t, _)| t.strong_count() > 0);
    if kept.len() >= MOST {
        kept.remove(0);
    }
    kept.push((Arc::downgrade(toolpath), print.clone()));
    print
}

/// The print of design body `name`; one that isn't there has the same one each time.
fn body_print(st: &ModelState, name: &str) -> Option<String> {
    st.body(name).map_or_else(|| Some("none".to_string()), |b| shape_print(&b.body))
}

/// Whether `p` is of files that can be out of reach: with no print, then or now, nobody can say
/// whether they were changed.
fn is_of_files(p: &PostedFrom) -> bool {
    [what::FIXTURE_FILES, what::BEFORE_FILES].contains(&p.what.as_str())
}

/// Whether nothing can be said of a fixture file that `last` or `now` has.
fn not_told(last: &[PostedFrom], now: &[PostedFrom]) -> bool {
    let told = |list: &[PostedFrom], p: &PostedFrom| list.iter().any(|n| n.what == p.what && n.id == p.id && !n.print.is_empty());
    last.iter().chain(now).filter(|p| is_of_files(p)).any(|p| !told(last, p) || !told(now, p))
}

/// What of `last` is not as it was, for its setup as it is `now`. The moves are only held against
/// each other where the toolpath is made: with all it is made from the same it comes out the same.
/// Files nothing can be said of are not among them ([`not_told`]).
fn differs(last: &LastPost, now: &[PostedFrom]) -> Vec<PostedFrom> {
    let its = |list: &[PostedFrom], p: &PostedFrom| list.iter().find(|n| n.what == p.what && n.id == p.id).map(|n| n.print.clone());
    let as_was = |p: &&PostedFrom| match its(now, p) {
        // A fixture that came or went, files and all, is told by itself.
        None => p.what == what::MOVES || is_of_files(p),
        Some(print) if is_of_files(p) && (print.is_empty() || p.print.is_empty()) => true,
        Some(print) => !print.is_empty() && print == p.print,
    };
    let new = |p: &&PostedFrom| p.what != what::MOVES && !is_of_files(p) && its(&last.from, p).is_none();
    last.from.iter().filter(|p| !as_was(p)).chain(now.iter().filter(new)).cloned().collect()
}

/// What [`differs`] found, as it is said.
fn since(s: &Session, setup: &Setup, other: &[PostedFrom]) -> Vec<Since> {
    let mut out: Vec<Since> = other.iter().map(|p| said(s, setup, p)).collect();
    out.sort();
    out.dedup();
    // A toolpath that came or went is in the list of them already.
    if out.contains(&Since::Toolpaths) {
        out.retain(|x| !matches!(x, Since::Toolpath(name) if name.is_empty()));
    }
    out
}

fn said(s: &Session, setup: &Setup, p: &PostedFrom) -> Since {
    let m = &s.doc.manufacture;
    let toolpath = || Since::Toolpath(setup.operations.iter().find(|o| o.id == p.id).map(|o| o.name.clone()).unwrap_or_default());
    match p.what.as_str() {
        what::TOOLPATH | what::MOVES => toolpath(),
        what::EARLIER => {
            let whole = m.setup(&setup.id).map(|x| x.operations.as_slice()).unwrap_or_default();
            Since::Toolpath(whole.iter().find(|o| o.id == p.id).map(|o| o.name.clone()).unwrap_or_default())
        }
        what::ORDER => Since::Toolpaths,
        what::TOOL => m.tool(&p.id).map_or(Since::Toolpaths, |t| Since::Tool(t.number)),
        what::MACHINE => Since::Machine,
        what::ZERO => Since::Zero,
        what::STOCK => Since::Stock,
        what::FIXTURE | what::FIXTURE_FILES => {
            let its = setup.workholding.iter().find(|u| u.use_id() == p.id);
            Since::Fixture(its.map(|u| u.def.nickname.clone().unwrap_or_else(|| u.def.name.clone())).unwrap_or_default())
        }
        what::FIXTURE_BODY => Since::Fixture(p.id.clone()),
        what::BODY if setup.stock.bodies().contains(&p.id) => Since::Stock,
        what::BODY | what::PICKS => Since::Part,
        what::SKETCH => Since::Sketch,
        what::BEFORE | what::BEFORE_FILES => Since::Before(m.setup(&p.id).map(|x| x.name.clone()).unwrap_or_default()),
        what::FIXES => Since::Fix,
        _ => Since::Setup,
    }
}

impl Told {
    /// Whether what `posted` left on the machine was cut by something else than the design has now,
    /// for `restart`, which goes on with that part: a change of the toolpath it starts at or of one
    /// below it (what the program was stopped for, as a rule) is none of what was cut.
    pub(super) fn changed_above(&self, m: &Manufacture, posted: &NcProgram, restart: &NcProgram) -> bool {
        let Some(setup) = m.setup(&posted.setup) else { return true };
        let live: Vec<&Operation> = setup.operations.iter().filter(|o| !o.suppressed).collect();
        let start = live.iter().position(|o| restart.takes(&o.id)).unwrap_or(live.len());
        let (above, below) = live.split_at(start);
        let was: &[String] = posted.last_post.as_ref().map_or(&[], |l| &l.toolpaths);
        // What it had cut when it came to the first of those cut now.
        let cut: Vec<&str> = was.iter().map(String::as_str).take_while(|id| !below.iter().any(|o| o.id == *id)).collect();
        // One made since is not on the part: it is told as not cut yet.
        let still: Vec<&str> = above.iter().map(|o| o.id.as_str()).filter(|id| was.iter().any(|w| w == id)).collect();
        let is_above = |id: &str| cut.contains(&id) || still.contains(&id);
        let outright = |id: &String| setup.part_bodies.contains(id) || setup.stock.bodies().contains(id);
        let had = |p: &PostedFrom| posted.last_post.iter().flat_map(|l| &l.from).any(|f| f.what == p.what && f.id == p.id);
        let below_changed = self.differs.iter().any(|p| p.what == what::TOOLPATH && !is_above(&p.id));
        self.differs.iter().any(|p| match p.what.as_str() {
            what::TOOLPATH | what::MOVES | what::SKETCH | what::EARLIER => is_above(&p.id),
            what::FIXES => p.id.is_empty() || is_above(&p.id),
            what::ORDER => was.is_empty() || cut != still,
            what::TOOL => above.iter().any(|o| o.tool == p.id && is_above(&o.id)),
            // One number for the picks of all of them. What a toolpath above picked shows in its
            // moves too, or it is told as not generated.
            what::PICKS => !below_changed,
            // One that came in with a toolpath below; one the setup itself names is the part.
            what::BODY => outright(&p.id) || had(p),
            _ => true,
        })
    }
}

/// What a look found of one posted program.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Told {
    /// The things it was made from that are not as they were.
    differs: Vec<PostedFrom>,
    /// What was changed since; nothing, where it is as posted.
    pub(super) since: Vec<Since>,
    /// A fixture's file could not be read, now or when it was posted: whether that was changed
    /// can't be said.
    pub(super) files_away: bool,
}

/// What a look at a design's posted programs found, by program.
pub(super) type Found = Vec<(String, Told)>;

/// What a look goes by: the design's revision, the fixture files', where components were moved to
/// without capturing it (which is no change of the design), the model and the toolpaths.
struct Of {
    moves: BTreeMap<u64, solidcraft_doc::Mat>,
    revisions: (u64, u64),
    model: Weak<ModelState>,
    made: Vec<Weak<Toolpath>>,
}

impl Of {
    fn stands(&self, s: &Session, made: &Made) -> bool {
        self.revisions == revisions(s)
            && self.moves == *s.uncaptured_moves()
            && std::ptr::eq(self.model.as_ptr(), Arc::as_ptr(&s.model.state()))
            && self.made.len() == made.len()
            && self.made.iter().zip(made).all(|(a, (_, b))| std::ptr::eq(a.as_ptr(), Arc::as_ptr(b)))
    }
}

/// The last look at one open design.
struct Looked {
    session: u64,
    of: Of,
    found: Arc<Found>,
}

/// The designs whose looks are kept.
const MOST_KEPT: usize = 8;
static LOOKED: Mutex<Vec<Looked>> = Mutex::new(Vec::new());
static LOOKS: AtomicU64 = AtomicU64::new(0);

fn looked() -> MutexGuard<'static, Vec<Looked>> {
    LOOKED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn revisions(s: &Session) -> (u64, u64) {
    (s.doc_revision(), super::manufacture_fixture_files::fixture_files_changed())
}

/// Whether the design of `s` has a program that says what it was made from.
fn any(s: &Session) -> bool {
    s.doc.manufacture.nc_programs.iter().any(|p| p.last_post.as_ref().is_some_and(|l| !l.from.is_empty()))
}

/// A look at the posted programs, to be made beside the window ([`Look::run`], [`take`]).
pub struct Look {
    s: Session,
    st: Arc<ModelState>,
    made: Vec<(String, Arc<Toolpath>)>,
    of: Of,
}

/// What a [`Look`] found, for [`take`].
pub struct LookDone(Looked);

/// The look that is due for the design of `s`; `None` while the last one still stands.
pub fn begin(s: &Session) -> Option<Look> {
    if !any(s) {
        return None;
    }
    let statuses = super::manufacture_toolpath::statuses(s);
    let made = statuses.made();
    if looked().iter().any(|l| l.session == s.uid && l.of.stands(s, made)) {
        return None;
    }
    let of = Of {
        moves: s.uncaptured_moves().into_owned(),
        revisions: revisions(s),
        model: Arc::downgrade(&s.model.state()),
        made: made.iter().map(|(_, t)| Arc::downgrade(t)).collect(),
    };
    Some(Look { st: s.world_state().ok()?, s: s.scratch(), made: made.to_vec(), of })
}

impl Look {
    pub fn run(self) -> LookDone {
        let s = &self.s;
        let found = s.doc.manufacture.nc_programs.iter().filter_map(|p| {
            let last = p.last_post.as_ref().filter(|l| !l.from.is_empty())?;
            let mut setup = s.doc.manufacture.setup(&p.setup)?.clone();
            super::manufacture_nc_program::as_posted("cam.program", s, &mut setup, &p.id).ok()?;
            let now = reads(s, &self.st, &setup, &self.made);
            let differs = differs(last, &now);
            Some((p.id.clone(), Told { since: since(s, &setup, &differs), differs, files_away: not_told(&last.from, &now) }))
        });
        LookDone(Looked { session: s.uid, found: Arc::new(found.collect()), of: self.of })
    }
}

/// Keeps what a look found. One for a design that has changed meanwhile is kept too, until the next
/// one, which is due already.
pub fn take(LookDone(done): LookDone) {
    let mut looked = looked();
    looked.retain(|l| l.session != done.session);
    if looked.len() >= MOST_KEPT {
        looked.remove(0);
    }
    looked.push(done);
    LOOKS.fetch_add(1, Ordering::Relaxed);
}

/// Another number whenever a look was taken in. Cheap enough for each frame.
pub fn looks() -> u64 {
    LOOKS.load(Ordering::Relaxed)
}

/// What the last look at the design of `s` found changed in each posted program; with no window to
/// look beside it, or `now` for what is about to be posted, looked at here. `None` for a design not
/// looked at yet.
pub(super) fn found(s: &Session, now: bool) -> Option<Arc<Found>> {
    if (now || !s.cam_fixture_files_beside)
        && let Some(look) = begin(s)
    {
        take(look.run());
    }
    looked().iter().find(|l| l.session == s.uid).map(|l| l.found.clone())
}

#[cfg(test)]
#[path = "manufacture_posted_from_tests.rs"]
pub(in crate::cmd) mod tests;
