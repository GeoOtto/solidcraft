//! SolidCraft CAM: the design's bodies as solids the simulation checks toolpaths against.
//!
//! [`PartSolid`] is a cam-sim [`Obstacle`] made from kernel [`Body`]s: the part, so a gouge
//! check measures the real model, and fixtures, so a collision check measures the real vise.
//! Its signed distance is never more than the true one, so a check that prunes by it never
//! misses a gouge:
//! - **the sign** is the kernel's point classification (inside, outside, or on the boundary
//!   within the body's tolerance, which counts as 0), exact;
//! - **outside**, the size is a certified lower bound, never a solve: for each face, the larger
//!   of the distance to its box (the kernel's own box the face lies in) and the distance to its
//!   untrimmed surface less the body's tolerance (a face's edges may stand that far off it), in
//!   closed form for planes, cylinders, cones, spheres and tori, and by
//!   branch and bound over the control hulls for B-spline and NURBS surfaces (to
//!   [`PartSolid::spline_tolerance`]); the least over the faces. A face on any other surface is
//!   bounded by its box alone ([`PartSolid::box_only_faces`] counts them: a check against such a
//!   part reports clearances near them low, never high);
//! - **inside**, the size is the kernel's minimum-distance solve to the faces. A solve gives a
//!   point it found, so its distance is never less than the true depth: a gouge is never
//!   reported shallower than it is.
//!
//! Far from a body (further than [`PartSolid::exact_within`] outside its exact box) the distance
//! to that box is given instead, a lower bound too, so the check stays cheap where nothing is
//! near; a clearance that far is past what a check reports anyway (its `clearance_limit`).
//!
//! Taken away from another solid ([`solidcraft_cam_sim::Difference`] with this second), a
//! point outside the other solid but inside these bodies is reported by its depth here, which
//! errs deep: such a value is no lower bound of the difference's distance there. Use a
//! `PartSolid` as a part or fixture of its own, not as the second of a `Difference`.

#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

use solidcraft_cam_sim::{Obstacle, ObstacleError};
use solidcraft_kernel::{Body, PointClass};
use solidcraft_math::{Vec3, Vec3Geom};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::bound::{Need, SurfaceBound, box_gap};
pub use crate::facets::{FacetSolid, Took};

mod bound;
mod facets;
mod flat;
mod side_counts;
mod sides;
#[cfg(test)]
mod tests;
mod whole;

/// The default reach of the exact measure outside a body's box, mm: cam-sim's default
/// `clearance_limit` of 5 mm, so every clearance a default check reports is exact.
pub const EXACT_WITHIN: f64 = 5.0;

/// The default size B-spline patches are split down to, mm: a clearance near a spline face is
/// reported at most this much below the truth.
pub const SPLINE_TOLERANCE: f64 = 0.005;

/// The most patch splits one spline face's bound takes at one point; past it the bound so far
/// (lower, still sound) is used.
const SPLIT_BUDGET: usize = 4000;

/// One face: its box and its surface's bound.
struct FaceBound {
    lo: Vec3,
    hi: Vec3,
    surface: SurfaceBound,
    /// The torus its B-spline is proved to lie on ([`SurfaceBound::ring_of`]).
    ring: Option<SurfaceBound>,
    /// A cylinder's or cone's face: the heights along its axis it lies between, as its edges say
    /// ([`spans_along`]); `None` where only the box is known.
    along: Option<(f64, f64)>,
    /// A flat face without facets: its edges, which say where on its plane it ends.
    flat: OnceLock<flat::Flat>,
}

impl FaceBound {
    /// The face's surface, in closed form where that is known of it.
    fn closed(&self) -> &SurfaceBound {
        self.ring.as_ref().unwrap_or(&self.surface)
    }
}

/// How much less than the distance solved a torus may say of a face on it and still be the face's
/// bound: what the solve itself is good to. Where it says less, its nearest point is off the face.
const ON_A_RING: f64 = 1e-6;

/// One body and what is measured of it once.
struct Member {
    body: Body,
    /// The body's tolerance: how far a face's edges may stand off its surface.
    tolerance: f64,
    faces: Vec<usize>,
    bounds: Vec<FaceBound>,
    /// Its edges, walked ([`whole::Seams`]); `None` when the kernel cannot walk them.
    seams: Option<whole::Seams>,
    lo: Vec3,
    hi: Vec3,
    /// Set where a face of it could not be made into facets: the kernel's word on a point's side
    /// is then held against a second one ([`sides`]).
    doubtful: Option<Doubt>,
}

/// What goes with holding the kernel's word on a point's side against a second one.
struct Doubt {
    /// The sides told so far.
    settled: sides::Settled,
    /// The corners and edges looser than the body, within whose tolerance the kernel says a point
    /// is on the part: a point there is asked for itself, never read off a cube.
    loose: Vec<facets::Loose>,
}

/// The design's bodies (a part of one or more bodies, or a fixture) as one solid: their union.
pub struct PartSolid {
    members: Vec<Member>,
    /// Whether a call is using the members' own bodies. The kernel measures one body for one
    /// caller at a time, so a check spread over cores gives each other caller its own copies.
    primary_busy: AtomicBool,
    /// Copies of the members' bodies (one per member, in order) not in use: made from each body's
    /// record the first time a second caller needs them, and kept for the next.
    spares: Mutex<Vec<Vec<Body>>>,
    /// How many sets of copies have been made (`copies_kept` at most).
    copies: AtomicUsize,
    /// How many sets of copies may be made ([`copies_for`]).
    copies_kept: usize,
    lo: Vec3,
    hi: Vec3,
    exact_within: f64,
    spline_tolerance: f64,
}

impl std::fmt::Debug for PartSolid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PartSolid").field("bodies", &self.members.len()).field("lo", &self.lo).field("hi", &self.hi).finish()
    }
}

/// The body's edges walked, each with how far it stands off the faces it bounds. Measured
/// where the edge is shared by exactly two faces, or is a closed face's seam (used twice by that
/// one face) or a point edge of one face (a cone's apex, a sphere's pole), and every face it
/// bounds is on a plane, cylinder, cone or sphere: the most any point of its walked line is from
/// those surfaces ([`SurfaceBound::off_along`]). Any other edge (open, more than two faces, a
/// face on a torus or a spline) keeps the most the body states of it (its own tolerance, the
/// edge's, its own corners' beside them: [`stated_apart`]). A file's stated figure is one for all
/// its edges (a STEP's uncertainty, 0.01 mm in George's 102936), far above what clean geometry is
/// off by. Measured once, here, the same on any number of cores. `None` when the kernel cannot
/// walk the edges or name their faces.
///
/// Tells each face on a cylinder or cone how far along its axis it goes ([`FaceBound::along`]).
fn seams_of(body: &Body, bounds: &mut [FaceBound], tolerance: f64) -> Option<whole::Seams> {
    let (lines, off) = edges_off(body, bounds, tolerance)?;
    let spans = spans_along(&body.edge_faces_and_points(), &lines, &off, bounds);
    let (lines, off) = stated_apart(body, lines, &off, tolerance);
    let seams = whole::Seams::new(lines, &off)?;
    for (b, along) in bounds.iter_mut().zip(spans) {
        b.along = along;
    }
    Some(seams)
}

/// For each face on a cylinder or cone, the heights along its axis it lies between: those of its
/// edges, each as far out as the face's boundary may stand off it. On such a surface the height
/// has no peak but a cone's apex, so a face without its apex goes no further than its boundary.
/// The kernel's face box is wider by the body's tolerance: 0.01 mm down a hole's chamfer on an
/// imported part, where the cone is already narrower than a tool finishing the hole to size.
/// `None` for any other face, one with an edge whose stand-off was not measured, and a cone whose
/// box reaches its apex.
fn spans_along(on: &[(Vec<u32>, Vec<Vec3>)], lines: &[Vec<Vec3>], off: &[(f64, bool)], bounds: &[FaceBound]) -> Vec<Option<(f64, f64)>> {
    let mut spans: Vec<Option<(f64, f64)>> = vec![Some((f64::INFINITY, f64::NEG_INFINITY)); bounds.len()];
    for (((faces, _), line), &(off, measured)) in on.iter().zip(lines).zip(off) {
        for &f in faces {
            let (Some(b), Some(span)) = (bounds.get(f as usize), spans.get_mut(f as usize)) else { continue };
            let Some((origin, axis)) = b.surface.straight_sided(b.lo, b.hi).filter(|_| measured) else {
                *span = None;
                continue;
            };
            if let Some((lo, hi)) = span {
                let allow = whole::allowance(off);
                for p in line {
                    let h = (*p - origin).dot(axis);
                    (*lo, *hi) = (lo.min(h - allow), hi.max(h + allow));
                }
            }
        }
    }
    // A face with no edge named, or a height that is not a number, is not said.
    spans.into_iter().map(|s| s.filter(|(lo, hi)| lo <= hi && lo.is_finite() && hi.is_finite())).collect()
}

/// How many pieces a straight edge with a loose corner is cut into, each as far off its faces as
/// its looser end.
const TAPER: usize = 16;

/// The lines of [`edges_off`] with how far each stands off its faces, the corners' own tolerances
/// told: an edge whose stand-off was not measured may be off by its corner's as well, but only
/// there. One loose corner of an imported part (.87 mm on a die block, SurfCAM row 39) said of
/// every edge on a spline face kept every tool that near any of them from being cleared at once.
///
/// A straight edge runs between its corners' points, so it stands off by its share of each, all the
/// way along, and its faces may stand off it by its own on top. Any other is its own curve, joined
/// to its corners within their tolerance: a line of no length stands for each.
fn stated_apart(body: &Body, lines: Vec<Vec<Vec3>>, off: &[(f64, bool)], tolerance: f64) -> (Vec<Vec<Vec3>>, Vec<f64>) {
    let record = body.record();
    let corner = |v: u32| record.vertices.get(v as usize).map(|x| (Vec3::new(x.point[0], x.point[1], x.point[2]), x.tolerance));
    let mut out = (Vec::with_capacity(lines.len()), Vec::with_capacity(lines.len()));
    let mut add = |points: Vec<Vec3>, off: f64| {
        out.0.push(points);
        out.1.push(off);
    };
    for (e, (points, &(off, measured))) in lines.into_iter().zip(off).enumerate() {
        let edge = record.edges.get(e);
        let ends = edge.map(|x| x.vertices.map(corner)).unwrap_or_default();
        let loose = ends.iter().flatten().any(|c| c.1 > off.max(tolerance));
        if measured || !loose {
            add(points, off);
            continue;
        }
        let straight = edge.is_some_and(|x| matches!(x.curve, solidcraft_kernel::api::record::brep::Curve::Line { .. }));
        if straight && let (Some((a, ta)), Some((b, tb))) = (ends[0], ends[1]) {
            let at = |k: usize| k as f64 / TAPER as f64;
            for k in 0..TAPER {
                let (s, t) = (at(k), at(k + 1));
                let far = |s: f64| ta + (tb - ta) * s;
                add(vec![a + (b - a) * s, a + (b - a) * t], off + far(s).max(far(t)));
            }
            continue;
        }
        for (p, t) in ends.into_iter().flatten().filter(|c| c.1 > off) {
            add(vec![p], off + t);
        }
        add(points, off);
    }
    out
}

/// Whether the kernel work on this thread was asked to stop ([`solidcraft_kernel::Stop::within`]):
/// a part's own reading of the bodies stops with it.
pub(crate) fn stopped() -> bool {
    solidcraft_kernel::stop_token().is_some_and(|t| t.is_cancelled())
}

/// The walked edges of [`seams_of`], each with how far it stands off its faces and whether that
/// was measured (`false`: the stated tolerance).
fn edges_off(body: &Body, bounds: &[FaceBound], tolerance: f64) -> Option<(Vec<Vec<Vec3>>, Vec<(f64, bool)>)> {
    let lines = body.edge_polylines(whole::EDGE_CHORD).ok()?;
    let faces = body.edge_faces_and_points();
    if faces.len() != lines.len() {
        return None;
    }
    let record = body.record();
    let off = lines
        .iter()
        .zip(&faces)
        .enumerate()
        .map(|(e, (points, (on, _)))| {
            let stated = (body.edge_tolerance(e).map_or(tolerance, |t| t.max(tolerance)), false);
            let Some(first) = points.first() else { return stated };
            let point = points.iter().all(|p| (*p - *first).len() <= 1e-12);
            let surfaces: Vec<&SurfaceBound> = match on.as_slice() {
                [f, g] if f != g => match (bounds.get(*f as usize), bounds.get(*g as usize)) {
                    (Some(f), Some(g)) => vec![&f.surface, &g.surface],
                    _ => return stated,
                },
                [f] => {
                    // One face: its seam (used twice by it) or a point edge of it; never an
                    // open edge.
                    let uses = record.edges.get(e).map(|x| x.uses.as_slice()).unwrap_or(&[]);
                    let seam = uses.len() == 2 && uses.iter().all(|u| u.face == *f);
                    let degenerate = point && !uses.is_empty() && uses.iter().all(|u| u.face == *f);
                    match bounds.get(*f as usize) {
                        Some(b) if seam || degenerate => vec![&b.surface],
                        _ => return stated,
                    }
                }
                _ => return stated,
            };
            let pairs: Vec<(Vec3, Vec3)> = if points.len() < 2 {
                vec![(*first, *first)]
            } else {
                points
                    .windows(2)
                    .filter_map(|w| match w {
                        [a, b] => Some((*a, *b)),
                        _ => None,
                    })
                    .collect()
            };
            let mut worst = 0.0_f64;
            for (a, b) in pairs {
                for s in &surfaces {
                    match s.off_along(a, b) {
                        Some(d) => worst = worst.max(d),
                        None => return stated,
                    }
                }
            }
            (worst, true)
        })
        .collect();
    Some((lines, off))
}

fn failed(what: &str, e: impl std::fmt::Display) -> ObstacleError {
    ObstacleError::Failed(format!("{what}: {e}"))
}

impl PartSolid {
    /// The solid of `bodies` (each a solid body of the design, in the design's coordinates).
    ///
    /// # Errors
    /// [`ObstacleError::Failed`] for no bodies, a body that is a sheet or a mesh the kernel cannot
    /// measure, or a body whose box the kernel cannot give.
    pub fn new(bodies: Vec<Body>) -> Result<PartSolid, ObstacleError> {
        PartSolid::build(bodies, false)
    }

    /// [`PartSolid::new`] for a stock, which may also be a mesh body (an STL): one to read with
    /// [`FacetSolid::for_stock`] on its own triangles. The kernel has no faces to measure a mesh
    /// body by, so where that fails there is nothing to fall back on.
    ///
    /// # Errors
    /// As [`PartSolid::new`].
    pub fn for_stock(bodies: Vec<Body>) -> Result<PartSolid, ObstacleError> {
        PartSolid::build(bodies, true)
    }

    fn build(bodies: Vec<Body>, meshes: bool) -> Result<PartSolid, ObstacleError> {
        if bodies.is_empty() {
            return Err(ObstacleError::Failed("a part solid needs at least one body".into()));
        }
        let mut members = Vec::with_capacity(bodies.len());
        let mut lo = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
        let mut hi = -lo;
        for body in bodies {
            if stopped() {
                return Err(ObstacleError::Failed("stopped".into()));
            }
            let b = body.exact_bounds().map_err(|e| failed("the body's box", e))?;
            let (blo, bhi) = (Vec3::new(b.min.x, b.min.y, b.min.z), Vec3::new(b.max.x, b.max.y, b.max.z));
            if !(blo.is_finite() && bhi.is_finite()) {
                return Err(ObstacleError::Failed("the body's box is not finite".into()));
            }
            lo = lo.min(blo);
            hi = hi.max(bhi);
            let faces: Vec<usize> = (0..body.face_count()).collect();
            let boxes = match body.face_boxes() {
                Some(boxes) => boxes,
                // A mesh body's faces are not boxed: each is somewhere in the body's own box.
                None if meshes && body.is_mesh() => vec![b; faces.len()],
                None => return Err(failed("the faces' boxes", "the kernel could not box them")),
            };
            if boxes.len() != faces.len() {
                return Err(ObstacleError::Failed(format!("the kernel gave {} face boxes for {} faces", boxes.len(), faces.len())));
            }
            let mut bounds = Vec::with_capacity(faces.len());
            for (f, b) in boxes.iter().enumerate() {
                let (flo, fhi) = (Vec3::new(b.min.x, b.min.y, b.min.z), Vec3::new(b.max.x, b.max.y, b.max.z));
                if !(flo.is_finite() && fhi.is_finite() && flo.x <= fhi.x && flo.y <= fhi.y && flo.z <= fhi.z) {
                    return Err(ObstacleError::Failed(format!("face {f}'s box is not a box")));
                }
                let exact = body.face_exact(f);
                let surface = exact.as_ref().map_or(SurfaceBound::BoxOnly, |e| SurfaceBound::of(&e.surface, e.form.as_ref()));
                let ring = exact.and_then(|e| SurfaceBound::ring_of(&e.surface, &surface));
                bounds.push(FaceBound { lo: flo, hi: fhi, surface, ring, along: None, flat: OnceLock::new() });
            }
            let tolerance = body.tolerance();
            if !(tolerance.is_finite() && tolerance >= 0.0) {
                return Err(ObstacleError::Failed(format!("the body's tolerance {tolerance} is not a length")));
            }
            let seams = seams_of(&body, &mut bounds, tolerance);
            members.push(Member { body, tolerance, faces, bounds, seams, lo: blo, hi: bhi, doubtful: None });
        }
        let copies_kept = copies_for(members.iter().map(|m| m.faces.len()).sum(), cores());
        Ok(PartSolid {
            members,
            primary_busy: AtomicBool::new(false),
            spares: Mutex::new(Vec::new()),
            copies: AtomicUsize::new(0),
            copies_kept,
            lo,
            hi,
            exact_within: EXACT_WITHIN,
            spline_tolerance: SPLINE_TOLERANCE,
        })
    }

    /// How far outside a body's box the exact measure reaches, mm; further out the distance to
    /// the box is given (never more than the true distance).
    #[must_use]
    pub fn exact_within(&self) -> f64 {
        self.exact_within
    }

    /// The same solid with the exact measure reaching `mm` outside each body's box: set it to at
    /// least the check's `clearance_limit` for every clearance it reports to be exact.
    #[must_use]
    pub fn with_exact_within(mut self, mm: f64) -> PartSolid {
        if mm.is_finite() && mm >= 0.0 {
            self.exact_within = mm;
        }
        self
    }

    /// How finely spline faces are bounded, mm.
    #[must_use]
    pub fn spline_tolerance(&self) -> f64 {
        self.spline_tolerance
    }

    /// What the faces of body `member` (in the order given to [`PartSolid::new`]) say of the
    /// cylinder, from their own surfaces, boxes and edges ([`whole`]): an error is "not known";
    /// else it holds no point of any face so long as none of the points given (one on each
    /// surface it crosses, with that face) is on the body.
    pub(crate) fn member_misses_cylinder(&self, member: usize, c: &whole::Cylinder) -> Result<Vec<(usize, Vec3)>, Unsaid> {
        let m = self.members.get(member).ok_or(Unsaid::NoEdges)?;
        let seams = m.seams.as_ref().ok_or(Unsaid::NoEdges)?;
        // Clear of the body's box by more than any edge of it may be off.
        let by = seams.most();
        if c.box_clear_of(m.lo - Vec3::new(by, by, by), m.hi + Vec3::new(by, by, by)) {
            return Ok(Vec::new());
        }
        if let Some(edge) = seams.beside(c) {
            return Err(Unsaid::Edge(edge));
        }
        let mut ask = Vec::new();
        for (i, f) in m.bounds.iter().enumerate() {
            match f.closed().crossing(c, f.lo, f.hi, f.along) {
                whole::Crossing::Misses => {}
                whole::Crossing::Maybe(p) => ask.push((i, p)),
                whole::Crossing::Unknown => return Err(Unsaid::Face(i)),
            }
        }
        Ok(ask)
    }

    /// What kept body `member` from saying it is clear of a whole tool, in words for the log: sizes
    /// only, never where on the part.
    pub(crate) fn unsaid_words(&self, member: usize, why: Unsaid) -> String {
        let edge = |e: usize| self.members.get(member)?.seams.as_ref()?.words(e);
        match why {
            Unsaid::NoEdges => "its edges could not be read".into(),
            Unsaid::Edge(e) => format!("beside {}", edge(e).unwrap_or_else(|| "an edge".into())),
            Unsaid::Face(f) => format!("{} says nothing of it", self.face_words(member, f)),
            Unsaid::Side(f) => format!("the facets do not say whether it is in {}", self.face_words(member, f)),
        }
    }

    /// The kind and the size of face `face` of body `member`, for the log.
    pub(crate) fn face_words(&self, member: usize, face: usize) -> String {
        let Some(f) = self.members.get(member).and_then(|m| m.bounds.get(face)) else { return "a face".into() };
        let size = f.hi - f.lo;
        format!("{} {:.3} x {:.3} x {:.3} mm", self.face_kind(member, face), size.x, size.y, size.z)
    }

    /// The kind of face `face` of body `member`, for the log.
    pub(crate) fn face_kind(&self, member: usize, face: usize) -> &'static str {
        let Some(f) = self.members.get(member).and_then(|m| m.bounds.get(face)) else { return "a face" };
        match &f.surface {
            SurfaceBound::Plane { .. } => "a plane",
            SurfaceBound::Revolved { profile: bound::Profile::Line { slope, .. }, .. } if *slope == 0.0 => "a cylinder",
            SurfaceBound::Revolved { profile: bound::Profile::Line { .. }, .. } => "a cone",
            SurfaceBound::Revolved { .. } => "a ball or a torus",
            SurfaceBound::Patches(_) => "a spline face",
            SurfaceBound::BoxOnly => "a face of another kind",
        }
    }

    /// How far `p` is from the faces `faces` of body `member`, as the kernel solves it; `None`
    /// when it cannot.
    pub(crate) fn member_distance(&self, member: usize, faces: &[usize], p: Vec3) -> Option<f64> {
        self.member_nearest(member, faces, p).map(|(d, _)| d)
    }

    /// [`PartSolid::member_distance`], with the point of the faces that near.
    fn member_nearest(&self, member: usize, faces: &[usize], p: Vec3) -> Option<(f64, Vec3)> {
        let m = self.members.get(member)?;
        let lease = self.lease().ok()?;
        let near = lease.body(member, m).closest_to_point(faces, &[], [p.x, p.y, p.z]).ok()??;
        near.distance.is_finite().then(|| (near.distance, Vec3::new(near.to[0], near.to[1], near.to[2])))
    }

    /// [`PartSolid::member_distance`] of each of `points`, through one set-up of the solve.
    pub(crate) fn member_distances(&self, member: usize, faces: &[usize], points: &[Vec3]) -> Vec<Option<f64>> {
        self.member_nearests(member, faces, points).into_iter().map(|n| n.map(|(d, _)| d)).collect()
    }

    /// [`PartSolid::member_distances`], with the points of the faces that near.
    pub(crate) fn member_nearests(&self, member: usize, faces: &[usize], points: &[Vec3]) -> Vec<Option<(f64, Vec3)>> {
        let together = || -> Option<Vec<Option<(f64, Vec3)>>> {
            let m = self.members.get(member)?;
            let at: Vec<[f64; 3]> = points.iter().map(|p| [p.x, p.y, p.z]).collect();
            let near = self.lease().ok()?.body(member, m).closest_to_points(faces, &[], &at).ok()?;
            (near.len() == points.len()).then(|| {
                let said = |c: solidcraft_kernel::api::MembersClosest| (c.distance, Vec3::new(c.to[0], c.to[1], c.to[2]));
                near.into_iter().map(|c| c.map(said).filter(|(d, _)| d.is_finite())).collect()
            })
        };
        // One point the solve fails on fails them all: then each is asked alone.
        together().unwrap_or_else(|| points.iter().map(|&p| self.member_nearest(member, faces, p)).collect())
    }

    /// The part as if its bodies were modelled to `mm` (an imported STEP's tolerance), its
    /// faces meeting at their edges only to within that: tests only.
    #[cfg(test)]
    pub(crate) fn with_body_tolerance(mut self, mm: f64) -> PartSolid {
        for m in &mut self.members {
            m.tolerance = mm;
            if let Some(s) = &mut m.seams {
                s.met_within(mm);
            }
            for b in &mut m.bounds {
                b.along = None;
            }
        }
        self
    }

    /// The same solid with spline faces bounded to `mm` (above zero; finer is slower).
    #[must_use]
    pub fn with_spline_tolerance(mut self, mm: f64) -> PartSolid {
        if mm.is_finite() && mm > 0.0 {
            self.spline_tolerance = mm;
        }
        self
    }

    /// How many faces are on a surface bounded only by the face's box (neither analytic nor a
    /// B-spline): near them a clearance is reported lower than it is, down to 0. A caller should
    /// say so beside a check's findings when this is not 0.
    #[must_use]
    pub fn box_only_faces(&self) -> usize {
        self.members.iter().flat_map(|m| &m.bounds).filter(|f| f.surface.box_only()).count()
    }

    /// One body's signed distance at `p`: exact sign, a lower bound outside, a solve's depth
    /// (never shallower) inside.
    fn exact(&self, m: &Member, body: &Body, p: Vec3) -> Result<f64, ObstacleError> {
        if m.doubtful.is_some() {
            let told = self.sides_of(m, body, &[p])?;
            let &(class, bound) = told.first().ok_or_else(|| ObstacleError::Failed("no side told".into()))?;
            return self.located(m, body, p, class, bound);
        }
        SIDES.fetch_add(1, Ordering::Relaxed);
        let class = body.classify_point(p).map_err(|e| failed("point classification", e))?;
        self.located(m, body, p, class, None)
    }

    /// The side each of `points` lies on, and what [`PartSolid::beyond`] says of it where that was
    /// worked out. On a body with a face that would not make facets a side is read off its cube
    /// ([`sides::Cube`]) where there is room, and where not the kernel's word is held against a
    /// second and a third ask.
    fn sides_of(&self, m: &Member, body: &Body, points: &[Vec3]) -> Result<Vec<(PointClass, Option<f64>)>, ObstacleError> {
        let Some(doubt) = &m.doubtful else {
            SIDES.fetch_add(points.len() as u64, Ordering::Relaxed);
            let classes = body.classify_points(points).map_err(|e| failed("point classification", e))?;
            if classes.len() != points.len() {
                return Err(ObstacleError::Failed(format!("{} classes for {} points", classes.len(), points.len())));
            }
            return Ok(classes.into_iter().map(|c| (c, None)).collect());
        };
        let bounds: Vec<f64> = points.iter().map(|&p| self.beyond(m, p)).collect();
        let on_a_loose_line = |p: Vec3| doubt.loose.iter().any(|l| l.holds(p));
        let cubes: Vec<Option<sides::Cube>> =
            points.iter().zip(&bounds).map(|(&p, &room)| sides::Cube::about(p, room, m.tolerance).filter(|_| !on_a_loose_line(p))).collect();
        let mut told: Vec<Option<PointClass>> = self.by_cubes(doubt, body, &cubes)?;
        let left: Vec<usize> = (0..points.len()).filter(|&i| told.get(i).is_some_and(Option::is_none)).collect();
        if !left.is_empty() {
            let at: Vec<Vec3> = left.iter().filter_map(|&i| points.get(i).copied()).collect();
            SIDES.fetch_add(at.len() as u64, Ordering::Relaxed);
            let mut classes = body.classify_points(&at).map_err(|e| failed("point classification", e))?;
            if classes.len() != at.len() {
                return Err(ObstacleError::Failed(format!("{} classes for {} points", classes.len(), at.len())));
            }
            let steps: Vec<Option<f64>> = left
                .iter()
                .zip(&at)
                .zip(&classes)
                .map(|((&i, p), &c)| {
                    if c == PointClass::OnBoundary {
                        return None;
                    }
                    // The faces' own surfaces say how near a face can be; a surface that runs on
                    // past its face can say next to nothing, and then the kernel's nearest point does.
                    sides::step_in(*bounds.get(i)?, sides::FURTHEST, m.tolerance).or_else(|| {
                        let near = body.closest_to_point(&m.faces, &[], [p.x, p.y, p.z]).ok()??;
                        sides::step_in(near.distance, sides::FURTHEST_SOLVED, m.tolerance)
                    })
                })
                .collect();
            hold(body, &at, &steps, &mut classes)?;
            self.held_further(m, body, &at, &mut classes)?;
            for (&i, c) in left.iter().zip(classes) {
                if let Some(t) = told.get_mut(i) {
                    *t = Some(c);
                }
            }
        }
        // A side is set for each by now; one that was not would be the part's own surface.
        Ok(told.into_iter().zip(bounds).map(|(c, b)| (c.unwrap_or(PointClass::OnBoundary), Some(b))).collect())
    }

    /// Each of `points` told inside right beside a face, where the second and third ask can still be
    /// on the wrong line ([`sides::cramped`]), told by two points further off that face on the same
    /// side ([`sides::further`]): outside only where both say so. Those told outside stand: most of a check's points are beside a wall.
    fn held_further(&self, m: &Member, body: &Body, points: &[Vec3], classes: &mut [PointClass]) -> Result<(), ObstacleError> {
        let (mut which, mut at) = (Vec::new(), Vec::new());
        for (i, (&p, &c)) in points.iter().zip(classes.iter()).enumerate() {
            if c != PointClass::Inside || !sides::cramped(self.beyond(m, p)) {
                continue;
            }
            // A check can hold thousands of these, each a solve on the whole body.
            if stopped() {
                return Err(ObstacleError::Failed("stopped".into()));
            }
            let Some(near) = body.closest_to_point(&m.faces, &[], [p.x, p.y, p.z]).map_err(|e| failed("nearest point", e))? else { continue };
            let [x, y, z] = near.to;
            if let Some(two) = sides::further(p, Vec3::new(x, y, z), &|q| self.beyond(m, q)) {
                which.push(i);
                at.extend(two);
            }
        }
        if at.is_empty() {
            return Ok(());
        }
        // Each has more room than `cramped` asks for, so this goes no deeper.
        let told = self.sides_of(m, body, &at)?;
        let mut turned = 0_u64;
        for (i, two) in which.into_iter().zip(told.as_chunks::<2>().0) {
            let outside = two.iter().all(|(side, _)| *side == PointClass::Outside);
            if let Some(c) = classes.get_mut(i).filter(|_| outside) {
                *c = PointClass::Outside;
                turned += 1;
            }
        }
        TURNED.fetch_add(turned, Ordering::Relaxed);
        Ok(())
    }

    /// The side of each of `cubes`' middles, those not asked before asked together.
    fn by_cubes(&self, doubt: &Doubt, body: &Body, cubes: &[Option<sides::Cube>]) -> Result<Vec<Option<PointClass>>, ObstacleError> {
        let mut all: Vec<sides::Cube> = cubes.iter().flatten().copied().collect();
        all.sort_unstable();
        all.dedup();
        let mut side: BTreeMap<sides::Cube, Option<PointClass>> = BTreeMap::new();
        let mut ask = Vec::new();
        for (&cube, known) in all.iter().zip(doubt.settled.known(&all)) {
            match known {
                Some(s) => {
                    side.insert(cube, s);
                }
                None => ask.push(cube),
            }
        }
        if !ask.is_empty() {
            let at: Vec<Vec3> = ask.iter().map(|c| c.middle()).collect();
            let steps: Vec<Option<f64>> = ask.iter().map(|c| Some(c.step())).collect();
            let mut classes: Vec<PointClass> = sides_asked(body, &at)?.into_iter().map(|c| c.unwrap_or(PointClass::OnBoundary)).collect();
            hold(body, &at, &steps, &mut classes)?;
            let told: Vec<_> = ask.into_iter().zip(classes.into_iter().map(|c| (c != PointClass::OnBoundary).then_some(c))).collect();
            doubt.settled.keep(told.iter().copied());
            side.extend(told);
        }
        Ok(cubes.iter().map(|c| c.and_then(|c| side.get(&c).copied().flatten())).collect())
    }

    /// The bodies a call measures with: the members' own when no other call is using them, else
    /// a set of copies of them, so calls on several cores never wait for one another. Once
    /// its sets of copies (`copies_for`) are out, a further call shares the members' own bodies and waits for
    /// the kernel (each copy holds the whole part, so their number is kept to a few).
    fn lease(&self) -> Result<Lease<'_>, ObstacleError> {
        let began = web_time::Instant::now();
        if self.primary_busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_ok() {
            return Ok(Lease { part: self, spare: None, owns_primary: true, began });
        }
        let kept = self.spares.lock().map_err(|_| ObstacleError::Failed("the part's spare bodies were lost".into()))?.pop();
        if let Some(spare) = kept {
            return Ok(Lease { part: self, spare: Some(spare), owns_primary: false, began });
        }
        if self.copies.try_update(Ordering::AcqRel, Ordering::Acquire, |n| (n < self.copies_kept).then_some(n + 1)).is_err() {
            return Ok(Lease { part: self, spare: None, owns_primary: false, began });
        }
        let spare = self
            .members
            .iter()
            .map(|m| Body::from_record((*m.body.shared_record()).clone()))
            .collect::<Result<Vec<Body>, _>>()
            .map_err(|e| failed("a copy of the body", e))?;
        Ok(Lease { part: self, spare: Some(spare), owns_primary: false, began })
    }

    /// [`Obstacle::signed_distances`] on this thread, with one lease of the bodies.
    fn signed_distances_here(&self, points: &[Vec3]) -> Result<Vec<f64>, ObstacleError> {
        let lease = self.lease()?;
        let mut best = vec![f64::INFINITY; points.len()];
        for (k, m) in self.members.iter().enumerate() {
            let body = lease.body(k, m);
            // The points this body's box could still bring nearer, and of those the ones near
            // enough for its exact faces: classified together, one classification of the body.
            let mut exact: Vec<usize> = Vec::new();
            for (i, (p, b)) in points.iter().zip(best.iter_mut()).enumerate() {
                let gap = box_gap(*p, m.lo, m.hi);
                if gap >= *b {
                    continue;
                }
                if gap > self.exact_within {
                    *b = gap;
                } else {
                    exact.push(i);
                }
            }
            if exact.is_empty() {
                continue;
            }
            let at: Vec<Vec3> = exact.iter().filter_map(|&i| points.get(i).copied()).collect();
            let classes = self.sides_of(m, body, &at)?;
            // Inside points need the kernel's nearest point; asked together, one shape of the
            // faces and one set of the body's search objects serve them all.
            let inside: Vec<[f64; 3]> = at.iter().zip(&classes).filter(|&(_, c)| c.0 == PointClass::Inside).map(|(p, _)| [p.x, p.y, p.z]).collect();
            let mut nearest = if inside.is_empty() {
                Vec::new()
            } else {
                body.closest_to_points(&m.faces, &[], &inside).map_err(|e| failed("nearest point", e))?
            }
            .into_iter();
            for ((&i, &p), (class, bound)) in exact.iter().zip(&at).zip(classes) {
                let d = if class == PointClass::Inside {
                    inside_depth(p, nearest.next().flatten().map(|c| c.distance))?
                } else {
                    self.located(m, body, p, class, bound)?
                };
                if let Some(b) = best.get_mut(i) {
                    *b = b.min(d);
                }
            }
        }
        Ok(best)
    }

    /// The signed distance of `p` once the kernel has said where it lies, `bound` being
    /// [`PartSolid::beyond`] there where it is known.
    fn located(&self, m: &Member, body: &Body, p: Vec3, class: PointClass, bound: Option<f64>) -> Result<f64, ObstacleError> {
        if class == PointClass::OnBoundary {
            return Ok(0.0);
        }
        if class == PointClass::Outside {
            return Ok(bound.unwrap_or_else(|| self.beyond(m, p)));
        }
        let near = body.closest_to_point(&m.faces, &[], [p.x, p.y, p.z]).map_err(|e| failed("nearest point", e))?;
        inside_depth(p, near.map(|c| c.distance))
    }

    /// The least any of the body's faces can be from `p`, by their surfaces and by its box.
    fn beyond(&self, m: &Member, p: Vec3) -> f64 {
        self.outside(m, p).max(box_gap(p, m.lo, m.hi))
    }

    /// A lower bound of the distance from `p` (outside) to the body's faces: the least over the
    /// faces of the larger of the box gap and the surface bound.
    fn outside(&self, m: &Member, p: Vec3) -> f64 {
        self.outside_of(m, m.bounds.iter(), p, f64::INFINITY)
    }

    /// [`PartSolid::outside`] of the faces `faces` alone, solved as `near` away. A face on a torus
    /// that says no less than that is not bounded by its patches, a hundred times the work.
    fn outside_of<'a>(&self, m: &Member, faces: impl Iterator<Item = &'a FaceBound>, p: Vec3, near: f64) -> f64 {
        let mut order: Vec<(f64, &FaceBound)> = faces.map(|f| (box_gap(p, f.lo, f.hi), f)).collect();
        order.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut best = f64::INFINITY;
        for (gap, f) in order {
            if gap >= best {
                break;
            }
            // The face's edges may stand off its surface by up to the body's tolerance, so the
            // surface's bound gives that much up (the box already holds the edges).
            // One no nearer than the best so far need not be bounded any finer.
            let lower = |s: &SurfaceBound| s.lower_to(p, f.lo, f.hi, self.spline_tolerance, SPLIT_BUDGET, Need::Fine(best + m.tolerance));
            let ring = f.ring.as_ref().map(lower).filter(|d| *d >= near - ON_A_RING);
            let surface = ring.unwrap_or_else(|| lower(&f.surface)) - m.tolerance;
            let d = gap.max(surface);
            best = best.min(d);
        }
        if best.is_finite() { best } else { 0.0 }
    }
}

/// How near the depth found a corner radius must say the tool is in it, mm, to be why
/// ([`Obstacle::corner_radius_cut`]): what a part check's depth and the turns looked at are good to.
const SAME_DEPTH: f64 = 0.02;

/// How far behind a corner radius the part is looked for, mm, at least: past the tolerance within
/// which an imported body says only that a point is on it.
const BEHIND: f64 = 0.05;

/// How far round the tool its corner is looked at: this many places in each quarter turn.
const CORNER_TURNS: u32 = 64;

/// How many faces' corners are looked behind for one gouge.
const CORNERS_TRIED: usize = 4;

impl PartSolid {
    /// [`Obstacle::corner_radius_cut`], `inside` saying whether a place is in the material: asked
    /// once for a face at most, and of [`CORNERS_TRIED`] in all.
    pub(crate) fn corner_radius_where(
        &self,
        tip: Vec3,
        axis: Vec3,
        radius: f64,
        corner: f64,
        depth: f64,
        inside: &dyn Fn(Vec3) -> bool,
    ) -> Option<f64> {
        let axis = axis.normalized()?;
        let numbers = [radius, corner, depth].iter().all(|x| x.is_finite());
        if !(tip.is_finite() && numbers && corner >= 0.0 && corner <= radius && depth > 0.0) {
            return None;
        }
        let x = axis.any_perp();
        let y = axis.cross(x);
        let ways = (0..CORNER_TURNS).flat_map(|k| {
            let t = f64::from(k) / f64::from(CORNER_TURNS);
            let (c, s) = ((1.0 - t * t) / (1.0 + t * t), 2.0 * t / (1.0 + t * t));
            [x * c + y * s, y * c - x * s, -(x * c + y * s), x * s - y * c]
        });
        // The middle of the tool's corner each way round: of a sharp one the corner itself.
        let corners: Vec<(Vec3, Vec3)> = ways.map(|out| (out, tip + out * (radius - corner) + axis * corner)).collect();
        // How far each is from saying the depth found, the radius, and a place behind it.
        let mut found: Vec<(f64, f64, Vec3)> = Vec::new();
        for f in self.members.iter().flat_map(|m| &m.bounds) {
            let Some(r) = f.closed().round_of(axis).filter(|r| *r > corner) else { continue };
            let size = f.hi - f.lo;
            // Up the tool a corner radius is about as high as itself, its box a little more, and
            // half a hole twice that.
            let high = (size.x * axis.x).abs() + (size.y * axis.y).abs() + (size.z * axis.z).abs();
            if high > 1.5 * r || box_gap(tip, f.lo, f.hi) > radius + r + depth {
                continue;
            }
            let at = corners.iter().filter_map(|&(out, c)| {
                let (off, away) = f.closed().beside(c, 0.0)?;
                let miss = (off + corner - depth).abs();
                let foot = c - away * off;
                // A tool's bottom corner goes into an inside one down and outwards: what else of the
                // ring is that near is no part of the round.
                let into = away.dot(axis) < 0.0 && away.dot(out) > 0.0;
                let there = into && miss <= SAME_DEPTH && box_gap(foot, f.lo, f.hi) <= SAME_DEPTH;
                // A tool whose corner is the round's own must be clear here: past the round's middle,
                // out or down, it is in the wall or the floor whatever its corner is.
                let theirs = c + (axis - out) * (r - corner);
                let past = f.closed().beside(theirs, 0.0).map_or(Vec3::ZERO, |(off, away)| away * (off + r));
                let there = there && past.dot(out) <= SAME_DEPTH && past.dot(axis) >= -SAME_DEPTH;
                there.then(|| (miss, r, foot + away * (0.5 * depth).max(BEHIND)))
            });
            found.extend(at.min_by(|a, b| a.0.total_cmp(&b.0)));
        }
        // An outside round curves the other way: there the tool would be in the air.
        found.sort_by(|a, b| a.0.total_cmp(&b.0));
        found.into_iter().take(CORNERS_TRIED).find(|&(_, _, behind)| inside(behind)).map(|(_, r, _)| r)
    }
}

impl Obstacle for PartSolid {
    fn words_at(&self, _p: Vec3) -> Option<String> {
        let said = "the exact part, which has no triangles to ask".to_string();
        let counted = self.sides_counted(&|_| Vec::new(), &|q| self.signed_distance(q).ok());
        Some(counted.map_or_else(|| said.clone(), |c| format!("{said}; {c}")))
    }

    fn corner_radius_cut(&self, tip: Vec3, axis: Vec3, radius: f64, corner: f64, depth: f64) -> Option<f64> {
        self.corner_radius_where(tip, axis, radius, corner, depth, &|p| self.signed_distance(p).is_ok_and(|d| d < 0.0))
    }

    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        if !p.is_finite() {
            return Err(ObstacleError::Failed(format!("the point {p:?} is not finite")));
        }
        let lease = self.lease()?;
        let mut best = f64::INFINITY;
        for (k, m) in self.members.iter().enumerate() {
            let gap = box_gap(p, m.lo, m.hi);
            // Not nearer than the best so far, or far enough that its box will do.
            if gap >= best {
                continue;
            }
            let d = if gap > self.exact_within { gap } else { self.exact(m, lease.body(k, m), p)? };
            best = best.min(d);
        }
        Ok(best)
    }

    fn signed_distances(&self, points: &[Vec3]) -> Result<Vec<f64>, ObstacleError> {
        if let Some(p) = points.iter().find(|p| !p.is_finite()) {
            return Err(ObstacleError::Failed(format!("the point {p:?} is not finite")));
        }
        // A large batch is spread over the cores, each piece with its own copies of the bodies
        // ([`PartSolid::lease`]); every point's distance is the same however it is batched.
        let pieces = solidcraft_cam_par::threads().min(points.len() / PAR_POINTS);
        if pieces > 1 {
            let size = points.len().div_ceil(pieces);
            let parts = solidcraft_cam_par::try_map(pieces, |k| {
                let from = (k * size).min(points.len());
                let to = ((k + 1) * size).min(points.len());
                points.get(from..to).map_or_else(|| Ok(Vec::new()), |chunk| self.signed_distances_here(chunk))
            })?;
            return Ok(parts.into_iter().flatten().collect());
        }
        self.signed_distances_here(points)
    }

    fn distance_bounds(&self, points: &[Vec3]) -> Result<Vec<f64>, ObstacleError> {
        // From the faces' boxes and surfaces alone, no classification: the nearest face is at
        // least this far whichever side of the body `p` lies.
        Ok(points
            .iter()
            .map(|&p| {
                if !p.is_finite() {
                    return 0.0;
                }
                self.members.iter().map(|m| box_gap(p, m.lo, m.hi).max(self.outside(m, p)).max(0.0)).fold(f64::INFINITY, f64::min)
            })
            .map(|b| if b.is_finite() { b } else { 0.0 })
            .collect())
    }

    fn clear_along(&self, points: &[Vec3], dir: Vec3, level: f64, margin: f64) -> Result<Vec<f64>, ObstacleError> {
        // A face lies inside its box and within the body's tolerance of its surface: the ray
        // keeps clear of the distance `level` from the face while it is short of the box (grown
        // by that much) or while its surface says so, whichever is longer. The least over the
        // faces holds for the body's whole surface.
        if !(dir.is_finite() && margin.is_finite() && margin >= 0.0 && level.is_finite() && level >= 0.0) {
            return Ok(vec![0.0; points.len()]);
        }
        Ok(points
            .iter()
            .map(|&p| {
                if !p.is_finite() {
                    return 0.0;
                }
                let mut least = f64::INFINITY;
                for m in &self.members {
                    let grow = level + margin + m.tolerance;
                    let by = Vec3::new(grow, grow, grow);
                    if bound::ray_to_box(p, dir, m.lo - by, m.hi + by) >= least {
                        continue;
                    }
                    // Asked once a member, when a face needs it.
                    let mut edges: Option<f64> = None;
                    for f in &m.bounds {
                        let near = bound::ray_to_box(p, dir, f.lo - by, f.hi + by);
                        if near >= least {
                            continue;
                        }
                        let (surface, slab) =
                            f.surface.clear_along(p, dir, level, margin, m.tolerance, f.lo, f.hi, self.spline_tolerance, SPLIT_BUDGET);
                        let along = if slab {
                            let e = *edges.get_or_insert_with(|| m.seams.as_ref().map_or(0.0, |s| s.ray_clear(p, dir, level + margin)));
                            surface.min(e)
                        } else {
                            surface
                        };
                        least = least.min(near.max(along));
                        if least <= 0.0 {
                            return 0.0;
                        }
                    }
                }
                least.max(0.0)
            })
            .collect())
    }

    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        // Without asking the kernel: a box clear of every body's box is at least that far from
        // the bodies. One that reaches into a body's box goes no deeper into the body than it
        // goes into that box along any one axis (the body lies inside its box), so a flat of the
        // tool lying on the top of the part is known not to be in it without a search. No upper
        // bound is claimed (far away the distance given is only a lower one).
        let mut lo = f64::INFINITY;
        for m in &self.members {
            let g = box_box_gap((min, max), (m.lo, m.hi));
            let bound = if g > 0.0 { g } else { -(box_box_reach((min, max), (m.lo, m.hi)) + m.tolerance) };
            lo = lo.min(bound);
        }
        Some(Ok((lo, f64::INFINITY)))
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        (self.lo, self.hi)
    }
}

/// The fewest points a core is given when a batch of signed distances is spread over cores.
const PAR_POINTS: usize = 512;

/// The bodies one call measures with ([`PartSolid::lease`]): given back when the call ends.
struct Lease<'a> {
    part: &'a PartSolid,
    /// Copies of the members' bodies, or `None` for the members' own.
    spare: Option<Vec<Body>>,
    /// Whether this lease holds the members' own bodies for itself (and frees them at its end).
    owns_primary: bool,
    began: web_time::Instant,
}

/// How many calls have measured with an exact part, and the time in them, ns ([`exact_asked`]).
static ASKED: (AtomicU64, AtomicU64) = (AtomicU64::new(0), AtomicU64::new(0));

/// How many times the exact bodies of any part have been asked since the app started, and the
/// seconds spent there, every core's added up: for a log line, as a slow check is nearly always
/// one that the facets leave to the exact part.
#[must_use]
pub fn exact_asked() -> (u64, f64) {
    (ASKED.0.load(Ordering::Relaxed), ASKED.1.load(Ordering::Relaxed) as f64 * 1e-9)
}

/// How many points the exact part has told the side of ([`sides_told`]).
static SIDES: AtomicU64 = AtomicU64::new(0);

/// How many points the exact bodies of any part have told in or out since the app started: for the
/// same log line, as on a faulty body a single one of them can be told wrong.
#[must_use]
pub fn sides_told() -> u64 {
    SIDES.load(Ordering::Relaxed)
}

/// How many of the first answers were turned round by a second and a third ([`sides_turned`]).
static TURNED: AtomicU64 = AtomicU64::new(0);

/// How many points a body with a face without facets was told to be on the wrong side of at first,
/// and two more asks put right, since the app started: for the same log line.
#[must_use]
pub fn sides_turned() -> u64 {
    TURNED.load(Ordering::Relaxed)
}

/// [`sides::held`] with the kernel's own answers for `body`.
fn hold(body: &Body, points: &[Vec3], steps: &[Option<f64>], classes: &mut [PointClass]) -> Result<(), ObstacleError> {
    let turned = sides::held(points, steps, classes, &mut |at: &[Vec3]| sides_asked(body, at))?;
    TURNED.fetch_add(turned as u64, Ordering::Relaxed);
    Ok(())
}

/// The side the kernel tells each of `at`; `None` for one it cannot tell.
fn sides_asked(body: &Body, at: &[Vec3]) -> Result<Vec<Option<PointClass>>, ObstacleError> {
    SIDES.fetch_add(at.len() as u64, Ordering::Relaxed);
    let said = match body.classify_points(at) {
        Ok(all) if all.len() == at.len() => all.into_iter().map(Some).collect(),
        // One point the kernel cannot tell fails them all: then each is asked alone.
        _ => at.iter().map(|&p| body.classify_point(p).ok()).collect(),
    };
    // A stop makes every ask fail, which is no answer to go on with.
    if stopped() { Err(ObstacleError::Failed("stopped".into())) } else { Ok(said) }
}

/// Why the faces' own surfaces do not say that a body is clear of a whole tool
/// ([`PartSolid::member_misses_cylinder`]).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Unsaid {
    /// Its edges could not be walked.
    NoEdges,
    /// The tool is beside this edge (of the walked ones).
    Edge(usize),
    /// This face's surface says nothing of it.
    Face(usize),
    /// The tool crosses this face's surface, and the facets do not say that the face is not there.
    Side(usize),
}

/// The tools no part cleared whole since [`take_not_cleared`]: how many, and why the first
/// [`REASONS_KEPT`] of them.
static NOT_CLEARED: (AtomicU64, Mutex<BTreeMap<String, u64>>) = (AtomicU64::new(0), Mutex::new(BTreeMap::new()));

/// How many are asked why: words for each of millions would slow the check they are about.
const REASONS_KEPT: u64 = 200;

/// Keeps `why` a tool was not cleared whole, for the log.
pub(crate) fn not_cleared(why: impl FnOnce() -> String) {
    if NOT_CLEARED.0.fetch_add(1, Ordering::Relaxed) < REASONS_KEPT
        && let Ok(mut kept) = NOT_CLEARED.1.lock()
    {
        *kept.entry(why()).or_default() += 1;
    }
}

/// How many tools were not cleared whole since the last call, and why the first of them were not,
/// the most common first: a tool that is not has its surface searched, which is where a slow check
/// spends its time. Counted for every part checked at the time, for a log line.
pub fn take_not_cleared() -> (u64, Vec<(String, u64)>) {
    let mut why: Vec<_> = NOT_CLEARED.1.lock().map(|mut kept| std::mem::take(&mut *kept)).unwrap_or_default().into_iter().collect();
    why.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    (NOT_CLEARED.0.swap(0, Ordering::Relaxed), why)
}

/// How many sets of copies of the bodies a part makes at most: with its own bodies, that many
/// plus one calls measure at once.
const COPIES_MADE: usize = 7;

/// A part of at most this many faces may have a set of copies for every core: one copy of a
/// machined plate costs a few tens of MB (about 21-25 times its STEP file).
const SMALL_PART_FACES: usize = 500;

/// The most sets of copies made of a small part, whatever the core count.
const SMALL_PART_COPIES: usize = 31;

/// How many sets of copies a part of `faces` faces makes on a machine of `cores` cores:
/// [`COPIES_MADE`], or for a small part one per core besides the caller's (George's shop PCs have
/// 22-24; with 7 a check sat on 8 of them, 2026-12-09), at most [`SMALL_PART_COPIES`].
fn copies_for(faces: usize, cores: usize) -> usize {
    if faces <= SMALL_PART_FACES { cores.saturating_sub(1).clamp(COPIES_MADE, SMALL_PART_COPIES) } else { COPIES_MADE }
}

/// The machine's cores (1 where it cannot say, as in a browser).
fn cores() -> usize {
    std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
}

impl Lease<'_> {
    /// Member `k`'s body (`m`) in this lease.
    fn body<'b>(&'b self, k: usize, m: &'b Member) -> &'b Body {
        self.spare.as_ref().and_then(|s| s.get(k)).unwrap_or(&m.body)
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        ASKED.0.fetch_add(1, Ordering::Relaxed);
        ASKED.1.fetch_add(u64::try_from(self.began.elapsed().as_nanos()).unwrap_or(u64::MAX), Ordering::Relaxed);
        if let Some(s) = self.spare.take() {
            if let Ok(mut kept) = self.part.spares.lock() {
                kept.push(s);
            }
        } else if self.owns_primary {
            self.part.primary_busy.store(false, Ordering::Release);
        }
    }
}

/// The signed distance of `p`, inside, from the kernel's distance to the nearest point of the
/// faces.
fn inside_depth(p: Vec3, distance: Option<f64>) -> Result<f64, ObstacleError> {
    let d = distance.ok_or_else(|| ObstacleError::Failed(format!("the kernel found no nearest point to {p:?}")))?;
    if !(d.is_finite() && d >= 0.0) {
        return Err(ObstacleError::Failed(format!("the kernel's distance {d} at {p:?}")));
    }
    Ok(-d)
}

/// How far box `a` reaches into box `b` at most, for boxes that touch or overlap: the least over
/// the axes of the depth of `a`'s deepest point past either face of `b`. No point of `a` is
/// further than this inside `b`.
fn box_box_reach(a: (Vec3, Vec3), b: (Vec3, Vec3)) -> f64 {
    let r = |lo0: f64, hi0: f64, lo1: f64, hi1: f64| (hi0 - lo1).min(hi1 - lo0).max(0.0);
    r(a.0.x, a.1.x, b.0.x, b.1.x).min(r(a.0.y, a.1.y, b.0.y, b.1.y)).min(r(a.0.z, a.1.z, b.0.z, b.1.z))
}

/// How far apart two boxes are (0 when they touch or overlap).
fn box_box_gap(a: (Vec3, Vec3), b: (Vec3, Vec3)) -> f64 {
    let g = |lo0: f64, hi0: f64, lo1: f64, hi1: f64| (lo1 - hi0).max(lo0 - hi1).max(0.0);
    let (x, y, z) = (g(a.0.x, a.1.x, b.0.x, b.1.x), g(a.0.y, a.1.y, b.0.y, b.1.y), g(a.0.z, a.1.z, b.0.z, b.1.z));
    (x * x + y * y + z * z).sqrt()
}
