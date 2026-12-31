//! [`FacetSolid`]: the part measured on its facets, with the exact part asked only where a gouge
//! may be.
//!
//! A part check asks the signed distance at many points where the tool runs along the part's
//! walls; on the exact part each such point is a kernel classification (a ray cast through the
//! faces), milliseconds a point, and a 3D Adaptive along a plate's walls never finished (George's
//! a big plate, 2026-12-09). George chose facets within tolerance for everything (2026-12-08), so:
//!
//! - the part is meshed at `chord` (a small share of the check's tolerance), and the mesh is used
//!   only when it is closed and consistently turned (every edge between exactly two triangles,
//!   once each way, no triangle without area, enclosing a positive volume); else
//!   [`FacetSolid::from_part`] gives the exact part back to be used as it was;
//! - a face the mesher could not mesh leaves a gap in it, allowed only where the gap's edges run
//!   along that face (a face whose facets do not hold together is left bare too): a point nearer the facets than the bare face is measured as ever, one
//!   nearer the bare face by that face's own surface bound, its side told by a ray that keeps
//!   clear of every bare face; where neither says, the exact part is asked at that point. One such
//!   face, or one flat facet, used to send the whole part to the exact faces (SurfCAM row 39's die
//!   block, 2026-12-22: a Post not done in sixteen minutes);
//! - the distance to the mesh is signed by the angle-weighted pseudo-normal at its nearest
//!   point (vertex, edge or face), which is exact for a closed mesh;
//! - the mesh stands off the true surface by at most `chord` (the mesher's promise) and the
//!   B-rep's own edges by its tolerance, so the true signed distance is never below the mesh's
//!   less `slack` = 2 × (`chord` + the body's tolerance) (a point between the two surfaces has
//!   both distances within that of 0). The value given is the mesh's less `slack`: never above
//!   the true one, and as 1-Lipschitz as the mesh's own, as [`Obstacle`] asks;
//! - a corner or an edge of a looser tolerance than the body's own (an imported file's corner
//!   standing off the edges that meet there) lets the mesh stand that much further off, but only
//!   on the facets at it: those carry the difference as an allowance of their own
//!   ([`Facets::loosen`]), and the rest of the part is measured as closely as before;
//! - a point that may be a gouge (below −`gate`, the check's tolerance) is settled: well below
//!   it (by twice the slack) it surely is one, and is given the facets' own distance, within
//!   `slack` of the true depth; in the thin band between, the exact part is asked. A gouge is
//!   never missed (a point deeper than `gate` is deeper than that on the facets too), and one
//!   is never reported that is not one.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use cad_geom::det::DetMath;
use solidcraft_cam_sim::{Obstacle, ObstacleError};
use solidcraft_kernel::api::Mesh;
use solidcraft_kernel::api::record::brep::Curve;
use solidcraft_kernel::{Body, MeshTolerance, PointClass};
use solidcraft_math::{Vec3, Vec3Geom};

use crate::bound::{Need, SurfaceBound, box_gap, ray_to_box};
use crate::flat::{Flat, Near};
use crate::whole::{Crossing, Cylinder, EDGE_CHORD};
use crate::{Member, PartSolid, side_counts};

/// The most triangles a part is measured on; a finer mesh than this is not made, and the exact
/// part is used.
const MAX_TRIANGLES: usize = 4_000_000;

/// The largest number of triangles in one leaf of the search tree.
const LEAF: usize = 4;

/// The most parts more than there are triangles that slim ones are cut into, for a mesh of few
/// ([`Facets::in_parts`]); no more than one more for each triangle for one of many.
const PARTS_LEAST: usize = 2048;

/// The size coordinates are welded to, mm: two mesh nodes of neighbouring faces at the same
/// place are one node. Far below any chord used.
const WELD: f64 = 1e-7;

/// One box of the search tree: a leaf holds triangles `first..first + count` of `order`; a branch
/// its two children at `first` and `first + 1`... held as indices in `left`/`right`.
#[derive(Clone, Copy, Debug)]
struct Node {
    lo: Vec3,
    hi: Vec3,
    /// For a leaf, the first of its triangles in `order`; for a branch, its left child.
    first: u32,
    /// For a leaf, how many triangles; 0 for a branch (whose right child is `first + 1`).
    count: u32,
    /// The most any triangle under it may stand off the true surface past the body's `slack`.
    extra: f64,
}

/// Which part of a triangle a point is nearest to.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Feature {
    Vertex(usize),
    /// The edge from corner `k` to corner `k + 1` (mod 3).
    Edge(usize),
    Face,
}

/// The ways a point is looked along to tell which side of the part it is on: none along an axis
/// or in a plane parts are made of.
const LOOKS: [[f64; 3]; 6] =
    [[0.137, 0.211, 0.968], [0.953, 0.173, 0.249], [-0.227, 0.941, 0.251], [-0.931, -0.259, 0.257], [0.193, -0.947, 0.257], [-0.163, 0.229, -0.960]];

/// The most steps one look takes past one bare face.
const LOOK_STEPS: usize = 24;

/// The most splits one bound of a bare spline face takes: past it the bound so far stands, and
/// where that says too little the exact part does. Where a mesh's open edge is asked whether it
/// lies along a bare face the bound so far may let a gap count as lying along it: it only runs out
/// within a few slacks of that face, too near for a gap that matters (Verify Vera, 2026-12-23).
const GAP_SPLITS: usize = 150;

/// The most splits of a bare spline face's patches one look past it takes.
const LOOK_SPLITS: usize = 400;

/// The most balls a cylinder is covered with to clear it of one bare face.
const MOST_BALLS: usize = 16;

/// The most facets of one piece of a part with bare faces looked beside for a point whose side can
/// be held against the exact part.
const HELD_AGAINST: usize = 32;

/// How many more of those points must say one thing of a piece than the other before it is taken:
/// on a faulty body the kernel tells a single point wrong here and there (SurfCAM row 39).
const HELD_BY: usize = 3;

/// Where on a facet they are taken, as shares of its corners: a piece of one facet or two has
/// enough of them.
const HELD_AT: [[f64; 3]; 4] = [[1.0 / 3.0; 3], [0.6, 0.2, 0.2], [0.2, 0.6, 0.2], [0.2, 0.2, 0.6]];

/// The most times one triangle at a loose corner is halved to clear a tool of it.
const SLAB_SPLITS: usize = 32;

/// Why a read whose kernel work was stopped gives no facets.
const STOPPED: &str = "stopped";

/// How square to a facet, as a cosine, a point must stand off its nearest point for the facet to say
/// which side it is on ([`Facets::side_off`]): some 10 degrees, more than a facet of a small corner
/// radius leans from the true face, and less than a solve that stopped short would leave.
const SQUARE: f64 = 0.985;

/// How far a distance worked out from faces in closed form may be off ([`Facets::by_closed_faces`]):
/// this share of the check's tolerance, and in mm never more than that share of a 0.01 mm one.
const CLOSED_TO: f64 = 0.1;
const CLOSED_MOST: f64 = 0.001;

/// Nearer the surface than this the side means nothing: the depth there is none.
const ON_THE_SURFACE: f64 = 1e-6;

/// How many times faces whose facets do not hold together are left bare and the rest tried again.
const BARE_ROUNDS: usize = 8;

const A_GAP: &str = "the facets have a gap (an edge with one triangle)";

/// Why facets are not one closed surface, and the faces they are on, where that is known.
#[derive(Debug)]
struct Broken {
    why: String,
    on: Vec<u32>,
}

impl Broken {
    fn on(why: &str, faces: impl IntoIterator<Item = u32>) -> Broken {
        Broken { why: why.to_string(), on: faces.into_iter().collect() }
    }
}

impl From<String> for Broken {
    fn from(why: String) -> Broken {
        Broken { why, on: Vec::new() }
    }
}

impl From<&str> for Broken {
    fn from(why: &str) -> Broken {
        Broken::on(why, [])
    }
}

/// One body's mesh, ready to measure: closed but for its bare faces.
#[derive(Debug)]
struct Facets {
    nodes_at: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    /// Each triangle's unit normal.
    face_normal: Vec<Vec3>,
    /// Each node's angle-weighted pseudo-normal (not unit: only its direction is used); zero
    /// where it is on a bare face's edge, as is such an edge's own.
    node_normal: Vec<Vec3>,
    /// Each triangle's edges' pseudo-normals (the sum of the two triangles' normals), edge `k`
    /// from corner `k` to corner `k + 1`.
    edge_normal: Vec<[Vec3; 3]>,
    tree: Vec<Node>,
    order: Vec<u32>,
    /// A tree and its order for [`Facets::nearest`] alone, where some triangles are long and slim: each
    /// in it several times, in boxes of its parts ([`Facets::in_parts`]). Empty where none is.
    parts: (Vec<Node>, Vec<u32>),
    lo: Vec3,
    hi: Vec3,
    /// The value is the mesh's signed distance less this.
    slack: f64,
    /// How much further than `slack` allows each node may stand off the true surface: 0 but at a
    /// corner or an edge of a looser tolerance than the body's, and round a triangle the mesher
    /// could not keep to its chord. Between a triangle's corners, its
    /// share of theirs ([`Facets::leeway`]).
    extra: Vec<f64>,
    /// How much further than `slack` allows each face of the body may end past its edges: the
    /// most of its own edges and corners. Empty where none is loose.
    past_edges: Vec<f64>,
    /// The body's faces with no facets, by their index in it.
    bare: Vec<usize>,
    /// The body's corners and edges looser than the body, until the exact part takes them.
    loose: Vec<Loose>,
    /// Each triangle's piece: bare faces may cut the mesh into several, each turned one way
    /// throughout (its edges say so) but not tied to the others' by any edge.
    piece: Vec<u32>,
    /// The face each triangle is on, where told.
    on: Vec<u32>,
    /// What reading them took.
    took: Took,
}

/// Where the time of reading a part's facets went, in seconds.
#[derive(Clone, Copy, Debug, Default)]
pub struct Took {
    /// The kernel's mesh.
    pub mesh: f64,
    /// Putting the facets together, over every round.
    pub join: f64,
    /// Asking the exact part which side of each piece is out.
    pub sides: f64,
    /// How many times they were put together: once more for every lot of faces left bare.
    pub rounds: usize,
    /// A number that is the same whenever the kernel's mesh is, to the last bit.
    pub mark: u64,
    /// The pieces, and the faces of them, left bare because too few points told their side, or
    /// told it at odds: with one point to go by they had been taken.
    pub undecided: (usize, usize),
    /// The flat faces that had no triangles, or none that joined up, and were given some from the
    /// facets round them.
    pub filled: usize,
}

/// The faces whose triangles are left out (tests), and whether they may be filled again.
#[derive(Clone, Copy, Default)]
struct LeftOut<'a> {
    faces: &'a [usize],
    filled: bool,
}

/// `h` with `v` put into it (FNV-1a, a word at a time).
fn mixed(h: u64, v: u64) -> u64 {
    (h ^ v).wrapping_mul(0x0100_0000_01b3).rotate_left(29)
}

/// A mesh's mark: of its points' and triangles' every bit, in their order.
fn mesh_mark(points: &[Vec3], triangles: &[[u32; 3]]) -> u64 {
    let h = points.iter().flat_map(|p| [p.x, p.y, p.z]).fold(0xcbf2_9ce4_8422_2325, |h, v| mixed(h, v.to_bits()));
    triangles.iter().flatten().fold(h, |h, &i| mixed(h, u64::from(i)))
}

/// What the facets say of one point: the true signed distance is from `low` to `high`, and the
/// facets' own (or a bare face's, where that is nearer and measured) is `mesh`.
#[derive(Clone, Copy, Debug)]
struct Reading {
    low: f64,
    mesh: f64,
    high: f64,
    /// How far apart `low` and `high` stand where only the slack there parts them: any further,
    /// and a bare face left the distance open.
    room: f64,
}

/// What of a mesh is nearest a point.
#[derive(Clone, Copy, Debug)]
struct Nearest {
    /// How far the mesh is.
    far: f64,
    /// The least of each facet's distance less its `extra`: the true surface of the meshed faces
    /// is no nearer than this less the slack.
    least: f64,
    /// The least of each facet's distance plus its `extra`: the true surface is no further than
    /// this plus the slack.
    most: f64,
    /// Below 0 behind the mesh, above 0 in front of it, and 0 on it or where its nearest point is
    /// on a bare face's edge.
    side: f64,
    /// The nearest triangle.
    facet: usize,
}

/// An edge, or a piece of one, that the mesh may stand further off than the body's tolerance says;
/// a corner is one of no length.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Loose {
    line: [Vec3; 2],
    /// The tolerance at each end; between them, its share of both.
    at: [f64; 2],
}

impl Reading {
    /// Nothing near.
    const NONE: Reading = Reading { low: f64::INFINITY, mesh: f64::INFINITY, high: f64::INFINITY, room: 0.0 };

    /// The distance to the nearer of two bodies.
    fn min(self, o: Reading) -> Reading {
        Reading { low: self.low.min(o.low), mesh: self.mesh.min(o.mesh), high: self.high.min(o.high), room: self.room.max(o.room) }
    }
}

impl Loose {
    /// A corner at `p`: for tests.
    #[cfg(test)]
    pub(crate) fn at_corner(p: Vec3, tolerance: f64) -> Loose {
        Loose { line: [p, p], at: [tolerance; 2] }
    }

    /// One from `line`'s start to its end, stated to `at` there: for tests.
    #[cfg(test)]
    pub(crate) fn between(line: [Vec3; 2], at: [f64; 2]) -> Loose {
        Loose { line, at }
    }

    /// The most of its tolerance that a place is asked about ([`Loose::at`]).
    pub(crate) const FURTHEST: f64 = 2.0;

    /// The box of every place that any of the questions here can say is at it.
    pub(crate) fn about(&self) -> [Vec3; 2] {
        let [a, b] = self.line;
        let out = Loose::FURTHEST * self.widest() + 2.0 * EDGE_CHORD;
        // A tolerance that is no number holds everywhere.
        let out = if out.is_finite() { out + 1e-9 } else { f64::INFINITY };
        let out = Vec3::new(out, out, out);
        [a.min(b) - out, a.max(b) + out]
    }

    pub(crate) fn middle(&self) -> Vec3 {
        (self.line[0] + self.line[1]) * 0.5
    }

    /// How much further than `slack` allows the mesh may stand off the true surface at its node
    /// `p`, on a body of `tolerance`: twice what this is looser by, as `slack` counts the body's
    /// own; 0 where `p` is not on it (within its tolerance and the walk's chord).
    fn extra(&self, p: Vec3, tolerance: f64) -> f64 {
        let ([a, b], [ta, tb]) = (self.line, self.at);
        let (off, along) = off_segment(p, a, b);
        if off <= self.reach() { (2.0 * (ta + (tb - ta) * along - tolerance)).max(0.0) } else { 0.0 }
    }

    /// The looser of its ends.
    fn widest(&self) -> f64 {
        self.at[0].max(self.at[1])
    }

    /// Whether `p` is within its tolerance of it, where the kernel says a point is on the part.
    pub(crate) fn holds(&self, p: Vec3) -> bool {
        off_segment(p, self.line[0], self.line[1]).0 <= self.reach()
    }

    /// Its tolerance at `foot`, a place on the body, where that is on it, or no further from it than
    /// `share` of that tolerance.
    pub(crate) fn at(&self, foot: Vec3, share: f64) -> Option<f64> {
        let ([a, b], [ta, tb]) = (self.line, self.at);
        let (off, along) = off_segment(foot, a, b);
        let t = ta + (tb - ta) * along;
        (off <= share * t + 2.0 * EDGE_CHORD).then_some(t)
    }

    /// How far from it a node of the mesh on it may be.
    fn reach(&self) -> f64 {
        self.widest() + 2.0 * EDGE_CHORD
    }
}

/// The part's bodies on facets, with the exact part for points that may be a gouge.
#[derive(Debug)]
pub struct FacetSolid {
    exact: PartSolid,
    bodies: Vec<Facets>,
    gate: f64,
}

impl FacetSolid {
    /// The part `exact` measured on facets of `chord` mm (above zero), the exact part asked at
    /// points below −`gate` mm. `Err` gives the exact part back, with why the facets cannot be
    /// used (most of a body's faces could not be meshed, too many triangles).
    ///
    /// # Errors
    /// The exact part and the reason, as above: the caller measures with it as before.
    pub fn from_part(exact: PartSolid, chord: f64, gate: f64) -> Result<FacetSolid, (Box<PartSolid>, String)> {
        if !(chord.is_finite() && chord > 0.0 && gate.is_finite() && gate >= 0.0) {
            return Err((Box::new(exact), format!("facets of {chord} mm, gate {gate} mm")));
        }
        FacetSolid::read(exact, chord, gate, false, LeftOut::default())
    }

    /// [`FacetSolid::from_part`], or with `stock` [`FacetSolid::for_stock`]: a mesh body on its own
    /// triangles too, and no face bare. The triangles of the faces `left_out` are left out (tests).
    fn read(mut exact: PartSolid, chord: f64, gate: f64, stock: bool, left_out: LeftOut<'_>) -> Result<FacetSolid, (Box<PartSolid>, String)> {
        let mut bodies = Vec::with_capacity(exact.members.len());
        for m in &exact.members {
            if crate::stopped() {
                return Err((Box::new(exact), STOPPED.into()));
            }
            if m.body.is_mesh() && !stock {
                return Err((Box::new(exact), "a mesh body is measured as it is".into()));
            }
            match Facets::of(m, chord, left_out) {
                // Beside a bare face the value may stand well below the true one until the exact
                // part is asked, and a stock never asks it.
                Ok(f) if stock && !f.bare.is_empty() => {
                    return Err((Box::new(exact), format!("{} face(s) could not be made into facets", f.bare.len())));
                }
                Ok(f) => bodies.push(f),
                Err(why) => return Err((Box::new(exact), why)),
            }
        }
        for (m, f) in exact.members.iter_mut().zip(&mut bodies) {
            if !f.bare.is_empty() || f.took.filled > 0 {
                m.doubtful = Some(crate::Doubt { settled: crate::sides::Settled::default(), loose: std::mem::take(&mut f.loose).into() });
            }
        }
        Ok(FacetSolid { exact, bodies, gate })
    }

    /// The part `exact` measured on its facets alone, for a stock read off a body: the value is
    /// never above the true one, so the stock is never smaller than the body, and at most twice
    /// the slack below it (2 × (`chord` + the body's tolerance) each). The exact part is not
    /// asked anywhere: a stock's columns cross the surface in steps of a hundredth of a cell, and
    /// asking it at each took hours on an imported body (George, 2026-12-22). A mesh body (an
    /// STL) is read on its own triangles.
    ///
    /// # Errors
    /// As [`FacetSolid::from_part`].
    pub fn for_stock(exact: PartSolid, chord: f64) -> Result<FacetSolid, (Box<PartSolid>, String)> {
        if !(chord.is_finite() && chord > 0.0) {
            return Err((Box::new(exact), format!("facets of {chord} mm")));
        }
        FacetSolid::read(exact, chord, f64::MAX, true, LeftOut::default())
    }

    /// The most a solid read by [`FacetSolid::for_stock`] stands outside the body, mm.
    #[must_use]
    pub fn proud(&self) -> f64 {
        2.0 * self.slack()
    }

    /// [`FacetSolid::from_part`] of a one-body part as if the mesher had left out `left_out`, with
    /// those faces bare: for tests.
    #[cfg(test)]
    pub(crate) fn with_bare_faces(exact: PartSolid, chord: f64, gate: f64, left_out: &[usize]) -> Result<FacetSolid, String> {
        FacetSolid::read(exact, chord, gate, false, LeftOut { faces: left_out, filled: false }).map_err(|(_, why)| why)
    }

    /// The same, the flat ones then given triangles from the facets round them.
    #[cfg(test)]
    pub(crate) fn with_filled_faces(exact: PartSolid, chord: f64, gate: f64, left_out: &[usize]) -> Result<FacetSolid, String> {
        FacetSolid::read(exact, chord, gate, false, LeftOut { faces: left_out, filled: true }).map_err(|(_, why)| why)
    }

    /// The same with no flat face known by its edges, as if none said all of its outline: for tests.
    #[cfg(test)]
    pub(crate) fn without_flats(mut self) -> FacetSolid {
        for b in self.exact.members.iter_mut().flat_map(|m| &mut m.bounds) {
            b.flat = std::sync::OnceLock::new();
        }
        self
    }

    /// [`FacetSolid::for_stock`] of a one-body part as if the mesher had left out `left_out`: for
    /// tests.
    #[cfg(test)]
    pub(crate) fn stock_with_bare_faces(exact: PartSolid, chord: f64, left_out: &[usize]) -> Result<FacetSolid, String> {
        FacetSolid::read(exact, chord, f64::MAX, true, LeftOut { faces: left_out, filled: false }).map_err(|(_, why)| why)
    }

    /// How many faces have no facets: near them the check is slower.
    #[must_use]
    pub fn bare_faces(&self) -> usize {
        self.bodies.iter().map(|b| b.bare.len()).sum()
    }

    /// The kind and the size of the first few of them, for the log.
    #[must_use]
    pub fn bare_words(&self) -> String {
        let named = self.bodies.iter().enumerate().flat_map(|(i, b)| b.bare.iter().map(move |&f| self.exact.face_words(i, f)));
        named.take(8).collect::<Vec<_>>().join(", ")
    }

    /// The exact part behind the facets.
    #[must_use]
    pub fn exact(&self) -> &PartSolid {
        &self.exact
    }

    /// The most (mm) the true distance at `p` can be, never under it: a test that this is at
    /// least `want` passes everything that truly clears `want`. A corner or an edge of a looser
    /// tolerance than its body's raises it only beside itself.
    #[must_use]
    pub fn most_at(&self, p: Vec3) -> f64 {
        let mut most = f64::INFINITY;
        for (b, m) in self.bodies.iter().zip(&self.exact.members) {
            // A body reads no less than the gap to its box, so one further off can't lower it.
            if box_gap(p, b.lo, b.hi) < most {
                most = most.min(b.between(m, p).high);
            }
        }
        most
    }

    /// How far over the true distance [`FacetSolid::most_at`] may lie, mm, away from any corner
    /// or edge of a looser tolerance than its body's. `None` with a bare face: beside one it may
    /// lie over by any amount.
    #[must_use]
    pub fn over(&self) -> Option<f64> {
        (self.bare_faces() == 0).then(|| 2.0 * self.bodies.iter().map(|b| b.slack).fold(0.0, f64::max))
    }

    /// How many triangles the part is measured on.
    #[must_use]
    pub fn triangles(&self) -> usize {
        self.bodies.iter().map(|b| b.triangles.len()).sum()
    }

    /// The value given for what the facets say of a point: their low end where it cannot be a
    /// gouge (not below −`gate`); the facets' own distance (within the slack there of the true
    /// one either way), where it surely is one and is known that well, so a gouge is measured to
    /// well within the check's resolution without the exact part; NaN else, where only the exact
    /// part can say whether it is one, or how deep.
    fn settled(&self, at: Reading) -> f64 {
        if at.low >= -self.gate {
            at.low
        } else if at.high < -self.gate && at.high - at.low <= at.room + 1e-9 {
            at.mesh
        } else {
            f64::NAN
        }
    }

    /// The most any body's value is taken down by, mm: 2 × (the chord the mesher kept to + the
    /// body's own tolerance), or its loosest corner's or edge's tolerance on the facets there. A
    /// whole tool position is cleared in one test only where it stands more than this off the
    /// part, so a loose body tolerance shows here first.
    #[must_use]
    pub fn slack(&self) -> f64 {
        self.bodies.iter().map(Facets::most).fold(0.0, f64::max)
    }

    /// How many facets are at a corner or an edge of a looser tolerance than their body's, and
    /// so are allowed more than the rest.
    #[must_use]
    pub fn loose_facets(&self) -> usize {
        self.bodies.iter().map(|b| (0..b.triangles.len()).filter(|&t| b.most_at(t) > 0.0).count()).sum()
    }

    /// Where the time of reading the facets went, over every body.
    #[must_use]
    pub fn took(&self) -> Took {
        self.bodies.iter().fold(Took::default(), |a, b| Took {
            mesh: a.mesh + b.took.mesh,
            join: a.join + b.took.join,
            sides: a.sides + b.took.sides,
            rounds: a.rounds + b.took.rounds,
            mark: mixed(a.mark, b.took.mark),
            undecided: (a.undecided.0 + b.took.undecided.0, a.undecided.1 + b.took.undecided.1),
            filled: a.filled + b.took.filled,
        })
    }

    /// The body's own slack, without what a loose corner adds beside it: the most of any body's.
    #[must_use]
    pub fn slack_elsewhere(&self) -> f64 {
        self.bodies.iter().map(|b| b.slack).fold(0.0, f64::max)
    }

    /// How many facets are allowed more than `extra` mm over their body's slack.
    #[must_use]
    pub fn facets_looser_than(&self, extra: f64) -> usize {
        self.bodies.iter().map(|b| (0..b.triangles.len()).filter(|&t| b.most_at(t) > extra).count()).sum()
    }

    /// The same facets with every body's slack set to `slack`, as a body of a loose tolerance
    /// (an imported STEP) would give: for tests.
    #[cfg(test)]
    pub(crate) fn with_slack(mut self, slack: f64) -> FacetSolid {
        for b in &mut self.bodies {
            b.slack = slack;
        }
        self
    }

    /// The facets' own signed distance at `p` (nothing taken off), and the most taken off it:
    /// for tests that hold the facets against the exact part.
    #[cfg(test)]
    pub(crate) fn mesh_distance(&self, p: Vec3) -> (f64, f64) {
        let d = self.bodies.iter().map(|b| b.signed(p)).fold(f64::INFINITY, f64::min);
        (d, self.slack())
    }

    /// Whether `p` is further than the slack from body `i`'s facets `b` and from its bare faces
    /// themselves, as the kernel measures them: a point asked of a surface the tool crosses is
    /// on that surface, so where its face is bare the surface's own bound can only say 0.
    ///
    /// The kernel's distance is a solve's, not certified. It is let clear a tool only because the
    /// points asked come from planes, cylinders and cones ([`Crossing::Maybe`]) and every other
    /// face has to answer for itself: a spline face says [`Crossing::Unknown`], and must go on
    /// doing so.
    fn off_the_bare(&self, i: usize, b: &Facets, p: Vec3) -> bool {
        if !(b.nearest(p).least > b.slack) {
            return false;
        }
        // Only the few faces whose surface may come that near are solved for: a die block with 108
        // bare faces (SurfCAM row 39) had all of them solved for at every point.
        let Some(m) = self.exact.members.get(i) else { return false };
        let near: Vec<usize> = b.bare.iter().copied().filter(|&f| !(bare_gap(m, &[f], p, 2.0 * b.slack) > b.slack)).collect();
        near.is_empty() || self.exact.member_distance(i, &near, p).is_some_and(|d| d > b.slack)
    }

    /// [`FacetSolid::settled`] at each of `points` once each body it is surely inside, but whose
    /// bare faces left its depth open, is measured to those of them that may be the nearest: NaN
    /// where that too leaves it to the exact part. The exact part would measure every face, and
    /// first ask where the point lies (20 s for 2 mm of a cut into a bare spline face).
    ///
    /// Points beside the same bare faces are solved for together: most of a solve for one point
    /// goes to setting it up.
    fn settled_by_the_bare(&self, points: &[(Vec3, Reading)]) -> Vec<f64> {
        if self.bodies.iter().all(|b| b.bare.is_empty()) {
            return vec![f64::NAN; points.len()];
        }
        let mut best = vec![Reading::NONE; points.len()];
        for (i, (b, m)) in self.bodies.iter().zip(&self.exact.members).enumerate() {
            let mut beside: BTreeMap<Vec<usize>, Vec<(usize, Vec3, Nearest, Reading)>> = BTreeMap::new();
            for (k, (&(p, whole), best)) in points.iter().zip(best.iter_mut()).enumerate() {
                let at = self.own(b, m, p, whole);
                // Nothing told which side `p` is on where the high end is above 0: how near the
                // surface is may still say that it is no gouge.
                let open = at.high < 0.0 || at.low < -self.gate;
                if open && at.high - at.low > at.room + 1e-9 {
                    let n = b.nearest(p);
                    let reach = n.most + b.slack;
                    let near: Vec<usize> = b.bare.iter().copied().filter(|&f| bare_gap(m, &[f], p, reach) < reach).collect();
                    beside.entry(near).or_default().push((k, p, n, at));
                } else {
                    *best = best.min(at);
                }
            }
            for (near, asked) in beside {
                let at: Vec<Vec3> = asked.iter().map(|a| a.1).collect();
                let depths = self.exact.member_distances(i, &near, &at);
                for ((k, _, n, mut at), d) in asked.into_iter().zip(depths) {
                    if let Some(d) = d {
                        let (least, most) = (n.least.min(d), n.most.min(d));
                        if at.high >= 0.0 {
                            // The solve gives the distance to a point on the face, so it may be
                            // too far but never too near: the low end reads as deep as the truth
                            // or deeper, never shallower (Verify Vera, 2026-12-23).
                            at.low = at.low.max(least.min(-most) - b.slack);
                        } else {
                            at = Reading { low: least.min(-most) - b.slack, mesh: -n.far.min(d), high: b.slack - least, room: at.room };
                        }
                    }
                    if let Some(best) = best.get_mut(k) {
                        *best = best.min(at);
                    }
                }
            }
        }
        best.into_iter().map(|at| self.settled(at)).collect()
    }

    /// The signed distance at `p` where each body the facets leave open has one plain face there
    /// ([`Facets::beside_one_face`]): NaN where one has not, or where what is left open may still
    /// be a gouge or not. A tool a hair under a floor (0.0004 in, George's comparison part 10)
    /// is all over in the band the facets leave open, and the kernel took minutes over it.
    fn settled_by_one_face(&self, p: Vec3, whole: Reading) -> f64 {
        let mut best = (f64::INFINITY, f64::INFINITY);
        for (b, m) in self.bodies.iter().zip(&self.exact.members) {
            let (low, high) = match b.beside_one_face(m, p).or_else(|| b.beside_a_flat(m, p)) {
                Some(d) => (d, d),
                None => {
                    let at = self.own(b, m, p, whole);
                    (at.low, at.high)
                }
            };
            best = (best.0.min(low), best.1.min(high));
        }
        // One value for the least of the bodies, or well clear of a gouge.
        if best.0 >= -self.gate || best.1 - best.0 <= 0.0 { best.0 } else { f64::NAN }
    }

    /// The signed distance at each of `points` as the exact part gives it, of a part of one body
    /// with facets on every face, where the faces beside the point say it; NaN for the others.
    ///
    /// No face further off than the facets say some of the surface is can be the nearest, so the
    /// kernel solves the nearest point of the others only: the same distance as of all of them.
    /// Which side the point is on the facets say, or, in the band about the surface where they
    /// cannot, the way it is off its nearest point ([`Facets::side_off`]). Asking the whole part
    /// is some 20 times the work, and a real cut's depth is found from thousands of points close
    /// together (63,214 round one small corner radius, SurfCAM's row 18).
    fn settled_by_near_faces(&self, points: &[Vec3]) -> Vec<f64> {
        let mut out = vec![f64::NAN; points.len()];
        let ([b], [m]) = (self.bodies.as_slice(), self.exact.members.as_slice()) else { return out };
        if !b.bare.is_empty() || m.body.is_mesh() {
            return out;
        }
        let eps = (CLOSED_TO * self.gate).min(CLOSED_MOST);
        // Points beside the same faces are solved together.
        let mut beside: BTreeMap<Vec<usize>, Vec<(usize, Vec3, Nearest)>> = BTreeMap::new();
        for (k, &p) in points.iter().enumerate() {
            let n = b.nearest(p);
            if let (Some(d), Some(o)) = (b.by_closed_faces(m, p, &n, eps), out.get_mut(k)) {
                *o = d;
                continue;
            }
            let reach = n.most + b.slack;
            let near = m.bounds.iter().enumerate().filter(|(i, f)| box_gap(p, f.lo, f.hi) <= reach + b.past(*i)).map(|(i, _)| i);
            beside.entry(near.collect()).or_default().push((k, p, n));
        }
        for (near, asked) in beside.into_iter().filter(|(near, _)| !near.is_empty()) {
            let at: Vec<Vec3> = asked.iter().map(|a| a.1).collect();
            for ((k, p, n), found) in asked.into_iter().zip(self.exact.member_nearests(0, &near, &at)) {
                // A solve that missed is left to the whole part.
                let Some((d, foot)) = found.filter(|(d, _)| (n.least - b.slack..=n.most + b.slack).contains(d)) else { continue };
                if d <= ON_THE_SURFACE {
                    if let Some(o) = out.get_mut(k) {
                        *o = 0.0;
                    }
                    continue;
                }
                let inside = if n.least > b.slack && n.side != 0.0 { Some(n.side < 0.0) } else { b.side_off(p, foot) };
                let (Some(inside), Some(o)) = (inside, out.get_mut(k)) else { continue };
                // Outside, a bound below the true distance, as the exact part gives.
                *o = if inside {
                    -d
                } else {
                    self.exact.outside_of(m, near.iter().filter_map(|&i| m.bounds.get(i)), p, d).max(box_gap(p, m.lo, m.hi))
                };
            }
        }
        out
    }

    /// What the facets `b` of one body say at `p`, where all of them say `whole`: not worked out
    /// again for a part of one body.
    fn own(&self, b: &Facets, m: &Member, p: Vec3, whole: Reading) -> Reading {
        if self.bodies.len() == 1 { whole } else { b.between(m, p) }
    }

    /// The signed distance at each of `points`, which the facets leave open, saying only what
    /// stands with each.
    fn left_open(&self, points: &[(Vec3, Reading)]) -> Vec<f64> {
        let by_the_bare = self.settled_by_the_bare(points);
        let mut out: Vec<f64> =
            points.iter().zip(by_the_bare).map(|(&(p, at), d)| if d.is_nan() { self.settled_by_one_face(p, at) } else { d }).collect();
        let (left, asked): (Vec<usize>, Vec<Vec3>) =
            points.iter().enumerate().filter(|(i, _)| out.get(*i).is_some_and(|d| d.is_nan())).map(|(i, a)| (i, a.0)).unzip();
        for (i, d) in left.into_iter().zip(self.settled_by_near_faces(&asked)) {
            if let Some(o) = out.get_mut(i) {
                *o = d;
            }
        }
        out
    }

    /// The signed distance at `p`, where the facets say `at`: theirs, or what else settles it, or
    /// the exact part's.
    fn or_exact(&self, p: Vec3, at: Reading) -> Result<f64, ObstacleError> {
        let d = self.settled(at);
        if !d.is_nan() {
            return Ok(d);
        }
        match self.left_open(&[(p, at)]).first() {
            Some(d) if !d.is_nan() => Ok(*d),
            _ => self.exact.signed_distance(p),
        }
    }

    /// What gave the signed distance at `p`, and what each way to it says there: for the log beside
    /// a hit, so a false one can be read off a run on the part itself.
    fn told_by(&self, p: Vec3) -> String {
        let at = self.on_facets(p);
        let open = [(p, at)];
        let told = |d: Option<&f64>| d.copied().filter(|d| !d.is_nan());
        let (by, d) = if let Some(d) = told(Some(&self.settled(at))) {
            ("its triangles", d)
        } else if let Some(d) = told(self.settled_by_the_bare(&open).first()) {
            ("its faces without triangles", d)
        } else if let Some(d) = told(Some(&self.settled_by_one_face(p, at))) {
            ("the one face there", d)
        } else if let Some(d) = told(self.settled_by_near_faces(&[p]).first()) {
            ("the faces beside it", d)
        } else {
            ("the exact part", self.exact.signed_distance(p).unwrap_or(f64::NAN))
        };
        let mut said = format!("{d:.4} mm by {by}; its triangles say {:.4} to {:.4}", at.low, at.high);
        for (i, (b, m)) in self.bodies.iter().zip(&self.exact.members).enumerate() {
            let n = b.nearest(p);
            let near: Vec<(usize, f64, Vec3)> = {
                let boxed = m.bounds.iter().enumerate().filter(|(f, at)| box_gap(p, at.lo, at.hi) <= n.most + b.slack + b.past(*f));
                let mut near: Vec<_> =
                    boxed.filter_map(|(f, _)| self.exact.member_nearests(i, &[f], &[p]).pop()?.map(|(d, foot)| (f, d, foot))).collect();
                near.sort_by(|a, b| a.1.total_cmp(&b.1));
                near.truncate(3);
                near
            };
            let side = |s: f64| {
                if s < 0.0 {
                    "inside"
                } else if s > 0.0 {
                    "outside"
                } else {
                    "on it"
                }
            };
            said += &format!(
                "; body {i}: the nearest triangle {:.4} off ({}), on {}, allowed {:.4} over the slack {:.4}, a ray says {}",
                n.far,
                side(n.side),
                b.on.get(n.facet).map_or_else(|| "no face".into(), |&f| self.exact.face_words(i, f as usize)),
                b.most_at(n.facet),
                b.slack,
                b.within(m, p).map_or("nothing", |w| if w { "inside" } else { "outside" })
            );
            for (f, d, foot) in near {
                let bare = if b.bare.contains(&f) { ", without triangles" } else { "" };
                // Stepped off that face along the way to it: which side the kernel says of either.
                let class = |q: Vec3| {
                    m.body.classify_point(q).map_or("nothing", |c| match c {
                        PointClass::Inside => "inside",
                        PointClass::Outside => "outside",
                        PointClass::OnBoundary => "on it",
                    })
                };
                let off = (p - foot).normalized().unwrap_or_default();
                said += &format!(
                    "; {} {d:.4} off{bare}, loose by {:.4}, the kernel says {} here, {} .5 mm off it this way, {} the other",
                    self.exact.face_words(i, f),
                    b.past(f),
                    class(p),
                    class(foot + off * 0.5),
                    class(foot - off * 0.5)
                );
            }
        }
        said
    }

    /// [`FacetSolid::told_by`], with the part's wrong sides counted once where `count` asks for it.
    pub(crate) fn words(&self, p: Vec3, count: bool) -> String {
        let mut said = self.told_by(p);
        let bare = |i: usize| self.bodies.get(i).map(|b| b.bare.clone()).unwrap_or_default();
        if count && let Some(counted) = self.exact.sides_counted(&bare, &|q| self.signed_distance(q).ok()) {
            said += &format!("; {counted}; {}", self.drawn_words());
        }
        said
    }

    /// On how many faces a triangle the check reads stands further off its face than is allowed for,
    /// by kind, for the log.
    fn drawn_words(&self) -> String {
        let looked = self.drawn_off(4, 250);
        let mut over: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for (face, ..) in looked.iter().filter(|(_, off, allowed)| off > allowed) {
            *over.entry(self.exact.face_kind(0, *face)).or_default() += 1;
        }
        let kinds: Vec<String> = over.iter().map(|(kind, n)| format!(" ({kind}: {n})")).collect();
        format!(
            "the check's triangles stand further off than allowed on {} of {} faces{}",
            over.values().sum::<usize>(),
            looked.len(),
            kinds.concat()
        )
    }

    /// How far each triangle's own points stand off the face it is on, as the kernel solves it, over
    /// what is allowed for there: the worst place of each face, `(face, off, allowed)`. For the log and
    /// for tests.
    pub(crate) fn drawn_off(&self, most_a_face: usize, most_faces: usize) -> Vec<(usize, f64, f64)> {
        let (Some(b), Some(m)) = (self.bodies.first(), self.exact.members.first()) else { return Vec::new() };
        let mut out = Vec::new();
        let every = m.bounds.len().div_ceil(most_faces.max(1)).max(1);
        for face in (0..m.bounds.len()).filter(|f| !b.bare.contains(f)).step_by(every) {
            if crate::stopped() {
                break;
            }
            let mut on: Vec<usize> = (0..b.triangles.len()).filter(|&t| b.on.get(t).is_some_and(|&f| f as usize == face)).collect();
            // The largest say the most: a small one cannot stand far off.
            on.sort_by(|&x, &y| longest_side(b.corners(y)).total_cmp(&longest_side(b.corners(x))));
            on.truncate(most_a_face);
            let (mut at, mut allowed) = (Vec::new(), Vec::new());
            for t in on {
                let ([p, q, r], [e, f, g]) = (b.corners(t), b.at_corners(t));
                for i in 0..=5_u32 {
                    for j in 0..=5 - i {
                        let (u, v) = (f64::from(i) / 5.0, f64::from(j) / 5.0);
                        at.push(p * (1.0 - u - v) + q * u + r * v);
                        allowed.push(b.slack + e * (1.0 - u - v) + f * u + g * v);
                    }
                }
            }
            let off = self.exact.member_distances(0, &[face], &at);
            let worst = off.into_iter().zip(allowed).filter_map(|(d, a)| Some((d?, a))).max_by(|x, y| (x.0 - x.1).total_cmp(&(y.0 - y.1)));
            if let Some((d, a)) = worst {
                out.push((face, d, a));
            }
        }
        out
    }

    /// What the facets say at `p`, and whether they leave it to the exact part: for tests.
    #[cfg(test)]
    pub(crate) fn between(&self, p: Vec3) -> (f64, f64) {
        let at = self.on_facets(p);
        (at.low, at.high)
    }

    /// [`Facets::beside_one_face`] of the first body: for tests.
    #[cfg(test)]
    pub(crate) fn by_one_face(&self, p: Vec3) -> Option<f64> {
        self.bodies.first()?.beside_one_face(self.exact.members.first()?, p)
    }

    /// [`FacetSolid::settled_by_near_faces`] at one point: for tests.
    #[cfg(test)]
    pub(crate) fn by_near_faces(&self, p: Vec3) -> Option<f64> {
        self.settled_by_near_faces(&[p]).first().copied().filter(|d| !d.is_nan())
    }

    #[cfg(test)]
    pub(crate) fn asks_the_exact_part(&self, p: Vec3) -> bool {
        self.settled(self.on_facets(p)).is_nan()
    }

    /// What the facets say of the signed distance at `p`: the least over the bodies, the low end
    /// never above the true distance.
    fn on_facets(&self, p: Vec3) -> Reading {
        let mut best = Reading::NONE;
        for (b, m) in self.bodies.iter().zip(&self.exact.members) {
            if box_gap(p, b.lo, b.hi) - b.most() >= best.low {
                continue;
            }
            best = best.min(b.between(m, p));
        }
        best
    }
}

/// The kernel's stop over the work of this thread, asked while a part's facets are put together:
/// a casting has hundreds of thousands, a second or more of work after the mesher has ended
/// (George, 2026-12-24: "Stop still doesn't work").
struct Stopping(Option<Box<dyn Fn() -> bool>>);

/// Facets, corners or edges between two looks for a stop.
const LOOK_EVERY: usize = 4096;

impl Stopping {
    fn here() -> Stopping {
        Stopping(solidcraft_kernel::stop_token().map(|t| -> Box<dyn Fn() -> bool> { Box::new(move || t.is_cancelled()) }))
    }

    /// An error once stopped; asked at every [`LOOK_EVERY`]th `n`.
    fn look(&self, n: usize) -> Result<(), String> {
        if n.is_multiple_of(LOOK_EVERY) && self.0.as_ref().is_some_and(|stopped| stopped()) { Err(STOPPED.into()) } else { Ok(()) }
    }
}

/// What [`HELD_BY`] more of `answers` say than say the other, `None` when they never do; and how
/// many said something.
fn agreed(answers: impl Iterator<Item = Result<Option<bool>, String>>) -> Result<(Option<bool>, usize), String> {
    let (mut yes, mut no) = (0usize, 0usize);
    for answer in answers {
        match answer? {
            Some(true) => yes += 1,
            Some(false) => no += 1,
            None => continue,
        }
        if yes.abs_diff(no) >= HELD_BY {
            return Ok((Some(yes > no), yes + no));
        }
    }
    Ok((None, yes + no))
}

impl Facets {
    /// `m`'s mesh at `chord`, closed but for the faces it gives no triangles and consistently
    /// turned, or why not; the triangles of `left_out` are left out (tests).
    fn of(m: &Member, chord: f64, left_out: LeftOut<'_>) -> Result<Facets, String> {
        let body = &m.body;
        let began = web_time::Instant::now();
        let made = |chord: f64| body.triangles_and_strays_stopping(&MeshTolerance::chord(chord)).map_err(|e| format!("the part's facets: {e}"));
        let (mesh, strays, chord) = best_mesh(made, chord)?;
        let meshed = began.elapsed().as_secs_f64();
        if mesh.triangles.len() > MAX_TRIANGLES {
            return Err(format!("{} facets is more than {MAX_TRIANGLES}", mesh.triangles.len()));
        }
        let points: Vec<Vec3> = mesh.positions.iter().map(|p| Vec3::new(p.x, p.y, p.z)).collect();
        let kept = meshed_chord(chord, body.size(), (m.hi - m.lo).len());
        let slack = 2.0 * (kept + m.tolerance);
        if body.is_mesh() {
            // Its own triangles, all of them or none: it has no surfaces to stand in for one.
            return Facets::closed(&points, &mesh.triangles, slack);
        }
        if mesh.tri_face.len() != mesh.triangles.len() {
            return Err("the mesher did not say which face each facet is on".into());
        }
        let far = corners_off(&points, &mesh.triangles, &strays, kept);
        let mut f = Facets::of_faces(m, &points, &mesh.triangles, &mesh.tri_face, &far, slack, left_out)?;
        f.took.mesh = meshed;
        f.took.mark = mesh_mark(&points, &mesh.triangles);
        Ok(f)
    }

    /// The mesh of `points` and `triangles`, each on the face of `m` that `tri_face` names, closed
    /// but for the faces with no triangles, `left_out`, and those whose own do not hold together;
    /// `far` as [`Facets::stray`] takes them.
    fn of_faces(
        m: &Member,
        points: &[Vec3],
        triangles: &[[u32; 3]],
        tri_face: &[u32],
        far: &[(Vec3, f64)],
        slack: f64,
        left_out: LeftOut<'_>,
    ) -> Result<Facets, String> {
        let mut meshed = vec![false; m.bounds.len()];
        for &face in tri_face {
            *meshed.get_mut(face as usize).ok_or("the mesher gave a facet on a face the part does not have")? = true;
        }
        for &face in left_out.faces {
            if let Some(f) = meshed.get_mut(face) {
                *f = false;
            }
        }
        let loose = loose_lines(&m.body, m.tolerance)?;
        let mut took = Took::default();
        let mut kept_bare: BTreeSet<usize> = if left_out.filled { BTreeSet::new() } else { left_out.faces.iter().copied().collect() };
        for _ in 0..BARE_ROUNDS {
            if crate::stopped() {
                return Err(STOPPED.into());
            }
            let began = web_time::Instant::now();
            took.rounds += 1;
            let mut bare: Vec<usize> = meshed.iter().enumerate().filter(|(_, s)| !**s).map(|(f, _)| f).collect();
            if 2 * bare.len() > meshed.len() {
                return Err(format!("{} of the {} faces could not be made into sound facets", bare.len(), meshed.len()));
            }
            let (kept, on): (Vec<[u32; 3]>, Vec<u32>) =
                triangles.iter().zip(tri_face).filter(|&(_, &f)| meshed.get(f as usize) == Some(&true)).map(|(t, f)| (*t, *f)).unzip();
            let broken = match Facets::closed_beside(points, &kept, &on, slack, (m, &bare, &loose)) {
                Ok(mut f) => {
                    for b in bare.iter().filter_map(|&i| m.bounds.get(i)) {
                        f.lo = f.lo.min(b.lo);
                        f.hi = f.hi.max(b.hi);
                    }
                    for (i, flat) in Flat::of(m, &bare) {
                        if let Some(b) = m.bounds.get(i) {
                            let _ = b.flat.set(flat);
                        }
                    }
                    let filled = f.filled(m, &bare, &kept_bare, &loose);
                    took.filled = 0;
                    if let Some((filled, left)) = filled {
                        took.filled = bare.len() - left.len();
                        (f, bare) = (filled, left);
                        for b in bare.iter().filter_map(|&i| m.bounds.get(i)) {
                            f.lo = f.lo.min(b.lo);
                            f.hi = f.hi.max(b.hi);
                        }
                    }
                    f.bare = bare;
                    for l in &loose {
                        f.loosen(l, m.tolerance);
                    }
                    f.stray(far);
                    f.tell_the_tree();
                    f.past_edges = past_edges(m);
                    let joined = began.elapsed().as_secs_f64();
                    let turned = f.wrong_pieces(m, &mut took)?;
                    took.join += joined;
                    took.sides += began.elapsed().as_secs_f64() - joined;
                    if turned.is_empty() {
                        f.took = took;
                        f.loose = loose;
                        return Ok(f);
                    }
                    // One filled and turned all the same is not filled again.
                    kept_bare.extend(turned.iter().map(|&f| f as usize).filter(|&f| meshed.get(f) == Some(&false)));
                    Broken { why: "the facets are turned the wrong way, or tell no side".into(), on: turned }
                }
                Err(broken) => {
                    took.join += began.elapsed().as_secs_f64();
                    broken
                }
            };
            if broken.on.is_empty() {
                return Err(broken.why);
            }
            // The faces whose facets do not hold together are measured bare, as one with none is.
            for f in broken.on {
                if let Some(f) = meshed.get_mut(f as usize) {
                    *f = false;
                }
            }
        }
        Err("the facets do not close, whichever faces are left out".into())
    }

    /// These facets and triangles for the flat ones of the faces `bare` of `m` ([`crate::fill`]),
    /// but those of `not`, with the faces still left bare: `None` where none could be filled.
    fn filled(&self, m: &Member, bare: &[usize], not: &BTreeSet<usize>, loose: &[Loose]) -> Option<(Facets, Vec<usize>)> {
        let flat = |i: &usize| m.bounds.get(*i).is_some_and(|b| b.flat.get().is_some());
        let to_fill: Vec<usize> = bare.iter().copied().filter(|i| !not.contains(i) && flat(i)).collect();
        if to_fill.is_empty() {
            return None;
        }
        let mut open: HashSet<[u32; 2]> = self.triangles.iter().flat_map(|t| [[t[1], t[0]], [t[2], t[1]], [t[0], t[2]]]).collect();
        for t in &self.triangles {
            for e in [[t[0], t[1]], [t[1], t[2]], [t[2], t[0]]] {
                open.remove(&e);
            }
        }
        let mut rim: Vec<[u32; 2]> = open.into_iter().collect();
        rim.sort_unstable();
        // As far as the mesher holds a node to the faces it is on.
        let off = |p: Vec3| 0.5 * (self.slack + loose.iter().map(|l| l.extra(p, m.tolerance)).fold(0.0, f64::max)) + 2.0 * EDGE_CHORD;
        let made = crate::fill::fill(m, &to_fill, &crate::fill::Gap { nodes: &self.nodes_at, rim, off: &off });
        let points = [self.nodes_at.as_slice(), &made.nodes].concat();
        let mut left_bare: BTreeSet<u32> = BTreeSet::new();
        // Those that do not join up are left out, and the rest tried again.
        for _ in 0..BARE_ROUNDS {
            let new: Vec<([u32; 3], u32)> = made.triangles.iter().filter(|t| !left_bare.contains(&t.1)).copied().collect();
            if new.is_empty() {
                return None;
            }
            let still: Vec<usize> = bare.iter().copied().filter(|&i| !new.iter().any(|t| t.1 as usize == i)).collect();
            let triangles: Vec<[u32; 3]> = self.triangles.iter().copied().chain(new.iter().map(|t| t.0)).collect();
            let on: Vec<u32> = self.on.iter().copied().chain(new.iter().map(|t| t.1)).collect();
            match Facets::closed_beside(&points, &triangles, &on, self.slack, (m, &still, loose)) {
                Ok(f) => return Some((f, still)),
                Err(broken) => {
                    let before = left_bare.len();
                    left_bare.extend(broken.on.into_iter().filter(|f| bare.contains(&(*f as usize))));
                    if left_bare.len() == before {
                        return None;
                    }
                }
            }
        }
        None
    }

    /// Allows every node on `loose` what it is looser by than `tolerance` (the body's, already in
    /// `slack`). A facet's points move with its corners, each by its share of them, so only a
    /// facet with a corner there stands further off.
    fn loosen(&mut self, loose: &Loose, tolerance: f64) {
        let [a, b] = loose.line;
        let near = loose.reach();
        let grow = Vec3::new(near, near, near);
        let (lo, hi) = (a.min(b) - grow, a.max(b) + grow);
        let mut path: Vec<u32> = vec![0];
        while let Some(at) = path.pop() {
            let Some(node) = self.tree.get(at as usize).copied() else { continue };
            if !boxes_meet((lo, hi), (node.lo, node.hi)) {
                continue;
            }
            if node.count == 0 {
                path.extend([node.first, node.first + 1]);
            }
            let first = node.first as usize;
            for i in first..first + node.count as usize {
                let Some(corners) = self.order.get(i).and_then(|&t| self.triangles.get(t as usize)).copied() else { continue };
                for n in corners {
                    if let (Some(&c), Some(e)) = (self.nodes_at.get(n as usize), self.extra.get_mut(n as usize)) {
                        *e = e.max(loose.extra(c, tolerance));
                    }
                }
            }
        }
    }

    /// Allows the nodes at `far`, the corners of the triangles the mesher could not bring within
    /// the chord, what those stand off their face over it, twice, as `slack` counts the chord. By
    /// an edge the part's edge and face stand apart at, close to a drill point's tip above all, no
    /// triangle can be.
    fn stray(&mut self, far: &[(Vec3, f64)]) {
        if far.is_empty() {
            return;
        }
        let mut most: HashMap<[i64; 3], f64> = HashMap::new();
        for (p, off) in far {
            let e = most.entry(weld_key(*p)).or_insert(0.0);
            *e = e.max(*off);
        }
        for (p, e) in self.nodes_at.iter().zip(&mut self.extra) {
            if let Some(off) = most.get(&weld_key(*p)) {
                *e = e.max(*off);
            }
        }
    }

    /// Tells each box of the trees the most any triangle in it is allowed.
    fn tell_the_tree(&mut self) {
        let (mut tree, mut parts) = (std::mem::take(&mut self.tree), std::mem::take(&mut self.parts));
        for (tree, order) in [(&mut tree, &self.order), (&mut parts.0, &parts.1)] {
            // A box's two halves come after it.
            for at in (0..tree.len()).rev() {
                let Some(node) = tree.get(at).copied() else { continue };
                let first = node.first as usize;
                let most = if node.count == 0 {
                    [first, first + 1].iter().filter_map(|&n| tree.get(n)).map(|n| n.extra).fold(0.0, f64::max)
                } else {
                    order.get(first..first + node.count as usize).unwrap_or(&[]).iter().map(|&t| self.most_at(t as usize)).fold(0.0, f64::max)
                };
                if let Some(n) = tree.get_mut(at) {
                    n.extra = most;
                }
            }
        }
        (self.tree, self.parts) = (tree, parts);
    }

    /// What each corner of triangle `t` is allowed over the slack.
    fn at_corners(&self, t: usize) -> [f64; 3] {
        self.triangles.get(t).map_or([0.0; 3], |c| c.map(|n| self.extra.get(n as usize).copied().unwrap_or(0.0)))
    }

    /// The most any point of triangle `t` is allowed over the slack.
    fn most_at(&self, t: usize) -> f64 {
        self.at_corners(t).into_iter().fold(0.0, f64::max)
    }

    /// The least and the most the true surface of triangle `t` may be from a point `d` from the
    /// triangle, whose nearest point on it is `q` (the slack aside).
    ///
    /// The mesher puts a face's own points in a triangle's corners but where a corner or an edge of
    /// the part is loose, and a point of the triangle moves with its corners, each by its share of
    /// them: a point of the triangle is allowed `e`, which runs evenly between what its corners are
    /// allowed. So with `e` at `q` and `g` how fast it can grow, a point `s` along the triangle from
    /// `q` is at least √(d² + s²) away (the triangle is convex) and allowed at most `e + g s`: the
    /// least of the difference is `d √(1 − g²) − e`. A long triangle with one loose corner is then
    /// held close at its other end.
    fn leeway(&self, t: usize, q: Vec3, d: f64) -> (f64, f64) {
        let at = self.at_corners(t);
        let most = at.into_iter().fold(0.0, f64::max);
        if most == 0.0 {
            return (d, d);
        }
        let [a, b, c] = self.corners(t);
        let (u, v, w) = (b - a, c - a, q - a);
        let (uu, uv, vv, wu, wv) = (u.dot(u), u.dot(v), v.dot(v), w.dot(u), w.dot(v));
        let det = uu * vv - uv * uv;
        let share = |s: f64, r: f64| at[0] + (at[1] - at[0]) * s + (at[2] - at[0]) * r;
        if !(det > 1e-12 * uu * vv) {
            return (d - most, d + most);
        }
        let here = share((wu * vv - wv * uv) / det, (wv * uu - wu * uv) / det).clamp(0.0, most);
        // The gradient of the share in the triangle's plane: along u it climbs by at₁ − at₀, along
        // v by at₂ − at₀.
        let (du, dv) = (at[1] - at[0], at[2] - at[0]);
        let g2 = (du * du * vv - 2.0 * du * dv * uv + dv * dv * uu) / det;
        let least = if (0.0..1.0).contains(&g2) { (d * (1.0 - g2).sqrt() - here).max(d - most) } else { d - most };
        (least, d + here)
    }

    /// How much further than the slack face `face` of the body may end past its edges.
    fn past(&self, face: usize) -> f64 {
        self.past_edges.get(face).copied().unwrap_or(0.0)
    }

    /// The most any facet's value is taken down by.
    fn most(&self) -> f64 {
        self.slack + self.loosest()
    }

    /// How much further than the slack the loosest corner or edge lets the true surface stand off.
    fn loosest(&self) -> f64 {
        self.tree.first().map_or(0.0, |n| n.extra)
    }

    /// [`Facets::closed_but`] for gaps along the faces `bare` of `m`. A gap's edge at a corner of
    /// `loose` stands off the bare face by the corner's tolerance.
    fn closed_beside(
        points: &[Vec3],
        triangles: &[[u32; 3]],
        on: &[u32],
        slack: f64,
        (m, bare, loose): (&Member, &[usize], &[Loose]),
    ) -> Result<Facets, Broken> {
        let beside = |p: Vec3| {
            let off = slack + loose.iter().map(|l| l.extra(p, m.tolerance)).fold(0.0, f64::max);
            bare_gap(m, bare, p, 2.0 * off) <= off
        };
        Facets::closed_but(points, triangles, on, slack, if bare.is_empty() { None } else { Some(&beside) })
    }

    /// The mesh of `points` and `triangles` (counter-clockwise seen from outside), welded, if it
    /// is closed and encloses a positive volume.
    fn closed(points: &[Vec3], triangles: &[[u32; 3]], slack: f64) -> Result<Facets, String> {
        Facets::closed_but(points, triangles, &[], slack, None).map_err(|b| b.why)
    }

    /// The mesh of `points` and `triangles` (counter-clockwise seen from outside), welded, if it
    /// is closed and encloses a positive volume; or but for gaps whose edges run along a bare face
    /// where `beside_bare` is given (whether a point is on one). The volume is then not asked for: it has none. `on` is
    /// the face each triangle is on, for naming those at fault.
    fn closed_but(
        points: &[Vec3],
        triangles: &[[u32; 3]],
        on: &[u32],
        slack: f64,
        beside_bare: Option<&dyn Fn(Vec3) -> bool>,
    ) -> Result<Facets, Broken> {
        if triangles.is_empty() {
            return Err("the part has no facets".into());
        }
        let stop = Stopping::here();
        // Weld the nodes neighbouring faces share.
        let mut welded: HashMap<[i64; 3], u32> = HashMap::new();
        let mut nodes_at: Vec<Vec3> = Vec::new();
        let mut index = Vec::with_capacity(points.len());
        for (n, p) in points.iter().enumerate() {
            stop.look(n)?;
            if !p.is_finite() {
                return Err("a facet's corner is not finite".into());
            }
            let key = weld_key(*p);
            let next = u32::try_from(nodes_at.len()).map_err(|_| "too many facet corners".to_string())?;
            let at = *welded.entry(key).or_insert_with(|| {
                nodes_at.push(*p);
                next
            });
            index.push(at);
        }
        let mut tris = Vec::with_capacity(triangles.len());
        let mut faces = Vec::with_capacity(triangles.len());
        for (n, t) in triangles.iter().enumerate() {
            let corner = |k: usize| {
                t.get(k).and_then(|&i| index.get(i as usize).copied()).ok_or_else(|| "a facet names a corner it does not have".to_string())
            };
            let w = [corner(0)?, corner(1)?, corner(2)?];
            // Welded down to a line or a point: what it was between closes onto it.
            if w[0] == w[1] || w[1] == w[2] || w[2] == w[0] {
                continue;
            }
            tris.push(w);
            faces.extend(on.get(n));
        }
        without_flat(&mut tris, &mut faces, &nodes_at, beside_bare.is_some())?;
        let face_of = |n: usize| faces.get(n).copied();
        let at = |i: u32| nodes_at.get(i as usize).copied().unwrap_or_default();
        // Every edge between exactly two triangles, once each way.
        let mut edges: HashMap<(u32, u32), (usize, usize)> = HashMap::with_capacity(tris.len() * 3);
        let mut at_fault = Vec::new();
        for (n, t) in tris.iter().enumerate() {
            stop.look(n)?;
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if let Some((other, _)) = edges.insert((a, b), (n, k)) {
                    at_fault.push([face_of(n), face_of(other)]);
                }
            }
        }
        if !at_fault.is_empty() {
            return Err(Broken::on(
                "the facets are not one closed surface (an edge is used twice the same way)",
                at_fault.into_iter().flatten().flatten(),
            ));
        }
        let mut face_normal = Vec::with_capacity(tris.len());
        let mut volume = 0.0;
        for t in &tris {
            let (a, b, c) = (at(t[0]), at(t[1]), at(t[2]));
            face_normal.push(facet_normal(a, b, c).ok_or_else(|| "a facet has no area".to_string())?);
            volume += a.dot(b.cross(c)) / 6.0;
        }
        if beside_bare.is_none() && !(volume > 0.0) {
            return Err("the facets enclose no volume (turned inside out)".into());
        }
        let mut edge_normal = vec![[Vec3::default(); 3]; tris.len()];
        let mut rim: Vec<u32> = Vec::new();
        let mut gaps = Vec::new();
        for (looked, (&(a, b), &(n, k))) in edges.iter().enumerate() {
            stop.look(looked)?;
            let Some(&(m, _)) = edges.get(&(b, a)) else {
                if beside_bare.is_some_and(|on| on(at(a)) && on(at(b)) && on((at(a) + at(b)) * 0.5)) {
                    rim.extend([a, b]);
                    continue;
                }
                gaps.push(face_of(n));
                continue;
            };
            let sum = face_normal.get(n).copied().unwrap_or_default() + face_normal.get(m).copied().unwrap_or_default();
            if let Some(e) = edge_normal.get_mut(n).and_then(|e| e.get_mut(k)) {
                *e = sum;
            }
        }
        if !gaps.is_empty() {
            return Err(Broken::on(A_GAP, gaps.into_iter().flatten()));
        }
        let piece = pieces(tris.len(), edges.iter().filter_map(|(&(a, b), &(n, _))| edges.get(&(b, a)).map(|&(m, _)| (n, m))));
        let mut node_normal = vec![Vec3::default(); nodes_at.len()];
        for (looked, (t, n)) in tris.iter().zip(&face_normal).enumerate() {
            stop.look(looked)?;
            for k in 0..3 {
                let (p, q, r) = (at(t[k]), at(t[(k + 1) % 3]), at(t[(k + 2) % 3]));
                let angle = match ((q - p).normalized(), (r - p).normalized()) {
                    (Some(u), Some(v)) => u.dot(v).clamp(-1.0, 1.0).det_acos(),
                    _ => 0.0,
                };
                if let Some(v) = node_normal.get_mut(t[k] as usize) {
                    *v += *n * angle;
                }
            }
        }
        for i in rim {
            if let Some(v) = node_normal.get_mut(i as usize) {
                *v = Vec3::default();
            }
        }
        let mut f = Facets {
            nodes_at,
            triangles: tris,
            face_normal,
            node_normal,
            edge_normal,
            tree: Vec::new(),
            order: Vec::new(),
            parts: (Vec::new(), Vec::new()),
            lo: Vec3::default(),
            hi: Vec3::default(),
            slack,
            extra: Vec::new(),
            past_edges: Vec::new(),
            bare: Vec::new(),
            loose: Vec::new(),
            piece,
            on: faces,
            took: Took::default(),
        };
        f.extra = vec![0.0; f.nodes_at.len()];
        f.build_tree(&stop)?;
        Ok(f)
    }

    fn corners(&self, t: usize) -> [Vec3; 3] {
        let at = |i: u32| self.nodes_at.get(i as usize).copied().unwrap_or_default();
        self.triangles.get(t).map_or([Vec3::default(); 3], |t| [at(t[0]), at(t[1]), at(t[2])])
    }

    fn build_tree(&mut self, stop: &Stopping) -> Result<(), String> {
        let n = self.triangles.len();
        let boxes: Vec<(Vec3, Vec3, Vec3)> = (0..n)
            .map(|t| {
                let [a, b, c] = self.corners(t);
                (a.min(b).min(c), a.max(b).max(c), (a + b + c) * (1.0 / 3.0))
            })
            .collect();
        (self.tree, self.order) = tree_of(&boxes, stop)?;
        if let Some(root) = self.tree.first() {
            self.lo = root.lo;
            self.hi = root.hi;
        }
        self.parts = self.in_parts(&boxes, stop)?;
        Ok(())
    }

    /// The tree of [`Facets::nearest`] where triangles are much smaller than their boxes: a flat face
    /// with a hole in it is all slivers from the hole to the face's corners, and a point by the hole is
    /// in the box of nearly every one. The worst of them are cut in half across their boxes, over and
    /// over, each part put in the tree in a box of its own: the nearest point of a triangle is in one of
    /// them, and that box is no further than it. Up to twice the boxes; empty where no box is worth it, as on a casting of small ones.
    #[allow(clippy::cast_possible_truncation)]
    fn in_parts(&self, boxes: &[(Vec3, Vec3, Vec3)], stop: &Stopping) -> Result<(Vec<Node>, Vec<u32>), String> {
        /// A part of triangle `of`, by how much of its box's sides it leaves empty.
        struct Part {
            empty: f64,
            of: u32,
            corners: Vec<Vec3>,
        }
        impl PartialEq for Part {
            fn eq(&self, o: &Part) -> bool {
                self.cmp(o).is_eq()
            }
        }
        impl Eq for Part {}
        impl PartialOrd for Part {
            fn partial_cmp(&self, o: &Part) -> Option<std::cmp::Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Part {
            fn cmp(&self, o: &Part) -> std::cmp::Ordering {
                self.empty.total_cmp(&o.empty).then(o.of.cmp(&self.of))
            }
        }
        let span = |c: &[Vec3]| {
            c.iter().fold(
                (Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY), -Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY)),
                |(lo, hi), p| (lo.min(*p), hi.max(*p)),
            )
        };
        let part = |of: u32, corners: Vec<Vec3>| {
            let (lo, hi) = span(&corners);
            let e = hi - lo;
            // Twice its shadow along each axis.
            let shadow = corners.windows(2).skip(1).fold(Vec3::default(), |sum, w| match (corners.first(), w) {
                (Some(a), [b, c]) => sum + (*b - *a).cross(*c - *a),
                _ => sum,
            });
            let empty = e.x * e.y + e.y * e.z + e.z * e.x - (shadow.x.abs() + shadow.y.abs() + shadow.z.abs()) / 2.0;
            Part { empty, of, corners }
        };
        let e = self.hi - self.lo;
        // A ten-thousandth of the part's own: no smaller box is worth a cut.
        let least = 1e-4 * (e.x * e.y + e.y * e.z + e.z * e.x);
        let mut left: std::collections::BinaryHeap<Part> = std::collections::BinaryHeap::new();
        for t in 0..boxes.len() {
            stop.look(t)?;
            let p = part(t as u32, self.corners(t).to_vec());
            if p.empty > least {
                left.push(p);
            }
        }
        if left.is_empty() {
            return Ok((Vec::new(), Vec::new()));
        }
        let mut more = boxes.len().max(PARTS_LEAST);
        let mut done: Vec<Part> = Vec::new();
        while more > 0
            && let Some(p) = left.pop()
        {
            stop.look(more)?;
            more -= 1;
            let (lo, hi) = span(&p.corners);
            let e = hi - lo;
            let along = |q: Vec3| {
                if e.x >= e.y && e.x >= e.z {
                    q.x
                } else if e.y >= e.z {
                    q.y
                } else {
                    q.z
                }
            };
            let mid = (along(lo) + along(hi)) / 2.0;
            let (mut under, mut over) = (Vec::with_capacity(p.corners.len() + 1), Vec::with_capacity(p.corners.len() + 1));
            for (a, b) in p.corners.iter().zip(p.corners.iter().cycle().skip(1)) {
                let (da, db) = (along(*a) - mid, along(*b) - mid);
                if da <= 0.0 {
                    under.push(*a);
                }
                if da >= 0.0 {
                    over.push(*a);
                }
                if da * db < 0.0 {
                    let at = *a + (*b - *a) * (da / (da - db));
                    under.push(at);
                    over.push(at);
                }
            }
            for half in [under, over] {
                let half = part(p.of, half);
                if half.empty > least { left.push(half) } else { done.push(half) }
            }
        }
        done.extend(left);
        done.sort_by_key(|p| p.of);
        // A hair wider than the parts, so that rounding at a cut leaves nothing between two boxes.
        let hair = 1e-9 * (e.len() + self.lo.len());
        let hair = Vec3::new(hair, hair, hair);
        let mut of: Vec<u32> = Vec::with_capacity(boxes.len() + done.len());
        let mut parted: Vec<(Vec3, Vec3, Vec3)> = Vec::with_capacity(boxes.len() + done.len());
        let mut next = done.iter().peekable();
        for (t, whole) in boxes.iter().enumerate() {
            let t = t as u32;
            if next.peek().is_none_or(|p| p.of != t) {
                of.push(t);
                parted.push(*whole);
            }
            while let Some(p) = next.next_if(|p| p.of == t) {
                let (lo, hi) = span(&p.corners);
                of.push(t);
                parted.push((lo - hair, hi + hair, (lo + hi) * 0.5));
            }
        }
        let (tree, mut order) = tree_of(&parted, stop)?;
        for o in &mut order {
            *o = of.get(*o as usize).copied().unwrap_or(u32::MAX);
        }
        Ok((tree, order))
    }

    /// The signed distance from `p` to the mesh, exact for a closed one.
    #[cfg(test)]
    fn signed(&self, p: Vec3) -> f64 {
        let n = self.nearest(p);
        if n.side < 0.0 { -n.far } else { n.far }
    }

    /// What of the mesh is nearest `p`. Every point of a meshed face is within its facet's
    /// allowance `s` (`slack` and its `extra`) of the mesh and the other way round, so with `d`
    /// the distance to a facet those faces are at least the least `d − s` away and at most the
    /// least `d + s`.
    fn nearest(&self, p: Vec3) -> Nearest {
        let mut best = f64::INFINITY;
        // Both `best` where no facet near is loose.
        let (mut least, mut most) = (f64::INFINITY, f64::INFINITY);
        let mut near: Option<(usize, Feature, Vec3)> = None;
        let (tree, order) = if self.parts.0.is_empty() { (&self.tree, &self.order) } else { (&self.parts.0, &self.parts.1) };
        let mut stack: Vec<u32> = vec![0];
        while let Some(at) = stack.pop() {
            let Some(node) = tree.get(at as usize) else { continue };
            let gap = box_gap(p, node.lo, node.hi);
            if gap >= most && gap - node.extra >= least {
                continue;
            }
            if node.count == 0 {
                let (l, r) = (node.first, node.first + 1);
                let gl = tree.get(l as usize).map_or(f64::INFINITY, |n| box_gap(p, n.lo, n.hi));
                let gr = tree.get(r as usize).map_or(f64::INFINITY, |n| box_gap(p, n.lo, n.hi));
                // Nearer child last, so it is searched first.
                if gl < gr {
                    stack.push(r);
                    stack.push(l);
                } else {
                    stack.push(l);
                    stack.push(r);
                }
                continue;
            }
            let first = node.first as usize;
            for &t in order.get(first..first + node.count as usize).unwrap_or(&[]) {
                let t = t as usize;
                let (q, f) = closest_on_triangle(p, self.corners(t));
                let d = p.dist(q);
                let (from, to) = self.leeway(t, q, d);
                least = least.min(from);
                most = most.min(to);
                if d < best {
                    best = d;
                    near = Some((t, f, q));
                }
            }
        }
        let Some((t, f, q)) = near else {
            // No triangles (a closed mesh always has some).
            return Nearest { far: best, least, most, side: 0.0, facet: usize::MAX };
        };
        let normal = match f {
            Feature::Face => self.face_normal.get(t).copied(),
            Feature::Edge(k) => self.edge_normal.get(t).and_then(|e| e.get(k)).copied(),
            Feature::Vertex(k) => self.triangles.get(t).and_then(|c| c.get(k)).and_then(|&i| self.node_normal.get(i as usize)).copied(),
        }
        .unwrap_or_default();
        Nearest { far: best, least, most, side: (p - q).dot(normal), facet: t }
    }

    /// No less and no more than the true signed distance from `p` to the body `m`.
    ///
    /// The mesh closed over each bare face (by that face, met along the mesh's edges) stands off
    /// the true surface no more than the mesh does. Where the facets are nearer than the bare
    /// faces by more than the slack, its nearest point is the facets' own, and so is the side.
    /// Else the side is asked of a ray ([`Facets::within`]), and the surface is no nearer than the
    /// nearer of the two and no further than the facets. With no side told, only that last holds.
    ///
    /// Beside a loose facet the low end inside falls as low as it does just outside, so it has no
    /// step where `p` crosses the mesh.
    fn between(&self, m: &Member, p: Vec3) -> Reading {
        let n = self.nearest(p);
        let (bare, within) = if self.bare.is_empty() {
            (f64::INFINITY, Some(n.side < 0.0))
        } else {
            let bare = bare_gap(m, &self.bare, p, n.most + 2.0 * self.slack);
            (bare, if n.side != 0.0 && bare > n.most + self.slack { Some(n.side < 0.0) } else { self.within(m, p) })
        };
        // A flat one says how far it is at most, too: as good as facets of its own.
        let flat = self.nearest_flat(m, p);
        let (nearest, furthest) = (n.least.min(flat.least), n.most.min(flat.most));
        let least = n.least.min(bare) - self.slack;
        let within = within.or_else(|| self.within_beside(m, p, least));
        let most = furthest + self.slack;
        let low = (nearest - self.slack).min(-most);
        let room = 2.0 * self.slack + (furthest - nearest);
        let n = Nearest { far: n.far.min(flat.most), ..n };
        match within {
            Some(false) => Reading { low: least, mesh: n.far, high: most, room },
            Some(true) => Reading { low, mesh: -n.far, high: -least, room },
            None => Reading { low, mesh: n.far, high: most, room },
        }
    }

    /// How near `p` is to the nearest of the bare faces that are flat.
    fn nearest_flat(&self, m: &Member, p: Vec3) -> Near {
        let flats = self.bare.iter().filter_map(|&i| m.bounds.get(i)?.flat.get());
        flats.fold(Near { least: f64::INFINITY, most: f64::INFINITY }, |a, f| {
            let b = f.near(p);
            Near { least: a.least.min(b.least), most: a.most.min(b.most) }
        })
    }

    /// The signed distance from `p` to the body `m` where all of its surface near `p` is one flat
    /// face's without facets: `None` anywhere else. Which way is out is asked to either side of
    /// the face, further off than the facets round it may stand.
    fn beside_a_flat(&self, m: &Member, p: Vec3) -> Option<f64> {
        let n = self.nearest(p);
        let step = 2.5 * self.slack;
        self.bare.iter().find_map(|&i| {
            let flat = m.bounds.get(i)?.flat.get()?;
            let up = flat.height(p);
            let reach = up.abs() + step + self.slack;
            let near = flat.near(p);
            if !(near.most <= up.abs() && n.least > reach + self.past(i) && m.seams.as_ref()?.none_within(p, reach + self.past(i))) {
                return None;
            }
            if !self.bare.iter().filter(|&&other| other != i).all(|&other| bare_gap(m, &[other], p, 2.0 * reach) > reach) {
                return None;
            }
            let on = p - flat.normal() * up;
            let above = self.within(m, on + flat.normal() * step)?;
            let under = self.within(m, on - flat.normal() * step)?;
            (above != under).then_some(if above { -up } else { up })
        })
    }

    /// The signed distance from `p` to the body `m` where all of its surface near `p` is one
    /// face's, on a surface in closed form: `None` anywhere else.
    ///
    /// The true surface is within the slack of the facets, so some of it is within `near`. No
    /// other face comes that near and no face ends there, so what is there is the whole of the
    /// face's own surface near `p`, one sheet of it ([`SurfaceBound::beside`]), and the distance
    /// to it is the body's. The facet there says which side of it is out. A face may end past its
    /// edges by what its own loosest corner or edge allows, so none may come that much nearer.
    fn beside_one_face(&self, m: &Member, p: Vec3) -> Option<f64> {
        let n = self.nearest(p);
        let t = n.facet;
        let face = *self.on.get(t)? as usize;
        let near = n.most + self.slack;
        let (d, normal) = m.bounds.get(face)?.closed().beside(p, near)?;
        if !(d.abs() <= near) {
            return None;
        }
        let turned = normal.dot(*self.face_normal.get(t)?);
        // A facet lies along its face: one that does not says nothing.
        if !(turned.abs() > 0.9) {
            return None;
        }
        if !self.alone(m, face, p, n.most) || !m.seams.as_ref()?.none_within(p, near + self.past(face)) {
            return None;
        }
        Some(if turned < 0.0 { -d } else { d })
    }

    /// The signed distance from `p` to the body `m`, to `eps` or better, where all of its surface
    /// near `p` is faces in closed form that run on into one another (a corner radius into the
    /// floor and the wall beside it), `n` the facets' own word there: `None` anywhere else. Inside
    /// it is no less deep than the true one, and outside no further than it.
    ///
    /// *No nearer.* A face lies on its surface and within the slack of its own facets: with `s`
    /// from `p` to the surface's nearest point (its foot) and none of the face's facets within
    /// `w` and the slack of the foot, the face is at least √(s² + share × w²) away
    /// ([`SurfaceBound::share_along`]).
    ///
    /// *No further, and the side.* A line through `p` square to the nearest facet runs from a
    /// point certainly inside the body to one certainly outside, so it meets the surface between
    /// them, on some face: where the line meets that face's surface, and only where the face's
    /// facets are within the slack of there. The furthest such place is no nearer than the
    /// surface is, and with all of them to one side of `p`, `p` is on the other's.
    fn by_closed_faces(&self, m: &Member, p: Vec3, n: &Nearest, eps: f64) -> Option<f64> {
        let first = m.bounds.get(*self.on.get(n.facet)? as usize)?.closed();
        let facet = *self.face_normal.get(n.facet)?;
        let (d, normal) = first.beside(p, n.most + self.slack)?;
        let turned = normal.dot(facet);
        if !(turned.abs() > 0.9) {
            return None;
        }
        let (out, d) = if turned < 0.0 { (-normal, -d) } else { (normal, d) };
        // Far enough either side of the surface for the facets to be certain.
        let past = 2.5 * self.slack;
        let sure = |t: f64, outside: bool| {
            let end = self.nearest(p + out * t);
            end.least > self.slack && (end.side > 0.0) == outside && end.side != 0.0
        };
        if !(sure(-d + past, true) && sure(-d - past, false)) {
            return None;
        }
        let reach = d.abs() + past;
        let (mut least, mut met) = (f64::INFINITY, None::<(f64, f64)>);
        for (i, f) in m.bounds.iter().enumerate() {
            let allowed = self.slack + self.past(i);
            if box_gap(p, f.lo, f.hi) > reach + allowed {
                continue;
            }
            let surface = f.closed();
            let beside = |at: Vec3| {
                let (d, normal) = surface.beside(at, reach)?;
                let along = normal.dot(out);
                (along.abs() > 0.9 && surface.met_once_in(2.0 * past)).then_some((d, normal, along))
            };
            let Some((s, normal, along)) = beside(p) else {
                // Not a surface to say it of: then it must be out of reach.
                if self.least_on(i, p, reach + allowed).is_some() {
                    return None;
                }
                continue;
            };
            let off = (self.least_on(i, p - normal * s, reach + allowed).unwrap_or(reach + allowed) - allowed).max(0.0);
            least = least.min((s * s + surface.share_along(p) * off * off).sqrt());
            let t = -s / along;
            // Past the reach by its own distance it is met by none of the line between the two sure
            // points. `t` alone is only about where on a curved one, so it proves nothing.
            if s.abs() > reach {
                continue;
            }
            if t.abs() > reach {
                return None;
            }
            // On a curved surface the line meets it a little to one side of there.
            let miss = beside(p + out * t)?.0.abs() / 0.9;
            if !(miss <= 0.25 * eps) {
                return None;
            }
            if self.least_on(i, p + out * t, allowed + miss).is_some() {
                let (a, b) = met.unwrap_or((t, t));
                met = Some((a.min(t - miss), b.max(t + miss)));
            }
        }
        let (from, to) = met?;
        let most = from.abs().max(to.abs());
        if !(most - least <= eps) {
            return None;
        }
        if to < 0.0 {
            return Some(least);
        }
        // All to the outside of `p`; or to either side of it within `eps`, on the surface, where
        // taken for inside it is only that much deeper.
        (from > 0.0 || most <= eps).then_some(-most)
    }

    /// The least, over the facets of face `face`, of the distance from `p` less what the facet is
    /// allowed past the slack; `None` where none is under `most`.
    fn least_on(&self, face: usize, p: Vec3, most: f64) -> Option<f64> {
        let mut least = most;
        let mut stack: Vec<u32> = vec![0];
        while let Some(at) = stack.pop() {
            let Some(node) = self.tree.get(at as usize) else { continue };
            if box_gap(p, node.lo, node.hi) - node.extra >= least {
                continue;
            }
            if node.count == 0 {
                stack.extend([node.first, node.first + 1]);
                continue;
            }
            let first = node.first as usize;
            for &t in self.order.get(first..first + node.count as usize).unwrap_or(&[]) {
                let t = t as usize;
                if self.on.get(t).is_some_and(|&f| f as usize == face) {
                    let (q, _) = closest_on_triangle(p, self.corners(t));
                    least = least.min(self.leeway(t, q, p.dist(q)).0);
                }
            }
        }
        (least < most).then_some(least)
    }

    /// Whether `p` is inside the body whose nearest point to it is `foot`: `None` where the
    /// facets about `foot` do not all say so.
    ///
    /// Nothing of the surface is between the two, so `p` is on the side it leaves `foot` by: the
    /// inside where that is against the way out of the face `foot` is on. That face's facet there
    /// is within the slack of `foot`, whichever it is, so every facet that near must say the same:
    /// beside a sharp edge they do not.
    fn side_off(&self, p: Vec3, foot: Vec3) -> Option<bool> {
        let off = (p - foot).normalized()?;
        let mut said: Option<bool> = None;
        let mut stack: Vec<u32> = vec![0];
        while let Some(at) = stack.pop() {
            let node = self.tree.get(at as usize)?;
            if box_gap(foot, node.lo, node.hi) - node.extra > self.slack {
                continue;
            }
            if node.count == 0 {
                stack.extend([node.first, node.first + 1]);
                continue;
            }
            let first = node.first as usize;
            for &t in self.order.get(first..first + node.count as usize)? {
                let t = t as usize;
                let (q, _) = closest_on_triangle(foot, self.corners(t));
                if self.leeway(t, q, foot.dist(q)).0 > self.slack {
                    continue;
                }
                let along = off.dot(*self.face_normal.get(t)?);
                if !(along.abs() > SQUARE) || said.is_some_and(|inside| inside != (along < 0.0)) {
                    return None;
                }
                said = Some(along < 0.0);
            }
        }
        said
    }

    /// No more than the signed distance from any point of the box `lo..hi` to the body `m`, where
    /// the box lies along one flat face of it: `None` where it may not.
    ///
    /// The face holds the foot of the box's middle and none of its boundary comes within half the
    /// box's diagonal of that foot, so it holds the foot of every point of the box. A point is no
    /// further from the body's surface than from its foot, whichever side of it it is on.
    fn along_a_flat(&self, m: &Member, t: usize, lo: Vec3, hi: Vec3) -> Option<f64> {
        let (mid, half) = ((lo + hi) * 0.5, (hi - lo) * 0.5);
        let face = *self.on.get(t)? as usize;
        let SurfaceBound::Plane { origin, normal } = &m.bounds.get(face)?.surface else { return None };
        let up = normal.dot(mid - *origin);
        let foot = mid - *normal * up;
        // The foot is in that facet, not only over the plane of a face that ends short of it.
        let (on, _) = closest_on_triangle(foot, self.corners(t));
        let off = on.dist(foot);
        if !(m.seams.as_ref()?.none_within(foot, half.len() + off + self.slack + self.past(face))) {
            return None;
        }
        let reach = normal.x.abs() * half.x + normal.y.abs() * half.y + normal.z.abs() * half.z;
        let mut low = -(up.abs() + reach);
        // With no other face in the box, all of it out from the plane is on the one side of the
        // surface, the outside: it is only as deep as it goes in past the plane. Else a tool's
        // corner radius on a floor is searched up its whole curve, each of its cells taken to be as
        // deep as it stands high.
        let turned = normal.dot(*self.face_normal.get(t)?);
        if turned.abs() > 0.9 && self.alone(m, face, mid, half.len()) {
            low = low.max((up * turned.signum() - reach).min(0.0));
        }
        low.is_finite().then_some(low)
    }

    /// No more than the signed distance from any point of the box `lo..hi`, by the facet `t`, nearest to
    /// its middle: a point is no deeper than it is far from that facet. How far a point is from a
    /// triangle has its most over a box at one of the box's corners (both are convex), so a long
    /// box beside a wall or a pocket's upright corner is bounded by how far it stands off, not by
    /// how long it is.
    fn beside_a_facet(&self, t: usize, lo: Vec3, hi: Vec3) -> f64 {
        if t >= self.triangles.len() {
            return f64::NEG_INFINITY;
        }
        let facet = self.corners(t);
        let corner =
            |i: u32| Vec3::new(if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z });
        let far = (0..8).map(corner).map(|c| closest_on_triangle(c, facet).0.dist(c)).fold(0.0, f64::max);
        -(far + self.slack + self.most_at(t))
    }

    /// Whether no face of `m` but `face` comes within `reach` and the slack of `p`, whatever its
    /// own corners and edges allow it.
    fn alone(&self, m: &Member, face: usize, p: Vec3, reach: f64) -> bool {
        m.bounds.iter().enumerate().filter(|&(i, _)| i != face).all(|(i, b)| {
            let clear = reach + self.slack + self.past(i);
            box_gap(p, b.lo, b.hi) > clear || face_gap(m, b, p, 2.0 * clear) > clear
        })
    }

    /// No more than how far `p` is from the body `m`'s surface.
    fn off(&self, m: &Member, p: Vec3) -> f64 {
        let least = self.nearest(p).least;
        least.min(bare_gap(m, &self.bare, p, least.max(0.0))) - self.slack
    }

    /// Whether `p` is inside the body `m`, by the first of [`LOOKS`] that keeps clear of every
    /// bare face and of the facets' edges; `None` when none does.
    fn within(&self, m: &Member, p: Vec3) -> Option<bool> {
        if box_gap(p, self.lo, self.hi) > self.most() {
            return Some(false);
        }
        LOOKS.iter().filter_map(|l| Vec3::new(l[0], l[1], l[2]).normalized()).find_map(|dir| {
            let within = self.leaves(p, dir)?;
            self.bare.iter().filter_map(|&i| Some((i, m.bounds.get(i)?))).all(|(i, b)| self.passes(m, i, b, p, dir)).then_some(within)
        })
    }

    /// [`Facets::within`] from beside `p`, where every look from `p` itself comes too near a bare
    /// face: none of the surface is nearer than `clear` to `p`, so a point nearer than that is on
    /// the same side of it.
    fn within_beside(&self, m: &Member, p: Vec3, clear: f64) -> Option<bool> {
        if !(clear > 0.0 && clear.is_finite()) {
            return None;
        }
        let step = clear * 0.9;
        [(0.0, 0.0, 1.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (-1.0, 0.0, 0.0), (0.0, -1.0, 0.0), (0.0, 0.0, -1.0)]
            .into_iter()
            .find_map(|(x, y, z)| self.within(m, p + Vec3::new(x, y, z) * step))
    }

    /// Whether the ray from `p` along `dir` keeps further than the slack (and its own loosest
    /// corner's share, as the gap's edge may stand off the face there) from face `i`, `b`, by steps
    /// as long as its surface bound allows; past a spline face, by the patches it meets.
    fn passes(&self, m: &Member, i: usize, b: &crate::FaceBound, p: Vec3, dir: Vec3) -> bool {
        let slack = self.slack + self.past(i);
        if let Some(passed) = b.flat.get().and_then(|flat| flat.passed(p, dir, slack + m.tolerance)) {
            return passed;
        }
        // The surface itself, and as far as the face's edges may stand off it.
        if let Some(passes) = b.surface.ray_passes(p, dir, b.lo, b.hi, slack + m.tolerance, LOOK_SPLITS) {
            return passes;
        }
        let grown = Vec3::new(slack, slack, slack);
        let mut x = p;
        for _ in 0..LOOK_STEPS {
            let ahead = ray_to_box(x, dir, b.lo - grown, b.hi + grown);
            if !ahead.is_finite() {
                return true;
            }
            x += dir * ahead;
            let clear = face_gap(m, b, x, f64::INFINITY);
            if clear <= 2.0 * slack {
                return false;
            }
            x += dir * (clear - slack);
        }
        false
    }

    /// Whether the ray from `p` along `dir` leaves the mesh once more than it enters it (`p` is
    /// inside), or as often (outside); `None` for any other count, or when it comes too near a
    /// facet's edge to say which side of it it passes.
    fn leaves(&self, p: Vec3, dir: Vec3) -> Option<bool> {
        let mut count = 0_i32;
        let mut stack: Vec<u32> = vec![0];
        while let Some(at) = stack.pop() {
            let Some(node) = self.tree.get(at as usize) else { continue };
            // A little wider: a facet flat on its box's side is not lost to rounding.
            let spare = Vec3::new(WELD, WELD, WELD);
            if !ray_to_box(p, dir, node.lo - spare, node.hi + spare).is_finite() {
                continue;
            }
            if node.count == 0 {
                stack.push(node.first);
                stack.push(node.first + 1);
                continue;
            }
            let first = node.first as usize;
            for &t in self.order.get(first..first + node.count as usize).unwrap_or(&[]) {
                count += crosses(p, dir, self.corners(t as usize))?;
            }
        }
        match count {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    /// Whether every bare face surely keeps out of the cylinder about the line through `base`
    /// along unit `axis`, between heights `h0` and `h1`, `radius` round (its slack already in it):
    /// by its surface, or by balls that together hold the cylinder.
    fn bare_miss(&self, m: &Member, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> bool {
        if self.bare.is_empty() {
            return true;
        }
        let whole = Cylinder::new(base, axis, h0, h1, radius);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let balls = ((h1 - h0) / (2.0 * radius).max(1e-9)).ceil().clamp(1.0, MOST_BALLS as f64) as usize;
        let half = (h1 - h0) / (2.0 * balls as f64);
        let ball = (radius * radius + half * half).sqrt();
        self.bare.iter().filter_map(|&i| m.bounds.get(i)).all(|b| {
            matches!(b.surface.crossing(&whole, b.lo, b.hi, b.along), Crossing::Misses)
                || b.flat.get().is_some_and(|flat| flat.beside_cylinder(base, axis, radius))
                || (0..balls).all(|k| face_gap(m, b, base + axis * (h0 + half * (2 * k + 1) as f64), ball * (1.0 + 1e-9)) > ball)
        })
    }

    /// The faces of every piece of a mesh with bare faces that is turned the wrong way round, or
    /// of which no side could be held against the exact body: its volume says nothing (it has
    /// none), and its edges tie together only the facets of one piece. A piece turned over reads
    /// a gouge as clear, so each is proved by points spread over it, each nearest it and told by
    /// its own normal, that the kernel says are on the same side ([`agreed`]).
    fn wrong_pieces(&self, m: &Member, took: &mut Took) -> Result<Vec<u32>, String> {
        if self.bare.is_empty() {
            return Ok(Vec::new());
        }
        let mut of: Vec<Vec<usize>> = vec![Vec::new(); self.piece.iter().max().map_or(0, |&n| n as usize + 1)];
        for (t, &n) in self.piece.iter().enumerate() {
            if let Some(ts) = of.get_mut(n as usize) {
                ts.push(t);
            }
        }
        let mut wrong = Vec::new();
        for facets in of {
            let step = facets.len().div_ceil(HELD_AGAINST).max(1);
            // Spread over the piece first, so one bad spot isn't asked three times.
            let few = (facets.len().div_ceil(step) / HELD_BY).max(1);
            let spread = (0..few).flat_map(|k| facets.iter().step_by(step).skip(k).step_by(few));
            let spots = HELD_AT.iter().flat_map(|at| spread.clone().map(move |&t| (t, *at)));
            let (right, told) = agreed(spots.map(|(t, at)| self.side_is_right(m, t, at)))?;
            if right != Some(true) {
                let mut faces: Vec<u32> = facets.iter().filter_map(|&t| self.on.get(t).copied()).collect();
                faces.sort_unstable();
                faces.dedup();
                if right.is_none() && told > 0 {
                    took.undecided = (took.undecided.0 + 1, took.undecided.1 + faces.len());
                }
                wrong.append(&mut faces);
            }
        }
        wrong.sort_unstable();
        wrong.dedup();
        Ok(wrong)
    }

    /// Whether the side told by its own normal just off triangle `t`, at the shares `at` of its
    /// corners, is the exact body's; `None` when neither side of it tells one.
    fn side_is_right(&self, m: &Member, t: usize, at: [f64; 3]) -> Result<Option<bool>, String> {
        let [a, b, c] = self.corners(t);
        let extra = self.most_at(t);
        let out = self.face_normal.get(t).copied().unwrap_or_default() * (4.0 * (self.slack + extra));
        let on = a * at[0] + b * at[1] + c * at[2];
        for p in [on - out, on + out] {
            let n = self.nearest(p);
            let told = n.side != 0.0 && n.least > self.slack && self.piece.get(n.facet) == self.piece.get(t);
            if !told || bare_gap(m, &self.bare, p, n.most + 2.0 * self.slack) <= n.most + self.slack {
                continue;
            }
            let mut class = [m.body.classify_point(p).map_err(|e| e.to_string())?];
            // Asked only on a body with a bare face, so held against a second ask as beside one.
            let step = if self.bare.is_empty() { None } else { crate::sides::step_in(n.least - self.slack, crate::sides::FURTHEST, m.tolerance) };
            crate::hold(&m.body, &[p], &[step], &mut class).map_err(|e| e.to_string())?;
            let [class] = class;
            match class {
                PointClass::Inside => return Ok(Some(n.side < 0.0)),
                PointClass::Outside => return Ok(Some(n.side > 0.0)),
                PointClass::OnBoundary => {}
            }
        }
        Ok(None)
    }

    /// Whether no triangle comes within `radius` of the line through `base` along unit `axis`
    /// between heights `h0` and `h1` along it (the triangle cut to that slab, seen down the axis,
    /// stays further than `radius` from it). A loose triangle is kept what it is allowed further off.
    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> bool {
        let (e1, e2) = across(axis);
        // The cylinder's box: its two end discs, each `radius` × √(1 − axisᵢ²) wide along axis i.
        let (p0, p1) = (base + axis * h0, base + axis * h1);
        let half = |a: f64| radius * (1.0 - a * a).max(0.0).sqrt();
        let w = Vec3::new(half(axis.x), half(axis.y), half(axis.z));
        let (lo, hi) = (p0.min(p1) - w, p0.max(p1) + w);
        // Standing up it is round seen from above: a box in a corner of its own box is missed too.
        let upright = axis.x == 0.0 && axis.y == 0.0;
        let reach = radius * (1.0 + 1e-9);
        let most = reach * reach;
        let round = |a: Vec3, b: Vec3| {
            let (x, y) = ((a.x - base.x).max(base.x - b.x).max(0.0), (a.y - base.y).max(base.y - b.y).max(0.0));
            !upright || x * x + y * y <= most
        };
        let mut stack: Vec<u32> = vec![0];
        while let Some(at) = stack.pop() {
            let Some(node) = self.tree.get(at as usize) else { continue };
            // A cylinder `extra` wider and longer is in a box twice that larger.
            let grow = Vec3::new(node.extra, node.extra, node.extra) * 2.0;
            let (low, high) = (node.lo - grow, node.hi + grow);
            if !boxes_meet((lo, hi), (low, high)) || !round(low, high) {
                continue;
            }
            if node.count == 0 {
                stack.push(node.first);
                stack.push(node.first + 1);
                continue;
            }
            let first = node.first as usize;
            for &t in self.order.get(first..first + node.count as usize).unwrap_or(&[]) {
                let c = self.corners(t as usize);
                let local = c.map(|q| {
                    let d = q - base;
                    [d.dot(axis), d.dot(e1), d.dot(e2)]
                });
                if !slab_clear(local, self.at_corners(t as usize), h0, h1, radius) {
                    return false;
                }
            }
        }
        true
    }
}

/// Every corner and edge of `body` of a looser tolerance than `tolerance` (the body's): the mesher
/// holds an edge's nodes to the faces within the edge's tolerance, and its end nodes and what it
/// leaves out past a corner within the vertex's; a straight edge's nodes lie on the line between
/// its two vertices, so they stand off by the share of each vertex's they are nearer to.
pub(crate) fn loose_lines(body: &Body, tolerance: f64) -> Result<Vec<Loose>, String> {
    let mut found = Vec::new();
    let mut corners = Vec::with_capacity(body.vertex_count());
    for v in 0..body.vertex_count() {
        let p = body.vertex_point(v).ok_or("a corner the kernel does not place")?;
        let t = body.vertex_tolerance(v).filter(|t| *t > tolerance).unwrap_or(tolerance);
        if t > tolerance {
            found.push(Loose { line: [p, p], at: [t, t] });
        }
        corners.push((p, t));
    }
    let record = body.record();
    for edge in record.edges.iter().filter(|e| matches!(e.curve, Curve::Line { .. })) {
        let end = |i: usize| edge.vertices.get(i).and_then(|v| corners.get(*v as usize)).copied();
        if let (Some((a, ta)), Some((b, tb))) = (end(0), end(1))
            && ta.max(tb) > tolerance
        {
            found.push(Loose { line: [a, b], at: [ta, tb] });
        }
    }
    if !record.edges.iter().any(|e| e.tolerance > tolerance) {
        return Ok(found);
    }
    let lines = body.edge_polylines(EDGE_CHORD).map_err(|e| format!("the part's edges: {e}"))?;
    for (e, edge) in record.edges.iter().enumerate().filter(|(_, edge)| edge.tolerance > tolerance) {
        for w in lines.get(e).ok_or("an edge the kernel does not walk")?.windows(2) {
            if let [a, b] = w {
                found.push(Loose { line: [*a, *b], at: [edge.tolerance; 2] });
            }
        }
    }
    Ok(found)
}

/// How much further than the body's own tolerance each face of `m` may end past its edges, doubled
/// as the slack doubles the body's: the most any of its edges and their corners is looser by; empty
/// where none is.
fn past_edges(m: &Member) -> Vec<f64> {
    let record = m.body.record();
    let mut past = vec![0.0_f64; m.bounds.len()];
    let looser = |t: f64| (2.0 * (t - m.tolerance)).max(0.0);
    let mut told = vec![false; record.vertices.len()];
    for edge in &record.edges {
        let mut most = looser(edge.tolerance);
        for &v in &edge.vertices {
            most = most.max(record.vertices.get(v as usize).map_or(0.0, |v| looser(v.tolerance)));
            if let Some(told) = told.get_mut(v as usize) {
                *told |= !edge.uses.is_empty();
            }
        }
        for u in &edge.uses {
            if let Some(p) = past.get_mut(u.face as usize) {
                *p = p.max(most);
            }
        }
    }
    // A loose corner on no edge that names a face may be any face's.
    let any = record.vertices.iter().zip(&told).filter(|(_, told)| !**told).map(|(v, _)| looser(v.tolerance)).fold(0.0, f64::max);
    past.iter_mut().for_each(|p| *p = p.max(any));
    if past.iter().all(|p| *p == 0.0) { Vec::new() } else { past }
}

/// The triangles a mesh leaves far off their faces, by their place in it, and how far.
type Strays = Vec<(usize, Option<f64>)>;

/// How many times nearer its faces a coarser mesh's worst triangle must be to be taken for a finer
/// one's ([`best_mesh`]), and how many times over its own chord that may be.
const NEARER: f64 = 4.0;

/// How many times the chord is doubled for one the mesher keeps.
const COARSER: usize = 5;

/// The corners of the triangles `strays` names, each with twice what its triangle stands off its
/// face over `kept`, as [`Facets::stray`] takes them. One whose distance off can't be measured is
/// taken to stand off by its longest side: its corners are on the surface, which between them would
/// have to turn a right angle away to go further.
fn corners_off(points: &[Vec3], triangles: &[[u32; 3]], strays: &[(usize, Option<f64>)], kept: f64) -> Vec<(Vec3, f64)> {
    let at = |n: u32| points.get(n as usize).copied().unwrap_or_default();
    strays
        .iter()
        .filter_map(|(t, far)| Some((triangles.get(*t)?.map(at), far.filter(|d| d.is_finite()))))
        .flat_map(|(t, far)| t.map(|p| (p, 2.0 * (far.unwrap_or_else(|| longest_side(t)) - kept))))
        .collect()
}

/// The furthest any of `strays` stands off its face; its longest side where that can't be measured.
fn worst_off(mesh: &Mesh, strays: &[(usize, Option<f64>)]) -> f64 {
    let at = |n: u32| mesh.positions.get(n as usize).map_or(Vec3::default(), |p| Vec3::new(p.x, p.y, p.z));
    let side = |t: usize| mesh.triangles.get(t).map_or(0.0, |t| longest_side(t.map(at)));
    strays.iter().map(|&(t, far)| far.filter(|d| d.is_finite()).unwrap_or_else(|| side(t))).fold(0.0, f64::max)
}

/// The mesh `made` gives at `chord`, its strays and its chord; or at a coarser one, where a face
/// runs into the most points the mesher gives one and is left with triangles far off it (a plain
/// ball of 60 mm radius at 0.00125 mm: 17 mm inside it, where a chord of 0.0025 is kept all over).
/// Triangles by an edge that no chord brings nearer stay as they are at `chord`.
fn best_mesh(made: impl Fn(f64) -> Result<(Mesh, Strays), String>, chord: f64) -> Result<(Mesh, Strays, f64), String> {
    let (mesh, strays) = made(chord)?;
    let far = worst_off(&mesh, &strays);
    let mut coarser = chord;
    for _ in 0..COARSER {
        coarser *= 2.0;
        // One that is as far off everywhere as this is at its worst is no better.
        if far <= 2.0 * coarser {
            break;
        }
        let (next, its) = made(coarser)?;
        if worst_off(&next, &its) <= (NEARER * coarser).min(far / NEARER) {
            return Ok((next, its, coarser));
        }
    }
    Ok((mesh, strays, chord))
}

/// The longest side of the triangle with corners `t`.
fn longest_side(t: [Vec3; 3]) -> f64 {
    let [a, b, c] = t;
    a.dist(b).max(b.dist(c)).max(c.dist(a))
}

/// Which cell of size [`WELD`] `p` is in: nodes in one cell are one node.
#[allow(clippy::cast_possible_truncation)]
fn weld_key(p: Vec3) -> [i64; 3] {
    [(p.x / WELD).round() as i64, (p.y / WELD).round() as i64, (p.z / WELD).round() as i64]
}

/// Whether two boxes (least and greatest corner) touch or overlap.
fn boxes_meet(a: (Vec3, Vec3), b: (Vec3, Vec3)) -> bool {
    a.0.x <= b.1.x && a.1.x >= b.0.x && a.0.y <= b.1.y && a.1.y >= b.0.y && a.0.z <= b.1.z && a.1.z >= b.0.z
}

/// How far `p` is from the segment from `a` to `b`, and how far along it its nearest point is
/// (0 at `a`, 1 at `b`).
pub(crate) fn off_segment(p: Vec3, a: Vec3, b: Vec3) -> (f64, f64) {
    let ab = b - a;
    let len2 = ab.dot(ab);
    let s = if len2 > 0.0 { ((p - a).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (p.dist(a + ab * s), s)
}

/// No more than how far `p` is from the face `b` of `m`: as [`PartSolid`] bounds it from outside,
/// but no finer than it takes to say whether it is `enough`.
fn face_gap(m: &Member, b: &crate::FaceBound, p: Vec3, enough: f64) -> f64 {
    let need = Need::Rough(enough + m.tolerance);
    let surface = b.surface.lower_to(p, b.lo, b.hi, crate::SPLINE_TOLERANCE, GAP_SPLITS, need) - m.tolerance;
    let surface = b.flat.get().map_or(surface, |flat| surface.max(flat.near(p).least - m.tolerance));
    box_gap(p, b.lo, b.hi).max(surface)
}

/// No more than how far `p` is from the nearest of `m`'s faces `bare`, or `enough` when that is
/// further (a face whose box is further than the nearest so far is not measured).
fn bare_gap(m: &Member, bare: &[usize], p: Vec3, enough: f64) -> f64 {
    let mut best = enough;
    for b in bare.iter().filter_map(|&i| m.bounds.get(i)) {
        if box_gap(p, b.lo, b.hi) < best {
            best = best.min(face_gap(m, b, p, best));
        }
    }
    best
}

/// Which piece each of `n` triangles is in, numbered from 0, given the pairs that share an edge.
fn pieces(n: usize, pairs: impl Iterator<Item = (usize, usize)>) -> Vec<u32> {
    let mut up: Vec<usize> = (0..n).collect();
    let root = |up: &mut Vec<usize>, mut t: usize| {
        while let Some(&next) = up.get(t).filter(|&&next| next != t) {
            // Each step halves the way for the next one.
            let over = up.get(next).copied().unwrap_or(next);
            if let Some(u) = up.get_mut(t) {
                *u = over;
            }
            t = over;
        }
        t
    };
    for (a, b) in pairs {
        let (a, b) = (root(&mut up, a), root(&mut up, b));
        if let Some(u) = up.get_mut(a.max(b)) {
            *u = a.min(b);
        }
    }
    let mut number: HashMap<usize, u32> = HashMap::new();
    (0..n)
        .map(|t| {
            let next = u32::try_from(number.len()).unwrap_or(u32::MAX);
            *number.entry(root(&mut up, t)).or_insert(next)
        })
        .collect()
}

/// 1 when the ray from `p` along `dir` goes out through the triangle, −1 in through it, 0 past it;
/// `None` when it comes within rounding of the triangle's edges or runs in its plane.
fn crosses(p: Vec3, dir: Vec3, [a, b, c]: [Vec3; 3]) -> Option<i32> {
    let (e1, e2, s) = (b - a, c - a, p - a);
    let across = dir.cross(e2);
    let det = e1.dot(across);
    let size = e1.len().max(e2.len());
    if det.abs() <= 1e-14 * size * size {
        return None;
    }
    let q = s.cross(e1);
    let (u, v) = (s.dot(across) / det, dir.dot(q) / det);
    let near = 1e-9 + 1e-14 * (s.len() + size) * size / det.abs();
    if u < -near || v < -near || u + v > 1.0 + near || e2.dot(q) / det <= 0.0 {
        return Some(0);
    }
    if u <= near || v <= near || u + v >= 1.0 - near {
        return None;
    }
    // `det` is minus the ray's way along the outward normal.
    Some(if det < 0.0 { 1 } else { -1 })
}

/// The least a facet's width (mm) may be for it to have a side: far below what corners are welded
/// at, and far above what coordinates of some metres are rounded to.
const LEAST_WIDTH: f64 = 1e-10;

/// The unit normal of the facet `a`, `b`, `c` (counter-clockwise seen from outside); `None` where
/// its corners are in a line. A small needle has one too: its area alone, a millionth of a
/// millimetre by a thousandth, would pass for none, and splitting its neighbours never gives it
/// more, so a face with a few of them was given up (a casting picked as stock, 2026-12-25).
fn facet_normal(a: Vec3, b: Vec3, c: Vec3) -> Option<Vec3> {
    let across = (b - a).cross(c - a);
    let long = a.dist(b).max(b.dist(c)).max(c.dist(a));
    let area = across.len();
    across.normalized().or_else(|| (area > long * LEAST_WIDTH).then(|| across * (1.0 / area)))
}

/// How many times [`without_flat`] goes over the facets: a row of flat ones needs a pass each.
const FLAT_PASSES: usize = 256;

/// Takes the facets with three corners in a line out of `tris` (no area, so no normal), the
/// surface left where it was and as closed as before: one is a corner lying on its neighbour's
/// longest edge, so the neighbour is split there and the flat one is gone. One flat facet used to
/// send the whole check to the exact faces (comparison part 9, 2026-12-23: a Post not done in
/// over five minutes). With `gaps` allowed, one whose longest edge is a gap's is taken out alone:
/// the gap's edge then runs by its corner, on the same line.
///
/// `faces` is the face each is on, kept in step (or empty).
fn without_flat(tris: &mut Vec<[u32; 3]>, faces: &mut Vec<u32>, nodes_at: &[Vec3], gaps: bool) -> Result<(), Broken> {
    let at = |i: u32| nodes_at.get(i as usize).copied().unwrap_or_default();
    let is_flat = |t: &[u32; 3]| facet_normal(at(t[0]), at(t[1]), at(t[2])).is_none();
    let mut flat: Vec<usize> = tris.iter().enumerate().filter(|(_, t)| is_flat(t)).map(|(n, _)| n).collect();
    if flat.is_empty() {
        return Ok(());
    }
    // A pass looks only at the flat ones and at what the pass before changed: 256 passes over the
    // 583,000 facets of a plate with a cross hole through its drilled ones took 39 s.
    let mut corners = AtCorners::of(tris, nodes_at.len());
    // Taken out in a pass before this one.
    let mut gone = vec![false; tris.len()];
    for _ in 0..FLAT_PASSES {
        // Each facet is changed once a pass, and looked up as it was when the pass began: what
        // every changed one was, and is now (`None`: gone).
        let mut changed: BTreeMap<usize, ([u32; 3], Option<[u32; 3]>)> = BTreeMap::new();
        for &n in &flat {
            let Some(&t) = tris.get(n) else { continue };
            // Its longest edge, from `p` to `q`, and the corner between them.
            let long = |k: usize| at(t[k]).dist(at(t[(k + 1) % 3]));
            let k = (0..3).fold(0, |best, k| if long(k) > long(best) { k } else { best });
            let (p, q, mid) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
            if changed.contains_key(&n) {
                continue;
            }
            let Some(m) = corners.with_edge(q, p, tris, &gone) else {
                if !gaps {
                    return Err(Broken::on(A_GAP, faces.get(n).copied()));
                }
                changed.insert(n, (t, None));
                continue;
            };
            if m == n || changed.contains_key(&m) {
                continue;
            }
            let Some(&beside) = tris.get(m) else { continue };
            let Some(far) = beside.iter().copied().find(|&c| c != p && c != q) else { continue };
            // A flat neighbour with a longer edge of its own goes first (it lies on the other side
            // of that): two that split each other in turn would never end.
            if is_flat(&beside) && at(far).dist(at(p)).max(at(far).dist(at(q))) > at(p).dist(at(q)) {
                continue;
            }
            if far == mid {
                // The same three corners turned the other way: nothing between them.
                changed.insert(n, (t, None));
                changed.insert(m, (beside, None));
            } else {
                changed.insert(n, (t, Some([q, mid, far])));
                changed.insert(m, (beside, Some([mid, p, far])));
                // Both halves are the neighbour's.
                if let Some(face) = faces.get(m).copied()
                    && let Some(f) = faces.get_mut(n)
                {
                    *f = face;
                }
            }
        }
        // In order, as a look over every facet would find them.
        flat.retain(|n| !changed.contains_key(n));
        for (&n, &(was, now)) in &changed {
            if let Some(g) = gone.get_mut(n) {
                *g = now.is_none();
            }
            let (Some(now), Some(t)) = (now, tris.get_mut(n)) else { continue };
            *t = now;
            corners.add(n, now.into_iter().filter(|c| !was.contains(c)));
            if is_flat(&now) {
                flat.push(n);
            }
        }
        flat.sort_unstable();
        if flat.is_empty() {
            break;
        }
    }
    if !flat.is_empty() {
        return Err(Broken::on("a facet has no area", flat.into_iter().filter_map(|n| faces.get(n).copied())));
    }
    let mut kept = gone.iter().map(|g| !g);
    tris.retain(|_| kept.next().unwrap_or(true));
    let mut kept = gone.iter().map(|g| !g);
    faces.retain(|_| kept.next().unwrap_or(true));
    Ok(())
}

/// The facets that may have a corner at each node: every one that does, and some that no longer do.
struct AtCorners {
    /// Where each node's own begin in `listed`, and one more at the end.
    from: Vec<usize>,
    listed: Vec<usize>,
    /// Those that came to a node since.
    more: HashMap<u32, Vec<usize>>,
}

impl AtCorners {
    fn of(tris: &[[u32; 3]], nodes: usize) -> AtCorners {
        let mut from = vec![0usize; nodes + 1];
        for c in tris.iter().flatten() {
            if let Some(n) = from.get_mut(*c as usize + 1) {
                *n += 1;
            }
        }
        let mut sum = 0;
        for n in &mut from {
            sum += *n;
            *n = sum;
        }
        let mut next = from.clone();
        let mut listed = vec![0usize; sum];
        for (n, t) in tris.iter().enumerate() {
            for c in t {
                let Some(slot) = next.get_mut(*c as usize) else { continue };
                if let Some(l) = listed.get_mut(*slot) {
                    *l = n;
                }
                *slot += 1;
            }
        }
        AtCorners { from, listed, more: HashMap::new() }
    }

    fn add(&mut self, n: usize, corners: impl Iterator<Item = u32>) {
        for c in corners {
            self.more.entry(c).or_default().push(n);
        }
    }

    /// The last of `tris`, less those `gone`, with an edge from `a` to `b`.
    fn with_edge(&self, a: u32, b: u32, tris: &[[u32; 3]], gone: &[bool]) -> Option<usize> {
        let i = a as usize;
        let first = match (self.from.get(i), self.from.get(i + 1)) {
            (Some(&f), Some(&t)) => self.listed.get(f..t).unwrap_or(&[]),
            _ => &[],
        };
        let has = |n: &usize| gone.get(*n) == Some(&false) && tris.get(*n).is_some_and(|t| (0..3).any(|k| t[k] == a && t[(k + 1) % 3] == b));
        first.iter().chain(self.more.get(&a).into_iter().flatten()).copied().filter(has).max()
    }
}

/// Two unit vectors square to unit `axis` and to each other.
fn across(axis: Vec3) -> (Vec3, Vec3) {
    // The world axis least along `axis`, made square to it.
    let pick = if axis.x.abs() <= axis.y.abs() && axis.x.abs() <= axis.z.abs() {
        Vec3::new(1.0, 0.0, 0.0)
    } else if axis.y.abs() <= axis.z.abs() {
        Vec3::new(0.0, 1.0, 0.0)
    } else {
        Vec3::new(0.0, 0.0, 1.0)
    };
    let e1 = (pick - axis * pick.dot(axis)).normalized().unwrap_or(Vec3::new(1.0, 0.0, 0.0));
    (e1, axis.cross(e1))
}

/// Whether a triangle keeps further than `radius` from the axis between heights `h0` and `h1`, its
/// corners given as (height, across, across), by what it may stand off the true surface: `extra` at
/// each corner, and evenly between them. Where a corner's own does not say so of the whole triangle
/// it is halved, each half by its own corners, a few times.
fn slab_clear(corners: [[f64; 3]; 3], extra: [f64; 3], h0: f64, h1: f64, radius: f64) -> bool {
    let clear = |c: &[[f64; 3]; 3], e: f64| slab_reach(c, h0 - e, h1 + e) > radius + e;
    let most = |e: &[f64; 3]| e.iter().copied().fold(0.0, f64::max);
    if clear(&corners, most(&extra)) {
        return true;
    }
    let mut left = SLAB_SPLITS;
    let mut todo = vec![(corners, extra)];
    while let Some((c, e)) = todo.pop() {
        if clear(&c, most(&e)) {
            continue;
        }
        // One allowed no more than another gains nothing by halving, and one that reaches the
        // cylinder with nothing allowed is in it.
        let least = e.iter().copied().fold(f64::INFINITY, f64::min);
        if left == 0 || most(&e) - least < 1e-3 || !clear(&c, least) {
            return false;
        }
        left -= 1;
        // Across the side its allowance changes most along.
        let k = (0..3).max_by(|&i, &j| (e[i] - e[(i + 1) % 3]).abs().total_cmp(&(e[j] - e[(j + 1) % 3]).abs())).unwrap_or(0);
        let (i, j, o) = (k, (k + 1) % 3, (k + 2) % 3);
        let mid = [0, 1, 2].map(|x| (c[i][x] + c[j][x]) * 0.5);
        let half = (e[i] + e[j]) * 0.5;
        todo.push(([c[i], mid, c[o]], [e[i], half, e[o]]));
        todo.push(([mid, c[j], c[o]], [half, e[j], e[o]]));
    }
    true
}

/// The least distance from the axis of the part of a triangle between heights `h0` and `h1`,
/// its corners given as (height, across, across); infinite when none of it is between them.
fn slab_reach(corners: &[[f64; 3]; 3], h0: f64, h1: f64) -> f64 {
    // Wholly below or above the slab: nothing of it is between (what the cut below finds too,
    // without cutting: most triangles a cylinder's box meets are of this kind).
    if corners.iter().all(|c| c[0] < h0) || corners.iter().all(|c| c[0] > h1) {
        return f64::INFINITY;
    }
    // Cut the triangle by h ≥ h0, then by h ≤ h1 (Sutherland–Hodgman): at most five corners,
    // kept on the stack (this runs for every triangle near every pose checked).
    fn cut(poly: &[[f64; 3]], keep: impl Fn(f64) -> f64, out: &mut [[f64; 3]; 5]) -> usize {
        let mut n = 0;
        let mut put = |q: [f64; 3]| {
            if let Some(slot) = out.get_mut(n) {
                *slot = q;
                n += 1;
            }
        };
        for (i, &a) in poly.iter().enumerate() {
            let b = poly.get((i + 1) % poly.len()).copied().unwrap_or(a);
            let (ka, kb) = (keep(a[0]), keep(b[0]));
            if ka >= 0.0 {
                put(a);
            }
            if (ka >= 0.0) != (kb >= 0.0) {
                let s = ka / (ka - kb);
                put([a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s, a[2] + (b[2] - a[2]) * s]);
            }
        }
        n
    }
    let mut once = [[0.0; 3]; 5];
    let n1 = cut(corners, |h| h - h0, &mut once);
    let mut twice = [[0.0; 3]; 5];
    let n2 = cut(once.get(..n1).unwrap_or(&[]), |h| h1 - h, &mut twice);
    let poly = twice.get(..n2).unwrap_or(&[]);
    if poly.is_empty() {
        return f64::INFINITY;
    }
    // Seen down the axis: a convex polygon; 0 when it holds the axis, else its nearest edge.
    let n = poly.len();
    let at = |i: usize| poly.get(i % n).map_or((0.0, 0.0), |q| (q[1], q[2]));
    let edge = |i: usize| (at(i), at(i + 1));
    let (mut pos, mut neg) = (false, false);
    let mut best = f64::INFINITY;
    for i in 0..n {
        let ((ax, ay), (bx, by)) = edge(i);
        let cross = ax * by - ay * bx;
        pos |= cross > 0.0;
        neg |= cross < 0.0;
        let (dx, dy) = (bx - ax, by - ay);
        let len2 = dx * dx + dy * dy;
        let s = if len2 > 0.0 { (-(ax * dx + ay * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
        let (x, y) = (ax + dx * s, ay + dy * s);
        best = best.min((x * x + y * y).sqrt());
    }
    // Every edge turning the same way about the axis (none against): the axis is inside. A
    // polygon seen edge-on has no inside, and its edges give the distance.
    if pos != neg { 0.0 } else { best }
}

/// The chord the mesher actually keeps to when asked for `chord` on a body of size `size` (as
/// the mesher reads it) and exact box diagonal `diagonal`: never finer than a millionth of the
/// body (`MeshTolerance`), so a part over a metre or so is meshed coarser than asked, and its
/// slack must allow for that (Vera on #396).
fn meshed_chord(chord: f64, size: f64, diagonal: f64) -> f64 {
    let size = if size.is_finite() { size.max(0.0) } else { 0.0 };
    let diagonal = if diagonal.is_finite() { diagonal.max(0.0) } else { 0.0 };
    chord.max(size.max(diagonal) * MESHER_FLOOR)
}

/// The finest the mesher goes, as a share of the body's size (`MeshTolerance::rules`).
const MESHER_FLOOR: f64 = 1e-6;

/// The search tree over `boxes`, each its two corners and a middle to sort it by, and the order its
/// leaves hold them in.
fn tree_of(boxes: &[(Vec3, Vec3, Vec3)], stop: &Stopping) -> Result<(Vec<Node>, Vec<u32>), String> {
    let n = boxes.len();
    #[allow(clippy::cast_possible_truncation)]
    let mut order: Vec<u32> = (0..n as u32).collect();
    let mut tree: Vec<Node> = Vec::with_capacity(2 * n / LEAF + 2);
    tree.push(Node { lo: Vec3::default(), hi: Vec3::default(), first: 0, count: 0, extra: 0.0 });
    // (node, range of `order`) still to split.
    let mut todo = vec![(0usize, 0usize, n)];
    while let Some((node, start, end)) = todo.pop() {
        // The top splits go over every facet each.
        stop.look(if end - start > LOOK_EVERY { 0 } else { tree.len() })?;
        let mut lo = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
        let mut hi = -lo;
        let mut clo = lo;
        let mut chi = hi;
        for &t in order.get(start..end).unwrap_or(&[]) {
            if let Some(&(blo, bhi, c)) = boxes.get(t as usize) {
                lo = lo.min(blo);
                hi = hi.max(bhi);
                clo = clo.min(c);
                chi = chi.max(c);
            }
        }
        let span = chi - clo;
        #[allow(clippy::cast_possible_truncation)]
        let leaf = Node { lo, hi, first: start as u32, count: (end - start) as u32, extra: 0.0 };
        if end - start <= LEAF {
            if let Some(slot) = tree.get_mut(node) {
                *slot = leaf;
            }
            continue;
        }
        let axis = if span.x >= span.y && span.x >= span.z {
            0
        } else if span.y >= span.z {
            1
        } else {
            2
        };
        let key = |t: &u32| boxes.get(*t as usize).map_or(0.0, |b| [b.2.x, b.2.y, b.2.z][axis]);
        let mid = start + (end - start) / 2;
        if let Some(part) = order.get_mut(start..end) {
            part.select_nth_unstable_by(mid - start, |a, b| key(a).total_cmp(&key(b)));
        }
        let left = tree.len();
        tree.push(Node { lo: Vec3::default(), hi: Vec3::default(), first: 0, count: 0, extra: 0.0 });
        tree.push(Node { lo: Vec3::default(), hi: Vec3::default(), first: 0, count: 0, extra: 0.0 });
        if let Some(slot) = tree.get_mut(node) {
            #[allow(clippy::cast_possible_truncation)]
            let branch = Node { lo, hi, first: left as u32, count: 0, extra: 0.0 };
            *slot = branch;
        }
        todo.push((left, start, mid));
        todo.push((left + 1, mid, end));
    }
    Ok((tree, order))
}

/// The nearest point to `p` on triangle `t`, and which part of it that is (Ericson, Real-Time
/// Collision Detection, 5.1.5, by regions).
fn closest_on_triangle(p: Vec3, t: [Vec3; 3]) -> (Vec3, Feature) {
    let [a, b, c] = t;
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, Feature::Vertex(0));
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return (b, Feature::Vertex(1));
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (a + ab * v, Feature::Edge(0));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return (c, Feature::Vertex(2));
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (a + ac * w, Feature::Edge(2));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (b + (c - b) * w, Feature::Edge(1));
    }
    let sum = va + vb + vc;
    if !(sum > 0.0) {
        // No area to project on (a facet with area never gets here): its nearest corner.
        let (da, db, dc) = (p.dist(a), p.dist(b), p.dist(c));
        return if da <= db && da <= dc {
            (a, Feature::Vertex(0))
        } else if db <= dc {
            (b, Feature::Vertex(1))
        } else {
            (c, Feature::Vertex(2))
        };
    }
    let (v, w) = (vb / sum, vc / sum);
    (a + ab * v + ac * w, Feature::Face)
}

impl Obstacle for FacetSolid {
    fn closed_facets(&self) -> Option<Vec<solidcraft_cam_sim::ClosedFacets<'_>>> {
        // A part's own value is its facets' only where it is no gouge, and a bare face has none.
        if self.gate < f64::MAX || self.bare_faces() > 0 {
            return None;
        }
        Some(
            self.bodies
                .iter()
                .map(|b| {
                    let proud = (0..b.triangles.len()).map(|t| b.slack + b.most_at(t)).collect();
                    solidcraft_cam_sim::ClosedFacets { nodes: &b.nodes_at, facets: &b.triangles, proud }
                })
                .collect(),
        )
    }

    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        if !p.is_finite() {
            return Err(ObstacleError::Failed(format!("the point {p:?} is not finite")));
        }
        self.or_exact(p, self.on_facets(p))
    }

    fn signed_distance_over(&self, p: Vec3, want: f64) -> Result<f64, ObstacleError> {
        if !p.is_finite() {
            return Err(ObstacleError::Failed(format!("the point {p:?} is not finite")));
        }
        // The facets put the true distance between two values: when `want` falls between them (a tool running at the tolerance beside the part, on a body whose own
        // tolerance makes the slack wider than the check's), only the exact part can say.
        let at = self.on_facets(p);
        if at.low <= want && at.high > want && at.low >= -self.gate {
            return match self.settled_by_near_faces(&[p]).first() {
                Some(d) if !d.is_nan() => Ok(*d),
                _ => self.exact.signed_distance(p),
            };
        }
        self.or_exact(p, at)
    }

    fn signed_distances(&self, points: &[Vec3]) -> Result<Vec<f64>, ObstacleError> {
        self.signed_distances_above(points, &[])
    }

    fn signed_distances_above(&self, points: &[Vec3], least: &[f64]) -> Result<Vec<f64>, ObstacleError> {
        if let Some(p) = points.iter().find(|p| !p.is_finite()) {
            return Err(ObstacleError::Failed(format!("the point {p:?} is not finite")));
        }
        let read: Vec<(Vec3, Reading)> = points.iter().map(|&p| (p, self.on_facets(p))).collect();
        // The true distance is no more than the facets' high end: where that is no more than what
        // is asked above, nothing else need be asked.
        let enough = |i: usize, at: Reading| least.get(i).is_some_and(|least| at.high <= *least);
        let mut out: Vec<f64> = read.iter().enumerate().map(|(i, (_, at))| if enough(i, *at) { at.low } else { self.settled(*at) }).collect();
        let open = |out: &[f64]| -> Vec<usize> { out.iter().enumerate().filter(|(_, d)| d.is_nan()).map(|(i, _)| i).collect() };
        let mut fill = |at: &[usize], ds: Vec<f64>| {
            for (&i, d) in at.iter().zip(ds) {
                if let Some(o) = out.get_mut(i) {
                    *o = d;
                }
            }
            open(&out)
        };
        let left = fill(&[], Vec::new());
        if left.is_empty() {
            return Ok(out);
        }
        let asked: Vec<(Vec3, Reading)> = left.iter().filter_map(|&i| read.get(i).copied()).collect();
        let left = fill(&left, self.left_open(&asked));
        if !left.is_empty() {
            let asked: Vec<Vec3> = left.iter().filter_map(|&i| points.get(i).copied()).collect();
            fill(&left, self.exact.signed_distances(&asked)?);
        }
        Ok(out)
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        self.exact.bounds()
    }

    fn corner_radius_cut(&self, tip: Vec3, axis: Vec3, radius: f64, corner: f64, depth: f64) -> Option<f64> {
        // The facets say it, but for a place in their slack.
        self.exact.corner_radius_where(tip, axis, radius, corner, depth, &|p| self.signed_distance(p).is_ok_and(|d| d < 0.0))
    }

    fn words_at(&self, p: Vec3) -> Option<String> {
        Some(self.words(p, side_counts::wanted()))
    }

    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<Result<bool, ObstacleError>> {
        let axis = axis.normalized()?;
        if !(base.is_finite() && h0.is_finite() && h1.is_finite() && radius.is_finite() && h0 <= h1 && radius >= 0.0) {
            return None;
        }
        // A body whose faces' own surfaces say it holds none of them is not asked on facets
        // (their slack, with an imported part's tolerance in it, would refuse a tool standing
        // on a wall): each point given, on a surface the cylinder crosses, must be off the body,
        // further from its facets than the true surface ever is. Else the true surface is
        // within `slack` of the mesh: no triangle within `slack` of the cylinder (the cylinder
        // grown by it, wider and longer, is missed) means no surface in it.
        let whole = Cylinder::new(base, axis, h0, h1, radius);
        for (i, (b, m)) in self.bodies.iter().zip(&self.exact.members).enumerate() {
            let off = |p: Vec3| b.off(m, p) > 0.0 || (!b.bare.is_empty() && self.off_the_bare(i, b, p));
            let unsaid = match self.exact.member_misses_cylinder(i, &whole) {
                Ok(ask) => match ask.into_iter().find(|&(_, p)| !off(p)) {
                    None => continue,
                    Some((face, _)) => crate::Unsaid::Side(face),
                },
                Err(why) => why,
            };
            let (from, to, wide) = (h0 - b.slack, h1 + b.slack, radius + b.slack);
            if !(b.misses_cylinder(base, axis, from, to, wide) && b.bare_miss(m, base, axis, from, to, wide)) {
                crate::not_cleared(|| format!("{:.4} mm round, {:.2} mm long: {}", 2.0 * radius, h1 - h0, self.exact.unsaid_words(i, unsaid)));
                return Some(Ok(false));
            }
        }
        // So each body holds all of it or none: one point on its axis says which. Only where
        // it is further than the slack from every body's facets: nearer, the facets' sign is
        // not the true one (on a convex face the chords lie inside the surface, so a point
        // between a chord and the arc reads outside), and the cells are searched instead.
        let mid = base + axis * ((h0 + h1) / 2.0);
        if self.bodies.iter().all(|b| b.bare.is_empty()) {
            // Both from one look for the nearest facet, and none for a body whose box it is off
            // by more than the true surface ever stands off the facets.
            let mut held = false;
            for b in self.bodies.iter().filter(|b| box_gap(mid, b.lo, b.hi) <= b.most()) {
                let n = b.nearest(mid);
                if !(n.least > b.slack) {
                    return None;
                }
                held |= n.side < 0.0;
            }
            return Some(Ok(!held));
        }
        if self.bodies.iter().zip(&self.exact.members).any(|(b, m)| b.off(m, mid) <= 0.0) {
            return None;
        }
        Some(self.signed_distance(mid).map(|d| d > 0.0))
    }

    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        self.box_bounds_above(min, max, f64::NEG_INFINITY)
    }

    fn box_bounds_above(&self, min: Vec3, max: Vec3, least: f64) -> Option<Result<(f64, f64), ObstacleError>> {
        if !(min.is_finite() && max.is_finite()) {
            return None;
        }
        // The facets' value is 1-Lipschitz, so over the box it is within half the diagonal of
        // its value at the centre. The exact part's box test can only raise the low end.
        let centre = (min + max) * 0.5;
        let half = (max - min).len() * 0.5;
        let at = self.on_facets(centre);
        let mut low = at.low - half;
        // No low end is more than the true distance at the centre, nor that than the facets' high
        // end there: with no use for so little, none closer need be looked for.
        if at.high <= least {
            return Some(Ok((low, at.high + half)));
        }
        if low < -self.gate {
            // The flat of a tool a hair past a floor: as deep all over, so its middle less its
            // reach clears no part of it until the parts are as small as the resolution, 100
            // times the work. The floor's own plane says at once how deep it can be.
            low = self.bodies.iter().zip(&self.exact.members).fold(f64::INFINITY, |least, (b, m)| {
                let own = self.own(b, m, centre, at).low - half;
                if own >= -self.gate {
                    return least.min(own);
                }
                let t = b.nearest(centre).facet;
                least.min(b.along_a_flat(m, t, min, max).map_or(own, |flat| own.max(flat)).max(b.beside_a_facet(t, min, max)))
            });
        }
        let low = match self.exact.box_bounds(min, max) {
            Some(Ok((l, _))) => low.max(l),
            _ => low,
        };
        // A value given is never above the true one.
        Some(Ok((low, at.high + half)))
    }
}

#[cfg(test)]
mod facet_tests {
    use super::*;

    /// A closed axis box as 12 triangles turned outward.
    fn cube(lo: Vec3, hi: Vec3) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let p = |i: u32| Vec3::new(if i & 1 == 0 { lo.x } else { hi.x }, if i & 2 == 0 { lo.y } else { hi.y }, if i & 4 == 0 { lo.z } else { hi.z });
        let points: Vec<Vec3> = (0..8).map(p).collect();
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let mut tris = Vec::new();
        for q in quads {
            tris.push([q[0], q[1], q[2]]);
            tris.push([q[0], q[2], q[3]]);
        }
        (points, tris)
    }

    /// A flat face with a hole or a round end in it is all slivers: each is looked for in boxes of its
    /// parts, and the nearest is the one that asking every triangle gives.
    #[test]
    fn slivers_looked_for_in_parts_give_the_nearest_of_all_the_triangles() {
        // A round bar of 160 sides, each end one fan from a point of its rim.
        let n = 160u32;
        let at = |k: u32, z: f64| {
            let (s, c) = (std::f64::consts::TAU * f64::from(k) / f64::from(n)).sin_cos();
            Vec3::new(20.0 * c, 20.0 * s, z)
        };
        let points: Vec<Vec3> = (0..n).map(|k| at(k, 0.0)).chain((0..n).map(|k| at(k, 6.0))).collect();
        let mut tris: Vec<[u32; 3]> = (1..n - 1).flat_map(|k| [[0, k + 1, k], [n, n + k, n + k + 1]]).collect();
        tris.extend((0..n).flat_map(|k| [[k, (k + 1) % n, n + k], [(k + 1) % n, n + (k + 1) % n, n + k]]));
        let f = Facets::closed(&points, &tris, 0.0).unwrap();
        assert!(!f.parts.0.is_empty() && f.parts.1.len() > tris.len(), "{} of {}", f.parts.1.len(), tris.len());
        let mut k = 0u32;
        let mut some = |span: f64| {
            k = k.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (f64::from(k >> 8) / f64::from(1u32 << 24) - 0.5) * span
        };
        for _ in 0..4000 {
            let p = Vec3::new(some(50.0), some(50.0), 3.0 + some(12.0));
            let all = (0..tris.len()).map(|t| p.dist(closest_on_triangle(p, f.corners(t)).0)).fold(f64::INFINITY, f64::min);
            let got = f.nearest(p);
            assert!(got.far == all, "{p:?}: {} against {all}", got.far);
            let inside = p.z > 0.0 && p.z < 6.0 && p.x.hypot(p.y) < 20.0 * (std::f64::consts::PI / f64::from(n)).cos();
            assert!(!inside || got.side < 0.0, "{p:?}");
        }
    }

    #[test]
    fn a_closed_box_of_facets_measures_its_exact_signed_distance() {
        let (pts, tris) = cube(Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 10.0, 10.0));
        let f = Facets::closed(&pts, &tris, 0.0).unwrap();
        let cases = [
            (Vec3::new(5.0, 5.0, 5.0), -5.0),
            (Vec3::new(1.0, 5.0, 5.0), -1.0),
            (Vec3::new(12.0, 5.0, 5.0), 2.0),
            (Vec3::new(13.0, 14.0, 5.0), 5.0),
            (Vec3::new(13.0, 14.0, 22.0), 13.0),
            (Vec3::new(0.0, 5.0, 5.0), 0.0),
            // Just outside an edge and a corner, where a face normal alone would sign wrong.
            (Vec3::new(10.001, 10.001, 5.0), 0.001 * 2f64.sqrt()),
            (Vec3::new(-0.001, -0.001, -0.001), 0.001 * 3f64.sqrt()),
            (Vec3::new(9.999, 9.999, 9.999), -0.001),
        ];
        for (p, want) in cases {
            let got = f.signed(p);
            assert!((got - want).abs() < 1e-9, "{p:?}: {got} not {want}");
        }
    }

    #[test]
    fn a_cylinder_clear_of_a_box_of_facets_misses_it_and_one_reaching_it_does_not() {
        let (pts, tris) = cube(Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 10.0, 10.0));
        let f = Facets::closed(&pts, &tris, 0.0).unwrap();
        let (up, along_y) = (Vec3::new(0.0, 0.0, 1.0), Vec3::new(0.0, 1.0, 0.0));
        let tilted = Vec3::new(1.0, 0.0, -1.0).normalized().unwrap();
        let cases = [
            // Beside a wall, standing on nothing: clear just short of it.
            (Vec3::new(15.0, 5.0, 0.0), up, 0.0, 10.0, 4.9, true),
            (Vec3::new(15.0, 5.0, 0.0), up, 0.0, 10.0, 5.1, false),
            // Over the top: clear above it, not when it reaches down into it.
            (Vec3::new(5.0, 5.0, 10.0), up, 0.1, 5.0, 3.0, true),
            (Vec3::new(5.0, 5.0, 10.0), up, -0.1, 5.0, 3.0, false),
            // Lying along Y beside the wall, and over a corner from the side.
            (Vec3::new(15.0, 0.0, 5.0), along_y, -5.0, 15.0, 4.9, true),
            (Vec3::new(15.0, 0.0, 5.0), along_y, -5.0, 15.0, 5.1, false),
            // Tilted 45° across the top edge at x = 10, z = 10, 2 out from it.
            (Vec3::new(10.0 + 2f64.sqrt(), 5.0, 10.0 + 2f64.sqrt()), tilted, -3.0, 3.0, 1.9, true),
            (Vec3::new(10.0 + 2f64.sqrt(), 5.0, 10.0 + 2f64.sqrt()), tilted, -3.0, 3.0, 2.1, false),
            // Wholly inside: no facet comes near (whether it is in or out is the solid's to say).
            (Vec3::new(5.0, 5.0, 2.0), up, 0.0, 5.0, 2.0, true),
        ];
        for (base, axis, h0, h1, r, want) in cases {
            assert_eq!(f.misses_cylinder(base, axis, h0, h1, r), want, "{base:?} {axis:?} {h0}..{h1} r {r}");
        }
    }

    #[test]
    fn a_triangle_cut_to_a_slab_reaches_the_axis_where_it_comes_nearest() {
        // Corners as (height, across, across).
        // Its near edge runs out from 1 at h = 0 to 5 at h = 10.
        let t = [[0.0, 1.0, 0.0], [10.0, 5.0, 0.0], [0.0, 5.0, 0.0]];
        assert!((slab_reach(&t, 0.0, 10.0) - 1.0).abs() < 1e-12);
        assert!((slab_reach(&t, 2.0, 4.0) - 1.8).abs() < 1e-12);
        assert!((slab_reach(&t, 8.0, 12.0) - 4.2).abs() < 1e-12);
        assert_eq!(slab_reach(&t, 11.0, 12.0), f64::INFINITY);
        // Round the axis it is 0; seen edge-on, its nearest edge.
        let round = [[1.0, -1.0, -1.0], [1.0, 2.0, -1.0], [1.0, -1.0, 2.0]];
        assert_eq!(slab_reach(&round, 0.0, 2.0), 0.0);
        let edge_on = [[0.0, 2.0, 0.0], [5.0, 2.0, 0.0], [0.0, 4.0, 0.0]];
        assert!((slab_reach(&edge_on, 1.0, 2.0) - 2.0).abs() < 1e-12);
    }

    #[test]
    fn a_flat_facet_leaves_the_box_as_it_was() {
        let (lo, hi) = (Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 10.0, 10.0));
        let (pts, tris) = cube(lo, hi);
        let plain = Facets::closed(&pts, &tris, 0.0).unwrap();
        // Corners put along the edge from (0, 0, 0) to (0, 10, 0) on the bottom's side only: a fan
        // of flat facets between them and the edge the wall x = 0 still has whole.
        let on_the_edge = |ys: &[f64]| {
            let (mut pts, mut tris) = (pts.clone(), tris.clone());
            let bottom = tris.iter().position(|t| (0..3).any(|k| (t[k], t[(k + 1) % 3]) == (0, 2)) && t.contains(&3)).unwrap();
            let far = 3;
            tris.remove(bottom);
            let mut last = 0;
            for &y in ys {
                let new = u32::try_from(pts.len()).unwrap();
                pts.push(Vec3::new(0.0, y, 0.0));
                tris.push([last, new, far]);
                // Between the edge as split so far and the wall's own.
                tris.push([new, last, 2]);
                last = new;
            }
            tris.push([last, 2, far]);
            (pts, tris)
        };
        // (The last a long row of them, which takes a pass each.)
        let row: Vec<f64> = (1..100).map(|k| 0.1 * f64::from(k)).collect();
        for ys in [vec![4.0], vec![2.5, 5.0, 7.5], vec![1e-9], vec![5.0, 5.0 + 1e-9], vec![1e-6, 9.9], row] {
            let (pts, tris) = on_the_edge(&ys);
            let f = Facets::closed(&pts, &tris, 0.0).unwrap();
            for k in 0..1000_u32 {
                let g = |n: u32| f64::from((k / n) % 10) * 1.6 - 2.2;
                let p = Vec3::new(g(1), g(10), g(100));
                assert!((f.signed(p) - plain.signed(p)).abs() < 1e-6, "{ys:?} {p:?}: {} not {}", f.signed(p), plain.signed(p));
            }
        }
        // A gap beside a flat facet is still a gap.
        let (pts, mut tris) = on_the_edge(&[4.0]);
        tris.pop();
        assert!(Facets::closed(&pts, &tris, 0.0).is_err());
    }

    #[test]
    fn a_facet_that_cant_be_measured_is_allowed_its_longest_side() {
        let (pts, tris) = cube(Vec3::new(0.0, 0.0, 0.0), Vec3::new(3.0, 4.0, 10.0));
        // Both facets of the bottom, 3 by 4: one not measured, one half a millimetre off.
        for (far, extra) in [(None, 2.0 * 4.9), (Some(0.5), 0.8), (Some(f64::NAN), 2.0 * 4.9)] {
            let off = corners_off(&pts, &tris, &[(0, far)], 0.1);
            assert!(off.len() == 3 && off.iter().all(|(_, e)| *e == extra), "{far:?}: {off:?}");
            let mut f = Facets::closed(&pts, &tris, 0.0).unwrap();
            f.stray(&off);
            f.tell_the_tree();
            let at = f.nearest(Vec3::new(1.5, 2.0, -20.0));
            assert!(at.least <= 20.0 - extra + 1e-9 && at.far == 20.0 && at.most >= 20.0, "{far:?}: {at:?}");
        }
    }

    #[test]
    fn a_tiny_facet_has_its_normal_and_one_on_a_line_has_none() {
        let at = Vec3::new(30.0, -20.0, 10.0);
        let n = facet_normal(at, at + Vec3::new(1e-5, 0.0, 0.0), at + Vec3::new(0.0, 1e-7, 0.0)).unwrap();
        assert!(n.dist(Vec3::Z) < 1e-6, "{n:?}");
        assert_eq!(facet_normal(at, at + Vec3::new(1e-4, 0.0, 0.0), at + Vec3::new(3e-4, 0.0, 0.0)), None);
        assert_eq!(facet_normal(at, at + Vec3::new(1.0, 1.0, 1.0), at + Vec3::new(3.0, 3.0, 3.0)), None);
    }

    #[test]
    fn a_mesh_with_a_gap_or_turned_inside_out_is_not_used() {
        let (pts, mut tris) = cube(Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0));
        let flipped: Vec<[u32; 3]> = tris.iter().map(|t| [t[0], t[2], t[1]]).collect();
        assert!(Facets::closed(&pts, &flipped, 0.0).is_err(), "inside out");
        tris.pop();
        assert!(Facets::closed(&pts, &tris, 0.0).is_err(), "a gap");
        assert!(Facets::closed(&pts, &[], 0.0).is_err(), "nothing");
    }

    #[test]
    fn a_gap_is_allowed_only_along_a_bare_face_and_its_edges_tell_no_side() {
        let (pts, tris) = cube(Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 10.0, 10.0));
        // The top (its two triangles are the third and fourth) left out.
        let open: Vec<[u32; 3]> = tris.iter().enumerate().filter(|(n, _)| !(2..4).contains(n)).map(|(_, t)| *t).collect();
        assert!(Facets::closed(&pts, &open, 0.0).is_err());
        assert!(Facets::closed_but(&pts, &open, &[], 0.0, Some(&|p: Vec3| p.z < 1.0)).is_err(), "the bare face is elsewhere");
        let f = Facets::closed_but(&pts, &open, &[], 0.0, Some(&|p: Vec3| p.z > 9.0)).unwrap();
        assert_eq!(f.nearest(Vec3::new(5.0, 5.0, 11.0)).side, 0.0, "nearest the gap's edge");
        assert!(f.nearest(Vec3::new(1.0, 5.0, 5.0)).side < 0.0 && f.nearest(Vec3::new(-1.0, 5.0, 5.0)).side > 0.0);
        // The four walls beside the gap are named when it is not allowed (two facets a face).
        let on: Vec<u32> = (0..12).filter(|n| !(2..4).contains(n)).map(|n| n / 2).collect();
        let mut named = Facets::closed_but(&pts, &open, &on, 0.0, None).unwrap_err().on;
        named.sort_unstable();
        assert_eq!(named, [2, 3, 4, 5]);
        // Along a ray clear of the gap the side is told; one out through the gap is not counted
        // here (it passes the bare face, which the caller asks of).
        let down = Vec3::new(0.1, 0.2, -1.0).normalized().unwrap();
        assert_eq!(f.leaves(Vec3::new(5.0, 4.0, 5.0), down), Some(true));
        assert_eq!(f.leaves(Vec3::new(5.0, 4.0, -5.0), down), Some(false));
        assert_eq!(f.leaves(Vec3::new(5.0, 4.0, 15.0), Vec3::new(0.0, 0.1, 1.0).normalized().unwrap()), Some(false));
        // Down the bottom's diagonal, between its two triangles: not told.
        assert_eq!(f.leaves(Vec3::new(5.0, 5.0, 5.0), Vec3::new(0.0, 0.0, -1.0)), None);
    }

    #[test]
    fn a_face_whose_facets_do_not_hold_together_is_filled_if_flat_and_else_left_bare() {
        let block = solidcraft_kernel::build::box_solid(Vec3::ZERO, Vec3::new(40.0, 30.0, 20.0)).unwrap();
        let hole = solidcraft_kernel::build::cylinder(Vec3::new(15.0, 15.0, 8.0), Vec3::Z, 6.0, 20.0).unwrap();
        let body = solidcraft_kernel::boolean(&block, &hole, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap();
        let mesh = body.mesh(&MeshTolerance::chord(0.01)).unwrap();
        let part = PartSolid::new(vec![body]).unwrap();
        let m = &part.members[0];
        let points: Vec<Vec3> = mesh.positions.iter().map(|p| Vec3::new(p.x, p.y, p.z)).collect();
        let of = |tris: &[[u32; 3]], on: &[u32]| Facets::of_faces(m, &points, tris, on, &[], 0.02, LeftOut::default());
        assert!(of(&mesh.triangles, &mesh.tri_face).unwrap().bare.is_empty());
        for face in 0..u32::try_from(m.bounds.len()).unwrap() {
            let n = mesh.tri_face.iter().position(|&f| f == face).unwrap();
            // One facet missing, one there twice, one turned over.
            let (mut gone, mut on_gone) = (mesh.triangles.clone(), mesh.tri_face.clone());
            gone.remove(n);
            on_gone.remove(n);
            let (mut twice, mut on_twice) = (mesh.triangles.clone(), mesh.tri_face.clone());
            twice.push(twice[n]);
            on_twice.push(face);
            let mut over = mesh.triangles.clone();
            over[n].swap(0, 1);
            for (what, tris, on) in [("gone", &gone, &on_gone), ("twice", &twice, &on_twice), ("over", &over, &mesh.tri_face)] {
                let f = of(tris, on).unwrap_or_else(|e| panic!("{what} on face {face}: {e}"));
                // The hole's wall is left bare, and with it the hole's floor when both are; the
                // other flat faces are filled from the edges of the rest.
                let round = |i: usize| m.bounds[i].flat.get().is_none();
                let left =
                    if round(face as usize) { f.bare.contains(&(face as usize)) } else { f.bare.is_empty() || f.bare.iter().any(|&i| round(i)) };
                assert!(left && f.bare.len() <= 2, "{what} on face {face}: {:?} bare", f.bare);
            }
        }
        // All of them turned inside out hold together, but tell the wrong side: none is kept.
        let inside_out: Vec<[u32; 3]> = mesh.triangles.iter().map(|t| [t[0], t[2], t[1]]).collect();
        assert!(Facets::of_faces(m, &points, &inside_out, &mesh.tri_face, &[], 0.02, LeftOut { faces: &[0], filled: false }).is_err());
    }

    #[test]
    fn a_piece_cut_off_by_bare_faces_and_turned_over_is_left_bare() {
        // A counterbore's floor, its wall and the hole's wall bare: no edge ties it to the rest.
        let block = solidcraft_kernel::build::box_solid(Vec3::ZERO, Vec3::new(40.0, 30.0, 20.0)).unwrap();
        let bore = |b: &solidcraft_kernel::Body, z: f64, r: f64| {
            let tool = solidcraft_kernel::build::cylinder(Vec3::new(15.0, 15.0, z), Vec3::Z, r, 40.0).unwrap();
            solidcraft_kernel::boolean(b, &tool, solidcraft_kernel::BoolOp::Cut).unwrap().unwrap()
        };
        let body = bore(&bore(&block, -1.0, 4.0), 12.0, 7.0);
        let mesh = body.mesh(&MeshTolerance::chord(0.01)).unwrap();
        let part = PartSolid::new(vec![body]).unwrap();
        let m = &part.members[0];
        let points: Vec<Vec3> = mesh.positions.iter().map(|p| Vec3::new(p.x, p.y, p.z)).collect();
        let (mut floor, mut walls) = (Vec::new(), Vec::new());
        for f in 0..m.bounds.len() {
            let mut zs =
                mesh.triangles.iter().zip(&mesh.tri_face).filter(|(_, on)| **on as usize == f).flat_map(|(t, _)| t.map(|i| points[i as usize]));
            if zs.clone().all(|p| (p.z - 12.0).abs() < 1e-6) {
                floor.push(f);
            } else if zs.all(|p| (p.x - 15.0).hypot(p.y - 15.0) < 7.001) {
                walls.push(f);
            }
        }
        assert!(floor.len() == 1 && !walls.is_empty() && 2 * (walls.len() + 1) <= m.bounds.len(), "{floor:?} {walls:?}");
        // A tool .2 into the floor.
        let gouge = Vec3::new(20.5, 15.0, 11.8);
        let f = Facets::of_faces(m, &points, &mesh.triangles, &mesh.tri_face, &[], 0.02, LeftOut { faces: &walls, filled: false }).unwrap();
        assert_eq!(f.bare, walls, "the floor the right way round is kept");
        assert!(f.piece.iter().any(|&n| n > 0), "it is a piece of its own");
        assert!(f.between(m, gouge).high < 0.0);
        let over: Vec<[u32; 3]> =
            mesh.triangles.iter().zip(&mesh.tri_face).map(|(t, on)| if floor.contains(&(*on as usize)) { [t[0], t[2], t[1]] } else { *t }).collect();
        let f = Facets::of_faces(m, &points, &over, &mesh.tri_face, &[], 0.02, LeftOut { faces: &walls, filled: false }).unwrap();
        assert!(f.bare.contains(&floor[0]), "turned over: {:?} bare", f.bare);
        assert!(f.between(m, gouge).low < 0.0, "never read as clear");
    }

    /// A sliver's facet with two corners a hair apart (a sharp corner of an imported face) used to
    /// refuse the whole part's facets, and the part check then took hours on the exact faces.
    #[test]
    fn a_facet_whose_corners_weld_together_is_left_out_and_the_rest_stays_closed() {
        let (mut pts, mut tris) = cube(Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0));
        // The first facet's edge a-b gets a third corner a hair from a: a needle fills the crack.
        let [a, b, c] = tris[0];
        let near = u32::try_from(pts.len()).unwrap();
        pts.push(pts[a as usize] + Vec3::new(1e-9, 1e-9, 0.0));
        tris[0] = [near, b, c];
        tris.push([a, b, near]);
        tris.push([a, near, c]);
        let f = Facets::closed(&pts, &tris, 0.0).unwrap();
        assert_eq!(f.triangles.len(), 12, "the cube's own facets");
        assert!((f.signed(Vec3::new(0.5, 0.5, 2.0)) - 1.0).abs() < 1e-6 && f.signed(Vec3::new(0.5, 0.5, 0.5)) < 0.0);
    }

    #[test]
    fn nodes_of_neighbouring_faces_at_one_place_are_welded() {
        // Each triangle with corners of its own, as a mesher gives them face by face.
        let (pts, tris) = cube(Vec3::new(0.0, 0.0, 0.0), Vec3::new(2.0, 3.0, 4.0));
        let mut own = Vec::new();
        let mut own_tris = Vec::new();
        for t in &tris {
            let base = u32::try_from(own.len()).unwrap();
            for &i in t {
                own.push(pts[i as usize]);
            }
            own_tris.push([base, base + 1, base + 2]);
        }
        let f = Facets::closed(&own, &own_tris, 0.0).unwrap();
        assert_eq!(f.nodes_at.len(), 8);
        assert!((f.signed(Vec3::new(1.0, 1.5, 2.0)) + 1.0).abs() < 1e-12);
    }

    /// One point the kernel tells wrong, at any place among them, neither takes a piece that is
    /// turned over nor leaves out a good one; points at odds with each other take none.
    #[test]
    fn one_point_told_wrong_decides_no_piece() {
        let of = |said: &[Option<bool>]| agreed(said.iter().map(|&a| Ok(a))).unwrap().0;
        for right in [true, false] {
            assert_eq!(of(&[None, Some(right), Some(right), None, Some(right)]), Some(right));
            for n in 0..4 {
                let mut said = [Some(right); 5];
                said[n] = Some(!right);
                assert_eq!(of(&said), Some(right), "the wrong one at {n}");
            }
            assert_eq!(of(&[Some(right), Some(right)]), None, "too few");
        }
        let odds: Vec<_> = (0..40).map(|n| Some(n % 2 == 0)).collect();
        assert_eq!((of(&odds), of(&[])), (None, None));
        assert!(agreed([Ok(Some(true)), Err("stopped".to_string())].into_iter()).is_err());
    }
}
