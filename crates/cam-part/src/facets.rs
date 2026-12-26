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
//!   ([`Facets::loosen`]), and the rest of the part is measured as closely as before. So do the
//!   facets the mesher says it could not bring within `chord` ([`Facets::stray`]);
//! - a point that may be a gouge (below −`gate`, the check's tolerance) is settled: well below
//!   it (by twice the slack) it surely is one, and is given the facets' own distance, within
//!   `slack` of the true depth; in the thin band between, the exact part is asked. A gouge is
//!   never missed (a point deeper than `gate` is deeper than that on the facets too), and one
//!   is never reported that is not one.

use cad_geom::det::DetMath;
use std::collections::HashMap;

use solidcraft_cam_sim::{Obstacle, ObstacleError};
use solidcraft_kernel::api::Mesh;
use solidcraft_kernel::api::record::brep::Curve;
use solidcraft_kernel::{Body, MeshTolerance};
use solidcraft_math::{Vec3, Vec3Geom};

use crate::PartSolid;
use crate::bound::box_gap;
use crate::whole::Cylinder;

/// How far the walked line of an edge stands off its curve, mm, at most.
const EDGE_CHORD: f64 = 0.001;

/// The most triangles a part is measured on; a finer mesh than this is not made, and the exact
/// part is used.
const MAX_TRIANGLES: usize = 4_000_000;

/// The largest number of triangles in one leaf of the search tree.
const LEAF: usize = 4;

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

/// One body's closed mesh, ready to measure.
#[derive(Debug)]
struct Facets {
    nodes_at: Vec<Vec3>,
    triangles: Vec<[u32; 3]>,
    /// Each triangle's unit normal.
    face_normal: Vec<Vec3>,
    /// Each node's angle-weighted pseudo-normal (not unit: only its direction is used).
    node_normal: Vec<Vec3>,
    /// Each triangle's edges' pseudo-normals (the sum of the two triangles' normals), edge `k`
    /// from corner `k` to corner `k + 1`.
    edge_normal: Vec<[Vec3; 3]>,
    tree: Vec<Node>,
    order: Vec<u32>,
    lo: Vec3,
    hi: Vec3,
    /// The value is the mesh's signed distance less this.
    slack: f64,
    /// How much further than `slack` allows each triangle may stand off the true surface: 0 but
    /// at a corner or an edge of a looser tolerance than the body's, and where the mesher could
    /// not keep to its chord.
    extra: Vec<f64>,
    /// Each triangle's place among those the mesher gave (a sliver's are left out).
    given: Vec<u32>,
}

/// What the facets say of one point: the true signed distance is from `low` to `high`, and the
/// mesh's own is `mesh`.
#[derive(Clone, Copy, Debug)]
struct Reading {
    low: f64,
    mesh: f64,
    high: f64,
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
    /// used (a face the mesher could not mesh, a mesh with a gap, too many triangles).
    ///
    /// # Errors
    /// The exact part and the reason, as above: the caller measures with it as before.
    pub fn from_part(exact: PartSolid, chord: f64, gate: f64) -> Result<FacetSolid, (Box<PartSolid>, String)> {
        if !(chord.is_finite() && chord > 0.0 && gate.is_finite() && gate >= 0.0) {
            return Err((Box::new(exact), format!("facets of {chord} mm, gate {gate} mm")));
        }
        FacetSolid::read(exact, chord, gate, false)
    }

    /// [`FacetSolid::from_part`]; `meshes` takes a mesh body on its own triangles too.
    fn read(exact: PartSolid, chord: f64, gate: f64, meshes: bool) -> Result<FacetSolid, (Box<PartSolid>, String)> {
        let mut bodies = Vec::with_capacity(exact.members.len());
        for m in &exact.members {
            if m.body.is_mesh() && !meshes {
                return Err((Box::new(exact), "a mesh body is measured as it is".into()));
            }
            match Facets::of(&m.body, chord, m.tolerance, (m.hi - m.lo).len()) {
                Ok(f) => bodies.push(f),
                Err(why) => return Err((Box::new(exact), why)),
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
        FacetSolid::read(exact, chord, f64::MAX, true)
    }

    /// The most a solid read by [`FacetSolid::for_stock`] stands outside the body, mm.
    #[must_use]
    pub fn proud(&self) -> f64 {
        2.0 * self.slack()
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
        for b in &self.bodies {
            // A body reads no less than the gap to its box, so one further off can't lower it.
            if box_gap(p, b.lo, b.hi) < most {
                most = most.min(b.read(p).high);
            }
        }
        most
    }

    /// How far over the true distance [`FacetSolid::most_at`] may lie, mm, away from any corner
    /// or edge of a looser tolerance than its body's.
    #[must_use]
    pub fn over(&self) -> f64 {
        2.0 * self.bodies.iter().map(|b| b.slack).fold(0.0, f64::max)
    }

    /// How many triangles the part is measured on.
    #[must_use]
    pub fn triangles(&self) -> usize {
        self.bodies.iter().map(|b| b.triangles.len()).sum()
    }

    /// The value given for what the facets say of a point: their low end where it cannot be a
    /// gouge (not below −`gate`); the facets' own distance (within the slack there of the true
    /// one either way) where it surely is one (the true one is below −`gate`), so a gouge is
    /// measured to well within the check's resolution without the exact part; NaN between, where
    /// only the exact part can say whether it is one.
    fn settled(&self, at: Reading) -> f64 {
        if at.low >= -self.gate {
            at.low
        } else if at.high < -self.gate {
            at.mesh
        } else {
            f64::NAN
        }
    }

    /// The most any body's value is taken down by, mm: 2 × (the chord the mesher kept to + the
    /// body's own tolerance), or its loosest corner's or edge's tolerance on the facets there. A
    /// whole tool position is cleared in one test only where it stands more than this off the
    /// part, so a loose body tolerance shows here first.
    fn slack(&self) -> f64 {
        self.bodies.iter().map(Facets::most).fold(0.0, f64::max)
    }

    /// How many facets are at a corner or an edge of a looser tolerance than their body's, and
    /// so are allowed more than the rest.
    #[must_use]
    pub fn loose_facets(&self) -> usize {
        self.bodies.iter().map(|b| b.extra.iter().filter(|e| **e > 0.0).count()).sum()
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

    /// The least and the most the true distance at `p` is by the facets: for tests.
    #[cfg(test)]
    pub(crate) fn between(&self, p: Vec3) -> (f64, f64) {
        let at = self.on_facets(p);
        (at.low, at.high)
    }

    /// What the facets say of `p`: the least over the bodies, the low end never above the true
    /// distance.
    fn on_facets(&self, p: Vec3) -> Reading {
        let mut best = Reading { low: f64::INFINITY, mesh: f64::INFINITY, high: f64::INFINITY };
        for b in &self.bodies {
            if box_gap(p, b.lo, b.hi) - b.most() >= best.low {
                continue;
            }
            let at = b.read(p);
            best = Reading { low: best.low.min(at.low), mesh: best.mesh.min(at.mesh), high: best.high.min(at.high) };
        }
        best
    }
}

/// The kernel's stop over the work of this thread, asked while a part's facets are put together:
/// a casting has hundreds of thousands, a second or more of work after the mesher has ended
/// (George, 2026-12-24: "Stop still doesn't work").
pub(crate) struct Stopping(Option<Box<dyn Fn() -> bool>>);

/// Facets, corners or edges between two looks for a stop.
const LOOK_EVERY: usize = 4096;

impl Stopping {
    pub(crate) fn here() -> Stopping {
        Stopping(solidcraft_kernel::stop_token().map(|t| -> Box<dyn Fn() -> bool> { Box::new(move || t.is_cancelled()) }))
    }

    /// An error once stopped; asked at every [`LOOK_EVERY`]th `n`.
    pub(crate) fn look(&self, n: usize) -> Result<(), String> {
        if n.is_multiple_of(LOOK_EVERY) && self.0.as_ref().is_some_and(|stopped| stopped()) { Err("stopped".into()) } else { Ok(()) }
    }
}

impl Facets {
    /// `body`'s mesh at `chord`, closed and consistently turned, or why not. `diagonal` is the
    /// body's exact box's.
    fn of(body: &Body, chord: f64, tolerance: f64, diagonal: f64) -> Result<Facets, String> {
        let made = |chord: f64| body.triangles_and_strays(&MeshTolerance::chord(chord)).map_err(|e| format!("the part's facets: {e}"));
        let (mesh, strays, chord) = best_mesh(made, chord)?;
        // Counted on this mesh, not on the coarse one [`Body::unmeshed_faces`] makes: there a
        // face much smaller than the part, such as what a cross hole leaves of a drill point,
        // can fall together to nothing.
        if !body.is_mesh() {
            let mut bare = vec![true; body.face_count()];
            for f in &mesh.tri_face {
                if let Some(b) = bare.get_mut(*f as usize) {
                    *b = false;
                }
            }
            let bare = bare.into_iter().filter(|b| *b).count();
            if bare > 0 {
                return Err(format!("{bare} face(s) could not be made into facets"));
            }
        }
        if mesh.triangles.len() > MAX_TRIANGLES {
            return Err(format!("{} facets is more than {MAX_TRIANGLES}", mesh.triangles.len()));
        }
        let points: Vec<Vec3> = mesh.positions.iter().map(|p| Vec3::new(p.x, p.y, p.z)).collect();
        let kept = meshed_chord(chord, body.size(), diagonal);
        let mut facets = Facets::closed(&points, &mesh.triangles, 2.0 * (kept + tolerance))?;
        facets.stray(&strays, kept);
        if !body.is_mesh() {
            facets.loosen(body, tolerance)?;
        }
        Ok(facets)
    }

    /// Allows the facets the mesher left further than `kept`, the chord in `slack`, off their
    /// surface (`strays`, by their place among those it gave) what they stand off over it, twice,
    /// as `slack` counts the chord. By an edge the part's edge and face stand apart at, close to a
    /// drill point's tip above all, no facet can be brought within it. One whose distance off
    /// can't be measured is taken to stand off by its longest side: its corners are on the
    /// surface, which between them would have to turn a right angle away to go further.
    fn stray(&mut self, strays: &[(usize, Option<f64>)], kept: f64) {
        if strays.is_empty() {
            return;
        }
        let far: HashMap<usize, Option<f64>> = strays.iter().copied().collect();
        for t in 0..self.triangles.len() {
            let Some(far) = self.given.get(t).and_then(|i| far.get(&(*i as usize))) else { continue };
            let off = far.filter(|d| d.is_finite()).unwrap_or_else(|| longest_side(self.corners(t)));
            if let Some(e) = self.extra.get_mut(t) {
                *e = e.max(2.0 * (off - kept));
            }
        }
        // A box takes the most its triangles are given. A branch's children come after it.
        for at in (0..self.tree.len()).rev() {
            let Some(node) = self.tree.get(at).copied() else { continue };
            let first = node.first as usize;
            let most = if node.count == 0 {
                self.tree.get(first..first + 2).unwrap_or(&[]).iter().map(|n| n.extra).fold(0.0, f64::max)
            } else {
                let under = self.order.get(first..first + node.count as usize).unwrap_or(&[]);
                under.iter().filter_map(|t| self.extra.get(*t as usize)).copied().fold(0.0, f64::max)
            };
            if let Some(n) = self.tree.get_mut(at) {
                n.extra = n.extra.max(most);
            }
        }
    }

    /// Allows the facets at a corner or an edge of a looser tolerance than `tolerance` (the
    /// body's, already in `slack`) the difference: the mesher holds an edge's nodes to the faces
    /// within the edge's tolerance, and its end nodes and what it leaves out past a corner within
    /// the vertex's; a straight edge's nodes lie on the line between its two vertices, so they
    /// stand off by the share of each vertex's they are nearer to. A facet's points move with its
    /// corners, so only a facet with a corner there stands further off.
    fn loosen(&mut self, body: &Body, tolerance: f64) -> Result<(), String> {
        let mut corners = Vec::with_capacity(body.vertex_count());
        for v in 0..body.vertex_count() {
            let p = body.vertex_point(v).ok_or("a corner the kernel does not place")?;
            let t = body.vertex_tolerance(v).filter(|t| *t > tolerance).unwrap_or(tolerance);
            if t > tolerance {
                self.allow([p, p], [t, t], tolerance);
            }
            corners.push((p, t));
        }
        let record = body.record();
        for edge in record.edges.iter().filter(|e| matches!(e.curve, Curve::Line { .. })) {
            let end = |i: usize| edge.vertices.get(i).and_then(|v| corners.get(*v as usize)).copied();
            if let (Some((a, ta)), Some((b, tb))) = (end(0), end(1))
                && ta.max(tb) > tolerance
            {
                self.allow([a, b], [ta, tb], tolerance);
            }
        }
        if !record.edges.iter().any(|e| e.tolerance > tolerance) {
            return Ok(());
        }
        let lines = body.edge_polylines(EDGE_CHORD).map_err(|e| format!("the part's edges: {e}"))?;
        for (e, edge) in record.edges.iter().enumerate().filter(|(_, edge)| edge.tolerance > tolerance) {
            for w in lines.get(e).ok_or("an edge the kernel does not walk")?.windows(2) {
                if let [a, b] = w {
                    self.allow([*a, *b], [edge.tolerance; 2], tolerance);
                }
            }
        }
        Ok(())
    }

    /// Allows every facet with a corner on the `line` (within its looser tolerance and the walk's
    /// chord) what the tolerance there is over `tolerance`, twice, as `slack` counts the body's
    /// own; `loose` is the tolerance at each end, and between them its share of both.
    fn allow(&mut self, line: [Vec3; 2], loose: [f64; 2], tolerance: f64) {
        let ([a, b], [ta, tb]) = (line, loose);
        let widest = ta.max(tb);
        let near = widest + 2.0 * EDGE_CHORD;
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
                let Some(&t) = self.order.get(i) else { continue };
                let mut most = 0.0_f64;
                for c in self.corners(t as usize) {
                    let (off, along) = off_segment(c, a, b);
                    if off <= near {
                        most = most.max(2.0 * (ta + (tb - ta) * along - tolerance));
                    }
                }
                if let Some(e) = self.extra.get_mut(t as usize) {
                    *e = e.max(most);
                }
            }
            // A box takes the most its triangles may be given, never less than they are.
            if let Some(n) = self.tree.get_mut(at as usize) {
                n.extra = n.extra.max(2.0 * (widest - tolerance));
            }
        }
    }

    /// The most any facet's value is taken down by.
    fn most(&self) -> f64 {
        self.slack + self.tree.first().map_or(0.0, |n| n.extra)
    }

    /// The mesh of `points` and `triangles` (counter-clockwise seen from outside), welded, if it
    /// is closed and encloses a positive volume.
    fn closed(points: &[Vec3], triangles: &[[u32; 3]], slack: f64) -> Result<Facets, String> {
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
            #[allow(clippy::cast_possible_truncation)]
            let key = [(p.x / WELD).round() as i64, (p.y / WELD).round() as i64, (p.z / WELD).round() as i64];
            let next = u32::try_from(nodes_at.len()).map_err(|_| "too many facet corners".to_string())?;
            let at = *welded.entry(key).or_insert_with(|| {
                nodes_at.push(*p);
                next
            });
            index.push(at);
        }
        let mut tris = Vec::with_capacity(triangles.len());
        let mut given = Vec::with_capacity(triangles.len());
        for (i, t) in (0u32..).zip(triangles) {
            let corner = |k: usize| {
                t.get(k).and_then(|&i| index.get(i as usize).copied()).ok_or_else(|| "a facet names a corner it does not have".to_string())
            };
            let w = [corner(0)?, corner(1)?, corner(2)?];
            // A sliver's facet whose corners weld into one another is a segment run both ways: left
            // out, the facets either side of it meet along it (the closed check below sees to that).
            if w[0] != w[1] && w[1] != w[2] && w[2] != w[0] {
                tris.push(w);
                given.push(i);
            }
        }
        let at = |i: u32| nodes_at.get(i as usize).copied().unwrap_or_default();
        // Every edge between exactly two triangles, once each way.
        let mut edges: HashMap<(u32, u32), (usize, usize)> = HashMap::with_capacity(tris.len() * 3);
        for (n, t) in tris.iter().enumerate() {
            stop.look(n)?;
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                if edges.insert((a, b), (n, k)).is_some() {
                    return Err("the facets are not one closed surface (an edge is used twice the same way)".into());
                }
            }
        }
        let mut face_normal = Vec::with_capacity(tris.len());
        let mut volume = 0.0;
        for t in &tris {
            let (a, b, c) = (at(t[0]), at(t[1]), at(t[2]));
            let n = (b - a).cross(c - a);
            face_normal.push(unit_normal(n, [a, b, c]).ok_or_else(|| "a facet has no area".to_string())?);
            volume += a.dot(b.cross(c)) / 6.0;
        }
        if !(volume > 0.0) {
            return Err("the facets enclose no volume (turned inside out)".into());
        }
        let mut edge_normal = vec![[Vec3::default(); 3]; tris.len()];
        for (looked, (&(a, b), &(n, k))) in edges.iter().enumerate() {
            stop.look(looked)?;
            let &(m, _) = edges.get(&(b, a)).ok_or_else(|| "the facets have a gap (an edge with one triangle)".to_string())?;
            let sum = face_normal.get(n).copied().unwrap_or_default() + face_normal.get(m).copied().unwrap_or_default();
            if let Some(e) = edge_normal.get_mut(n).and_then(|e| e.get_mut(k)) {
                *e = sum;
            }
        }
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
        let mut f = Facets {
            nodes_at,
            triangles: tris,
            face_normal,
            node_normal,
            edge_normal,
            tree: Vec::new(),
            order: Vec::new(),
            lo: Vec3::default(),
            hi: Vec3::default(),
            slack,
            extra: Vec::new(),
            given,
        };
        f.extra = vec![0.0; f.triangles.len()];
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
        if let Some(root) = tree.first() {
            self.lo = root.lo;
            self.hi = root.hi;
        }
        self.tree = tree;
        self.order = order;
        Ok(())
    }

    /// The signed distance from `p` to the mesh, exact for its closed surface.
    #[cfg(test)]
    fn signed(&self, p: Vec3) -> f64 {
        self.read(p).mesh
    }

    /// The signed distance from `p` to the mesh, exact for its closed surface, and between what
    /// the true one is. Every point of the true surface is within its facet's allowance `s`
    /// (`slack` and its `extra`) of the mesh and the other way round, so with `d` the distance to
    /// a facet the true surface is at least the least `d − s` away and at most the least `d + s`.
    fn read(&self, p: Vec3) -> Reading {
        let mut best = f64::INFINITY;
        // The least `d − extra` and `d + extra`: both `best` where no facet near is loose.
        let (mut least, mut most) = (f64::INFINITY, f64::INFINITY);
        let mut near: Option<(usize, Feature, Vec3)> = None;
        let mut stack: Vec<u32> = vec![0];
        while let Some(at) = stack.pop() {
            let Some(node) = self.tree.get(at as usize) else { continue };
            let gap = box_gap(p, node.lo, node.hi);
            if gap >= most && gap - node.extra >= least {
                continue;
            }
            if node.count == 0 {
                let (l, r) = (node.first, node.first + 1);
                let gl = self.tree.get(l as usize).map_or(f64::INFINITY, |n| box_gap(p, n.lo, n.hi));
                let gr = self.tree.get(r as usize).map_or(f64::INFINITY, |n| box_gap(p, n.lo, n.hi));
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
            for &t in self.order.get(first..first + node.count as usize).unwrap_or(&[]) {
                let t = t as usize;
                let (q, f) = closest_on_triangle(p, self.corners(t));
                let d = p.dist(q);
                let extra = self.extra.get(t).copied().unwrap_or(0.0);
                least = least.min(d - extra);
                most = most.min(d + extra);
                if d < best {
                    best = d;
                    near = Some((t, f, q));
                }
            }
        }
        let Some((t, f, q)) = near else {
            // No triangles (a closed mesh always has some).
            return Reading { low: f64::INFINITY, mesh: f64::INFINITY, high: f64::INFINITY };
        };
        let normal = match f {
            Feature::Face => self.face_normal.get(t).copied(),
            Feature::Edge(k) => self.edge_normal.get(t).and_then(|e| e.get(k)).copied(),
            Feature::Vertex(k) => self.triangles.get(t).and_then(|c| c.get(k)).and_then(|&i| self.node_normal.get(i as usize)).copied(),
        }
        .unwrap_or_default();
        if (p - q).dot(normal) < 0.0 {
            // Beside a loose facet the low end falls to `least`, as it does just outside, so it
            // has no step where the point crosses the mesh.
            Reading { low: least.min(-most) - self.slack, mesh: -best, high: self.slack - least }
        } else {
            Reading { low: least - self.slack, mesh: best, high: most + self.slack }
        }
    }

    /// Whether `p` is surely off the true surface: further from every facet than that one may
    /// stand from it, a loose or stray facet's own allowance counted.
    fn surely_off(&self, p: Vec3) -> bool {
        let at = self.read(p);
        at.low > 0.0 || at.high < 0.0
    }

    /// Whether no triangle comes within `radius` of the line through `base` along unit `axis`
    /// between heights `h0` and `h1` along it (the triangle cut to that slab, seen down the axis,
    /// stays further than `radius` from it). A loose triangle is kept its `extra` further off.
    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> bool {
        let (e1, e2) = across(axis);
        // The cylinder's box: its two end discs, each `radius` × √(1 − axisᵢ²) wide along axis i.
        let (p0, p1) = (base + axis * h0, base + axis * h1);
        let half = |a: f64| radius * (1.0 - a * a).max(0.0).sqrt();
        let w = Vec3::new(half(axis.x), half(axis.y), half(axis.z));
        let (lo, hi) = (p0.min(p1) - w, p0.max(p1) + w);
        // Standing up it is round seen from above: a box in a corner of its own box is missed too.
        let upright = axis.x == 0.0 && axis.y == 0.0;
        let wide = radius * (1.0 + 1e-9);
        let most = wide * wide;
        let round = |a: Vec3, b: Vec3| {
            let (x, y) = ((a.x - base.x).max(base.x - b.x).max(0.0), (a.y - base.y).max(base.y - b.y).max(0.0));
            !upright || x * x + y * y <= most
        };
        let mut stack: Vec<u32> = vec![0];
        while let Some(at) = stack.pop() {
            let Some(node) = self.tree.get(at as usize) else { continue };
            // A cylinder `extra` wider and longer is in a box twice that larger.
            let grow = Vec3::new(node.extra, node.extra, node.extra) * 2.0;
            let (from, to) = (node.lo - grow, node.hi + grow);
            if !boxes_meet((lo, hi), (from, to)) || !round(from, to) {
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
                let extra = self.extra.get(t as usize).copied().unwrap_or(0.0);
                if slab_reach(&local, h0 - extra, h1 + extra) <= radius + extra {
                    return false;
                }
            }
        }
        true
    }
}

/// The triangles a mesh leaves far off their faces, by their place in it, and how far.
type Strays = Vec<(usize, Option<f64>)>;

/// How many times nearer its faces a coarser mesh's worst triangle must be to be taken for a finer
/// one's ([`best_mesh`]), and how many times over its own chord that may be.
const NEARER: f64 = 4.0;

/// How many times the chord is doubled for one the mesher keeps.
const COARSER: usize = 5;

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

/// The unit normal of the facet with corners `t` and edge product `n`, however small it is: by
/// a cut edge near a drill point's tip facets are a hundred-thousandth of a millimetre across.
/// `None` where the corners' own rounding could turn it (by about a hundredth of a degree).
fn unit_normal(n: Vec3, t: [Vec3; 3]) -> Option<Vec3> {
    let [a, b, c] = t;
    let far = a.len().max(b.len()).max(c.len());
    let side = longest_side(t);
    let long = n.len();
    (long.is_finite() && long > 2e4 * f64::EPSILON * far * side).then(|| n * (1.0 / long))
}

/// Whether two boxes (least and greatest corner) touch or overlap.
fn boxes_meet(a: (Vec3, Vec3), b: (Vec3, Vec3)) -> bool {
    a.0.x <= b.1.x && a.1.x >= b.0.x && a.0.y <= b.1.y && a.1.y >= b.0.y && a.0.z <= b.1.z && a.1.z >= b.0.z
}

/// How far `p` is from the segment from `a` to `b`, and how far along it its nearest point is
/// (0 at `a`, 1 at `b`).
fn off_segment(p: Vec3, a: Vec3, b: Vec3) -> (f64, f64) {
    let ab = b - a;
    let len2 = ab.dot(ab);
    let s = if len2 > 0.0 { ((p - a).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
    (p.dist(a + ab * s), s)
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

/// The least distance from the axis of the part of a triangle between heights `h0` and `h1`,
/// its corners given as (height, across, across); infinite when none of it is between them.
fn slab_reach(corners: &[[f64; 3]; 3], h0: f64, h1: f64) -> f64 {
    // Cut the triangle by h ≥ h0, then by h ≤ h1 (Sutherland–Hodgman): at most five corners.
    let cut = |poly: &[[f64; 3]], keep: &dyn Fn(f64) -> f64| -> Vec<[f64; 3]> {
        let mut out = Vec::with_capacity(poly.len() + 2);
        for (i, &a) in poly.iter().enumerate() {
            let b = poly.get((i + 1) % poly.len()).copied().unwrap_or(a);
            let (ka, kb) = (keep(a[0]), keep(b[0]));
            if ka >= 0.0 {
                out.push(a);
            }
            if (ka >= 0.0) != (kb >= 0.0) {
                let s = ka / (ka - kb);
                out.push([a[0] + (b[0] - a[0]) * s, a[1] + (b[1] - a[1]) * s, a[2] + (b[2] - a[2]) * s]);
            }
        }
        out
    };
    let poly = cut(corners, &|h| h - h0);
    let poly = cut(&poly, &|h| h1 - h);
    if poly.is_empty() {
        return f64::INFINITY;
    }
    // Seen down the axis: a convex polygon; 0 when it holds the axis, else its nearest edge.
    let pts: Vec<(f64, f64)> = poly.iter().map(|q| (q[1], q[2])).collect();
    let n = pts.len();
    let edge = |i: usize| (pts.get(i).copied().unwrap_or((0.0, 0.0)), pts.get((i + 1) % n).copied().unwrap_or((0.0, 0.0)));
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
        best = best.min((ax + dx * s).det_hypot(ay + dy * s));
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
        // A part's own value is its facets' only where it is no gouge.
        if self.gate < f64::MAX {
            return None;
        }
        Some(
            self.bodies
                .iter()
                .map(|b| {
                    let proud = b.extra.iter().map(|e| b.slack + e).collect();
                    solidcraft_cam_sim::ClosedFacets { nodes: &b.nodes_at, facets: &b.triangles, proud }
                })
                .collect(),
        )
    }

    fn signed_distance(&self, p: Vec3) -> Result<f64, ObstacleError> {
        if !p.is_finite() {
            return Err(ObstacleError::Failed(format!("the point {p:?} is not finite")));
        }
        let d = self.settled(self.on_facets(p));
        if d.is_nan() { self.exact.signed_distance(p) } else { Ok(d) }
    }

    fn signed_distance_over(&self, p: Vec3, want: f64) -> Result<f64, ObstacleError> {
        if !p.is_finite() {
            return Err(ObstacleError::Failed(format!("the point {p:?} is not finite")));
        }
        // The facets' value is at most twice the slack below the true one: when `want` falls in
        // that gap (a tool running at the tolerance beside the part, on a body whose own
        // tolerance makes the slack wider than the check's), only the exact part can say.
        let at = self.on_facets(p);
        if at.low <= want && at.high > want && at.low >= -self.gate {
            return self.exact.signed_distance(p);
        }
        let d = self.settled(at);
        if d.is_nan() { self.exact.signed_distance(p) } else { Ok(d) }
    }

    fn signed_distances(&self, points: &[Vec3]) -> Result<Vec<f64>, ObstacleError> {
        if let Some(p) = points.iter().find(|p| !p.is_finite()) {
            return Err(ObstacleError::Failed(format!("the point {p:?} is not finite")));
        }
        let mut out: Vec<f64> = points.iter().map(|&p| self.settled(self.on_facets(p))).collect();
        let deep: Vec<usize> = out.iter().enumerate().filter(|&(_, d)| d.is_nan()).map(|(i, _)| i).collect();
        if deep.is_empty() {
            return Ok(out);
        }
        let at: Vec<Vec3> = deep.iter().filter_map(|&i| points.get(i).copied()).collect();
        let exact = self.exact.signed_distances(&at)?;
        for (i, d) in deep.into_iter().zip(exact) {
            if let Some(o) = out.get_mut(i) {
                *o = d;
            }
        }
        Ok(out)
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        self.exact.bounds()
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
        for (i, b) in self.bodies.iter().enumerate() {
            if let Some(ask) = self.exact.member_misses_cylinder(i, &whole)
                && ask.iter().all(|&p| b.surely_off(p))
            {
                continue;
            }
            if !b.misses_cylinder(base, axis, h0 - b.slack, h1 + b.slack, radius + b.slack) {
                return Some(Ok(false));
            }
        }
        // So each body holds all of it or none: one point on its axis says which. Only where
        // it is further than the slack from every body's facets: nearer, the facets' sign is
        // not the true one (on a convex face the chords lie inside the surface, so a point
        // between a chord and the arc reads outside), and the cells are searched instead.
        let mid = base + axis * ((h0 + h1) / 2.0);
        // Both from one look for the nearest facet of each body.
        for b in &self.bodies {
            let at = b.read(mid);
            if at.high < 0.0 {
                return Some(Ok(false));
            }
            if at.low <= 0.0 {
                return None;
            }
        }
        Some(Ok(true))
    }

    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), ObstacleError>> {
        if !(min.is_finite() && max.is_finite()) {
            return None;
        }
        // The facets' value is 1-Lipschitz, so over the box it is within half the diagonal of
        // its value at the centre. The exact part's box test can only raise the low end.
        let centre = (min + max) * 0.5;
        let half = (max - min).len() * 0.5;
        let at = self.on_facets(centre);
        let low = at.low - half;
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
    fn a_facet_that_cant_be_measured_is_allowed_its_longest_side() {
        let (pts, tris) = cube(Vec3::new(0.0, 0.0, 0.0), Vec3::new(3.0, 4.0, 10.0));
        let mut f = Facets::closed(&pts, &tris, 0.0).unwrap();
        // Both facets of the bottom, 3 by 4: one not measured, one half a millimetre off.
        f.stray(&[(0, None), (1, Some(0.5))], 0.1);
        assert_eq!((f.extra[0], f.extra[1], f.extra[2]), (2.0 * 4.9, 0.8, 0.0));
        let at = f.read(Vec3::new(1.5, 2.0, -20.0));
        assert!(at.low <= 20.0 - 9.8 + 1e-9 && at.mesh == 20.0 && at.high >= 20.0, "{at:?}");
    }

    #[test]
    fn a_tiny_facet_has_its_normal_and_one_on_a_line_has_none() {
        let at = Vec3::new(30.0, -20.0, 10.0);
        let of = |b: Vec3, c: Vec3| unit_normal((b - at).cross(c - at), [at, b, c]);
        let n = of(at + Vec3::new(1e-5, 0.0, 0.0), at + Vec3::new(0.0, 1e-7, 0.0)).unwrap();
        assert!(n.dist(Vec3::Z) < 1e-6, "{n:?}");
        assert_eq!(of(at + Vec3::new(1e-4, 0.0, 0.0), at + Vec3::new(3e-4, 0.0, 0.0)), None);
        assert_eq!(of(at + Vec3::new(1.0, 1.0, 1.0), at + Vec3::new(3.0, 3.0, 3.0)), None);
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
    fn a_mesh_with_a_gap_or_turned_inside_out_is_not_used() {
        let (pts, mut tris) = cube(Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0));
        let flipped: Vec<[u32; 3]> = tris.iter().map(|t| [t[0], t[2], t[1]]).collect();
        assert!(Facets::closed(&pts, &flipped, 0.0).is_err(), "inside out");
        tris.pop();
        assert!(Facets::closed(&pts, &tris, 0.0).is_err(), "a gap");
        assert!(Facets::closed(&pts, &[], 0.0).is_err(), "nothing");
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
}
