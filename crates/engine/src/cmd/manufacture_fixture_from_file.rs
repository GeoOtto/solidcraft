//! A library vise, riser or plate in a setup, kept in the design as a component (George,
//! 2026-12-27: "Put every vise in the design").
//!
//! The component holds what stands still, and each jaw and jaw plate is a component inside it, so
//! the vise stands in the design as open as the setup has it. Each is an import of the library
//! file's own text with the other bodies left out, so a design holds that text once, and the bodies
//! keep the library's axes: only where a jaw's component stands says how far it is open, written from
//! the setup and read by nothing.
//!
//! What nobody changed is drawn and checked from the library as before. A part a person changed
//! stands for the library's bodies it was, moved as they are ([`Changed`]).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};

use serde_json::json;
use solidcraft_cam_fixture::place::GripLine;
use solidcraft_cam_fixture::place::{frame_of, rigid};
use solidcraft_cam_fixture::{PlacedBody, PlacedFixture, Placement};
use solidcraft_doc::manufacture::model::{ChangedPart, DesignPiece, FixtureUse, Frame, ModelRef, PartRole, PieceChild, PieceRead, SetupFinding};
use solidcraft_doc::{FeatureKind, ModelState};
use solidcraft_kernel::{Body, StepImport};
use solidcraft_math::Vec3;

use super::manufacture_fixture_piece::{GONE, IN_DESIGN, PieceNow, keep, kept, rolled_back, stand};
use super::manufacture_fixture_solids::{FixtureSolid, MAX_MODEL_TEXT, frame_matrix, read_model_for_picture};
use super::manufacture_gripper_step::{cut_in as cut_step, jaw_with_step};
use super::manufacture_same_part::same_part;
use super::manufacture_soft_jaw_piece::has_cut_jaws;
use super::manufacture_soft_jaws::jaws_of;
use crate::{Result, Session};

/// Bodies of a fixture's model that stand or move as one.
struct Group {
    names: Vec<String>,
    /// The jaw they are on: the moving one, or the fixed. `None`: the fixture itself.
    jaw: Option<bool>,
    set: Option<String>,
    model: ModelRef,
    frame: Frame,
}

impl Group {
    /// Whether `child` was brought in as this group.
    fn is(&self, child: &PieceChild) -> bool {
        self.jaw == Some(child.moves) && self.set == child.set && self.model.sha256 == child.made && same_names(&self.names, &child.names)
    }

    /// Whether `child` holds a body of this group.
    fn shares(&self, child: &PieceChild) -> bool {
        self.model.sha256 == child.made && self.names.iter().any(|n| child.names.contains(n))
    }

    /// What its component is called in a fixture whose jaw sets have names.
    fn title(&self) -> String {
        match (&self.set, self.jaw) {
            (Some(set), Some(true)) => format!("{set}, moving side"),
            (Some(set), _) => format!("{set}, fixed side"),
            (None, Some(true)) => "Moving jaw".into(),
            (None, _) => "Fixed jaw".into(),
        }
    }
}

fn same_names(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().all(|n| b.contains(n))
}

/// The bodies of `u` as `placed` has them, in groups that move as one: the fixture itself first, by
/// itself also when nothing of it stands still. Jaws cut to the part are a component of their own.
fn groups(u: &FixtureUse, placed: &Placement) -> Option<Vec<Group>> {
    let id = u.use_id();
    let at = placed.fixtures.iter().find(|f| f.id == id)?;
    let set = at.jaw_set.as_deref().and_then(|n| u.def.jaw_sets.iter().find(|s| s.name == n));
    // A vise that holds a copy of the part has the holding vise's cut jaws.
    let copy = u.config.cut.is_some() && placed.runs.iter().any(|r| r.fixture == id);
    let cut = if copy || has_cut_jaws(u) { jaws_of(u, at.jaw_set.as_deref()) } else { Vec::new() };
    // Plates another jaw set takes the place of come and go by themselves.
    let swapped = |b: &str| u.def.jaw_sets.iter().map(|s| s.replaces.iter().any(|r| r == b)).collect::<Vec<_>>();
    let mut out = vec![(Vec::new(), Group { names: Vec::new(), jaw: None, set: None, model: u.def.model.clone(), frame: at.frame })];
    for b in placed.bodies.iter().filter(|b| b.fixture == id) {
        let of_set = set.and_then(|s| Some((s, s.side_of(&b.body, b.model.as_ref())?)));
        // A blank jaw is not brought in beside the one cut from it.
        if cut.contains(&b.body.as_str()) && of_set.is_some() == set.is_some() {
            continue;
        }
        let part = u.def.parts.iter().find(|p| p.bodies.contains(&b.body)).map(|p| p.role);
        let jaw = match (of_set, part) {
            (Some((_, moving)), _) => Some(moving),
            (None, Some(PartRole::MovingJaw)) => Some(true),
            (None, Some(PartRole::FixedJaw)) => Some(false),
            (None, _) => None,
        };
        let swap = if of_set.is_none() && jaw.is_some() { swapped(&b.body) } else { Vec::new() };
        let set = of_set.map(|(s, _)| s.name.clone());
        let model = b.model.clone().unwrap_or_else(|| u.def.model.clone());
        match out.iter_mut().find(|(w, g)| *w == swap && g.jaw == jaw && g.set == set && g.model == model && (jaw.is_none() || g.frame == b.frame)) {
            Some((_, g)) => g.names.push(b.body.clone()),
            None => out.push((swap, Group { names: vec![b.body.clone()], jaw, set, model, frame: b.frame })),
        }
    }
    Some(out.into_iter().map(|(_, g)| g).collect())
}

/// Where `group` stands inside its fixture's component.
fn inside(group: &Group, fixture: &Frame) -> Option<[[f64; 4]; 4]> {
    let back = frame_matrix(&frame_of(&rigid(fixture, "fixture").ok()?.inverse()));
    Some(super::manufacture_fixture_keepout::then(&frame_matrix(&group.frame), &back))
}

/// A text of a STEP file a design holds, and its hash once it was worked out.
type Text = (Weak<str>, Option<String>);

/// The texts of STEP files the open designs hold.
static TEXTS: Mutex<Vec<Text>> = Mutex::new(Vec::new());

fn is_text(t: &Text, text: &Arc<str>) -> bool {
    t.0.upgrade().is_some_and(|t| Arc::ptr_eq(&t, text))
}

/// The hash of `text`, worked out once for each text a design holds.
fn hash_of(text: &Arc<str>) -> String {
    let known = |k: &Vec<Text>| k.iter().find(|t| is_text(t, text)).and_then(|(_, h)| h.clone());
    if let Some(hash) = TEXTS.lock().ok().and_then(|k| known(&k)) {
        return hash;
    }
    let hash = super::manufacture_fixture_solids::sha256_hex(text.as_bytes());
    if let Ok(mut kept) = TEXTS.lock() {
        kept.retain(|(t, _)| t.strong_count() > 0);
        match kept.iter_mut().find(|t| is_text(t, text)) {
            Some(t) => t.1 = Some(hash.clone()),
            None => kept.push((Arc::downgrade(text), Some(hash.clone()))),
        }
    }
    hash
}

/// The designs [`offer`] looked through last, by session and revision.
static OFFERED: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

/// Makes the files' texts that the fixtures in the design of `s` came from known to [`held_text`].
/// Only notes where they are, once for each revision: cheap enough for the window's thread.
pub(super) fn offer(s: &Session) {
    let now = (s.uid, s.doc_revision());
    match OFFERED.lock() {
        Ok(mut done) if !done.contains(&now) => {
            done.retain(|(session, _)| *session != s.uid);
            let over = (done.len() + 1).saturating_sub(MOST_OFFERED);
            done.drain(..over);
            done.push(now);
        }
        _ => return,
    }
    let mine = super::manufacture_fixture_left_out::workholding_components(&s.doc);
    if mine.is_empty() {
        return;
    }
    let texts = s.doc.features.iter().filter(|f| mine.contains(&f.component)).filter_map(|f| match &f.kind {
        // One not all of which could be read is not the file's text.
        FeatureKind::Import { step, .. } if !step.is_empty() => Some(step),
        _ => None,
    });
    let Ok(mut kept) = TEXTS.lock() else { return };
    for text in texts {
        if !kept.iter().any(|t| is_text(t, text)) {
            kept.push((Arc::downgrade(text), None));
        }
    }
}

/// How many designs [`offer`] remembers.
const MOST_OFFERED: usize = 64;

/// The text of the library file with hash `sha256`, when an open design holds it ([`offer`]): the
/// same bytes, whatever was done to the bodies since. Works out hashes not known yet, so never on the
/// window's thread, which asks [`may_hold`].
pub(crate) fn held_text(sha256: &str) -> Option<Arc<str>> {
    let new: Vec<Arc<str>> = TEXTS.lock().ok()?.iter().filter(|(_, h)| h.is_none()).filter_map(|(t, _)| t.upgrade()).collect();
    for text in &new {
        hash_of(text);
    }
    TEXTS.lock().ok()?.iter().find(|(_, h)| h.as_deref() == Some(sha256)).and_then(|(t, _)| t.upgrade())
}

/// Whether an open design holds the file with hash `sha256`, or one whose hash isn't known yet.
pub(super) fn may_hold(sha256: &str) -> bool {
    TEXTS.lock().is_ok_and(|k| k.iter().any(|(t, h)| h.as_deref().is_none_or(|h| h == sha256) && t.strong_count() > 0))
}

/// The text of `model`'s file: the design's own when it holds it already.
fn text_of(s: &Session, folder: &Path, model: &ModelRef) -> Option<Arc<str>> {
    let mine = s.doc.features.iter().find_map(|f| match &f.kind {
        FeatureKind::Import { step, .. } if !step.is_empty() && hash_of(step) == model.sha256 => Some(step.clone()),
        _ => None,
    });
    let ahead = || {
        let mut read = READ_AHEAD.lock().ok()?;
        let at = read.iter().position(|(h, _)| *h == model.sha256)?;
        Some(read.swap_remove(at).1)
    };
    mine.or_else(ahead).or_else(|| file_text(folder, model))
}

/// The text of `model`'s file in the library, held to its hash.
fn file_text(folder: &Path, model: &ModelRef) -> Option<Arc<str>> {
    let bytes = crate::slicer_icon::read_capped(&folder.join(&model.path), MAX_MODEL_TEXT)?;
    (super::manufacture_fixture_solids::sha256_hex(&bytes) == model.sha256).then(|| Arc::from(String::from_utf8_lossy(&bytes)))
}

/// Texts read for the save that comes next, with their hashes ([`ToBringIn::run`]).
static READ_AHEAD: Mutex<Vec<(String, Arc<str>)>> = Mutex::new(Vec::new());

/// The library files a setup's save is about to bring into the design, to be read on any thread
/// before it: the first real vise takes seconds to read, and the save runs on the window's.
pub struct ToBringIn {
    folder: PathBuf,
    models: Vec<ModelRef>,
    /// The texts the design holds: their hashes are worked out here too.
    held: Vec<Arc<str>>,
}

/// What a save of `setup` (`None`: a new one) with the fixtures `uses` (`None`: those it has) brings in,
/// and with `opened` ("Change in Design" pressed on that one) what opening it does; `None` when it is
/// nothing.
pub fn to_bring_in(s: &Session, setup: Option<&str>, uses: Option<&[FixtureUse]>, opened: Option<&str>) -> Option<ToBringIn> {
    // With no folder set, a fixture the design has already comes from its own text.
    let folder = PathBuf::from(s.cam_fixture_folder.clone().unwrap_or_default());
    offer(s);
    let has = setup.and_then(|id| s.doc.manufacture.setup(id)).map_or(&[][..], |x| &x.workholding);
    let as_it_is = |u: &FixtureUse| has.iter().any(|w| w.use_id() == u.use_id() && w.def == u.def && w.config.jaw_set == u.config.jaw_set);
    // A setup made before fixtures came into the design has some that are in no component yet.
    let opens = |u: &FixtureUse| u.piece.is_none() && opened == Some(u.use_id());
    let mut models: Vec<ModelRef> = Vec::new();
    for u in uses.unwrap_or(has).iter().filter(|u| !super::manufacture_fixture_piece::is_kept(&u.def) && (opens(u) || !as_it_is(u))) {
        // Of the jaws, those that are fitted; one picked by itself may be any of them.
        let fitted = |name: &str| u.config.jaw_set.as_deref().is_none_or(|n| n == name);
        let jaws = u.def.jaw_sets.iter().filter(|j| fitted(&j.name)).flat_map(|j| [false, true].map(|m| j.drawn_in(m).0)).flatten();
        for m in std::iter::once(&u.def.model).chain(jaws) {
            if !models.contains(m) {
                models.push(m.clone());
            }
        }
    }
    let texts = s.doc.features.iter().filter_map(|f| match &f.kind {
        FeatureKind::Import { step, .. } if !step.is_empty() => Some(step.clone()),
        _ => None,
    });
    (!models.is_empty()).then(|| ToBringIn { folder, models, held: texts.collect() })
}

impl ToBringIn {
    /// Reads them. One that can't be read is left for the save, which says so.
    pub fn run(self) {
        let held: HashSet<String> = self.held.iter().map(hash_of).collect();
        let mut texts = Vec::new();
        for m in &self.models {
            if read_model_for_picture(&self.folder, m).is_some()
                && !held.contains(&m.sha256)
                && let Some(text) = file_text(&self.folder, m)
            {
                texts.push((m.sha256.clone(), text));
            }
        }
        // Those of a save that was given up go.
        if let Ok(mut ahead) = READ_AHEAD.lock() {
            *ahead = texts;
        }
    }
}

/// Lets go of what [`ToBringIn::run`] read for a save that is given up.
pub fn give_up() {
    if let Ok(mut ahead) = READ_AHEAD.lock() {
        ahead.clear();
    }
}

/// One group to bring in: what its component is called, where it stands, and in which component.
struct Coming<'a> {
    group: &'a Group,
    title: String,
    at: [[f64; 4]; 4],
    /// The component it goes in; `None`: it is the fixture, in the design itself.
    parent: Option<u64>,
}

/// Brings `coming` in as one step of the design's history. Each one's component and its bodies' names in
/// the file, or `None` when the library's files can't be read or don't give the bodies they are known for.
fn bring_in(s: &mut Session, folder: &Path, coming: &[Coming]) -> Option<Vec<(u64, Vec<String>)>> {
    let mut files: Vec<(&ModelRef, Arc<str>, Arc<StepImport>)> = Vec::new();
    for c in coming {
        if files.iter().all(|(m, ..)| *m != &c.group.model) {
            files.push((&c.group.model, text_of(s, folder, &c.group.model)?, read_model_for_picture(folder, &c.group.model)?));
        }
    }
    let mut doc = (*s.doc).clone();
    let mut taken: HashSet<String> = s.model.state().bodies.iter().map(|b| b.name.clone()).collect();
    let (mut made, mut steps) = (Vec::new(), Vec::new());
    for c in coming {
        let (_, text, import) = files.iter().find(|(m, ..)| *m == &c.group.model)?;
        let inside = if c.group.jaw.is_some() { c.parent.or_else(|| made.first().map(|(c, _): &(u64, _)| *c)) } else { None };
        let component = doc.add_component(Some(&c.title), inside.unwrap_or(0)).ok()?;
        doc.occurrences.iter_mut().find(|o| o.component == component)?.transform = c.at;
        // Each name must mean one body of the file, as everywhere the library is read.
        if c.group.names.iter().any(|n| import.bodies.iter().filter(|b| b.name == *n).count() != 1) {
            return None;
        }
        // In the file's order, which is the order the design keeps its bodies' names in.
        made.push((component, import.bodies.iter().map(|b| &b.name).filter(|n| c.group.names.contains(n)).cloned().collect()));
        if c.group.names.is_empty() {
            continue;
        }
        let mine = |b: &str| c.group.names.iter().any(|n| n == b);
        let names: Vec<String> = import
            .bodies
            .iter()
            .map(|b| {
                if !mine(&b.name) {
                    return String::new();
                }
                let name =
                    if taken.contains(b.name.trim()) { solidcraft_doc::copy_name(&b.name, |n| taken.contains(n)) } else { b.name.trim().to_string() };
                taken.insert(name.clone());
                name
            })
            .collect();
        let kind = FeatureKind::Import {
            file: c.title.clone(),
            step: text.clone(),
            components: import.tree.clone(),
            skip: (0u64..).zip(&import.bodies).filter(|(_, b)| !mine(&b.name)).map(|(k, _)| k).collect(),
            records: None,
            body_index: None,
        };
        let step = doc.add_feature(kind, Some(&c.title)).ok()?;
        let f = doc.feature_mut(step)?;
        (f.component, f.body_names) = (component, names);
        steps.push(step);
    }
    s.set_doc(doc);
    s.refresh();
    // What came in is what the library has, body for body.
    let st = s.model.state();
    let mut left = steps.iter();
    for c in coming.iter().filter(|c| !c.group.names.is_empty()) {
        let step = *left.next()?;
        if s.model.result(step).is_some_and(|r| r.error.is_some()) {
            return None;
        }
        let (_, _, import) = files.iter().find(|(m, ..)| *m == &c.group.model)?;
        let names = &s.doc.feature(step)?.body_names;
        let of_it = |(name, b): (&String, &solidcraft_kernel::ImportedBody)| {
            name.is_empty() || st.body(name).is_some_and(|now| same_part(&now.body, &b.body))
        };
        if !names.iter().zip(&import.bodies).all(of_it) {
            return None;
        }
    }
    if steps.len() > 1 {
        let name = coming.first().map_or("", |c| c.title.as_str());
        super::edit::new_folder(s, name, steps, Vec::new(), None, "cam.setup.update").ok()?;
    }
    Some(made)
}

/// The record of `group` brought in as `component`, its bodies called `names` in the file.
fn child(group: &Group, (component, names): (u64, Vec<String>)) -> PieceChild {
    PieceChild { component, made: group.model.sha256.clone(), names, moves: group.jaw == Some(true), set: group.set.clone() }
}

/// `u` brought in from the library as a component standing at `at`, hidden: the setup draws it.
/// `None` when the library can't be read now.
pub(super) fn make(s: &mut Session, u: &FixtureUse, placed: &Placement, at: [[f64; 4]; 4]) -> Result<Option<DesignPiece>> {
    // With no folder set, a fixture the design has already comes from its own text.
    let folder = s.cam_fixture_folder.clone().unwrap_or_default();
    offer(s);
    let (Some(groups), Some(stands)) = (groups(u, placed), placed.fixtures.iter().find(|f| f.id == u.use_id())) else { return Ok(None) };
    let coming: Option<Vec<Coming>> = groups
        .iter()
        .map(|g| match g.jaw {
            None => Some(Coming { group: g, title: u.def.name.clone(), at, parent: None }),
            Some(_) => Some(Coming { group: g, title: g.title(), at: inside(g, &stands.frame)?, parent: None }),
        })
        .collect();
    let Some(made) = coming.and_then(|c| bring_in(s, Path::new(&folder), &c)) else { return Ok(None) };
    let mut made = made.into_iter();
    let Some((component, names)) = made.next() else { return Ok(None) };
    super::manufacture_fixture_piece::hide(s, component)?;
    let mut groups = groups.into_iter();
    let own = groups.next();
    Ok(own.map(|own| DesignPiece {
        component,
        made: own.model.sha256,
        opening: None,
        names,
        moving: groups.zip(made).map(|(g, c)| child(&g, c)).collect(),
        read: None,
    }))
}

/// Where `placed` has each jaw of `piece`, the component of `u`, inside that component.
pub(super) fn jaws_stand(u: &FixtureUse, piece: &DesignPiece, placed: &Placement) -> Vec<(u64, [[f64; 4]; 4])> {
    let (Some(groups), Some(stands)) = (groups(u, placed), placed.fixtures.iter().find(|f| f.id == u.use_id())) else { return Vec::new() };
    let of = |g: &Group| Some((piece.moving.iter().find(|c| g.is(c))?.component, inside(g, &stands.frame)?));
    groups.iter().filter(|g| g.jaw.is_some()).filter_map(of).collect()
}

/// `piece`, the component of `u`, with its jaws where `placed` has them, and those of another jaw set
/// or cut to the part now taken out or brought in. A part a person changed is never taken out.
pub(super) fn settle(s: &mut Session, u: &FixtureUse, piece: &DesignPiece, placed: &Placement) -> Option<DesignPiece> {
    let groups = groups(u, placed)?;
    let stands = placed.fixtures.iter().find(|f| f.id == u.use_id())?.frame;
    let mut now = piece.clone();
    for (component, at) in jaws_stand(u, piece, placed) {
        stand(s, component, at);
    }
    let gone: Vec<u64> = {
        let design = Design::of(s);
        let not_used = piece.moving.iter().filter(|c| !groups.iter().any(|g| g.is(c)));
        not_used
            .filter(|c| matches!(design.part(c.component, &c.made, &c.names), PartNow::AsInLibrary) && !design.worked_on(c.component))
            .map(|c| c.component)
            .collect()
    };
    for c in gone {
        // One something else in the design needs stays there, and nobody's any more.
        drop(s.execute("component.delete", &json!({ "component": c })));
        now.moving.retain(|m| m.component != c);
    }
    let new: Vec<&Group> = groups.iter().filter(|g| g.jaw.is_some() && !now.moving.iter().any(|c| g.is(c) || g.shares(c))).collect();
    if !new.is_empty() && s.doc.components.iter().any(|c| c.id == piece.component) {
        let coming: Option<Vec<Coming>> =
            new.iter().map(|g| Some(Coming { group: g, title: g.title(), at: inside(g, &stands)?, parent: Some(piece.component) })).collect();
        let folder = s.cam_fixture_folder.clone().unwrap_or_default();
        let made = super::manufacture_fixture_piece::or_as_it_was(s, |s| coming.and_then(|c| bring_in(s, Path::new(&folder), &c)));
        now.moving.extend(new.iter().zip(made.unwrap_or_default()).map(|(g, c)| child(g, c)));
    }
    (now != *piece).then_some(now)
}

/// What a part of a piece is now.
enum PartNow {
    AsInLibrary,
    /// Its bodies, each with the library's name when it is still that body.
    Changed(Vec<(Option<String>, Body)>),
    Lost(String),
}

/// The design, read once for all the parts of its pieces.
pub(super) struct Design<'a> {
    s: &'a Session,
    st: Arc<ModelState>,
    owners: Vec<u64>,
    /// Bodies a step after the one that brought them in worked on.
    touched: HashSet<String>,
}

impl<'a> Design<'a> {
    pub(super) fn of(s: &'a Session) -> Self {
        let st = s.model.state();
        let owners = s.doc.model_body_components(&st);
        let touched = st.bodies_changed_since_made().into_iter().map(str::to_string).collect();
        Design { s, st, owners, touched }
    }

    /// The part of a piece that `component` is, brought in as the bodies `names` of the file `made`.
    fn part(&self, component: u64, made: &str, names: &[String]) -> PartNow {
        let doc = &self.s.doc;
        if !doc.components.iter().any(|c| c.id == component) {
            return PartNow::Lost(GONE.into());
        }
        let step = doc.features.iter().find(|f| f.component == component && matches!(f.kind, FeatureKind::Import { .. }));
        let called: Vec<&str> = step.iter().flat_map(|f| &f.body_names).map(String::as_str).filter(|n| !n.is_empty()).collect();
        if rolled_back(self.s) {
            // Its bodies aren't there to read, but its steps say whether anybody worked on it.
            let on_it = |f: &solidcraft_doc::Feature| {
                (f.component == component && !matches!(f.kind, FeatureKind::Import { .. } | FeatureKind::CapturePosition { .. }))
                    || f.participants.iter().any(|b| b == "*" || called.contains(&b.as_str()))
                    || f.kind.input_bodies().iter().any(|b| called.contains(&b.as_str()))
            };
            // What stood in the timeline before it can't have.
            let since = step.map_or(0, |step| doc.features.iter().position(|f| f.id == step.id).unwrap_or(0) + 1);
            return if doc.features.iter().skip(since).any(on_it) {
                PartNow::Lost(super::manufacture_fixture_piece::ROLLED_BACK.into())
            } else {
                PartNow::AsInLibrary
            };
        }
        let mine: Vec<&solidcraft_doc::ModelBody> =
            self.st.bodies.iter().zip(&self.owners).filter(|(b, owner)| **owner == component && !b.envelope).map(|(b, _)| b).collect();
        let same_file = |f: &&solidcraft_doc::Feature| match &f.kind {
            // A text not all of which could be read has another hash than its file.
            FeatureKind::Import { step, records: None, .. } => hash_of(step) == made || step.contains(char::REPLACEMENT_CHARACTER),
            _ => false,
        };
        let untouched = |b: &solidcraft_doc::ModelBody| {
            let Some(step) = step.filter(|f| f.id == b.feature || self.touched.contains(&b.name)) else { return false };
            if step.id == b.feature && !self.touched.contains(&b.name) {
                return true;
            }
            // A step that names it need not have changed it.
            let first = self.s.model.result(step.id).filter(|r| !r.is_unkept());
            first.and_then(|r| r.state.body(&b.name)).is_some_and(|was| same_part(&was.body, &b.body))
        };
        let all_there = mine.len() == names.len() && mine.iter().all(|b| called.contains(&b.name.as_str()));
        if all_there && (names.is_empty() || step.as_ref().is_some_and(same_file)) && mine.iter().all(|b| untouched(b)) {
            return PartNow::AsInLibrary;
        }
        if mine.is_empty() {
            return PartNow::Lost("its component has no body left".into());
        }
        let library = |b: &str| called.iter().position(|c| *c == b).filter(|_| called.len() == names.len()).and_then(|k| names.get(k)).cloned();
        PartNow::Changed(mine.iter().map(|b| (library(&b.name), b.body.clone())).collect())
    }

    /// What the bodies are called that a person added to `component`.
    pub(super) fn added_to(&self, component: u64) -> Vec<String> {
        let step = self.s.doc.features.iter().find(|f| f.component == component && matches!(f.kind, FeatureKind::Import { .. }));
        let came = |b: &str| step.is_some_and(|f| f.body_names.iter().any(|n| n == b));
        let mine = self.st.bodies.iter().zip(&self.owners).filter(|(b, owner)| **owner == component && !b.envelope && !came(&b.name));
        mine.map(|(b, _)| b.name.clone()).collect()
    }

    /// Whether `component` has steps of a person's own after the one that brought it in.
    fn worked_on(&self, component: u64) -> bool {
        super::manufacture_fixture_piece::worked_on(self.s, component)
    }

    /// What `piece` is now, against the library's fixture it was brought in from.
    pub(super) fn read(&self, piece: &DesignPiece) -> PieceRead {
        let own = self.part(piece.component, &piece.made, &piece.names);
        if let PartNow::Lost(why) = own {
            return PieceRead::Lost { why };
        }
        let jaws = piece.moving.iter().map(|c| (self.part(c.component, &c.made, &c.names), &c.names, &c.made, &c.set));
        let parts = std::iter::once((own, &piece.names, &piece.made, &None)).chain(jaws);
        let mut changed: Vec<ChangedPart> = parts.filter_map(|(now, names, made, set)| changed_part(now, names, made, set.as_ref())).collect();
        // A body of the fixture joined to a jaw would move with it: nobody can say it is one to one.
        let of_itself = |c: &ChangedPart| c.set.is_none() && c.names == piece.names;
        let missing = changed.iter().find(|c| of_itself(c)).and_then(|c| c.names.iter().find(|n| !c.bodies.contains(n))).cloned();
        if let Some(gone) = missing {
            for c in changed.iter_mut().filter(|c| !of_itself(c) && c.doubt.is_none()) {
                c.doubt = Some(format!("{gone:?} went from the fixture itself while its jaw was changed, so what moves with the jaw can't be told"));
            }
        }
        PieceRead::FromFile { changed }
    }
}

/// `now` as the part of a use it stands for; `None` when nobody changed it.
fn changed_part(now: PartNow, names: &[String], made: &str, set: Option<&String>) -> Option<ChangedPart> {
    let part = |model, bodies, doubt| ChangedPart { names: names.to_vec(), made: made.to_string(), set: set.cloned(), model, bodies, doubt };
    match now {
        PartNow::AsInLibrary => None,
        PartNow::Lost(why) => Some(part(None, Vec::new(), Some(why))),
        PartNow::Changed(bodies) => {
            let (called, bodies): (Vec<Option<String>>, Vec<Body>) = bodies.into_iter().unzip();
            let called = called.into_iter().enumerate().map(|(i, n)| n.unwrap_or_else(|| format!("{ADDED}{}", i + 1))).collect();
            Some(match keep(bodies) {
                Ok((digest, _)) => part(Some(ModelRef { path: format!("{IN_DESIGN}{digest}"), sha256: digest }), called, None),
                Err(why) => part(None, Vec::new(), Some(why)),
            })
        }
    }
}

/// What a body of a changed part that the library doesn't have is called.
const ADDED: &str = "added body ";

/// What `piece` is now, for a card or a line about it.
pub(super) fn now(s: &Session, piece: &DesignPiece) -> PieceNow {
    match Design::of(s).read(piece) {
        PieceRead::Lost { why } => PieceNow::Lost(why),
        PieceRead::FromFile { changed } if changed.is_empty() => PieceNow::AsInLibrary,
        _ => PieceNow::Edited,
    }
}

/// The parts of `u` a person changed.
pub(super) fn changed_parts(u: &FixtureUse) -> &[ChangedPart] {
    match u.piece.as_ref().and_then(|p| p.read.as_ref()) {
        Some(PieceRead::FromFile { changed }) => changed,
        _ => &[],
    }
}

/// How little further a face may stand and still be the same place, mm: under what a jaw gives.
pub(super) const SAME_PLACE: f64 = 0.0025;

/// Where the metal of a fixture that a person changed no longer meets the stock where the library's
/// did, at the worst place for the jaws and for what the stock sits on. `was` and `now` are its bodies in
/// the setup before and after the change.
pub(super) fn grip_moved(fixture: &str, lines: &[GripLine], was: &[Body], now: &[FixtureSolid]) -> Vec<SetupFinding> {
    let point = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    let first = |b: &Body, l: &GripLine| b.raycast_face(point(l.from), point(l.toward)).map(|(far, _)| far);
    let nearest = |far: &mut dyn Iterator<Item = f64>| far.min_by(f64::total_cmp);
    let mut out = Vec::new();
    for floor in [false, true] {
        let mut worst: Option<Option<f64>> = None;
        for l in lines.iter().filter(|l| l.floor == floor) {
            // Nothing of the library's was there to hold by.
            let Some(held) = nearest(&mut was.iter().filter_map(|b| first(b, l))) else { continue };
            let by = nearest(&mut now.iter().filter_map(|b| first(&b.solid, l))).map(|far| far - held);
            let more = match (by, worst) {
                (Some(by), _) if by.abs() < SAME_PLACE => false,
                (_, None) => true,
                (None, _) => true,
                (_, Some(None)) => false,
                (Some(by), Some(Some(w))) => by.abs() > w.abs(),
            };
            if more {
                worst = Some(by);
            }
        }
        out.extend(worst.map(|by| SetupFinding::PieceGripMoved { fixture: fixture.to_string(), floor, by }));
    }
    out
}

/// How far the face at `point`, pointing `out`, went back on a fixture a person changed (below 0: came
/// out), and `None` inside when nothing is left there. Nothing where it stands as it did, or where the
/// library's bodies, `was`, had no face there to go by.
pub(super) fn face_moved((point, out): ([f64; 3], [f64; 3]), was: &[Body], now: &[Body]) -> Option<Option<f64>> {
    let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    // From 1 mm off the face, straight at it.
    let from = v(point) + v(out);
    let far = |b: &Body| b.raycast_face(from, v(out) * -1.0).map(|(far, _)| far);
    let nearest = |far: &mut dyn Iterator<Item = f64>| far.min_by(f64::total_cmp);
    let stood = nearest(&mut was.iter().filter_map(far)).filter(|d| (d - 1.0).abs() < SAME_PLACE)?;
    // Metal that came out past where this looks from: as far as it reaches.
    let over = now.iter().filter(|b| b.contains(from)).filter_map(|b| b.raycast_face(from, v(out)));
    let by = match over.map(|(far, _)| far).max_by(f64::total_cmp) {
        Some(far) => Some(-(far + stood)),
        None => nearest(&mut now.iter().filter_map(far)).map(|d| d - stood),
    };
    by.is_none_or(|by| by.abs() >= SAME_PLACE).then_some(by)
}

/// Puts the parts of `u` that a person changed in the design among `mine`, its solids, for the
/// library's: `of` says which placed body each solid is. A part that can't stand for the library's
/// one to one leaves both there.
///
/// # Errors
/// Why the fixture is not checked as it is, in words.
pub(super) fn put_in(mine: &mut Vec<FixtureSolid>, of: &[&PlacedBody], u: &FixtureUse, stands: &PlacedFixture) -> std::result::Result<(), String> {
    let mut out: HashSet<usize> = HashSet::new();
    let (mut new, mut doubts) = (Vec::new(), Vec::new());
    for part in changed_parts(u).iter().filter(|p| p.set.is_none() || p.set == stands.jaw_set) {
        let its = |b: &PlacedBody| part.names.contains(&b.body) && b.model.as_ref().unwrap_or(&u.def.model).sha256 == part.made;
        let stood: Vec<usize> = of.iter().enumerate().filter(|(_, b)| its(b)).map(|(i, _)| i).collect();
        // Plates of a jaw set that isn't fitted, or those the fitted one takes the place of.
        let Some(at) = stood.first().and_then(|i| of.get(*i)).map(|b| b.frame).or_else(|| part.names.is_empty().then_some(stands.frame)) else {
            continue;
        };
        let doubt = part.doubt.clone().or_else(|| {
            let apart = stood.len() != part.names.len() || stood.iter().any(|i| of.get(*i).is_none_or(|b| b.frame != at));
            apart.then(|| "its jaw was changed in this design before the jaws were turned or fitted another way".to_string())
        });
        let model = part.model.as_ref().map(|m| kept(m).unwrap_or_else(|| Err("it was not read".into()))).transpose()?;
        // A gripper step is cut in the jaw as it is now.
        let set = stands.jaw_set.as_ref().and_then(|n| u.def.jaw_sets.iter().find(|s| &s.name == n));
        let step = set.and_then(|s| Some((s, part.names.iter().find_map(|n| jaw_with_step(&u.def, Some(s), n))?)));
        for (body, name) in model.iter().flat_map(|m| &m.bodies).zip(&part.bodies) {
            let sha = part.model.as_ref().map_or("", |m| m.sha256.as_str());
            let cut = step.filter(|_| part.set.is_none()).map(|(s, moving)| cut_step(&u.def, s, moving, (sha, name), &body.body)).transpose()?;
            let Some(solid) = cut.map_or(Some(body.body.clone()), |c| c.body) else { continue };
            let solid = solidcraft_kernel::transform_matrix(&solid, frame_matrix(&at))
                .map_err(|e| format!("body {name:?} can't be moved into place: {e}"))?;
            new.push(FixtureSolid { fixture: u.use_id().to_string(), body: name.clone(), solid });
        }
        match doubt {
            Some(why) => doubts.push(why),
            None => out.extend(stood),
        }
    }
    let mut i = 0..;
    mine.retain(|_| i.next().is_none_or(|i| !out.contains(&i)));
    mine.extend(new);
    if doubts.is_empty() { Ok(()) } else { Err(doubts.join("; ")) }
}

#[cfg(test)]
#[path = "manufacture_fixture_from_file_tests.rs"]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests;
