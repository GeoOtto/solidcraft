//! Jaws turned end for end in a setup ([`solidcraft_cam_fixture::reversed`]): how each jaw goes
//! back on its bolts, or on the outside of what it is bolted to, read off the vise's own model, so the fixture library needs no numbers for it.

use std::path::Path;
use std::sync::Mutex;

use solidcraft_cam_fixture::edit::{FlatFace, HoleAxis};
use solidcraft_cam_fixture::place::rigid;
use solidcraft_cam_fixture::reversed::{self, JawBody, JawHole};
use solidcraft_doc::manufacture::model::{FixtureDef, FixtureUse, JawGrip, JawSet, JawsTurned, PartRole, ReversedJaws, SetupFinding};
use solidcraft_kernel::FaceSurface;
use solidcraft_math::{Rigid3, Vec3, Vec3Geom};

use super::manufacture_fixture_edit::{face_corners, is_hole};
use super::manufacture_fixture_solids::{read_model_for_picture, sha256_hex};
use crate::Session;

pub use solidcraft_cam_fixture::reversed::sides;

/// How many fixtures' turned jaws are kept read.
const KEPT: usize = 32;

/// Turned jaws read, by what they were read from: a definition as text, newest last.
static READ: Mutex<Vec<(String, Vec<JawsTurned>)>> = Mutex::new(Vec::new());

fn at(p: Vec3) -> [f64; 3] {
    [p.x, p.y, p.z]
}

/// One body of a model as [`reversed::turn_of`] reads it, moved by `to`: its flat faces, and its
/// holes and studs that run along `up` or along the slide.
fn jaw_body(name: &str, body: &solidcraft_kernel::Body, to: &Rigid3, along: [Vec3; 2]) -> JawBody {
    let mut out = JawBody { name: name.to_string(), flats: Vec::new(), holes: Vec::new() };
    let corners = |f: usize| face_corners(body, f).into_iter().map(|c| at(to.point(Vec3::new(c[0], c[1], c[2])))).collect();
    for f in 0..body.face_count() {
        match solidcraft_kernel::face_surface(body, f) {
            Some(FaceSurface::Plane { normal, point }) => {
                out.flats.push(FlatFace { point: at(to.point(point)), normal: at(to.vector(normal.vec())), corners: corners(f) });
            }
            Some(FaceSurface::Cylinder { origin, axis, .. }) => {
                let axis = to.vector(axis.vec());
                if along.iter().any(|d| axis.cross(*d).len() < 0.01) && is_hole(body, f) {
                    out.holes.push(JawHole { axis: HoleAxis { origin: at(to.point(origin)), axis: at(axis) }, corners: corners(f) });
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether pick `s` of two jaws leaves the model's own jaw on that side.
fn own_jaw(s: &JawSet, moving: bool) -> bool {
    s.pair.as_ref().is_some_and(|p| if moving { p.moving.is_none() } else { p.fixed.is_none() })
}

/// How the jaws of `def` with `set` fitted turn; `None` when its models can't be read now.
fn version(folder: &Path, def: &FixtureDef, set: Option<&JawSet>) -> Option<JawsTurned> {
    let (seat, slide) = (set.and_then(|s| s.seat).or(def.seat)?, def.slide?);
    let up = rigid(&seat.frame, "seat").ok()?.z;
    // Each side by the file it is drawn in: two jaws picked one by one can be of two.
    let read = |moving: bool| {
        let (model, frame) = set.map_or((None, None), |s| s.drawn_in(moving));
        let own = frame.filter(|_| model.is_some());
        let to = own.map_or(Some(Rigid3::IDENTITY), |f| rigid(f, "jaw set frame").ok())?;
        Some((read_model_for_picture(folder, model.unwrap_or(&def.model))?, to))
    };
    let sides = [read(false)?, read(true)?];
    let along = [up, Vec3::new(slide.axis[0], slide.axis[1], slide.axis[2])];
    let of_parts = |role: PartRole| def.parts.iter().filter(move |p| p.role == role).flat_map(|p| &p.bodies).collect::<Vec<_>>();
    // What a version's jaws bolt onto is the vise's own. One with teeth or a lip has them on one
    // side only: on the outside they would face away from the stock.
    let own = match set {
        Some(s) if s.grips == JawGrip::Plain && s.grip_inset.unwrap_or(0.0) == 0.0 => Some(read_model_for_picture(folder, &def.model)?),
        _ => None,
    };
    let jaw = |moving: bool| {
        let (imported, to) = &sides[usize::from(moving)];
        let names: Vec<&String> = match (set, moving) {
            (Some(s), false) if !own_jaw(s, moving) => s.fixed_bodies.iter().collect(),
            (Some(s), true) if !own_jaw(s, moving) => s.moving_bodies.iter().collect(),
            (_, false) => of_parts(PartRole::FixedJaw),
            (_, true) => of_parts(PartRole::MovingJaw),
        };
        let on: Vec<JawBody> = own
            .iter()
            .flat_map(|own| {
                let role = if moving { PartRole::MovingJaw } else { PartRole::FixedJaw };
                let stays = |n: &&String| !names.contains(n) && set.is_none_or(|s| !s.replaces.contains(n));
                let found = of_parts(role).into_iter().filter(stays).filter_map(|n| own.bodies.iter().find(|b| &b.name == n));
                found.map(|b| jaw_body(&b.name, &b.body, &Rigid3::IDENTITY, along)).collect::<Vec<_>>()
            })
            .collect();
        let found = names.into_iter().filter_map(|n| imported.bodies.iter().find(|b| &b.name == n));
        let bodies: Vec<JawBody> = found.map(|b| jaw_body(&b.name, &b.body, to, along)).collect();
        reversed::turn_of(&bodies, &on, &seat, if moving { slide.axis.map(|a| -a) } else { slide.axis }).ok()
    };
    // A step is cut along the edge that holds: turned round, it would face away from the stock. A
    // soft blank shows no bolts to turn it on.
    let step = set.is_some_and(super::manufacture_gripper_step::changes_own_jaws);
    let (fixed, moving) = if step { (None, None) } else { (jaw(false), jaw(true)) };
    Some(JawsTurned { set: set.map(|s| s.name.clone()), fixed, moving })
}

/// How the jaws of `def` turn, for the jaws its model shows and each of its jaw versions; `None`
/// when a model of it can't be read now.
fn turns_of(folder: &Path, def: &FixtureDef) -> Option<Vec<JawsTurned>> {
    let sets = || std::iter::once(None).chain(def.jaw_sets.iter().map(Some)).map(|set| version(folder, def, set)).collect();
    kept_of(folder, def, None, sets)
}

/// `make` of `def`, worked out once for this folder and `what` of it is asked.
fn kept_of(folder: &Path, def: &FixtureDef, what: Option<&JawSet>, make: impl FnOnce() -> Option<Vec<JawsTurned>>) -> Option<Vec<JawsTurned>> {
    // By everything but what only names it.
    let key = {
        let def = FixtureDef { name: String::new(), source: String::new(), configs: Vec::new(), ..def.clone() };
        let asked = what.map_or(String::new(), |s| s.name.clone());
        sha256_hex(format!("{}\n{asked}\n{}", folder.display(), serde_json::to_string(&def).ok()?).as_bytes())
    };
    if let Ok(kept) = READ.lock()
        && let Some((_, turns)) = kept.iter().find(|(k, _)| *k == key)
    {
        return Some(turns.clone());
    }
    let turns = make()?;
    if let Ok(mut kept) = READ.lock() {
        kept.push((key, turns.clone()));
        let over = kept.len().saturating_sub(KEPT);
        kept.drain(..over);
    }
    Some(turns)
}

/// Whether both jaws of `u`, only its fixed one and only its moving one can be reversed with jaw set
/// `fitted` in it; `None` while its model isn't read, or can't be.
pub(super) fn can_turn(s: &Session, u: &FixtureUse, fitted: Option<&str>) -> Option<[bool; 3]> {
    u.def.slide?;
    let folder = Path::new(s.cam_fixture_folder.as_deref().unwrap_or_default());
    let set = u.def.jaw_sets.iter().find(|j| Some(j.name.as_str()) == fitted);
    // Only the jaws that are on: the others' models may not be read yet.
    let only = FixtureDef { jaw_sets: set.cloned().into_iter().collect(), ..u.def.clone() };
    let turns = kept_of(folder, &only, set, || Some(vec![version(folder, &only, set)?]))?;
    let mut turned = u.clone();
    Some([[true, true], [true, false], [false, true]].map(|[fixed, moving]| {
        turned.config.reversed = Some(ReversedJaws { fixed, moving, turns: turns.clone() });
        reversed::not_turned(&turned, set).is_none()
    }))
}

/// Reads off its model how each reversed jaw of `workholding` turns. A fixture whose model can't be
/// read now keeps what it was saved with.
pub(super) fn measure(s: &Session, workholding: &mut [FixtureUse]) {
    let folder = s.cam_fixture_folder.clone().unwrap_or_default();
    for u in workholding {
        let Some(r) = &mut u.config.reversed else { continue };
        if !(r.fixed || r.moving) {
            u.config.reversed = None;
        } else if let Some(turns) = turns_of(Path::new(&folder), &u.def) {
            r.turns = turns;
        }
    }
}

/// Which jaws of `u` (the fixed one, the moving one) to reverse so that it holds the stock `found`
/// says it must open too far for, and how wide it opens then: what the setup form offers. Jaws that
/// turn end for end go both; of ones that go to the outside one is enough when it opens so far, and
/// the fixed one, which a zero may stand on, stays if it can.
pub(super) fn wide_enough(s: &Session, u: &FixtureUse, fitted: Option<&str>, found: &SetupFinding) -> Option<([bool; 2], f64)> {
    let SetupFinding::OpeningOutOfRange { needed, .. } = found else { return None };
    if u.config.reversed.is_some() || u.config.cut.is_some() {
        return None;
    }
    let turns = turns_of(Path::new(s.cam_fixture_folder.as_deref().unwrap_or_default()), &u.def)?;
    let set = u.def.jaw_sets.iter().find(|j| Some(j.name.as_str()) == fitted);
    let outside = turns.iter().find(|t| t.set.as_deref() == fitted)?.moving.as_ref().is_some_and(|t| t.outside.is_some());
    let ways: &[[bool; 2]] = if outside { &[[false, true], [true, false], [true, true]] } else { &[[true, true]] };
    ways.iter().find_map(|&[fixed, moving]| {
        let mut turned = u.clone();
        turned.config.reversed = Some(ReversedJaws { fixed, moving, turns: turns.clone() });
        let whole = reversed::not_turned(&turned, set).is_none();
        let most = reversed::as_turned(&turned, set).def.slide.filter(|_| whole)?.open_max;
        (most >= *needed && reversed::least_opening(&turned, set) <= *needed).then_some(([fixed, moving], most))
    })
}
