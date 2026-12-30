//! The two questions every 3D strategy asks, answered by branch and bound on the part's patches:
//!
//! - [`drop`]: how low can the tip go at `(x, y)` with no piece of the tool inside the part? The
//!   answer is **never below** the true height. When it says it is settled, it is at most
//!   `tolerance` above it, or (where the tool's side meets a steep wall and a height is
//!   ill-conditioned) the tool there is within `tolerance` of touching the face.
//! - [`check_move`]: is a straight move between two tip positions clear of the part along its
//!   whole length? Each tool piece is convex, so its sweep along the move is the convex hull of its
//!   two end placements; the check bounds that sweep against boxes round pieces of the patches,
//!   and answers `Clear` only with a proof.
//!
//! A patch's box holds the patch (its control points' box, positive weights), so a tool clear of a
//! box is clear of that piece of the face; a point evaluated on the face inside its trim is a true
//! contact. Halving patches and their (u, v) rectangles closes the gap between the two.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use crate::bezier::Patch;
use crate::boxes::sweep_reach;
use crate::part::Part3d;
use crate::plane::{Slab, Strip};
use crate::stack::{Part, Stack};
use crate::trim::{self, Side, TrimPiece};
use crate::{Box3, Stop, SurfaceError};

/// Most patch pieces one question may open before it settles for its safe bound.
pub const MAX_NODES: usize = 200_000;
/// Deepest halving of a patch.
const MAX_DEPTH: u32 = 60;

/// The share of the tolerance a drop halves a piece to before keeping its bound, where the bound
/// is more than the tolerance above the best contact (beside a steep wall).
const FINE_SHARE: f64 = 1.0 / 4096.0;

/// Where the tool's tip may go at one `(x, y)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Drop {
    /// The tip height: never below the lowest the tool can go; `None` when nothing of the part is
    /// under the tool.
    pub z: Option<f64>,
    /// The answer is within the tolerance of the true height. When false it is still never below,
    /// only possibly higher (a face that could not be read, a patch that would not settle).
    pub settled: bool,
    /// The piece of the tool that sets the height (the flutes, or the shank or holder above them).
    pub by: Part,
}

struct Node {
    ub: f64,
    face: usize,
    group: usize,
    patch: Patch,
    rect: [f64; 4],
    bounds: Box3,
    near: Vec<TrimPiece>,
    side: Side,
    depth: u32,
}

impl PartialEq for Node {
    fn eq(&self, o: &Self) -> bool {
        self.ub == o.ub
    }
}
impl Eq for Node {}
impl PartialOrd for Node {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Node {
    fn cmp(&self, o: &Self) -> Ordering {
        self.ub.total_cmp(&o.ub)
    }
}

/// The trim's view of a rectangle: the pieces near it and its side.
fn classify(part: &Part3d, face: usize, near: &[TrimPiece], rect: &[f64; 4]) -> (Vec<TrimPiece>, Side) {
    match part.trims.get(face).and_then(|t| t.as_ref()) {
        None => (Vec::new(), Side::Inside),
        Some(all) => {
            let n = trim::near(near, rect);
            let s = trim::side(&n, all, rect);
            (n, s)
        }
    }
}

/// Whether the face point at (s, t) of a node's patch is inside the face's trim, certainly.
fn on_face(part: &Part3d, node_face: usize, side: Side, rect: &[f64; 4], s: f64, t: f64) -> bool {
    match side {
        Side::Inside => true,
        Side::Outside => false,
        Side::Crossed => match part.trims.get(node_face).and_then(|t| t.as_ref()) {
            None => true,
            Some(all) => {
                let u = rect[0] + (rect[2] - rect[0]) * s;
                let v = rect[1] + (rect[3] - rect[1]) * t;
                matches!(trim::winding(all, u, v), Some(w) if w != 0)
            }
        },
    }
}

fn halves(part: &Part3d, n: &Node) -> [(Patch, [f64; 4], Vec<TrimPiece>, Side); 2] {
    // A piece a trim crosses keeps the height weight: its trim may run across the wall (a hole's
    // rim), and only halving along the height sets the face's part apart from the rest.
    let along_u = n.patch.longer_along_u(n.side != Side::Crossed);
    let (a, b) = n.patch.halve(along_u);
    let r = n.rect;
    let (ra, rb) = if along_u {
        let m = 0.5 * (r[0] + r[2]);
        ([r[0], r[1], m, r[3]], [m, r[1], r[2], r[3]])
    } else {
        let m = 0.5 * (r[1] + r[3]);
        ([r[0], r[1], r[2], m], [r[0], m, r[2], r[3]])
    };
    let (na, sa) = classify(part, n.face, &n.near, &ra);
    let (nb, sb) = classify(part, n.face, &n.near, &rb);
    [(a, ra, na, sa), (b, rb, nb, sb)]
}

/// The lowest tip height at `(x, y)` with every piece of `stack` out of `part`, never below it,
/// and to within `tolerance` (mm, positive) as the module docs say.
pub fn drop(part: &Part3d, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<Drop, SurfaceError> {
    search(part, stack, x, y, tolerance, None, false, stop).map(Drop::from)
}

/// Whether the tip may be at height `z` at `(x, y)` (see [`fits`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fit {
    /// Proved: the drop there is at or below `z`.
    Proved,
    /// A true face point, `at` (x, y, z in the frame), on a face of surface group `group`, holds
    /// the tool above `z`.
    Above { at: [f64; 3], group: usize },
    /// The drop is within the tolerance of `z` and not proved at or below it; treat as above.
    Near,
    /// Not proved either way within the work allowed, or a face could not be read; treat as above.
    Unsure,
}

/// Whether the tip may stand at `(x, y, z)` with the tool out of the part: the same search as
/// [`drop`], stopped as soon as the answer is known (a true contact above `z`, or every bound left
/// at or below it), so it is much cheaper than a full drop far from `z`.
pub fn fits(part: &Part3d, stack: &Stack, x: f64, y: f64, z: f64, tolerance: f64, stop: Stop) -> Result<Fit, SurfaceError> {
    if !z.is_finite() {
        return Err(SurfaceError::Parameter { name: "height", value: z });
    }
    let d = search(part, stack, x, y, tolerance, Some(z), false, stop)?;
    Ok(match d.z {
        Some(dz) if dz > z => {
            if !d.settled {
                Fit::Unsure
            } else if let Some((at, group)) = d.contact {
                Fit::Above { at, group }
            } else {
                Fit::Near
            }
        }
        _ if d.settled => Fit::Proved,
        _ => Fit::Unsure,
    })
}

struct Found {
    z: Option<f64>,
    settled: bool,
    by: Part,
    /// The face point that sets the height and its face's group, when it is a true contact (not a
    /// bound).
    contact: Option<([f64; 3], usize)>,
    /// For a touch ([`drop_touching`]): the best true contact when the answer is within the
    /// tolerance of it, and the face's unit normal there (either way round).
    touch: Option<[f64; 3]>,
    normal: Option<[f64; 3]>,
}

/// A drop and where the tool touches ([`drop_touching`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Touching {
    pub drop: Drop,
    /// The true face point that sets the height; `None` when a bound within the tolerance set it
    /// (beside a steep wall) or nothing is under the tool.
    pub at: Option<[f64; 3]>,
    /// The face's own unit normal at `at`, either way round; `None` where it cannot be read (a
    /// degenerate point).
    pub normal: Option<[f64; 3]>,
}

/// [`drop`], with the face point the tool touches and the face's normal there.
pub fn drop_touching(part: &Part3d, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<Touching, SurfaceError> {
    let f = search(part, stack, x, y, tolerance, None, true, stop)?;
    let at = f.touch;
    let normal = if at.is_some() { f.normal } else { None };
    Ok(Touching { drop: Drop::from(f), at, normal })
}

/// A patch's unit normal at `(s, t)` from its points a small step apart (one-sided at its edges).
fn patch_normal(patch: &Patch, s: f64, t: f64) -> Option<[f64; 3]> {
    const H: f64 = 1e-4;
    let (s0, s1) = if s + H <= 1.0 { (s, s + H) } else { (s - H, s) };
    let (t0, t1) = if t + H <= 1.0 { (t, t + H) } else { (t - H, t) };
    let a = patch.point(s0, t0)?;
    let b = patch.point(s1, t0)?;
    let c = patch.point(s0, t1)?;
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    (len.is_finite() && len > 0.0).then(|| [n[0] / len, n[1] / len, n[2] / len])
}

impl From<Found> for Drop {
    fn from(f: Found) -> Drop {
        Drop { z: f.z, settled: f.settled, by: f.by }
    }
}

/// The branch and bound behind [`drop`] and [`fits`]. With a `ceiling`, it stops once a true
/// contact is above it or every bound left is at or below it: the height it gives is then only
/// right about which side of the ceiling the drop is on.
fn search(
    part: &Part3d,
    stack: &Stack,
    x: f64,
    y: f64,
    tolerance: f64,
    ceiling: Option<f64>,
    want_normal: bool,
    stop: Stop,
) -> Result<Found, SurfaceError> {
    if !(tolerance.is_finite() && tolerance > 0.0) {
        return Err(SurfaceError::Parameter { name: "tolerance", value: tolerance });
    }
    if !(x.is_finite() && y.is_finite()) {
        return Err(SurfaceError::Parameter { name: "point", value: if x.is_finite() { y } else { x } });
    }
    let box_ub = |b: &Box3, g: usize| -> Option<(f64, Part)> {
        stack.group(g).iter().filter_map(|p| b.drop(p, x, y).map(|z| (z, p.part))).max_by(|a, b| a.0.total_cmp(&b.0))
    };
    // The box's bound, or the slab's where it is lower (each a bound for each tool piece).
    let node_ub = |b: &Box3, slab: Option<&Slab>, strip: Option<&Strip>, g: usize| -> Option<(f64, Part)> {
        stack
            .group(g)
            .iter()
            .filter_map(|p| {
                // Out of the tool piece's reach across the piece's band: it can't touch.
                if strip.is_some_and(|s| s.distance(x, y) > p.radius) {
                    return None;
                }
                let z = b.drop(p, x, y)?;
                let z = match slab.and_then(|s| s.drop(p, x, y, 0.1 * tolerance)) {
                    Some(s) => z.min(s),
                    None => z,
                };
                Some((z, p.part))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    // Unread faces: the tool stays above their whole box.
    let mut hard: Option<(f64, Part)> = None;
    let mut settled = true;
    for u in &part.unread {
        if let Some(z) = box_ub(&u.bounds, u.group) {
            settled = false;
            if hard.is_none_or(|h| z.0 > h.0) {
                hard = Some(z);
            }
        }
    }
    let mut heap = BinaryHeap::new();
    for fp in &part.patches {
        let slab = Slab::of(&fp.patch, &fp.bounds);
        let strip = Strip::of(&fp.patch);
        let Some((ub, _)) = node_ub(&fp.bounds, slab.as_ref(), strip.as_ref(), fp.group) else { continue };
        let all = part.trims.get(fp.face).and_then(|t| t.as_deref()).unwrap_or(&[]);
        let (near, side) = classify(part, fp.face, all, &fp.rect);
        if side == Side::Outside {
            continue;
        }
        heap.push(Node { ub, face: fp.face, group: fp.group, patch: fp.patch.clone(), rect: fp.rect, bounds: fp.bounds, near, side, depth: 0 });
    }
    let mut best: Option<(f64, Part)> = None;
    let mut contact: Option<([f64; 3], usize)> = None;
    let mut normal: Option<[f64; 3]> = None;
    let mut unsettled = false;
    let mut stuck: Option<(f64, Part)> = None;
    // The highest bound kept by the size or upright stop. Beside a steep wall either may stand far
    // above the true height (the tool's side within a quarter of the tolerance of grazing it), so
    // a drop it decides by more than the tolerance is not called settled: the strategy names the
    // place rather than riding up silently (Verify Vera, 2026-12-06). Whether a placement fits
    // needs no height, so `fits` keeps its answer.
    let mut kept = f64::NEG_INFINITY;
    let mut opened = 0usize;
    let higher = |a: Option<(f64, Part)>, b: (f64, Part)| if a.is_none_or(|a| b.0 > a.0) { Some(b) } else { a };
    while let Some(n) = heap.pop() {
        let lo = best.map_or(f64::NEG_INFINITY, |b| b.0);
        if let Some(c) = ceiling
            && (lo > c || n.ub <= c)
        {
            break;
        }
        if n.ub <= lo {
            break;
        }
        if n.ub - lo <= tolerance {
            // The remaining best bound is within the tolerance of a true contact.
            stuck = higher(stuck, (n.ub, best.map_or(Part::Flutes, |b| b.1)));
            break;
        }
        opened += 1;
        if opened.is_multiple_of(1024) {
            stop.check()?;
        }
        // A true contact: the patch's centre, if it is on the face. For a drop, on a narrow upright
        // piece also its corners and edge middles: there the height is set at the piece's top or
        // bottom (a rim), which the centre misses by half the piece's height however narrow it is
        // (a straight wall is not halved along its height). A fit needs no height.
        const CENTRE: [(f64, f64); 1] = [(0.5, 0.5)];
        const RIM: [(f64, f64); 9] = [(0.5, 0.5), (0.0, 0.0), (0.5, 0.0), (1.0, 0.0), (0.0, 0.5), (1.0, 0.5), (0.0, 1.0), (0.5, 1.0), (1.0, 1.0)];
        let at: &[(f64, f64)] = if ceiling.is_none() && n.bounds.upright_within(tolerance * 0.25) { &RIM } else { &CENTRE };
        for &(su, sv) in at {
            if on_face(part, n.face, n.side, &n.rect, su, sv)
                && let Some(q) = n.patch.point(su, sv)
                && let Some(z) = stack
                    .group(n.group)
                    .iter()
                    .filter_map(|p| p.height(((q[0] - x).powi(2) + (q[1] - y).powi(2)).sqrt()).map(|h| (q[2] - h, p.part)))
                    .max_by(|a, b| a.0.total_cmp(&b.0))
            {
                if best.is_none_or(|b| z.0 > b.0) {
                    contact = Some(([q[0], q[1], q[2]], n.group));
                    normal = if want_normal { patch_normal(&n.patch, su, sv) } else { None };
                }
                best = higher(best, z);
            }
        }
        let lo = best.map_or(f64::NEG_INFINITY, |b| b.0);
        if n.ub - lo <= tolerance {
            // Within the tolerance of a true contact now: its bound stays in the answer (never
            // below the true height), and the answer is as good as the tolerance asks.
            stuck = higher(stuck, (n.ub, best.map_or(Part::Flutes, |b| b.1)));
            continue;
        }
        // A drop beside a steep wall: a piece's bound may stand far above the truth however small
        // the piece, so a drop keeps halving there to a much finer share before it keeps one.
        let share = if ceiling.is_none() && n.ub > lo + tolerance { tolerance * FINE_SHARE } else { tolerance * 0.25 };
        if n.bounds.size() <= share {
            // Within a quarter of the tolerance of the face in every direction: its bound stays in
            // the answer. Where the tool's side meets a steep wall the height may then stand more
            // than the tolerance above the true one, but the tool is within the tolerance of
            // touching (a height is ill-conditioned there; the distance is not).
            stuck = higher(stuck, (n.ub, best.map_or(Part::Flutes, |b| b.1)));
            kept = kept.max(n.ub);
            continue;
        }
        if n.bounds.upright_within(share) && n.side != Side::Crossed {
            // A tall piece of wall no wider than a quarter of the tolerance: the tool's side is
            // within that of grazing it, and its bound (up to the wall's top) stays in the answer.
            // Not where a trim crosses it (a pocket's or hole's rim): there the box stands above
            // the face's edge, and halving along the height sets the edge apart.
            stuck = higher(stuck, (n.ub, best.map_or(Part::Flutes, |b| b.1)));
            kept = kept.max(n.ub);
            continue;
        }
        if n.depth >= MAX_DEPTH || opened >= MAX_NODES {
            // Out of work: its safe bound stays in the answer, and the answer is not settled.
            unsettled = true;
            stuck = higher(stuck, (n.ub, best.map_or(Part::Flutes, |b| b.1)));
            continue;
        }
        for (patch, rect, near, side) in halves(part, &n) {
            if side == Side::Outside {
                continue;
            }
            let Some(bounds) = patch.bounds() else {
                // A weight not positive: keep the parent's box (it is safe).
                unsettled = true;
                stuck = higher(stuck, (n.ub, Part::Flutes));
                continue;
            };
            let slab = Slab::of(&patch, &bounds);
            let strip = Strip::of(&patch);
            if let Some((ub, _)) = node_ub(&bounds, slab.as_ref(), strip.as_ref(), n.group)
                && ub > best.map_or(f64::NEG_INFINITY, |b| b.0)
            {
                heap.push(Node { ub, face: n.face, group: n.group, patch, rect, bounds, near, side, depth: n.depth + 1 });
            }
        }
    }
    let mut z = best;
    if let Some(s) = stuck
        && s.0 > z.map_or(f64::NEG_INFINITY, |b| b.0)
    {
        z = Some(s);
    }
    if unsettled {
        settled = false;
    }
    let best_z = best.map(|b| b.0);
    if ceiling.is_none() && z.is_some_and(|b| b.0 == kept) && kept > best_z.unwrap_or(f64::NEG_INFINITY) + tolerance {
        settled = false;
    }
    if let Some(h) = hard {
        z = higher(z, h);
    }
    let touch = contact.map(|c| c.0);
    let contact = if z.is_some_and(|b| Some(b.0) == best_z) { contact } else { None };
    // For a touch, the best true contact also serves when the answer is a bound within the
    // tolerance of it (the usual way a drop settles): the tool touches there, to the tolerance.
    let (touch, normal) = match (best_z, z) {
        (Some(b), Some(a)) if want_normal && a.0 - b <= tolerance => (touch, normal),
        _ => (None, None),
    };
    Ok(Found { z: z.map(|b| b.0), settled, by: z.map_or(Part::Flutes, |b| b.1), contact, touch, normal })
}

/// What [`check_move`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveCheck {
    /// Proved clear: no piece of the tool enters the part anywhere along the move.
    Clear,
    /// A piece of the tool enters the part (a true face point is inside its sweep).
    Hit,
    /// Not proved either way within the work allowed; treat as a hit.
    Unsure,
}

/// Whether the tool's tip moving straight from `a` to `b` keeps every piece of `stack` out of
/// `part`. `resolve` (mm, positive) is the finest box the proof halves down to; a move closer than
/// about that to the part answers `Unsure`.
pub fn check_move(part: &Part3d, stack: &Stack, a: [f64; 3], b: [f64; 3], resolve: f64, stop: Stop) -> Result<MoveCheck, SurfaceError> {
    if !(resolve.is_finite() && resolve > 0.0) {
        return Err(SurfaceError::Parameter { name: "resolution", value: resolve });
    }
    if !a.iter().chain(b.iter()).all(|v| v.is_finite()) {
        return Err(SurfaceError::Parameter { name: "move end", value: f64::NAN });
    }
    let reach = |bx: &Box3, g: usize| -> Option<f64> {
        stack.group(g).iter().filter_map(|p| sweep_reach(bx, p, a, b, resolve * 0.25)).max_by(|x, y| x.total_cmp(y))
    };
    // The box's reach, or the slab's where it is lower (each a bound for each tool piece).
    let node_reach = |bx: &Box3, slab: Option<&Slab>, strip: Option<&Strip>, g: usize| -> Option<f64> {
        stack
            .group(g)
            .iter()
            .filter_map(|p| {
                if strip.is_some_and(|s| s.segment_distance(a, b) > p.radius) {
                    return None;
                }
                let r = sweep_reach(bx, p, a, b, resolve * 0.25)?;
                Some(match slab.and_then(|s| s.sweep(p, a, b, resolve * 0.25)) {
                    Some(s) => r.min(s),
                    None => r,
                })
            })
            .max_by(|x, y| x.total_cmp(y))
    };
    for u in &part.unread {
        if reach(&u.bounds, u.group).is_some_and(|r| r > 0.0) {
            return Ok(MoveCheck::Hit);
        }
    }
    let mut heap = BinaryHeap::new();
    for fp in &part.patches {
        let slab = Slab::of(&fp.patch, &fp.bounds);
        let strip = Strip::of(&fp.patch);
        let Some(r) = node_reach(&fp.bounds, slab.as_ref(), strip.as_ref(), fp.group) else { continue };
        if r <= 0.0 {
            continue;
        }
        let all = part.trims.get(fp.face).and_then(|t| t.as_deref()).unwrap_or(&[]);
        let (near, side) = classify(part, fp.face, all, &fp.rect);
        if side == Side::Outside {
            continue;
        }
        heap.push(Node { ub: r, face: fp.face, group: fp.group, patch: fp.patch.clone(), rect: fp.rect, bounds: fp.bounds, near, side, depth: 0 });
    }
    let mut opened = 0usize;
    while let Some(n) = heap.pop() {
        opened += 1;
        if opened.is_multiple_of(1024) {
            stop.check()?;
        }
        if on_face(part, n.face, n.side, &n.rect, 0.5, 0.5)
            && let Some(q) = n.patch.point(0.5, 0.5)
        {
            let pt = Box3 { min: q, max: q };
            if reach(&pt, n.group).is_some_and(|r| r > 0.0) {
                return Ok(MoveCheck::Hit);
            }
        }
        if n.bounds.size() <= resolve || (n.bounds.upright_within(resolve) && n.side != Side::Crossed) || n.depth >= MAX_DEPTH || opened >= MAX_NODES
        {
            return Ok(MoveCheck::Unsure);
        }
        for (patch, rect, near, side) in halves(part, &n) {
            if side == Side::Outside {
                continue;
            }
            let Some(bounds) = patch.bounds() else { return Ok(MoveCheck::Unsure) };
            let slab = Slab::of(&patch, &bounds);
            let strip = Strip::of(&patch);
            if let Some(r) = node_reach(&bounds, slab.as_ref(), strip.as_ref(), n.group)
                && r > 0.0
            {
                heap.push(Node { ub: r, face: n.face, group: n.group, patch, rect, bounds, near, side, depth: n.depth + 1 });
            }
        }
    }
    Ok(MoveCheck::Clear)
}

/// What a 3D strategy asks of the part: the three questions above, answered by the exact search
/// on a [`Part3d`], or in closed form on its [`crate::facets::Facets`] (the tool grown by the
/// facets' bound, so every answer is as safe; the tolerances are then not needed and not read).
pub trait Surface: Sync + std::fmt::Debug {
    /// See [`drop`].
    fn drop(&self, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<Drop, SurfaceError>;
    /// [`Surface::drop`]'s answer, found sooner by a surface that can use a guess: the height is
    /// expected about `near`.
    fn drop_near(&self, stack: &Stack, x: f64, y: f64, _near: f64, tolerance: f64, stop: Stop) -> Result<Drop, SurfaceError> {
        self.drop(stack, x, y, tolerance, stop)
    }
    /// See [`fits`].
    fn fits(&self, stack: &Stack, x: f64, y: f64, z: f64, tolerance: f64, stop: Stop) -> Result<Fit, SurfaceError>;
    /// See [`check_move`].
    fn check_move(&self, stack: &Stack, a: [f64; 3], b: [f64; 3], resolve: f64, stop: Stop) -> Result<MoveCheck, SurfaceError>;
    /// A box the whole part lies in.
    fn bounds(&self) -> Option<Box3>;
    /// See [`drop_touching`].
    fn drop_touching(&self, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<Touching, SurfaceError>;
    /// The cells of a level's grid where `stack` may stand at `z` anywhere in the cell, all at
    /// once, for a surface that can say so without being asked place by place
    /// ([`crate::facets::Facets::level_cells`]). `None`: ask place by place.
    fn level_cells(&self, _stack: &Stack, _z: f64, _origin: [f64; 2], _cell: f64, _n: usize, _m: usize) -> Option<Vec<bool>> {
        None
    }
    /// The faces picked to finish, where only some are ([`crate::picked::Picked`]): the passes
    /// are cut only where the tool touches one. `None`: the whole part is finished.
    fn picked(&self) -> Option<&Part3d> {
        None
    }
    /// Straight-sided loops, seen from above, in which the tool must touch the part
    /// ([`crate::picked::TouchedWithin`]): the passes are cut only where it does. `None`: wherever
    /// the tool's center may go.
    fn touched_within(&self) -> Option<&[Vec<[f64; 2]>]> {
        None
    }
    /// The flattest and the steepest surface (radians from flat) the passes are cut on
    /// ([`crate::picked::TouchedWithin`]). `None`: any.
    fn touched_slopes(&self) -> Option<[f64; 2]> {
        None
    }
    /// How far under the part's own lower edge at each place the passes go
    /// ([`crate::picked::TouchedWithin`]). `None`: down to the bottom height everywhere.
    fn past_part(&self) -> Option<crate::past::PastPart<'_>> {
        None
    }
}

impl Surface for Part3d {
    fn drop(&self, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<Drop, SurfaceError> {
        drop(self, stack, x, y, tolerance, stop)
    }
    fn fits(&self, stack: &Stack, x: f64, y: f64, z: f64, tolerance: f64, stop: Stop) -> Result<Fit, SurfaceError> {
        fits(self, stack, x, y, z, tolerance, stop)
    }
    fn check_move(&self, stack: &Stack, a: [f64; 3], b: [f64; 3], resolve: f64, stop: Stop) -> Result<MoveCheck, SurfaceError> {
        check_move(self, stack, a, b, resolve, stop)
    }
    fn bounds(&self) -> Option<Box3> {
        Part3d::bounds(self)
    }
    fn drop_touching(&self, stack: &Stack, x: f64, y: f64, tolerance: f64, stop: Stop) -> Result<Touching, SurfaceError> {
        drop_touching(self, stack, x, y, tolerance, stop)
    }
}

impl Surface for crate::facets::Facets {
    fn level_cells(&self, stack: &Stack, z: f64, origin: [f64; 2], cell: f64, n: usize, m: usize) -> Option<Vec<bool>> {
        crate::facets::Facets::level_cells(self, stack, z, origin, cell, n, m)
    }
    fn drop(&self, stack: &Stack, x: f64, y: f64, _tolerance: f64, stop: Stop) -> Result<Drop, SurfaceError> {
        stop.check()?;
        self.drop_at(stack, x, y)
    }
    fn drop_near(&self, stack: &Stack, x: f64, y: f64, near: f64, tolerance: f64, stop: Stop) -> Result<Drop, SurfaceError> {
        stop.check()?;
        self.drop_near_at(stack, x, y, near, crate::facets::NEAR * tolerance)
    }
    fn fits(&self, stack: &Stack, x: f64, y: f64, z: f64, _tolerance: f64, stop: Stop) -> Result<Fit, SurfaceError> {
        stop.check()?;
        self.fits_at(stack, x, y, z)
    }
    fn check_move(&self, stack: &Stack, a: [f64; 3], b: [f64; 3], _resolve: f64, stop: Stop) -> Result<MoveCheck, SurfaceError> {
        stop.check()?;
        self.move_clear(stack, a, b)
    }
    fn bounds(&self) -> Option<Box3> {
        crate::facets::Facets::bounds(self)
    }
    fn drop_touching(&self, stack: &Stack, x: f64, y: f64, _tolerance: f64, stop: Stop) -> Result<Touching, SurfaceError> {
        stop.check()?;
        self.touching(stack, x, y)
    }
}
