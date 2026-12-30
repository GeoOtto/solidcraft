//! A fixture made while setting up (a new plate), kept in the design as a component of its own
//! (George, 2026-12-24: "i want the pieces I make in the setup to be components, not bodies"). It
//! stays a copy of the library's fixture until a person changes it in Design; from then on the
//! setup uses the piece as it is there (his 2026-12-21 pick: "Linked; copy when edited").
//!
//! Everything that reads a fixture's metal goes through [`super::manufacture_fixture_solids`], by
//! the use's model and parts. [`follow`] points both at the component's own bodies, so the
//! checks, the keep-out, the picks and the picture all read the one piece. A use whose component was
//! not read this way is not checked, never quietly taken from the library.
//!
//! Where the component stands in the design is written from the setup and read by nothing.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::json;
use solidcraft_doc::FeatureKind;
use solidcraft_doc::manufacture::model::{
    DesignPiece, FixtureDef, FixturePart, FixtureUse, Frame, ModelRef, PartRole, PieceRead, Setup, SetupFinding,
};
use solidcraft_kernel::{Body, ExportBody, ExportProduct, FaceSurface, ImportedBody, StepHeader, StepImport, face_surface};

use super::manufacture_fixture_solids::{frame_matrix, read_model_for_picture, sha256_hex};
use super::manufacture_same_part::same_part;
use crate::params::bad;
use crate::{Result, Session};

/// How a model that is a component of the design is named in a [`ModelRef`] ([`follow`]). No library
/// path starts so.
const IN_DESIGN: &str = "design:";

/// Why a piece whose component was taken out of the design can't be read ([`bodies_of`]).
const GONE: &str = "its component is no longer in the design";

/// `why` with what to press about it, when that is all it takes.
fn with_advice(why: String, press: &str) -> String {
    if why == GONE { format!("{why}: open the setup and press \"{press}\" on it") } else { why }
}

/// How many pieces' bodies are kept between calls, more when a design has more pieces ([`follow`]).
const KEPT: usize = 32;

/// A piece's bodies as they were read, kept under a name made of their geometry.
struct Kept {
    bodies: Vec<Body>,
    digest: String,
    import: Arc<StepImport>,
}
static PIECES: Mutex<Vec<Kept>> = Mutex::new(Vec::new());

/// Whether `def` is kept as a component of the design: made here, and in one rigid piece.
fn is_kept(def: &FixtureDef) -> bool {
    def.source.starts_with(super::manufacture_new_plate::MADE_HERE) && def.parts.iter().all(|p| p.role == PartRole::Base) && def.jaw_sets.is_empty()
}

/// Whether the timeline is rolled back to before its end.
fn rolled_back(s: &Session) -> bool {
    s.doc.marker.is_some_and(|m| m < s.doc.features.len())
}

/// The bodies of component `id` at the end of the timeline, in its own axes.
pub(super) fn bodies_of(s: &Session, id: u64) -> std::result::Result<Vec<Body>, String> {
    if rolled_back(s) {
        return Err("the timeline is rolled back, so it can't be read as it is".into());
    }
    if !s.doc.components.iter().any(|c| c.id == id) {
        return Err(GONE.into());
    }
    let st = s.model.state();
    let owners = s.doc.model_body_components(&st);
    let mine: Vec<Body> = st.bodies.iter().zip(owners).filter(|(_, owner)| *owner == id).map(|(b, _)| b.body.clone()).collect();
    if mine.is_empty() {
        return Err("its component has no body left".into());
    }
    Ok(mine)
}

/// A digest of the bodies' shapes: the same for the same shapes, whatever they are called.
fn digest_of(bodies: &[Body]) -> std::result::Result<String, String> {
    let bodies = bodies.iter().enumerate().map(|(i, body)| ExportBody { name: (i + 1).to_string(), body, color: None }).collect();
    let product = ExportProduct { name: "piece".into(), bodies, children: Vec::new() };
    let text =
        solidcraft_kernel::step_export_products(&[product], 0, &StepHeader::default()).map_err(|e| format!("its component can't be read: {e}"))?;
    // Without the header, which names the program that wrote it.
    let shapes = text.split_once("DATA;").map_or(text.as_str(), |(_, shapes)| shapes);
    Ok(sha256_hex(shapes.as_bytes()))
}

/// `bodies` as a model read from a file is. Their names in the design are a person's to change, so
/// they are named here: "body", or "body 1", "body 2" and so on.
fn as_model(bodies: &[Body]) -> StepImport {
    let name = |i: usize| if bodies.len() == 1 { "body".to_string() } else { format!("body {}", i + 1) };
    let one = |(i, body): (usize, &Body)| ImportedBody {
        source_item: 0,
        face_origin: Vec::new(),
        name: name(i),
        common_face_name: None,
        body: body.clone(),
        color: None,
        path: Vec::new(),
        instance: None,
        closed: true,
        file_faces: 0,
        refused: None,
        hidden: false,
        layer: None,
        material: None,
    };
    StepImport {
        bodies: bodies.iter().enumerate().map(one).collect(),
        curves: Vec::new(),
        tree: Vec::new(),
        warnings: Vec::new(),
        report: Default::default(),
        schema: String::new(),
        system: String::new(),
        preprocessor: String::new(),
        description: String::new(),
        author: String::new(),
        organization: String::new(),
        authors: Vec::new(),
        organizations: Vec::new(),
        file_name: String::new(),
        time_stamp: String::new(),
        authorization: String::new(),
    }
}

/// `bodies` kept, and the name they are kept under.
pub(super) fn keep(bodies: Vec<Body>) -> std::result::Result<(String, Arc<StepImport>), String> {
    let same = |k: &Kept| k.bodies.len() == bodies.len() && k.bodies.iter().zip(&bodies).all(|(a, b)| same_part(a, b));
    if let Some(found) = PIECES.lock().ok().and_then(|k| k.iter().find(|k| same(k)).map(|k| (k.digest.clone(), k.import.clone()))) {
        return Ok(found);
    }
    let digest = digest_of(&bodies)?;
    let import = Arc::new(as_model(&bodies));
    if let Ok(mut kept) = PIECES.lock() {
        kept.push(Kept { bodies, digest: digest.clone(), import: import.clone() });
    }
    Ok((digest, import))
}

/// Whether `model` is a component of the design's ([`follow`]), not a file of the library's.
pub(crate) fn is_in_design(model: &ModelRef) -> bool {
    model.path.starts_with(IN_DESIGN)
}

/// The components of the design `u` has: itself, and its soft jaws.
fn pieces_of(u: &FixtureUse) -> impl Iterator<Item = &DesignPiece> {
    u.piece.iter().chain(&u.jaws)
}

/// The names of the bodies that are fixtures of some setup, or stand inside one: never its part or
/// its stock, unless a person picks them.
pub fn fixture_piece_bodies(s: &Session) -> HashSet<String> {
    let pieces = super::manufacture_fixture_left_out::workholding_components(&s.doc);
    if pieces.is_empty() {
        return HashSet::new();
    }
    let st = s.model.state();
    let owners = s.doc.model_body_components(&st);
    st.bodies.iter().zip(owners).filter(|(_, o)| pieces.contains(o)).map(|(b, _)| b.name.clone()).collect()
}

/// What `piece`'s component is now, against what came from the library.
pub fn piece_now(s: &Session, piece: &DesignPiece) -> PieceNow {
    match bodies_of(s, piece.component).and_then(keep) {
        Ok((digest, _)) if digest == piece.made => PieceNow::AsInLibrary,
        Ok(_) => PieceNow::Edited,
        Err(why) => PieceNow::Lost(why),
    }
}

/// Whether `f` says that a hand change did not come along ([`SetupFinding::PieceNotCopied`]) and
/// that is still so: the setup has that copy, and nobody changed it either.
#[must_use]
pub fn still_not_copied(s: &Session, workholding: &[FixtureUse], f: &SetupFinding) -> bool {
    let SetupFinding::PieceNotCopied { fixture, jaws, component, .. } = f else { return false };
    let Some(u) = workholding.iter().find(|u| u.use_id() == fixture) else { return false };
    let Some(piece) = (if *jaws { &u.jaws } else { &u.piece }) else { return component.is_none() };
    component.is_none_or(|c| c == piece.component) && piece_now(s, piece) != PieceNow::Edited
}

/// The names of the bodies in `piece`'s component.
pub fn piece_bodies(s: &Session, piece: &DesignPiece) -> Vec<String> {
    let st = s.model.state();
    let owners = s.doc.model_body_components(&st);
    st.bodies.iter().zip(owners).filter(|(_, o)| *o == piece.component).map(|(b, _)| b.name.clone()).collect()
}

/// [`piece_now`]'s answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PieceNow {
    /// Nobody changed it.
    AsInLibrary,
    /// A person changed it in Design.
    Edited,
    /// It can't be read, in words.
    Lost(String),
}

/// The bodies `model` names, when it is a component of the design ([`follow`]).
pub(crate) fn kept(model: &ModelRef) -> Option<std::result::Result<Arc<StepImport>, String>> {
    let digest = model.path.strip_prefix(IN_DESIGN)?;
    let found = PIECES.lock().ok().and_then(|k| k.iter().find(|k| k.digest == digest).map(|k| k.import.clone()));
    Some(found.ok_or_else(|| "its component was read too long ago; try again".to_string()))
}

/// Points every use of `setup` that is a component of the design at that component's bodies.
///
/// What a person's change means for the setup goes in its findings: that the piece is not the
/// library's any more, and a face the setup stands something on that is gone.
pub(crate) fn follow(s: &Session, setup: &mut Setup) {
    // Room for each of the design's pieces as it is and as it was, so none a check is reading goes.
    let pieces = s.doc.manufacture.setups.iter().flat_map(|x| &x.workholding).flat_map(pieces_of).count();
    if let Ok(mut kept) = PIECES.lock() {
        let over = kept.len().saturating_sub(KEPT.max(4 * pieces));
        kept.drain(..over);
    }
    let settled: Vec<bool> = setup.findings.iter().map(|f| !still_not_copied(s, &setup.workholding, f)).collect();
    let mut settled = settled.into_iter();
    setup.findings.retain(|f| {
        let done = settled.next().unwrap_or_default();
        !matches!(f, SetupFinding::PieceEdited { .. } | SetupFinding::PieceFaceGone { .. } | SetupFinding::LinkedChangeNotUsed { .. }) && !(done && matches!(f, SetupFinding::PieceNotCopied { .. }))
    });
    let stood_on: Vec<(String, u32)> =
        setup.workholding.iter().filter_map(|u| u.config.on.as_ref()).map(|m| (m.fixture.clone(), m.station)).collect();
    let mut said = Vec::new();
    // A component that shows a fixture is the library's while it is linked to its file.
    let changed = |c: u64| s.doc.components.iter().any(|x| x.id == c) && !s.doc.links.contains_key(&c);
    for u in &setup.workholding {
        if setup.fixture_links.iter().any(|l| l.use_id == u.use_id() && changed(l.component)) {
            said.push(SetupFinding::LinkedChangeNotUsed { fixture: u.use_id().to_string() });
        }
    }
    for u in &mut setup.workholding {
        if let Some(jaws) = u.jaws.as_mut() {
            jaws.read = Some(match bodies_of(s, jaws.component).and_then(keep) {
                Ok((digest, _)) => {
                    PieceRead::Jaws { edited: digest != jaws.made, model: ModelRef { path: format!("{IN_DESIGN}{digest}"), sha256: digest } }
                }
                Err(why) => PieceRead::Lost { why: with_advice(why, "Cut the jaws again") },
            });
        }
        let Some(id) = u.piece.as_ref().map(|p| p.component) else { continue };
        let read = bodies_of(s, id).and_then(keep);
        let fixture = u.use_id().to_string();
        let press = if super::manufacture_new_plate::only_in_design(&u.def) { "Make the plate again" } else { "Use the library's copy" };
        let Some(piece) = u.piece.as_mut() else { continue };
        if let Ok((digest, import)) = &read
            && *digest != piece.made
        {
            let flat = flat_faces(import);
            let gone = |at: &Frame| !solidcraft_cam_fixture::on_a_flat_face(at, &flat);
            said.push(SetupFinding::PieceEdited { fixture: fixture.clone() });
            // What it stands on the table or on another fixture by: its own bottom.
            if u.def.mounts.first().is_some_and(gone) {
                said.push(SetupFinding::PieceFaceGone { fixture: fixture.clone(), point: None });
            }
            let mut points: Vec<u32> = stood_on.iter().filter(|(on, _)| *on == fixture).map(|(_, n)| *n).collect();
            points.sort_unstable();
            points.dedup();
            for point in points {
                let at = (point as usize).checked_sub(1).and_then(|k| u.def.stations.get(k));
                if at.is_some_and(gone) {
                    said.push(SetupFinding::PieceFaceGone { fixture: fixture.clone(), point: Some(point) });
                }
            }
        }
        piece.read = Some(match read {
            Ok((digest, import)) => {
                let model = ModelRef { path: format!("{IN_DESIGN}{digest}"), sha256: digest.clone() };
                let bodies = import.bodies.iter().map(|b| b.name.clone()).collect();
                let parts = vec![FixturePart { name: "piece".into(), bodies, role: PartRole::Base }];
                PieceRead::Read {
                    edited: digest != piece.made,
                    model: std::mem::replace(&mut u.def.model, model),
                    parts: std::mem::replace(&mut u.def.parts, parts),
                }
            }
            Err(why) => PieceRead::Lost { why: with_advice(why, press) },
        });
    }
    setup.findings.extend(said);
}

/// The flat faces of `model`'s bodies, each as a point on it and the way it faces.
fn flat_faces(model: &StepImport) -> Vec<([f64; 3], [f64; 3])> {
    let of = |b: &Body| (0..b.face_count()).filter_map(|n| face_surface(b, n)).collect::<Vec<_>>();
    let faces = model.bodies.iter().flat_map(|b| of(&b.body));
    faces
        .filter_map(|f| match f {
            FaceSurface::Plane { normal, point } => {
                let n = normal.vec();
                Some(([point.x, point.y, point.z], [n.x, n.y, n.z]))
            }
            _ => None,
        })
        .collect()
}

/// `u`'s fixture as the library has it, when [`follow`] pointed it at its component and nobody
/// changed that; `None` when it is a piece of the design's own.
pub(crate) fn as_in_library(u: &FixtureUse) -> Option<std::borrow::Cow<'_, FixtureDef>> {
    match u.piece.as_ref().and_then(|p| p.read.as_ref()) {
        None => Some(std::borrow::Cow::Borrowed(&u.def)),
        Some(PieceRead::Read { edited: false, model, parts }) => {
            Some(std::borrow::Cow::Owned(FixtureDef { model: model.clone(), parts: parts.clone(), ..u.def.clone() }))
        }
        Some(_) => None,
    }
}

/// `setup` with its unchanged components, of those that `wants`, as the library has them. A face
/// picked on one is kept by the library's names: they are the same before the first Save makes it a
/// component, whose body can get another name in the design, and on another job.
pub(crate) fn by_library_names<'a>(setup: &'a Setup, wants: &dyn Fn(&FixtureUse, &FixtureDef) -> bool) -> std::borrow::Cow<'a, Setup> {
    let library = |u: &FixtureUse| {
        let def = u.piece.as_ref().and_then(|_| as_in_library(u)).filter(|def| wants(u, def))?;
        Some(FixtureUse { def: def.into_owned(), piece: None, ..u.clone() })
    };
    let uses: Vec<Option<FixtureUse>> = setup.workholding.iter().map(library).collect();
    if uses.iter().all(Option::is_none) {
        return std::borrow::Cow::Borrowed(setup);
    }
    let mut out = setup.clone();
    for (u, library) in out.workholding.iter_mut().zip(uses) {
        if let Some(library) = library {
            *u = library;
        }
    }
    std::borrow::Cow::Owned(out)
}

/// `uses` as text, for a key of anything worked out from them. A use that is a component of the
/// design reads as the library's until a person changes it, so making the component, or cutting its
/// jaws again to the same part, puts no toolpath out of date; a change to it does. A nickname is
/// left out: it moves no metal.
pub(crate) fn uses_text(uses: &[FixtureUse]) -> Vec<u8> {
    let plain = |u: &FixtureUse| FixtureUse {
        def: FixtureDef { nickname: None, ..as_in_library(u).map_or_else(|| u.def.clone(), std::borrow::Cow::into_owned) },
        piece: None,
        jaws: None,
        ..u.clone()
    };
    let mut text = serde_json::to_vec(&uses.iter().map(plain).collect::<Vec<_>>()).unwrap_or_default();
    for piece in uses.iter().flat_map(pieces_of) {
        match &piece.read {
            Some(PieceRead::Read { edited: true, .. }) => text.push(b'e'),
            Some(PieceRead::Jaws { edited: true, model }) => text.extend(format!("{}{:?}", model.sha256, piece.opening).as_bytes()),
            Some(PieceRead::Lost { why }) => text.extend(why.as_bytes()),
            _ => {}
        }
    }
    text
}

/// Makes the setup's own pieces components of the design, moves them where the setup has them now,
/// and takes out the ones it no longer uses. `before` is its workholding until this step. Part of
/// the setup's own undo step.
///
/// A library that can't be read leaves the fixture drawn from the library, as any other.
pub(crate) fn settle(cmd: &str, s: &mut Session, setup_id: &str, before: &[FixtureUse]) -> Result<()> {
    // Rolled back, the design takes no new component at its end; the next save makes it.
    if rolled_back(s) {
        return Ok(());
    }
    take_out(s, before);
    one_each(s, setup_id);
    let Some(setup) = s.doc.manufacture.setup(setup_id).cloned() else { return Ok(()) };
    if !setup.workholding.iter().any(|u| u.piece.is_some() || u.jaws.is_some() || u.config.cut.is_some() || is_kept(&u.def)) {
        return Ok(());
    }
    for (use_id, at) in places(s, &setup) {
        let Some(u) = setup.workholding.iter().find(|u| u.use_id() == use_id) else { continue };
        match &u.piece {
            Some(p) => stand(s, p.component, at),
            None if is_kept(&u.def) => {
                // Typed work is never refused over it: without the component, the plate is the library's
                // file, and the next save tries again.
                let Some(piece) = or_as_it_was(s, |s| in_the_design_itself(s, |s| make(s, &u.def, at)).ok().flatten()) else { continue };
                let setup = super::manufacture::manufacture(s).setup_mut(setup_id);
                let mine = setup.and_then(|x| x.workholding.iter_mut().find(|x| x.use_id() == use_id));
                mine.ok_or_else(|| bad(cmd, "the fixture went away while its component was made"))?.piece = Some(piece);
            }
            None => {}
        }
        super::manufacture_soft_jaw_piece::settle(cmd, s, &setup, u, at)?;
    }
    Ok(())
}

/// Takes the components of `gone`'s pieces out of the design, those no setup uses any more. One a
/// person changed is theirs: it stays.
pub(crate) fn take_out(s: &mut Session, gone: &[FixtureUse]) {
    for piece in gone.iter().flat_map(pieces_of) {
        let used = s.doc.manufacture.setups.iter().flat_map(|x| &x.workholding).flat_map(pieces_of).any(|p| p.component == piece.component);
        if !used && piece_now(s, piece) == PieceNow::AsInLibrary && !worked_on(s, piece.component) {
            // One something else in the design needs stays there.
            drop(s.execute("component.delete", &json!({ "component": piece.component })));
        }
    }
}

/// Whether component `id` has steps of a person's own after the one that brought it in: one that
/// does nothing where the component stands now, as a hole does once a move in History comes before
/// it, is theirs all the same.
fn worked_on(s: &Session, id: u64) -> bool {
    s.doc.features.iter().filter(|f| f.component == id).any(|f| !matches!(f.kind, FeatureKind::Import { .. } | FeatureKind::CapturePosition { .. }))
}

/// One component is one fixture of one setup: a use of `setup_id` naming a component another use
/// has gets its own.
fn one_each(s: &mut Session, setup_id: &str) {
    let mut taken: HashSet<u64> =
        s.doc.manufacture.setups.iter().filter(|x| x.id != setup_id).flat_map(|x| &x.workholding).flat_map(pieces_of).map(|p| p.component).collect();
    let Some(setup) = s.doc.manufacture.setup(setup_id) else { return };
    let mut now = setup.workholding.clone();
    for u in &mut now {
        for piece in [&mut u.piece, &mut u.jaws] {
            if piece.as_ref().is_some_and(|p| !taken.insert(p.component)) {
                *piece = None;
            }
        }
    }
    if now != setup.workholding
        && let Some(setup) = super::manufacture::manufacture(s).setup_mut(setup_id)
    {
        setup.workholding = now;
    }
}

/// Where the setup has each of its fixtures, in the design. None that can't be placed.
fn places(s: &Session, setup: &Setup) -> Vec<(String, [[f64; 4]; 4])> {
    let stock_box = super::manufacture_toolpath::fixture_stock_box(s, setup);
    let Ok(placed) = solidcraft_cam_fixture::place(&setup.workholding, &setup.stock, stock_box) else { return Vec::new() };
    let to_design = frame_matrix(&Frame { origin: setup.wcs.origin, x_axis: setup.wcs.x_axis, z_axis: setup.wcs.z_axis });
    placed.fixtures.iter().map(|f| (f.id.clone(), super::manufacture_fixture_keepout::then(&frame_matrix(&f.frame), &to_design))).collect()
}

/// `setup` with the pieces whose component stands somewhere else than the setup has them said in
/// its findings: a person moved it, or what the fixture follows moved.
pub(crate) fn with_elsewhere(s: &Session, mut setup: Setup) -> Setup {
    if setup.workholding.iter().all(|u| pieces_of(u).next().is_none()) {
        return setup;
    }
    let near = |a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]| a.iter().flatten().zip(b.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-3);
    let mut said = Vec::new();
    for (use_id, at) in places(s, &setup) {
        let Some(u) = setup.workholding.iter().find(|u| u.use_id() == use_id) else { continue };
        let stray = |p: &DesignPiece| only_place(s, p.component).is_some_and(|o| !near(&o.transform, &at));
        if pieces_of(u).any(stray) {
            said.push(SetupFinding::PieceElsewhere { fixture: use_id });
        }
    }
    setup.findings.extend(said);
    setup
}

/// Whether `piece`'s component stands somewhere else in the design than the saved setup it is a
/// fixture of has it.
pub fn piece_elsewhere(s: &Session, piece: &DesignPiece) -> bool {
    let its = |u: &FixtureUse| pieces_of(u).any(|p| p.component == piece.component);
    let Some(setup) = s.doc.manufacture.setups.iter().find(|x| x.workholding.iter().any(its)) else { return false };
    let now = with_elsewhere(s, super::manufacture_stock_joint::follow(s, setup).into_owned());
    let stray = |f: &SetupFinding| matches!(f, SetupFinding::PieceElsewhere { fixture } if setup.workholding.iter().any(|u| u.use_id() == fixture && its(u)));
    now.findings.iter().any(stray)
}

/// The one place `component` has in the design; `None` when it has none or several.
fn only_place(s: &Session, component: u64) -> Option<&solidcraft_doc::Occurrence> {
    let mut all = s.doc.occurrences.iter().filter(|o| o.component == component);
    let one = all.next()?;
    all.next().is_none().then_some(one)
}

/// What `make` made; when it made nothing, the design is as it was before the try.
pub(super) fn or_as_it_was<T>(s: &mut Session, make: impl FnOnce(&mut Session) -> Option<T>) -> Option<T> {
    let (doc, visibility) = (s.doc.clone(), s.visibility.clone());
    let made = make(s);
    // A try that never touched it (the library's drive gone, say) builds nothing again.
    if made.is_none() && !Arc::ptr_eq(&doc, &s.doc) {
        s.visibility = visibility;
        s.set_doc((*doc).clone());
        s.refresh();
    }
    made
}

/// Runs `make` with the design itself active, whichever component is.
pub(super) fn in_the_design_itself<T>(s: &mut Session, make: impl FnOnce(&mut Session) -> Result<T>) -> Result<T> {
    let was = (std::mem::take(&mut s.active_component), s.active_occurrence_path.take());
    let made = make(s);
    (s.active_component, s.active_occurrence_path) = was;
    made
}

/// Moves the component's one place in the design to `at`.
pub(super) fn stand(s: &mut Session, component: u64, at: [[f64; 4]; 4]) {
    let Some(id) = only_place(s, component).filter(|o| o.transform != at).map(|o| o.id) else { return };
    if let Some(o) = s.doc_mut().occurrences.iter_mut().find(|o| o.id == id) {
        o.transform = at;
    }
}

/// `def` brought in from the library, or made from its sizes, as a component standing at `at`, hidden: the setup draws it.
fn make(s: &mut Session, def: &FixtureDef, at: [[f64; 4]; 4]) -> Result<Option<DesignPiece>> {
    // One that is only in the design comes from its sizes.
    if super::manufacture_new_plate::only_in_design(def) {
        let Ok(text) = super::manufacture_new_plate::text_from(&def.model) else { return Ok(None) };
        let component = super::manufacture_soft_jaw_piece::bring_in(s, (&def.name, &def.name), 1, &text, at)?;
        let Ok((digest, _)) = bodies_of(s, component).and_then(keep) else { return Ok(None) };
        return Ok(Some(DesignPiece { component, made: digest, opening: None, read: None }));
    }
    let Some(folder) = s.cam_fixture_folder.clone() else { return Ok(None) };
    let folder = Path::new(&folder);
    // Held to its hash first, so what comes in is what the setup's copy names.
    if read_model_for_picture(folder, &def.model).is_none() {
        return Ok(None);
    }
    let rows: Vec<Vec<f64>> = (0..4).map(|r| (0..4).map(|c| at[c][r]).collect()).collect();
    let file = folder.join(&def.model.path);
    let params = json!({"path": file, "name": def.name, "link": false, "flatten": true, "matrix": rows, "tolerance": 1e-6});
    // The drive gone in between, say: the setup is saved all the same.
    let Ok(made) = s.execute("file.insert_step", &params) else { return Ok(None) };
    let Some(component) = made["component"].as_u64() else { return Ok(None) };
    let Ok((digest, _)) = bodies_of(s, component).and_then(keep) else { return Ok(None) };
    s.execute("browser.visibility", &json!({ "items": made["bodies"], "visible": false }))?;
    Ok(Some(DesignPiece { component, made: digest, opening: None, read: None }))
}

#[cfg(test)]
#[path = "manufacture_fixture_piece_tests.rs"]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
