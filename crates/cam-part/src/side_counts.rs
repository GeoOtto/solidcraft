//! For the log only: how often the ways the check has of telling a point's side are wrong on the
//! part itself. A few points are taken a known depth into and out of each face, along the face's
//! own direction, and asked of the kernel and of the check. It says counts by kind of face and
//! never a size or a place (Verify Vera, 2026-12-26: a run on a part with a false red must also
//! look for metal read as air, which hides a gouge).
//!
//! On a part of some hundred spline faces it takes minutes (row 39: 220 s), so it is made only in
//! an app started with [`ASKED_FOR`] set.

use std::collections::BTreeMap;
use std::sync::Mutex;

use solidcraft_kernel::PointClass;
use solidcraft_math::{Vec3, Vec3Geom};

use crate::{Member, PartSolid, box_gap, facets, stopped};

/// The environment variable that has the wrong sides of a part with a gouge counted into the log.
const ASKED_FOR: &str = "SOLIDCRAFT_COUNT_SIDES";

/// Whether the count was asked for.
pub(crate) fn wanted() -> bool {
    std::env::var_os(ASKED_FOR).is_some()
}

/// How deep the points are taken, mm: .002, .010 and .040 in.
const DEPTHS: [f64; 3] = [0.0508, 0.254, 1.016];
/// How many faces of a body are looked at, those without triangles first.
const MOST_FACES: usize = 250;
/// How many places away from a face's edges, and as many beside them.
const PLACES: usize = 2;
/// How far in from an edge a place beside it is, over the depth asked: another face square to this
/// one at that edge is then further off than the depth.
const BESIDE: f64 = 1.5;

/// The parts already counted in this run of the app, by their marks.
static DONE: Mutex<Vec<u64>> = Mutex::new(Vec::new());

/// What was said of the points of one kind of face.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Said {
    pub(crate) asked: usize,
    /// Metal said where there is air, at each of [`DEPTHS`].
    pub(crate) metal_in_air: [usize; 3],
    /// Air said where there is metal: a gouge hidden.
    pub(crate) air_in_metal: [usize; 3],
    /// On the part's own surface, or no answer.
    pub(crate) nothing: usize,
}

impl Said {
    fn add(&mut self, depth: usize, metal: bool, said: Option<bool>) {
        self.asked += 1;
        let wrong = match said {
            None => return self.nothing += 1,
            Some(s) if s == metal => return,
            Some(true) => &mut self.metal_in_air,
            Some(false) => &mut self.air_in_metal,
        };
        if let Some(n) = wrong.get_mut(depth) {
            *n += 1;
        }
    }

    fn words(&self) -> String {
        let three = |n: [usize; 3]| format!("{}/{}/{}", n[0], n[1], n[2]);
        format!("metal in air {}, air in metal {}, nothing {}", three(self.metal_in_air), three(self.air_in_metal), self.nothing)
    }
}

/// The counts of one kind of face, away from its edges or beside them: the kernel's word, then the
/// check's.
pub(crate) type Counts = BTreeMap<(String, bool), (Said, Said)>;

/// A point whose side is known.
struct Known {
    p: Vec3,
    depth: usize,
    metal: bool,
    beside: bool,
}

impl PartSolid {
    /// The counts of this part in words, the first time it is asked for in this run of the app;
    /// `check` is how the check tells a point's signed distance and `bare` the faces of each body
    /// that have no triangles.
    pub(crate) fn sides_counted(&self, bare: &dyn Fn(usize) -> Vec<usize>, check: &dyn Fn(Vec3) -> Option<f64>) -> Option<String> {
        let mark = [self.lo, self.hi]
            .iter()
            .flat_map(|v| [v.x, v.y, v.z])
            .fold(self.members.iter().map(|m| m.bounds.len() as u64).sum(), |h: u64, v| h.rotate_left(9) ^ v.to_bits());
        {
            let mut done = DONE.lock().ok()?;
            if done.contains(&mark) {
                return None;
            }
            done.push(mark);
        }
        let mut said = String::from("wrong sides at .002/.010/.040 in");
        for member in 0..self.members.len() {
            let (faces, of, counts) = self.count_sides(member, &bare(member), check)?;
            said += &format!("; body {member}, {faces} of its {of} faces");
            for ((kind, beside), (kernel, by_check)) in &counts {
                let place = if *beside { "beside an edge" } else { "away from its edges" };
                said += &format!("; {kind} {place}, {} asked: the kernel {}; the check {}", kernel.asked, kernel.words(), by_check.words());
            }
        }
        Some(said)
    }

    /// The counts of body `member`, with how many of how many faces they are from.
    pub(crate) fn count_sides(&self, member: usize, bare: &[usize], check: &dyn Fn(Vec3) -> Option<f64>) -> Option<(usize, usize, Counts)> {
        let m = self.members.get(member)?;
        let mut faces: Vec<usize> = bare.iter().copied().take(MOST_FACES).collect();
        let others: Vec<usize> = (0..m.bounds.len()).filter(|f| !bare.contains(f)).collect();
        let every = others.len().div_ceil((MOST_FACES - faces.len()).max(1)).max(1);
        faces.extend(others.iter().step_by(every).take(MOST_FACES - faces.len()));
        let edges = m.body.edge_faces_and_points();
        let mut counts = Counts::new();
        for &face in &faces {
            if stopped() {
                return None;
            }
            let lines: Vec<&[Vec3]> = edges.iter().filter(|(on, _)| on.iter().any(|&f| f as usize == face)).map(|(_, l)| l.as_slice()).collect();
            let kind = format!("{}{}", self.face_kind(member, face), if bare.contains(&face) { " without triangles" } else { "" });
            for k in self.known_points(m, member, face, &lines) {
                let kernel = m.body.classify_point(k.p).ok().and_then(|c| match c {
                    PointClass::Inside => Some(true),
                    PointClass::Outside => Some(false),
                    PointClass::OnBoundary => None,
                });
                let by_check = check(k.p).filter(|d| *d != 0.0 && !d.is_nan()).map(|d| d < 0.0);
                let of = counts.entry((kind.clone(), k.beside)).or_default();
                of.0.add(k.depth, k.metal, kernel);
                of.1.add(k.depth, k.metal, by_check);
            }
        }
        Some((faces.len(), m.bounds.len(), counts))
    }

    /// Points into and out of `face`, whose edges are `lines`. The side of each is known without
    /// asking for it: no face of the body comes nearer to it than the place on `face` it was taken
    /// from, so nothing lies between the two.
    fn known_points(&self, m: &Member, member: usize, face: usize, lines: &[&[Vec3]]) -> Vec<Known> {
        let on = |at: &[Vec3]| self.member_nearests(member, &[face], at).into_iter().map(|n| n.map(|(_, foot)| foot)).collect::<Vec<_>>();
        let off_edges = |p: Vec3| lines.iter().flat_map(|l| l.windows(2)).map(|w| facets::off_segment(p, w[0], w[1]).0).fold(f64::INFINITY, f64::min);
        // Between points of its edges, brought onto the face: the furthest from any edge.
        let rim: Vec<Vec3> = lines.iter().flat_map(|l| [l.first(), l.get(l.len() / 2)]).flatten().copied().collect();
        let rim: Vec<Vec3> = rim.iter().copied().step_by(rim.len().div_ceil(8).max(1)).collect();
        let between: Vec<Vec3> = rim.iter().enumerate().flat_map(|(i, &a)| rim.iter().skip(i + 1).map(move |&b| (a + b) * 0.5)).collect();
        let mut away: Vec<(f64, Vec3)> = on(&between).into_iter().flatten().map(|p| (off_edges(p), p)).filter(|(d, _)| d.is_finite()).collect();
        away.sort_by(|a, b| b.0.total_cmp(&a.0));
        away.truncate(PLACES);
        let mut feet: Vec<(Vec3, usize, bool)> = Vec::new();
        for (depth, deep) in DEPTHS.iter().enumerate() {
            feet.extend(away.iter().map(|&(_, p)| (p, depth, false)));
            let Some(&(room, middle)) = away.first() else { continue };
            let step = BESIDE * deep;
            if room > step {
                let from = rim.iter().step_by(rim.len().div_ceil(PLACES).max(1));
                let beside: Vec<Vec3> = from.filter_map(|&e| Some(e + (middle - e).normalized()? * step)).collect();
                feet.extend(on(&beside).into_iter().flatten().map(|p| (p, depth, true)));
            }
        }
        let ways: Vec<Option<Vec3>> = solidcraft_kernel::probe::probe(&m.body, "part side counts", |b| {
            feet.iter().map(|(p, ..)| b.outward_normal(face, [p.x, p.y, p.z]).and_then(|n| Vec3::new(n[0], n[1], n[2]).normalized())).collect()
        })
        .unwrap_or_default();
        let mut known = Vec::new();
        for (&(foot, depth, beside), way) in feet.iter().zip(ways) {
            let Some(way) = way else { continue };
            for metal in [true, false] {
                let d = DEPTHS[depth];
                let p = foot + way * if metal { -d } else { d };
                let near: Vec<usize> = (0..m.bounds.len()).filter(|&f| m.bounds.get(f).is_some_and(|b| box_gap(p, b.lo, b.hi) <= d)).collect();
                // The body's faces stand off one another by its tolerance and no more is asked.
                if near.is_empty() || self.member_distance(member, &near, p).is_some_and(|n| n >= d * (1.0 - 1e-3)) {
                    known.push(Known { p, depth, metal, beside });
                }
            }
        }
        known
    }
}
