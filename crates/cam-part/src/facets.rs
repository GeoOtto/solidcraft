//! [`FacetSolid`]: the part measured on its facets, with the exact part asked only where a gouge
//! may be.
//!
//! A part check asks the signed distance at many points where the tool runs along the part's
//! walls; on the exact part each such point is a kernel classification (a ray cast through the
//! faces), milliseconds a point, and a 3D Adaptive along a plate's walls never finished (George's
//! job 102936, 2026-12-09). George chose facets within tolerance for everything (2026-12-08), so:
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
//! - a point that may be a gouge (below −`gate`, the check's tolerance) is settled: well below
//!   it (by twice the slack) it surely is one, and is given the facets' own distance, within
//!   `slack` of the true depth; in the thin band between, the exact part is asked. A gouge is
//!   never missed (a point deeper than `gate` is deeper than that on the facets too), and one
//!   is never reported that is not one.

use std::collections::HashMap;

use solidcraft_cam_sim::{Obstacle, ObstacleError};
use solidcraft_kernel::{Body, MeshTolerance};
use solidcraft_math::{Vec3, Vec3Geom};

use crate::PartSolid;
use crate::bound::box_gap;
use crate::whole::Cylinder;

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
        let mut bodies = Vec::with_capacity(exact.members.len());
        for m in &exact.members {
            match Facets::of(&m.body, chord, m.tolerance, (m.hi - m.lo).len()) {
                Ok(f) => bodies.push(f),
                Err(why) => return Err((Box::new(exact), why)),
            }
        }
        Ok(FacetSolid { exact, bodies, gate })
    }

    /// The exact part behind the facets.
    #[must_use]
    pub fn exact(&self) -> &PartSolid {
        &self.exact
    }

    /// How many triangles the part is measured on.
    #[must_use]
    pub fn triangles(&self) -> usize {
        self.bodies.iter().map(|b| b.triangles.len()).sum()
    }

    /// The value given for `d` on the facets: `d` where it cannot be a gouge (not below
    /// −`gate`); the facets' own distance (`d` + `slack`, within `slack` of the true one either
    /// way) where it surely is one (below −`gate` − 2 × `slack`: the true one is below −`gate`),
    /// so a gouge is measured to well within the check's resolution without the exact part; NaN
    /// between, where only the exact part can say whether it is one.
    fn settled(&self, d: f64) -> f64 {
        let slack = self.slack();
        if d >= -self.gate {
            d
        } else if d < -self.gate - 2.0 * slack {
            d + slack
        } else {
            f64::NAN
        }
    }

    /// The most any body's value is taken down by, mm: 2 × (the chord the mesher kept to + the
    /// body's own tolerance). A whole tool position is cleared in one test only where it stands
    /// more than this off the part, so a loose body tolerance shows here first.
    #[must_use]
    pub fn slack(&self) -> f64 {
        self.bodies.iter().map(|b| b.slack).fold(0.0, f64::max)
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

    /// The value on the facets at `p`: the least over the bodies, never above the true one.
    fn on_facets(&self, p: Vec3) -> f64 {
        let mut best = f64::INFINITY;
        for b in &self.bodies {
            if box_gap(p, b.lo, b.hi) - b.slack >= best {
                continue;
            }
            best = best.min(b.signed(p) - b.slack);
        }
        best
    }
}

impl Facets {
    /// `body`'s mesh at `chord`, closed and consistently turned, or why not. `diagonal` is the
    /// body's exact box's.
    fn of(body: &Body, chord: f64, tolerance: f64, diagonal: f64) -> Result<Facets, String> {
        if body.is_mesh() {
            return Err("a mesh body is measured as it is".into());
        }
        let mesh = body.mesh(&MeshTolerance::chord(chord)).map_err(|e| format!("the part's facets: {e}"))?;
        if body.unmeshed_faces() > 0 {
            return Err(format!("{} face(s) could not be made into facets", body.unmeshed_faces()));
        }
        if mesh.triangles.len() > MAX_TRIANGLES {
            return Err(format!("{} facets is more than {MAX_TRIANGLES}", mesh.triangles.len()));
        }
        let points: Vec<Vec3> = mesh.positions.iter().map(|p| Vec3::new(p.x, p.y, p.z)).collect();
        Facets::closed(&points, &mesh.triangles, 2.0 * (meshed_chord(chord, body.size(), diagonal) + tolerance))
    }

    /// The mesh of `points` and `triangles` (counter-clockwise seen from outside), welded, if it
    /// is closed and encloses a positive volume.
    fn closed(points: &[Vec3], triangles: &[[u32; 3]], slack: f64) -> Result<Facets, String> {
        if triangles.is_empty() {
            return Err("the part has no facets".into());
        }
        // Weld the nodes neighbouring faces share.
        let mut welded: HashMap<[i64; 3], u32> = HashMap::new();
        let mut nodes_at: Vec<Vec3> = Vec::new();
        let mut index = Vec::with_capacity(points.len());
        for p in points {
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
        for t in triangles {
            let corner = |k: usize| {
                t.get(k).and_then(|&i| index.get(i as usize).copied()).ok_or_else(|| "a facet names a corner it does not have".to_string())
            };
            let w = [corner(0)?, corner(1)?, corner(2)?];
            // Welded down to a line or a point: what it was between closes onto it.
            if w[0] == w[1] || w[1] == w[2] || w[2] == w[0] {
                continue;
            }
            tris.push(w);
        }
        without_flat(&mut tris, &nodes_at)?;
        let at = |i: u32| nodes_at.get(i as usize).copied().unwrap_or_default();
        // Every edge between exactly two triangles, once each way.
        let mut edges: HashMap<(u32, u32), (usize, usize)> = HashMap::with_capacity(tris.len() * 3);
        for (n, t) in tris.iter().enumerate() {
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
            face_normal.push(n.normalized().ok_or_else(|| "a facet has no area".to_string())?);
            volume += a.dot(b.cross(c)) / 6.0;
        }
        if !(volume > 0.0) {
            return Err("the facets enclose no volume (turned inside out)".into());
        }
        let mut edge_normal = vec![[Vec3::default(); 3]; tris.len()];
        for (&(a, b), &(n, k)) in &edges {
            let &(m, _) = edges.get(&(b, a)).ok_or_else(|| "the facets have a gap (an edge with one triangle)".to_string())?;
            let sum = face_normal.get(n).copied().unwrap_or_default() + face_normal.get(m).copied().unwrap_or_default();
            if let Some(e) = edge_normal.get_mut(n).and_then(|e| e.get_mut(k)) {
                *e = sum;
            }
        }
        let mut node_normal = vec![Vec3::default(); nodes_at.len()];
        for (t, n) in tris.iter().zip(&face_normal) {
            for k in 0..3 {
                let (p, q, r) = (at(t[k]), at(t[(k + 1) % 3]), at(t[(k + 2) % 3]));
                let angle = match ((q - p).normalized(), (r - p).normalized()) {
                    (Some(u), Some(v)) => u.dot(v).clamp(-1.0, 1.0).acos(),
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
        };
        f.build_tree();
        Ok(f)
    }

    fn corners(&self, t: usize) -> [Vec3; 3] {
        let at = |i: u32| self.nodes_at.get(i as usize).copied().unwrap_or_default();
        self.triangles.get(t).map_or([Vec3::default(); 3], |t| [at(t[0]), at(t[1]), at(t[2])])
    }

    fn build_tree(&mut self) {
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
        tree.push(Node { lo: Vec3::default(), hi: Vec3::default(), first: 0, count: 0 });
        // (node, range of `order`) still to split.
        let mut todo = vec![(0usize, 0usize, n)];
        while let Some((node, start, end)) = todo.pop() {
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
            let leaf = Node { lo, hi, first: start as u32, count: (end - start) as u32 };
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
            tree.push(Node { lo: Vec3::default(), hi: Vec3::default(), first: 0, count: 0 });
            tree.push(Node { lo: Vec3::default(), hi: Vec3::default(), first: 0, count: 0 });
            if let Some(slot) = tree.get_mut(node) {
                #[allow(clippy::cast_possible_truncation)]
                let branch = Node { lo, hi, first: left as u32, count: 0 };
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
    }

    /// The signed distance from `p` to the mesh, exact for its closed surface.
    fn signed(&self, p: Vec3) -> f64 {
        let mut best = f64::INFINITY;
        let mut near: Option<(usize, Feature, Vec3)> = None;
        let mut stack: Vec<u32> = vec![0];
        while let Some(at) = stack.pop() {
            let Some(node) = self.tree.get(at as usize) else { continue };
            let gap = box_gap(p, node.lo, node.hi);
            if gap >= best {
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
                if d < best {
                    best = d;
                    near = Some((t, f, q));
                }
            }
        }
        let Some((t, f, q)) = near else {
            // No triangles (a closed mesh always has some).
            return f64::INFINITY;
        };
        let normal = match f {
            Feature::Face => self.face_normal.get(t).copied(),
            Feature::Edge(k) => self.edge_normal.get(t).and_then(|e| e.get(k)).copied(),
            Feature::Vertex(k) => self.triangles.get(t).and_then(|c| c.get(k)).and_then(|&i| self.node_normal.get(i as usize)).copied(),
        }
        .unwrap_or_default();
        if (p - q).dot(normal) < 0.0 { -best } else { best }
    }

    /// Whether no triangle comes within `radius` of the line through `base` along unit `axis`
    /// between heights `h0` and `h1` along it (the triangle cut to that slab, seen down the axis,
    /// stays further than `radius` from it).
    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> bool {
        let (e1, e2) = across(axis);
        // The cylinder's box: its two end discs, each `radius` × √(1 − axisᵢ²) wide along axis i.
        let (p0, p1) = (base + axis * h0, base + axis * h1);
        let half = |a: f64| radius * (1.0 - a * a).max(0.0).sqrt();
        let w = Vec3::new(half(axis.x), half(axis.y), half(axis.z));
        let (lo, hi) = (p0.min(p1) - w, p0.max(p1) + w);
        let overlaps = |a: Vec3, b: Vec3| a.x <= hi.x && b.x >= lo.x && a.y <= hi.y && b.y >= lo.y && a.z <= hi.z && b.z >= lo.z;
        let mut stack: Vec<u32> = vec![0];
        while let Some(at) = stack.pop() {
            let Some(node) = self.tree.get(at as usize) else { continue };
            if !overlaps(node.lo, node.hi) {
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
                if slab_reach(&local, h0, h1) <= radius {
                    return false;
                }
            }
        }
        true
    }
}

/// How many times [`without_flat`] goes over the facets: a row of flat ones needs a pass each.
const FLAT_PASSES: usize = 256;

/// Takes the facets with three corners in a line out of `tris` (no area, so no normal), the
/// surface left where it was and as closed as before: one is a corner lying on its neighbour's
/// longest edge, so the neighbour is split there and the flat one is gone. One flat facet used to
/// send the whole check to the exact faces (comparison part 9, 2026-12-23: a Post not done in
/// over five minutes).
fn without_flat(tris: &mut Vec<[u32; 3]>, nodes_at: &[Vec3]) -> Result<(), String> {
    let at = |i: u32| nodes_at.get(i as usize).copied().unwrap_or_default();
    let is_flat = |t: &[u32; 3]| (at(t[1]) - at(t[0])).cross(at(t[2]) - at(t[0])).normalized().is_none();
    for _ in 0..FLAT_PASSES {
        let flat: Vec<usize> = tris.iter().enumerate().filter(|(_, t)| is_flat(t)).map(|(n, _)| n).collect();
        if flat.is_empty() {
            return Ok(());
        }
        let mut edges: HashMap<(u32, u32), usize> = HashMap::with_capacity(tris.len() * 3);
        for (n, t) in tris.iter().enumerate() {
            for k in 0..3 {
                edges.insert((t[k], t[(k + 1) % 3]), n);
            }
        }
        // Each facet is changed once a pass: `edges` no longer names a changed one's.
        let mut changed = vec![false; tris.len()];
        let mut gone = vec![false; tris.len()];
        for n in flat {
            let Some(&t) = tris.get(n) else { continue };
            // Its longest edge, from `p` to `q`, and the corner between them.
            let long = |k: usize| at(t[k]).dist(at(t[(k + 1) % 3]));
            let k = (0..3).fold(0, |best, k| if long(k) > long(best) { k } else { best });
            let (p, q, mid) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
            let free = |x: usize| changed.get(x) == Some(&false);
            if !free(n) {
                continue;
            }
            let &m = edges.get(&(q, p)).ok_or_else(|| "the facets have a gap (an edge with one triangle)".to_string())?;
            if m == n || !free(m) {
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
                for x in [n, m] {
                    if let Some(g) = gone.get_mut(x) {
                        *g = true;
                    }
                }
            } else {
                for (x, new) in [(n, [q, mid, far]), (m, [mid, p, far])] {
                    if let Some(old) = tris.get_mut(x) {
                        *old = new;
                    }
                }
            }
            for x in [n, m] {
                if let Some(c) = changed.get_mut(x) {
                    *c = true;
                }
            }
        }
        let mut n = 0;
        tris.retain(|_| {
            n += 1;
            gone.get(n - 1) != Some(&true)
        });
    }
    if tris.iter().any(is_flat) { Err("a facet has no area".into()) } else { Ok(()) }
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
        best = best.min((ax + dx * s).hypot(ay + dy * s));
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
        if at <= want && at + 2.0 * self.slack() > want && at >= -self.gate {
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
                && ask.iter().all(|&p| b.signed(p).abs() > b.slack)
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
        if self.bodies.iter().any(|b| b.signed(mid).abs() <= b.slack) {
            return None;
        }
        Some(self.signed_distance(mid).map(|d| d > 0.0))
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
        let slack = self.slack();
        let low = at - half;
        let low = match self.exact.box_bounds(min, max) {
            Some(Ok((l, _))) => low.max(l),
            _ => low,
        };
        // The true distance is at most the facets' value plus twice the slack (its own, plus the
        // one taken off); a value given is never above the true one.
        Some(Ok((low, at + half + 2.0 * slack)))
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
        for ys in [vec![4.0], vec![2.5, 5.0, 7.5], vec![1e-9], vec![5.0, 5.0 + 1e-9], vec![1e-6, 9.9]] {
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
    fn a_mesh_with_a_gap_or_turned_inside_out_is_not_used() {
        let (pts, mut tris) = cube(Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0));
        let flipped: Vec<[u32; 3]> = tris.iter().map(|t| [t[0], t[2], t[1]]).collect();
        assert!(Facets::closed(&pts, &flipped, 0.0).is_err(), "inside out");
        tris.pop();
        assert!(Facets::closed(&pts, &tris, 0.0).is_err(), "a gap");
        assert!(Facets::closed(&pts, &[], 0.0).is_err(), "nothing");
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
