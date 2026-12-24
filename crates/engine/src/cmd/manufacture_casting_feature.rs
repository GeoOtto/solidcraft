//! Which faces belong together as one hole, slot, pocket or notch, from any face of it, so one
//! click on a casting's copy closes the whole feature (George, 2026-12-24: "it should be able to
//! remove slots as well, not just holes. So like features in general").

use std::collections::BTreeSet;

use cad_geom::vec_geom::Vec3Geom;
use solidcraft_kernel::query::Query;
use solidcraft_kernel::{Body, FaceSurface, face_surface};
use solidcraft_kernel_api::Vec3;

/// Faces that turn by less than this across an edge (radians, 5 degrees) run on into each other.
const SMOOTH: f64 = 0.0873;

/// Cosine of [`SMOOTH`].
const SMOOTH_COS: f64 = 0.9962;

/// Cosine of 75 degrees: a mouth's chamfer turns by less than this from the wall it breaks, and
/// again to the face outside, where the wall itself turns by about 90.
const CHAMFER_COS: f64 = 0.2588;

/// The most faces a mouth's chamfer strip borders: its feature, the outside, its ends.
const STRIP: usize = 6;

/// The most faces a feature's own walls, floor and rounds come to: past it the hollow is the shape
/// between the casting's ribs, linked up by its rounds, not something cut into it.
const MOST: usize = 24;

/// How two faces meet along an edge.
#[derive(Clone, Copy, PartialEq)]
enum Meets {
    /// A corner sticking out of the metal: a feature's mouth.
    Out,
    /// A corner in the metal: a wall on a floor.
    In,
    /// Tangent: a round into the face beside it.
    Smooth,
}

/// How a round face lies in the metal.
#[derive(Clone, Copy, PartialEq)]
enum Round {
    No,
    /// The metal is outside it: a hole's wall, a pocket's corner, the round at a floor.
    Hollow,
    /// The metal is inside it: a boss, an outside corner.
    Boss,
}

/// A face beside another.
#[derive(Clone, Copy)]
struct Beside {
    face: usize,
    meets: Meets,
    /// The cosine of the angle the way out turns by from one to the other.
    turn: f64,
}

/// A body's faces as features are read from them. Read once for a body, then any number of faces
/// are asked of it at no cost.
pub struct FeatureMap {
    round: Vec<Round>,
    beside: Vec<Vec<Beside>>,
}

impl FeatureMap {
    pub fn of(body: &Body) -> Self {
        let faces = body.face_count();
        let mut map = Self { round: vec![Round::No; faces], beside: vec![Vec::new(); faces] };
        if body.is_mesh() {
            return map;
        }
        let q = Query::of(body);
        let accept = (q.tolerance().max(body.size() * 1e-9) * 10.0).max(1e-4);
        let out: BTreeSet<usize> = q.sharp_convex_edges(SMOOTH, accept).into_iter().map(|(e, _)| e).collect();
        let mut known = vec![false; faces];
        for e in 0..body.edge_count() {
            let on = q.edge_faces(e);
            let &[f, g] = on.as_slice() else { continue };
            let Some(p) = q.edge_interval(e).and_then(|[a, b]| q.edge_at(e, 0.5 * (a + b))).map(|(p, _)| p) else { continue };
            let normal = |f: usize| q.face_uv(f, p, accept).and_then(|uv| q.face_normal(f, uv));
            let (nf, ng) = (normal(f), normal(g));
            for (face, n) in [(f, nf), (g, ng)] {
                if let (Some(n), Some(done)) = (n, known.get_mut(face))
                    && !*done
                {
                    *done = true;
                    if let Some(r) = map.round.get_mut(face) {
                        *r = roundness(body, face, p, n);
                    }
                }
            }
            if f == g {
                continue;
            }
            let meets = match (nf, ng) {
                _ if out.contains(&e) => Meets::Out,
                (Some(a), Some(b)) if a.dot(b) >= SMOOTH_COS => Meets::Smooth,
                (Some(_), Some(_)) => Meets::In,
                // Not read: never joined across.
                _ => Meets::Out,
            };
            let turn = nf.zip(ng).map_or(-1.0, |(a, b)| a.dot(b));
            for (a, face) in [(f, g), (g, f)] {
                if let Some(list) = map.beside.get_mut(a) {
                    list.push(Beside { face, meets, turn });
                }
            }
        }
        map
    }

    fn beside(&self, f: usize) -> &[Beside] {
        self.beside.get(f).map_or(&[], Vec::as_slice)
    }

    fn round(&self, f: usize) -> Round {
        self.round.get(f).copied().unwrap_or(Round::No)
    }

    /// The faces met from `start` without leaving the hollow it is in: across inside corners, and
    /// across the rounds at them. A boss standing on a face is not of it.
    fn hollow(&self, start: usize) -> BTreeSet<usize> {
        let mut out = BTreeSet::from([start]);
        let mut todo = vec![start];
        while let Some(f) = todo.pop() {
            for b in self.beside(f) {
                let joined = match b.meets {
                    Meets::Out => false,
                    Meets::In => self.round(b.face) != Round::Boss && self.round(f) != Round::Boss,
                    Meets::Smooth => self.round(f) == Round::Hollow || self.round(b.face) == Round::Hollow,
                };
                if joined && out.insert(b.face) {
                    todo.push(b.face);
                }
            }
        }
        out
    }

    /// Whether `f` is of the casting's own shape: in a hollow of more faces than any feature has.
    pub fn is_own_shape(&self, f: usize) -> bool {
        self.hollow(f).len() > MOST
    }

    /// Whether `f` runs on smoothly into a face beside it: a round, or a face that ends in one.
    pub fn runs_on(&self, f: usize) -> bool {
        self.beside(f).iter().any(|b| b.meets == Meets::Smooth)
    }

    /// The faces of the feature `start` is on, in order: its walls, floor and rounds, and whatever
    /// lies only in it (a deeper step, a hole that ends in it, what stands in it). Just `start`
    /// where it is on no feature: an outside face, a boss, or a hollow that is the part's own shape.
    pub fn feature(&self, start: usize) -> Vec<usize> {
        let mut out = self.hollow(start);
        if out.len() > MOST || (out.len() == 1 && self.round(start) != Round::Hollow) {
            return vec![start];
        }
        while let Some(more) = self.lies_in(&out) {
            out.extend(more);
        }
        let mouth: Vec<usize> = self.around(&out).into_iter().filter(|c| self.breaks_the_mouth(*c, &out)).collect();
        out.extend(mouth);
        out.into_iter().collect()
    }

    /// `feature` with every hole, pocket or notch that breaks into it, which can keep it from
    /// closing; `None` where nothing does, or it comes to very many faces.
    pub fn with_what_breaks_in(&self, feature: &[usize]) -> Option<Vec<usize>> {
        let own: BTreeSet<usize> = feature.iter().copied().collect();
        let mut out = own.clone();
        for next in self.around(&own) {
            if self.round(next) == Round::Hollow {
                out.extend(self.feature(next));
            }
        }
        (out.len() > own.len() && out.len() <= 2 * MOST).then(|| out.into_iter().collect())
    }

    /// The faces that border `of` and are not in it.
    fn around(&self, of: &BTreeSet<usize>) -> BTreeSet<usize> {
        of.iter().flat_map(|f| self.beside(*f)).map(|b| b.face).filter(|g| !of.contains(g)).collect()
    }

    /// A hollow or boss that opens into the feature `of` and into nothing else but the faces the
    /// feature itself opens into (a slot open at both ends has them in common with its deeper step).
    fn lies_in(&self, of: &BTreeSet<usize>) -> Option<BTreeSet<usize>> {
        let around = self.around(of);
        around.iter().find_map(|next| {
            let mut inside = self.hollow(*next);
            // A boss's top borders only its side.
            let tops = self.around(&inside);
            inside.extend(tops.into_iter().filter(|t| !of.contains(t) && self.beside(*t).iter().all(|b| b.face == *next || of.contains(&b.face))));
            let all_here = inside.iter().all(|f| {
                let beside = self.beside(*f);
                let away = beside.iter().any(|b| !inside.contains(&b.face) && !of.contains(&b.face));
                let known = beside.iter().all(|b| inside.contains(&b.face) || of.contains(&b.face) || around.contains(&b.face));
                // A flat face by itself that goes on past the feature is the outside it opens into.
                known && !(away && inside.len() == 1 && self.round(*f) == Round::No)
            });
            (all_here && !inside.iter().any(|f| of.contains(f))).then_some(inside)
        })
    }

    /// Whether `c` is the chamfer or round broken on the feature `of`'s mouth.
    fn breaks_the_mouth(&self, c: usize, of: &BTreeSet<usize>) -> bool {
        let beside = self.beside(c);
        let breaks = |b: &Beside| match b.meets {
            Meets::Out => b.turn >= CHAMFER_COS,
            Meets::Smooth => self.round(c) == Round::Boss,
            Meets::In => false,
        };
        beside.len() <= STRIP
            && beside.iter().any(|b| of.contains(&b.face) && breaks(b))
            && beside.iter().any(|b| !of.contains(&b.face) && breaks(b))
    }

    /// Whether `f` is a round at a corner of the hollow it is in, running on into the faces beside
    /// it, not a hole's own wall.
    pub fn is_corner(&self, f: usize) -> bool {
        self.beside(f).iter().any(|b| b.meets == Meets::Smooth && self.round(b.face) == Round::No)
    }
}

/// A round solid that fills a stretch of a hole.
#[derive(Clone, Copy, Debug)]
pub struct Plug {
    pub base: Vec3,
    pub height: f64,
    pub radius: f64,
}

/// How closely the edges of a cone or round are followed for how far it reaches, mm; added to
/// what is read, so the plug is never short by it.
const SAG: f64 = 0.002;

/// The plugs that fill the hole whose faces are `hole`, round the axis `axis` (unit) through
/// `origin`: one for each stretch of it, as far along the axis and as wide as that stretch comes
/// anywhere. So they never leave part of the hole open, and stand proud where its mouth is on a
/// slanted or round face. `None` where a stretch can't be read.
pub fn plugs(body: &Body, hole: &[usize], origin: Vec3, axis: Vec3) -> Option<Vec<Plug>> {
    let q = Query::of(body);
    let fine = q.tolerance().max(1e-6);
    let along = |p: Vec3| (p - origin).dot(axis);
    let from_axis = |p: Vec3| (p - origin - axis * along(p)).length();
    let mut out: Vec<Plug> = Vec::new();
    for &f in hole {
        let ([mut lo, mut hi], mut radius) = ([f64::INFINITY, f64::NEG_INFINITY], 0.0_f64);
        let surface = face_surface(body, f);
        match surface {
            Some(FaceSurface::Plane { .. }) => continue,
            Some(FaceSurface::Cylinder { origin: own, axis: way, radius: r }) => {
                let reach = q.cylinder_axial_extent(f, fine)?;
                for t in reach.range {
                    // A hair more where the reach was read short of what was asked.
                    let spare = if reach.within_tolerance { fine } else { 0.01 * r };
                    let at = along(own + way.vec() * t);
                    (lo, hi) = (lo.min(at - spare), hi.max(at + spare));
                }
                radius = r;
            }
            _ => {
                for e in (0..body.edge_count()).filter(|e| q.edge_faces(*e).contains(&f)) {
                    for (_, p) in q.edge_points(e, SAG)? {
                        (lo, hi, radius) = (lo.min(along(p) - SAG), hi.max(along(p) + SAG), radius.max(from_axis(p) + SAG));
                    }
                }
                // A drill's point and a ball's end reach past their edge.
                let end = match surface {
                    Some(FaceSurface::Cone { apex, .. }) if q.face_contains(f, apex, 10.0 * fine) => Some(along(apex)),
                    Some(FaceSurface::Sphere { center, radius: r }) => {
                        let c = along(center);
                        Some(if 0.5 * (lo + hi) >= c { c - r } else { c + r })
                    }
                    _ => None,
                };
                if let Some(t) = end {
                    (lo, hi) = (lo.min(t), hi.max(t));
                }
            }
        }
        if !(lo.is_finite() && hi.is_finite() && radius > 0.0) {
            return None;
        }
        if hi - lo > fine {
            out.push(Plug { base: origin + axis * lo, height: hi - lo, radius });
        }
    }
    (!out.is_empty()).then_some(out)
}

/// How face `face` lies in the metal, from the way out `n` at `p` on it.
fn roundness(body: &Body, face: usize, p: Vec3, n: Vec3) -> Round {
    let off = |origin: Vec3, axis: Vec3| {
        let d = p - origin;
        d - axis * d.dot(axis)
    };
    let from_middle = match face_surface(body, face) {
        Some(FaceSurface::Cylinder { origin, axis, .. }) => off(origin, axis.vec()),
        Some(FaceSurface::Cone { apex, axis, .. }) => off(apex, axis.vec()),
        Some(FaceSurface::Sphere { center, .. }) => p - center,
        Some(FaceSurface::Torus { center, axis, major, .. }) => {
            let d = off(center, axis.vec());
            let reach = d.length();
            if reach <= 0.0 {
                return Round::No;
            }
            p - (center + d * (major / reach))
        }
        _ => return Round::No,
    };
    if n.dot(from_middle) < 0.0 { Round::Hollow } else { Round::Boss }
}
