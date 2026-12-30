//! Jaws turned end for end in a setup ([`solidcraft_cam_fixture::reversed`]): how each jaw goes
//! back on its bolts, read off the vise's own model, so the fixture library needs no numbers for it.

use std::path::Path;
use std::sync::Mutex;

use solidcraft_cam_fixture::edit::{FlatFace, HoleAxis};
use solidcraft_cam_fixture::place::rigid;
use solidcraft_cam_fixture::reversed::{self, JawBody, JawHole};
use solidcraft_doc::manufacture::model::{FixtureDef, FixtureUse, JawSet, JawsTurned, PartRole, ReversedJaws, SetupFinding};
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
/// holes and studs that run along `up`.
fn jaw_body(name: &str, body: &solidcraft_kernel::Body, to: &Rigid3, up: Vec3) -> JawBody {
    let mut out = JawBody { name: name.to_string(), flats: Vec::new(), holes: Vec::new() };
    let corners = |f: usize| face_corners(body, f).into_iter().map(|c| at(to.point(Vec3::new(c[0], c[1], c[2])))).collect();
    for f in 0..body.face_count() {
        match solidcraft_kernel::face_surface(body, f) {
            Some(FaceSurface::Plane { normal, point }) => {
                out.flats.push(FlatFace { point: at(to.point(point)), normal: at(to.vector(normal.vec())), corners: corners(f) });
            }
            Some(FaceSurface::Cylinder { origin, axis, .. }) => {
                let axis = to.vector(axis.vec());
                if axis.cross(up).len() < 0.01 && is_hole(body, f) {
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
    let jaw = |moving: bool| {
        let (imported, to) = &sides[usize::from(moving)];
        let of_parts = |role: PartRole| def.parts.iter().filter(move |p| p.role == role).flat_map(|p| &p.bodies).collect::<Vec<_>>();
        let names: Vec<&String> = match (set, moving) {
            (Some(s), false) if !own_jaw(s, moving) => s.fixed_bodies.iter().collect(),
            (Some(s), true) if !own_jaw(s, moving) => s.moving_bodies.iter().collect(),
            (_, false) => of_parts(PartRole::FixedJaw),
            (_, true) => of_parts(PartRole::MovingJaw),
        };
        let found = names.into_iter().filter_map(|n| imported.bodies.iter().find(|b| &b.name == n));
        let bodies: Vec<JawBody> = found.map(|b| jaw_body(&b.name, &b.body, to, up)).collect();
        reversed::turn_of(&bodies, &seat, if moving { slide.axis.map(|a| -a) } else { slide.axis }).ok()
    };
    let (fixed, moving) = (jaw(false), jaw(true));
    Some(JawsTurned { set: set.map(|s| s.name.clone()), fixed, moving })
}

/// How the jaws of `def` turn, for the jaws its model shows and each of its jaw versions; `None`
/// when a model of it can't be read now.
fn turns_of(folder: &Path, def: &FixtureDef) -> Option<Vec<JawsTurned>> {
    let key = {
        let what = FixtureDef { name: String::new(), source: String::new(), configs: Vec::new(), ..def.clone() };
        sha256_hex(format!("{}\n{}", folder.display(), serde_json::to_string(&what).ok()?).as_bytes())
    };
    if let Ok(kept) = READ.lock()
        && let Some((_, turns)) = kept.iter().find(|(k, _)| *k == key)
    {
        return Some(turns.clone());
    }
    let sets = std::iter::once(None).chain(def.jaw_sets.iter().map(Some));
    let turns: Vec<JawsTurned> = sets.map(|set| version(folder, def, set)).collect::<Option<_>>()?;
    if let Ok(mut kept) = READ.lock() {
        kept.push((key, turns.clone()));
        let over = kept.len().saturating_sub(KEPT);
        kept.drain(..over);
    }
    Some(turns)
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

/// How wide `u`, which `found` says must open too far for its stock, opens with both its jaws
/// reversed, when that is wide enough: what the setup form offers.
pub(super) fn wide_enough(s: &Session, u: &FixtureUse, fitted: Option<&str>, found: &SetupFinding) -> Option<f64> {
    let SetupFinding::OpeningOutOfRange { needed, .. } = found else { return None };
    if u.config.reversed.is_some() || u.config.cut.is_some() {
        return None;
    }
    let turns = turns_of(Path::new(s.cam_fixture_folder.as_deref().unwrap_or_default()), &u.def)?;
    let mut both = u.clone();
    both.config.reversed = Some(ReversedJaws { fixed: true, moving: true, turns });
    let set = u.def.jaw_sets.iter().find(|j| Some(j.name.as_str()) == fitted);
    let whole = reversed::not_turned(&both, set).is_none();
    let most = reversed::as_turned(&both, set).def.slide.filter(|_| whole)?.open_max;
    (most >= *needed).then_some(most)
}
