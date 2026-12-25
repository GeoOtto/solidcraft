//! 3D Blend finishing (George, 2026-12-22; Fusion's 3D Blend with "Offset Passes Using: Surface
//! Boundary"): passes that follow the outline of the picked faces and step in from it, evenly
//! spaced measured on the faces, until they meet.
//!
//! How far in a place is comes from a distance marched over the picked faces' own facets, joined
//! where the faces meet, so a pass runs on from one face to the next. A pass is a line of equal
//! distance. The spacing is then measured on the passes themselves, and tightened where it came
//! out wider than asked: the marched distance is close, not exact.
//!
//! With an extension, passes carry on past the outline too, straight on in line with the faces.
//! There they are only a guide outside the faces: the tool keeps their height over open air and
//! leaves them wherever the part is in the way.
//!
//! From the lines on, everything is Flow's ([`crate::flow`]): the tool is set off along the
//! face's normal, stops where another face holds it off, is dropped, followed and checked.

use std::collections::{BTreeMap, BinaryHeap, HashMap, VecDeque};

use solidcraft_cam_model::{CutDirection, Finding, FindingKind};

use crate::flow::{Cutters, Flow, FlowAlong, OnFace, Pass, Planned, cross, cusp_spacing, cut_passes, dot, left_uncut, len, sub};
use crate::search::Surface;
use crate::stack::{Piece, Stack};
use crate::{Stop, SurfaceError};

type P3 = [f64; 3];

/// Most corners the picked faces' facets are split to.
const MAX_CORNERS: usize = 400_000;
/// About how many corners even splitting aims for at most.
const EVEN_CORNERS: f64 = 50_000.0;
/// Most passes one Blend may have (as Flow's lines on one face).
pub const MAX_PASSES: usize = 20_000;
/// The first pass runs this share of a stepover in from the outline: exactly on it, it would run
/// along the facets' edges.
const FIRST: f64 = 1e-3;

/// How long a facet's side may be where passes from two sides meet, as a share of a pass: the
/// distance bends there, and is only known at the corners.
const RIDGE: f64 = 0.2;

/// A facet of a picked face, in the toolpath's frame: its corners (counter-clockwise seen from
/// outside) and the face's outward unit normal at each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GuideFacet {
    pub face: usize,
    pub p: [P3; 3],
    pub n: [P3; 3],
}

/// Which way round the passes are cut.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlendOrder {
    #[default]
    OutsideIn,
    InsideOut,
}

/// What a Blend finishing pass is asked for, in the toolpath's frame (mm).
#[derive(Clone, Debug, PartialEq)]
pub struct Blend {
    /// Most distance between neighbouring passes, measured on the faces.
    pub stepover: f64,
    /// A scallop height to leave instead of the stepover. Used with a round-ended cutter.
    pub cusp: Option<f64>,
    /// Two curves the passes run between, from the first to the second, each as lines of places
    /// along edges of the picked faces. `None`: the passes step in from the faces' outline.
    pub between: Option<[Vec<Vec<P3>>; 2]>,
    /// How far past the outline the passes carry on, in line with the faces (0: not at all).
    /// Between two curves, how far past the outline each pass's ends run straight on.
    pub extension: f64,
    pub order: BlendOrder,
    pub floor: f64,
    pub tolerance: f64,
    pub link_z: f64,
    pub plunge_from: f64,
    pub direction: CutDirection,
    pub feed: f64,
    pub plunge_feed: f64,
    pub smoothing: Option<f64>,
}

fn add(a: P3, b: P3, k: f64) -> P3 {
    [a[0] + k * b[0], a[1] + k * b[1], a[2] + k * b[2]]
}
fn unit(a: P3) -> Option<P3> {
    let l = len(a);
    (l.is_finite() && l > 0.0).then(|| [a[0] / l, a[1] / l, a[2] / l])
}
fn key(a: u32, b: u32) -> (u32, u32) {
    if a < b { (a, b) } else { (b, a) }
}

/// The place `t` of the way along the edge from `a` to `b` of a smooth face with these normals:
/// the curved edge that leaves both ends square to them.
fn on_edge(a: P3, b: P3, na: P3, nb: P3, t: f64) -> P3 {
    let d = sub(b, a);
    let (wa, wb) = (dot(d, na), -dot(d, nb));
    let mut out = [0.0; 3];
    let s = 1.0 - t;
    for k in 0..3 {
        let c1 = (2.0 * a[k] + b[k] - wa * na[k]) / 3.0;
        let c2 = (2.0 * b[k] + a[k] - wb * nb[k]) / 3.0;
        out[k] = s * s * s * a[k] + 3.0 * s * s * t * c1 + 3.0 * s * t * t * c2 + t * t * t * b[k];
    }
    out
}

/// The picked faces' facets, joined where faces meet. A corner is a place (`p`); a facet names its
/// corners by the place as seen on its own face (`g`, `n`), since two faces may meet at an edge.
struct Mesh {
    p: Vec<P3>,
    g: Vec<u32>,
    n: Vec<P3>,
    t: Vec<[u32; 3]>,
    face: Vec<u32>,
}

/// How far past upright a facet may lean and still count as a wall: a wall's facets, and the foot of
/// a fillet's, lean a hair either way.
pub(crate) const UPRIGHT: f64 = 0.02;

/// Whether the tool, from above, can't touch the facet.
fn away(f: &GuideFacet) -> bool {
    let n = cross(sub(f.p[1], f.p[0]), sub(f.p[2], f.p[0]));
    n[2] < -UPRIGHT * len(n)
}

/// The two facets on an edge (the second [`NONE`] on the outline), each with which side of it.
type Sides = [(u32, u8); 2];
const NONE: (u32, u8) = (u32::MAX, 0);

impl Mesh {
    fn new(facets: &[GuideFacet]) -> Mesh {
        let mut m = Mesh { p: Vec::new(), g: Vec::new(), n: Vec::new(), t: Vec::new(), face: Vec::new() };
        let mut places: HashMap<[u64; 3], u32> = HashMap::new();
        let mut seen: HashMap<(u32, usize), u32> = HashMap::new();
        for f in facets {
            // Facing away from the tool: out of reach, so the outline runs where the faces turn
            // away. A closed skin (a whole boss, a ball) has its outline there and nowhere else.
            if away(f) || !f.p.iter().chain(&f.n).flatten().all(|v| v.is_finite()) {
                continue;
            }
            let mut c = [0u32; 3];
            for (k, corner) in c.iter_mut().enumerate() {
                // Faces that meet share their edges' points exactly (`+ 0.0`: no minus nought).
                let place = f.p[k].map(|v| (v + 0.0).to_bits());
                let g = *places.entry(place).or_insert_with(|| {
                    m.p.push(f.p[k]);
                    m.p.len() as u32 - 1
                });
                *corner = *seen.entry((g, f.face)).or_insert_with(|| {
                    m.g.push(g);
                    m.n.push(unit(f.n[k]).unwrap_or([0.0, 0.0, 1.0]));
                    m.g.len() as u32 - 1
                });
            }
            let g = c.map(|l| m.g[l as usize]);
            if g[0] != g[1] && g[1] != g[2] && g[2] != g[0] {
                m.t.push(c);
                m.face.push(f.face as u32);
            }
        }
        m
    }

    fn place(&self, l: u32) -> P3 {
        self.p[self.g[l as usize] as usize]
    }

    /// Every edge once, in order, with the facets on it. An edge more than two facets share is
    /// given as the first two have it.
    fn edges(&self) -> Vec<((u32, u32), Sides)> {
        // By the lower corner first, then each corner's own few in order.
        let ends = |t: &[u32; 3], k: usize| key(self.g[t[k] as usize], self.g[t[(k + 1) % 3] as usize]);
        let mut start = vec![0usize; self.p.len() + 1];
        for t in &self.t {
            for k in 0..3 {
                start[ends(t, k).0 as usize + 1] += 1;
            }
        }
        for g in 1..start.len() {
            start[g] += start[g - 1];
        }
        let mut next = start.clone();
        let mut all: Vec<((u32, u32), (u32, u8))> = vec![((0, 0), NONE); 3 * self.t.len()];
        for (i, t) in self.t.iter().enumerate() {
            for k in 0..3 {
                let e = ends(t, k);
                let n = &mut next[e.0 as usize];
                all[*n] = (e, (i as u32, k as u8));
                *n += 1;
            }
        }
        for w in start.windows(2) {
            all[w[0]..w[1]].sort_unstable();
        }
        let mut out: Vec<((u32, u32), Sides)> = Vec::with_capacity(all.len() / 2 + 1);
        for (e, side) in all {
            match out.last_mut() {
                Some(l) if l.0 == e => {
                    if l.1[1] == NONE {
                        l.1[1] = side;
                    }
                }
                _ => out.push((e, [side, NONE])),
            }
        }
        out
    }

    /// Per side of a facet: the facet across it, and which of its sides that is.
    fn over(&self, edges: &[((u32, u32), Sides)]) -> Vec<[(u32, u8); 3]> {
        let mut over = vec![[NONE; 3]; self.t.len()];
        for (_, [s, o]) in edges {
            if *o != NONE {
                over[s.0 as usize][s.1 as usize] = *o;
                over[o.0 as usize][o.1 as usize] = *s;
            }
        }
        over
    }

    /// The corners on the outline.
    fn on_outline(&self, edges: &[((u32, u32), Sides)]) -> Vec<bool> {
        let mut out = vec![false; self.p.len()];
        for (e, s) in edges {
            if s[1] == NONE {
                out[e.0 as usize] = true;
                out[e.1 as usize] = true;
            }
        }
        out
    }

    /// The edges marked in `cut`, cut in half, and their facets with them. Whether any was.
    fn split(&mut self, edges: &[((u32, u32), Sides)], cut: &[bool]) -> bool {
        // Per side of a facet: the new corner on it, as that facet's face sees it.
        let mut new: Vec<[u32; 3]> = vec![[u32::MAX; 3]; self.t.len()];
        let mut any = false;
        for (e, cut) in edges.iter().zip(cut) {
            if self.p.len() >= MAX_CORNERS || !cut {
                continue;
            }
            any = true;
            let ends = |(i, k): (u32, u8)| {
                let t = self.t[i as usize];
                (t[k as usize], t[(k as usize + 1) % 3])
            };
            let (a, b) = ends(e.1[0]);
            let inner = e.1[1] != NONE && self.face[e.1[0].0 as usize] == self.face[e.1[1].0 as usize];
            let (pa, pb) = (self.place(a), self.place(b));
            let (na, nb) = (self.n[a as usize], self.n[b as usize]);
            // Where two faces meet, both must have the same place: the edge as drawn.
            let p = if inner { on_edge(pa, pb, na, nb, 0.5) } else { add(pa, sub(pb, pa), 0.5) };
            let g = self.p.len() as u32;
            self.p.push(p);
            let mut made: Option<(u32, u32)> = None;
            for side in e.1 {
                if side == NONE {
                    continue;
                }
                let f = self.face[side.0 as usize];
                let l = match made {
                    Some((face, l)) if face == f => l,
                    _ => {
                        let (a, b) = ends(side);
                        let (na, nb) = (self.n[a as usize], self.n[b as usize]);
                        self.g.push(g);
                        self.n.push(unit(add(na, nb, 1.0)).unwrap_or(na));
                        self.g.len() as u32 - 1
                    }
                };
                made = Some((f, l));
                new[side.0 as usize][side.1 as usize] = l;
            }
        }
        if !any {
            return false;
        }
        let (old, faces) = (std::mem::take(&mut self.t), std::mem::take(&mut self.face));
        for ((t, face), m) in old.into_iter().zip(faces).zip(new) {
            let mut push = |v: [u32; 3]| {
                self.t.push(v);
                self.face.push(face);
            };
            let is = |k: usize| m[k] != u32::MAX;
            match (is(0), is(1), is(2)) {
                (false, false, false) => push(t),
                (true, true, true) => {
                    push([t[0], m[0], m[2]]);
                    push([m[0], t[1], m[1]]);
                    push([m[2], m[1], t[2]]);
                    push(m);
                }
                _ => {
                    // Turned so that side 0 is cut and side 2 is not.
                    let r = (0..3).find(|&r| is(r) && !is((r + 2) % 3)).unwrap_or(0);
                    let (t, m) = ([t[r], t[(r + 1) % 3], t[(r + 2) % 3]], [m[r], m[(r + 1) % 3]]);
                    if m[1] == u32::MAX {
                        push([t[0], m[0], t[2]]);
                        push([m[0], t[1], t[2]]);
                    } else {
                        push([m[0], t[1], m[1]]);
                        push([t[0], m[0], m[1]]);
                        push([t[0], m[1], t[2]]);
                    }
                }
            }
        }
        true
    }

    /// Edges inside a face turned the other way where that makes better-shaped facets (the two
    /// angles facing an edge no more than a straight line together). The marched distance is only
    /// as good as the facets are.
    fn turn_edges(&mut self) {
        let edges = self.edges();
        let rim = self.on_outline(&edges);
        let mut over = self.over(&edges);
        let mut look: VecDeque<(u32, u8)> = edges.iter().filter(|e| e.1[1] != NONE).map(|e| e.1[0]).collect();
        // Turning ends by itself on a flat; a cap for the rest.
        let mut turns = 8 * edges.len();
        while let Some((fi, sk)) = look.pop_front() {
            let (i, k) = (fi as usize, sk as usize);
            let (fj, sl) = over[i][k];
            if (fj, sl) == NONE || self.face[i] != self.face[fj as usize] {
                continue;
            }
            let (j, l) = (fj as usize, sl as usize);
            let (ti, tj) = (self.t[i], self.t[j]);
            let (a, b, c, d) = (ti[k], ti[(k + 1) % 3], ti[(k + 2) % 3], tj[(l + 2) % 3]);
            // An edge from outline to outline would hide the inside between them.
            if c == d || (rim[self.g[c as usize] as usize] && rim[self.g[d as usize] as usize]) || tj[l] != b || tj[(l + 1) % 3] != a {
                continue;
            }
            let (pa, pb, pc, pd) = (self.place(a), self.place(b), self.place(c), self.place(d));
            let cot = |o: P3, p: P3, q: P3| {
                let (u, v) = (sub(p, o), sub(q, o));
                dot(u, v) / len(cross(u, v)).max(f64::MIN_POSITIVE)
            };
            if cot(pc, pa, pb) + cot(pd, pa, pb) >= -1e-6 {
                continue;
            }
            let up = add(self.n[a as usize], self.n[b as usize], 1.0);
            let (n1, n2) = (cross(sub(pd, pa), sub(pc, pa)), cross(sub(pb, pd), sub(pc, pd)));
            if dot(n1, up) <= 0.0 || dot(n2, up) <= 0.0 {
                continue;
            }
            if turns == 0 {
                return;
            }
            turns -= 1;
            let (bc, ca, ad, db) = (over[i][(k + 1) % 3], over[i][(k + 2) % 3], over[j][(l + 1) % 3], over[j][(l + 2) % 3]);
            self.t[i] = [a, d, c];
            self.t[j] = [d, b, c];
            over[i] = [ad, (fj, 2), ca];
            over[j] = [db, bc, (fi, 1)];
            for (at, o) in [((fi, 0), ad), ((fi, 2), ca), ((fj, 0), db), ((fj, 1), bc)] {
                if o != NONE {
                    over[o.0 as usize][o.1 as usize] = at;
                    look.push_back(at);
                }
            }
        }
    }

    fn long(&self, e: (u32, u32)) -> f64 {
        len(sub(self.p[e.0 as usize], self.p[e.1 as usize]))
    }

    fn area(&self) -> f64 {
        self.t.iter().map(|t| 0.5 * len(cross(sub(self.place(t[1]), self.place(t[0])), sub(self.place(t[2]), self.place(t[0]))))).sum()
    }

    /// Split evenly to edges no longer than `h`, with a corner inside wherever two places of the
    /// outline are joined across the inside.
    fn even(&mut self, h: f64, stop: Stop) -> Result<(), SurfaceError> {
        for _ in 0..40 {
            stop.check()?;
            let edges = self.edges();
            let rim = self.on_outline(&edges);
            let cut: Vec<bool> = edges.iter().map(|e| self.long(e.0) > h || (e.1[1] != NONE && rim[e.0.0 as usize] && rim[e.0.1 as usize])).collect();
            if !self.split(&edges, &cut) {
                return Ok(());
            }
            self.turn_edges();
        }
        Ok(())
    }
}

/// Where two places of the outline come within `near` of each other without meeting: faces that look
/// joined and are not.
fn gap(m: &Mesh, near: f64) -> Option<(P3, f64)> {
    let mut bits: HashMap<[i64; 3], Vec<(u32, u32)>> = HashMap::new();
    let edges: Vec<(u32, u32)> = m.edges().into_iter().filter(|e| e.1[1] == NONE).map(|e| e.0).collect();
    let cell = edges.iter().map(|e| m.long(*e)).fold(4.0 * near, f64::max);
    let at = |p: P3| p.map(|v| (v / cell).floor() as i64);
    for e in &edges {
        let mid = add(m.p[e.0 as usize], sub(m.p[e.1 as usize], m.p[e.0 as usize]), 0.5);
        bits.entry(at(mid)).or_default().push(*e);
    }
    let mut best: Option<(P3, f64)> = None;
    for e in &edges {
        let mid = add(m.p[e.0 as usize], sub(m.p[e.1 as usize], m.p[e.0 as usize]), 0.5);
        // An edge shorter than the gap looked for is as near to its neighbours as that by itself.
        if m.long(*e) < 4.0 * near {
            continue;
        }
        let c = at(mid);
        for o in (-1..=1)
            .flat_map(|i| (-1..=1).flat_map(move |j| (-1..=1).map(move |k| [c[0] + i, c[1] + j, c[2] + k])))
            .filter_map(|k| bits.get(&k))
            .flatten()
        {
            if o == e || [o.0, o.1].iter().any(|g| *g == e.0 || *g == e.1) {
                continue;
            }
            let (a, b) = (m.p[o.0 as usize], m.p[o.1 as usize]);
            let (d, q) = (sub(b, a), sub(mid, a));
            let t = (dot(q, d) / dot(d, d).max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
            let l = len(add(q, d, -t));
            if l < near && best.is_none_or(|b| l > b.1) {
                best = Some((mid, l));
            }
        }
    }
    best
}

/// How far in each corner is from the corners `from` (the outline's), in passes: marched outward over
/// the facets, each `slow` passes to the millimetre.
///
/// `known`: how far in the first corners are from the march before the facets were split again.
/// Only what is round the new corners is marched then.
fn march(m: &Mesh, edges: &[((u32, u32), Sides)], from: &[u32], slow: &[f64], known: Vec<f64>) -> Vec<f64> {
    #[derive(PartialEq)]
    struct Next(f64, u32);
    impl Eq for Next {}
    impl PartialOrd for Next {
        fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(o))
        }
    }
    impl Ord for Next {
        fn cmp(&self, o: &Self) -> std::cmp::Ordering {
            o.0.total_cmp(&self.0).then(o.1.cmp(&self.1))
        }
    }
    let old = known.len();
    let mut d = known;
    d.resize(m.p.len(), f64::INFINITY);
    let mut heap = BinaryHeap::new();
    // Where facets were split the march was too coarse: what it found there, two facets round, is
    // done again too.
    let mut again: Vec<bool> = (0..m.p.len()).map(|g| g >= old).collect();
    if old > 0 {
        for _ in 0..2 {
            let was = again.clone();
            for t in &m.t {
                if t.iter().any(|l| was[m.g[*l as usize] as usize]) {
                    for l in t {
                        again[m.g[*l as usize] as usize] = true;
                    }
                }
            }
        }
        for (d, again) in d.iter_mut().zip(&again) {
            if *again {
                *d = f64::INFINITY;
            }
        }
        // Marched on from the corners next to those.
        let mut on = vec![false; m.p.len()];
        for t in &m.t {
            let g = t.map(|l| m.g[l as usize] as usize);
            if g.iter().any(|g| again[*g]) {
                for g in g {
                    if !again[g] && !std::mem::replace(&mut on[g], true) {
                        heap.push(Next(d[g], g as u32));
                    }
                }
            }
        }
    }
    for &g in from {
        if d[g as usize] > 0.0 {
            d[g as usize] = 0.0;
            heap.push(Next(0.0, g));
        }
    }
    // The facets round each corner.
    let mut start = vec![0u32; m.p.len() + 1];
    for t in &m.t {
        for l in t {
            start[m.g[*l as usize] as usize + 1] += 1;
        }
    }
    for i in 1..start.len() {
        start[i] += start[i - 1];
    }
    let mut fill = start.clone();
    let mut round = vec![0u32; 3 * m.t.len()];
    for (i, t) in m.t.iter().enumerate() {
        for l in t {
            let f = &mut fill[m.g[*l as usize] as usize];
            round[*f as usize] = i as u32;
            *f += 1;
        }
    }
    let far = m.over(edges);
    let mut done = vec![false; m.p.len()];
    while let Some(Next(at, g)) = heap.pop() {
        if done[g as usize] || at > d[g as usize] {
            continue;
        }
        done[g as usize] = true;
        for &i in &round[start[g as usize] as usize..start[g as usize + 1] as usize] {
            let t = m.t[i as usize].map(|l| m.g[l as usize]);
            let s = slow[i as usize];
            for k in 0..3 {
                let (c, a, b) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
                if done[c as usize] || c == g {
                    continue;
                }
                let (pc, pa, pb) = (m.p[c as usize], m.p[a as usize], m.p[b as usize]);
                let (da, db) = (d[a as usize], d[b as usize]);
                let mut best = d[c as usize].min(da + s * len(sub(pc, pa))).min(db + s * len(sub(pc, pb)));
                if da.is_finite() && db.is_finite() {
                    if let Some(z) = across(pc, pa, pb, da, db, s) {
                        best = best.min(z);
                    }
                    // Wide open at the corner: a front may come at it from beyond the far side.
                    if dot(sub(pa, pc), sub(pb, pc)) < 0.0
                        && let Some(q) = beyond(m, far[i as usize][(k + 1) % 3])
                    {
                        let pq = unfolded(m.p[q as usize], pc, pa, pb);
                        let dq = d[q as usize];
                        if dq.is_finite() {
                            for (p, v) in [(pa, da), (pb, db)] {
                                if let Some(z) = across(pc, p, pq, v, dq, s) {
                                    best = best.min(z);
                                }
                            }
                        }
                    }
                }
                if best < d[c as usize] {
                    d[c as usize] = best;
                    heap.push(Next(best, c));
                }
            }
        }
    }
    d
}

/// The corner opposite this side of a facet.
fn beyond(m: &Mesh, (j, k): (u32, u8)) -> Option<u32> {
    let t = m.t.get(j as usize)?;
    Some(m.g[t[(k as usize + 2) % 3] as usize])
}

/// `q` turned about the edge `a`-`b` into the plane of `a`, `b`, `c`, on the side away from `c`.
fn unfolded(q: P3, c: P3, a: P3, b: P3) -> P3 {
    let Some(e) = unit(sub(b, a)) else { return q };
    let (qa, ca) = (sub(q, a), sub(c, a));
    let t = dot(qa, e);
    let out = len(add(qa, e, -t));
    match unit(add(ca, e, -dot(ca, e))) {
        Some(side) => add(add(a, e, t), side, -out),
        None => q,
    }
}

/// When a straight front that passed `a` at `da` and `b` at `db` reaches `c`, if it comes to it
/// between the two.
fn across(c: P3, a: P3, b: P3, da: f64, db: f64, slow: f64) -> Option<f64> {
    let e = sub(b, a);
    let l = len(e);
    if !(l > 0.0) {
        return None;
    }
    let ca = sub(c, a);
    let x = dot(ca, e) / l;
    let y = len(add(ca, e, -x / l));
    // Along the edge the front moves at this share of its own way.
    let g = (db - da) / (l * slow);
    if !(g.abs() < 1.0) {
        return None;
    }
    let up = (1.0 - g * g).sqrt();
    // Where the way back from `c` meets the edge.
    let foot = x - y * g / up;
    if foot < -1e-9 * l || foot > l * (1.0 + 1e-9) {
        return None;
    }
    Some(da + slow * (g * x + up * y))
}

/// The way the distance rises on each facet, times how far (passes per mm).
fn slopes(m: &Mesh, d: &[f64]) -> Vec<P3> {
    m.t.iter()
        .map(|t| {
            let g = t.map(|l| m.g[l as usize] as usize);
            let p = g.map(|i| m.p[i]);
            let n = cross(sub(p[1], p[0]), sub(p[2], p[0]));
            let nn = dot(n, n);
            if !(nn > 0.0) {
                return [0.0; 3];
            }
            let mut out = [0.0; 3];
            for k in 0..3 {
                let side = cross(n, sub(p[(k + 2) % 3], p[(k + 1) % 3]));
                out = add(out, side, d[g[k]] / nn);
            }
            out
        })
        .collect()
}

/// The facets each line at `at(k)` passes crosses, by k: a line then looks at its own few facets,
/// not at every one.
fn crossed(f: &Field, scale: f64, first: f64, most: usize) -> Vec<Vec<u32>> {
    let mut out: Vec<Vec<u32>> = vec![Vec::new(); most];
    for (i, t) in f.m.t.iter().enumerate() {
        let d = t.map(|l| f.d[f.m.g[l as usize] as usize] * scale - first);
        let (lo, hi) = (d[0].min(d[1]).min(d[2]), d[0].max(d[1]).max(d[2]));
        if !hi.is_finite() || hi < 0.0 {
            continue;
        }
        // One more either side: the line itself settles what it crosses.
        for k in (lo.floor().max(0.0) as usize)..=(hi.floor() as usize + 1) {
            if let Some(o) = out.get_mut(k) {
                o.push(i as u32);
            }
        }
    }
    out
}

/// The lines where the distance is `level`, on the facets `on`: each its places on the
/// faces, the inside (farther from the outline) on the left seen from outside, and whether it
/// closes on itself. Where it goes over the edge between two faces it has the place twice, once
/// with each face's normal.
fn lines(m: &Mesh, d: &[f64], level: f64, on: &[u32]) -> Vec<(Vec<OnFace>, bool)> {
    struct Bit {
        to: (u32, u32),
        a: OnFace,
        b: OnFace,
    }
    let mut bits: BTreeMap<(u32, u32), Bit> = BTreeMap::new();
    let mut into: HashMap<(u32, u32), (u32, u32)> = HashMap::new();
    for (t, face) in on.iter().filter_map(|i| Some((m.t.get(*i as usize)?, *m.face.get(*i as usize)? as usize))) {
        let high = t.map(|l| d[m.g[l as usize] as usize] >= level);
        let count = high.iter().filter(|h| **h).count();
        if count == 0 || count == 3 {
            continue;
        }
        // The odd corner out, and the two sides that run from it.
        let odd = count == 1;
        let Some(k) = high.iter().position(|h| *h == odd) else { continue };
        let (c, a, b) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
        let at = |o: u32| -> OnFace {
            // From the lower corner, so both facets on the edge get the very same place.
            let (u, v) = if m.g[o as usize] < m.g[c as usize] { (o, c) } else { (c, o) };
            let (du, dv) = (d[m.g[u as usize] as usize], d[m.g[v as usize] as usize]);
            let s = if dv == du { 0.5 } else { ((level - du) / (dv - du)).clamp(0.0, 1.0) };
            let (nu, nv) = (m.n[u as usize], m.n[v as usize]);
            let p = on_edge(m.place(u), m.place(v), nu, nv, s);
            OnFace { face, p, n: unit(add([nu[0] * (1.0 - s), nu[1] * (1.0 - s), nu[2] * (1.0 - s)], nv, s)) }
        };
        let e = |o: u32| key(m.g[o as usize], m.g[c as usize]);
        // Facets run counter-clockwise: past a high corner, in over the side before it.
        let (from, to) = if odd { (a, b) } else { (b, a) };
        into.insert(e(to), e(from));
        bits.insert(e(from), Bit { to: e(to), a: at(from), b: at(to) });
    }
    let mut out = Vec::new();
    while let Some((&any, _)) = bits.iter().next() {
        // Back to where the line starts, or once round.
        let mut first = any;
        while let Some(&before) = into.get(&first) {
            if before == any || !bits.contains_key(&before) {
                break;
            }
            first = before;
        }
        let mut run: Vec<OnFace> = Vec::new();
        let mut at = first;
        while let Some(b) = bits.remove(&at) {
            let turns = run.last().is_some_and(|l| l.face != b.a.face || l.n.zip(b.a.n).is_some_and(|(p, q)| dot(p, q) < 1.0 - 1e-5));
            if run.is_empty() || turns {
                run.push(b.a);
            }
            run.push(b.b);
            at = b.to;
        }
        let closed = at == first && run.len() > 3;
        out.push((run, closed));
    }
    out
}

/// The faces marched, and split finely where fronts meet.
struct Field {
    m: Mesh,
    d: Vec<f64>,
    /// Per corner, the most distance between passes there.
    apart: Vec<f64>,
    /// Per corner, whether passes from two sides meet there.
    ridge: Vec<bool>,
    /// A place on a picked curve's edge that runs along none of the faces.
    off: Option<P3>,
}

fn done(m: Mesh, d: Vec<f64>, slow: &[f64]) -> Field {
    let mut apart = vec![f64::INFINITY; m.p.len()];
    for (t, s) in m.t.iter().zip(slow) {
        for l in t {
            let a = &mut apart[m.g[*l as usize] as usize];
            *a = a.min(1.0 / s);
        }
    }
    let mut ridge = vec![false; m.p.len()];
    for t in m.t.iter().zip(ridges(&m, &d, &m.edges())).filter(|(_, r)| *r).map(|(t, _)| t) {
        for l in t {
            ridge[m.g[*l as usize] as usize] = true;
        }
    }
    // And the facets round those: the line where they meet runs between corners.
    for _ in 0..2 {
        let was = ridge.clone();
        for t in &m.t {
            if t.iter().any(|l| was[m.g[*l as usize] as usize]) {
                for l in t {
                    ridge[m.g[*l as usize] as usize] = true;
                }
            }
        }
    }
    Field { m, d, apart, ridge, off: None }
}

/// The facets where fronts from two sides meet: the way in turns from one to the next.
fn ridges(m: &Mesh, d: &[f64], edges: &[((u32, u32), Sides)]) -> Vec<bool> {
    let slope = slopes(m, d);
    let mut out = vec![false; m.t.len()];
    for (_, [(i, _), (j, _)]) in edges {
        let (i, j) = (*i as usize, *j as usize);
        if j < out.len() && dot(slope[i], slope[j]) < 0.95 * len(slope[i]) * len(slope[j]) {
            out[i] = true;
            out[j] = true;
        }
    }
    out
}

/// The corners on the faces' outline.
fn outline(edges: &[((u32, u32), Sides)]) -> Vec<u32> {
    edges.iter().filter(|(_, s)| s[1] == NONE).flat_map(|(e, _)| [e.0, e.1]).collect()
}

/// The sides that run along `line`, within `by`.
fn along(m: &Mesh, edges: &[((u32, u32), Sides)], line: &[P3], by: f64) -> Vec<(u32, u32)> {
    let on = |p: P3| {
        line.windows(2).any(|w| {
            let (e, q) = (sub(w[1], w[0]), sub(p, w[0]));
            let t = (dot(q, e) / dot(e, e).max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
            len(add(q, e, -t)) <= by
        })
    };
    let there: Vec<bool> = m.p.iter().map(|p| on(*p)).collect();
    let side = |e: &(u32, u32)| {
        let (a, b) = (e.0 as usize, e.1 as usize);
        there[a] && there[b] && on(add(m.p[a], sub(m.p[b], m.p[a]), 0.5))
    };
    edges.iter().map(|(e, _)| *e).filter(side).collect()
}

/// How far from the first curve to the second each corner is, in passes: as many as the widest
/// place between them needs, so no two passes are more than one apart there.
fn between(m: Mesh, slow: &[f64], curves: &[Vec<Vec<P3>>; 2], by: f64) -> Result<Field, SurfaceError> {
    let edges = m.edges();
    let mut off = None;
    let mut sides = |curve: &[Vec<P3>], which| {
        let mut all = Vec::new();
        for line in curve {
            let found = along(&m, &edges, line, by);
            if found.is_empty() {
                off = off.or(line.get(line.len() / 2).copied());
            }
            all.extend(found);
        }
        if all.is_empty() { Err(SurfaceError::Curve { which }) } else { Ok(all) }
    };
    let (start, end) = (sides(&curves[0], "start")?, sides(&curves[1], "end")?);
    let of_start: std::collections::HashSet<_> = start.iter().collect();
    if end.iter().any(|e| of_start.contains(e)) {
        return Err(SurfaceError::SameCurve);
    }
    let far = |from: &[(u32, u32)]| {
        let corners: Vec<u32> = from.iter().flat_map(|e| [e.0, e.1]).collect();
        march(&m, &edges, &corners, slow, Vec::new())
    };
    let (a, b) = (far(&start), far(&end));
    let most = a.iter().zip(&b).map(|(a, b)| a + b).filter(|l| l.is_finite()).fold(0.0, f64::max);
    let d = a
        .iter()
        .zip(&b)
        .map(|(a, b)| match a + b {
            // Not joined to both curves.
            l if !l.is_finite() => f64::INFINITY,
            l if l > 0.0 => most * (a / l),
            _ => 0.0,
        })
        .collect();
    let mut f = done(m, d, slow);
    f.ridge.fill(false);
    f.off = off;
    Ok(f)
}

/// `spacing(face, k)`: the most distance between passes where that face bulges by `k` (1/mm).
fn field(facets: &[GuideFacet], s: &Blend, spacing: &dyn Fn(usize, f64) -> f64, step: f64, stop: Stop) -> Result<Field, SurfaceError> {
    let mut m = Mesh::new(facets);
    let h = step.max(0.25).max((2.3 * m.area() / EVEN_CORNERS).sqrt());
    m.even(h, stop)?;
    let mut rounds = 0;
    let mut d = Vec::new();
    loop {
        stop.check()?;
        let edges = m.edges();
        let slow: Vec<f64> =
            m.t.iter()
                .zip(&m.face)
                .map(|(t, face)| {
                    // The most the face bulges along any side of the facet.
                    let k = (0..3)
                        .map(|k| {
                            let (a, b) = (t[k], t[(k + 1) % 3]);
                            let e = sub(m.place(b), m.place(a));
                            dot(sub(m.n[b as usize], m.n[a as usize]), e) / dot(e, e).max(f64::MIN_POSITIVE)
                        })
                        .fold(0.0, f64::max);
                    1.0 / spacing(*face as usize, k).max(1e-9)
                })
                .collect();
        if let Some(curves) = &s.between {
            return between(m, &slow, curves, 2.0 * s.tolerance);
        }
        d = march(&m, &edges, &outline(&edges), &slow, d);
        rounds += 1;
        if rounds > 8 {
            return Ok(done(m, d, &slow));
        }
        // Where the fronts from two sides meet, the farthest place is somewhere between corners:
        // split there until no side is over [`RIDGE`] of a pass long.
        let fine = ridges(&m, &d, &edges);
        let cut = |e: &((u32, u32), Sides)| {
            e.1.iter().any(|s| *s != NONE && fine[s.0 as usize] && len(sub(m.p[e.0.0 as usize], m.p[e.0.1 as usize])) * slow[s.0 as usize] > RIDGE)
        };
        let wanted: Vec<bool> = edges.iter().map(cut).collect();
        if !wanted.contains(&true) || !m.split(&edges, &wanted) {
            return Ok(done(m, d, &slow));
        }
        m.turn_edges();
    }
}

/// How much farther from a pass than half a stepover a place may be where passes meet in a corner.
const CORNER: f64 = 1.2;

/// Per corner, how far it is from the nearest of `lines`, as a share of the most allowed: half the
/// distance between passes there. With the worst.
///
/// In a square corner the place between two passes is 0.59 of a pass from both, as it is in every
/// pattern that steps in from an outline: that much ([`CORNER`]) is let be there, so a square
/// corner is not dabbed at once a pass. Anything sharper is filled.
fn left(f: &Field, lines: &[Laid], widest: f64) -> Result<(Vec<f64>, f64, P3), SurfaceError> {
    let near = Near::new(lines.iter().map(|l| l.line.as_slice()), 1.5 * widest);
    let share: Vec<f64> = solidcraft_cam_par::try_map(f.m.p.len(), |g| {
        let (d, a) = (f.d[g], f.apart[g]);
        if !d.is_finite() || !a.is_finite() {
            return Ok::<f64, SurfaceError>(0.0);
        }
        // Out of the search's reach: farther than any pass is wide.
        Ok(near.to(f.m.p[g]).unwrap_or(1.5 * widest) / (0.5 * a * if f.ridge[g] { CORNER } else { 1.0 }))
    })?;
    let (mut worst, mut at) = (0.0, [0.0; 3]);
    for (s, p) in share.iter().zip(&f.m.p) {
        if *s > worst {
            (worst, at) = (*s, *p);
        }
    }
    Ok((share, worst, at))
}

/// The facets a short pass half way between two others is wanted on: where the passes stepping in
/// from two sides meet, in a corner or down the middle, the last place can be up to a whole pass
/// from any (Vera, 2026-12-22). Such a place is less than half a pass from the line half way.
fn wanting(f: &Field, share: &[f64], scale: f64, half: &[Vec<u32>]) -> Result<Vec<(usize, Vec<u32>)>, SurfaceError> {
    let band = |g: usize| (f.d[g] * scale).max(0.0).floor() as usize;
    let mut wide: f64 = 0.0;
    let mut places: BTreeMap<usize, Vec<(P3, f64)>> = BTreeMap::new();
    for (g, s) in share.iter().enumerate() {
        if *s > 1.0 {
            wide = wide.max(f.apart[g]);
            places.entry(band(g)).or_default().push((f.m.p[g], f.apart[g]));
        }
    }
    let places: Vec<(usize, Vec<(P3, f64)>)> = places.into_iter().collect();
    solidcraft_cam_par::try_map(places.len(), |i| {
        let (k, at) = &places[i];
        let cell = |p: P3| p.map(|v| (v / wide).floor() as i64);
        let mut by: HashMap<[i64; 3], Vec<(P3, f64)>> = HashMap::new();
        for a in at {
            by.entry(cell(a.0)).or_default().push(*a);
        }
        let near = |p: P3| {
            let c = cell(p);
            (-1..=1)
                .flat_map(|i| (-1..=1).flat_map(move |j| (-1..=1).map(move |l| [c[0] + i, c[1] + j, c[2] + l])))
                .filter_map(|c| by.get(&c))
                .flatten()
                .any(|(q, a)| len(sub(*q, p)) <= *a)
        };
        let on = half.get(*k).map_or(&[] as &[u32], Vec::as_slice);
        // Facets share their corners: each is asked about once.
        let of = |i: u32| f.m.t.get(i as usize).map(|t| t.map(|l| f.m.g[l as usize])).unwrap_or_default();
        let mut corners: Vec<u32> = on.iter().flat_map(|i| of(*i)).collect();
        corners.sort_unstable();
        corners.dedup();
        corners.retain(|g| near(f.m.p[*g as usize]));
        Ok((*k, on.iter().copied().filter(|i| of(*i).iter().any(|g| corners.binary_search(g).is_ok())).collect()))
    })
}

/// Straight bits of passes, found by place.
pub(crate) struct Near {
    cell: f64,
    bits: HashMap<[i64; 3], Vec<(P3, P3)>>,
}

impl Near {
    pub(crate) fn new<'a>(lines: impl Iterator<Item = &'a [OnFace]>, cell: f64) -> Near {
        let mut bits: HashMap<[i64; 3], Vec<(P3, P3)>> = HashMap::new();
        for l in lines {
            for w in l.windows(2) {
                let (a, b) = (w[0].p, w[1].p);
                let c = |p: P3| p.map(|v| (v / cell).floor() as i64);
                let n = (len(sub(b, a)) / cell).ceil().max(1.0) as usize;
                let mut last = None;
                for k in 0..=n {
                    let at = c(add(a, sub(b, a), k as f64 / n as f64));
                    if last != Some(at) {
                        bits.entry(at).or_default().push((a, b));
                        last = Some(at);
                    }
                }
            }
        }
        Near { cell, bits }
    }

    /// How far `p` is from the nearest, if that is within a cell.
    pub(crate) fn to(&self, p: P3) -> Option<f64> {
        let c = p.map(|v| (v / self.cell).floor() as i64);
        let mut best: Option<f64> = None;
        for i in -1..=1 {
            for j in -1..=1 {
                for k in -1..=1 {
                    for (a, b) in self.bits.get(&[c[0] + i, c[1] + j, c[2] + k]).into_iter().flatten() {
                        let (e, q) = (sub(*b, *a), sub(p, *a));
                        let t = (dot(q, e) / dot(e, e).max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
                        let l = len(add(q, e, -t));
                        if best.is_none_or(|m| l < m) {
                            best = Some(l);
                        }
                    }
                }
            }
        }
        best.filter(|l| *l <= self.cell)
    }
}

/// The outline carried `out` past itself, straight on in line with the faces: round outside
/// corners, and trimmed in inside ones where it would come nearer the outline than `out`.
fn extended(outline: &[(Vec<OnFace>, bool)], near: &Near, out: f64, sag: f64) -> Vec<(Vec<OnFace>, bool)> {
    let mut made = Vec::new();
    for (l, closed) in outline {
        let n = l.len();
        if n < 2 {
            continue;
        }
        // Each bit's way out of the faces: the inside is on the left.
        let outward = |i: usize| -> Option<P3> {
            let (a, b) = (l[i], l[(i + 1) % n]);
            let m = unit(add(a.n?, b.n?, 1.0))?;
            unit(cross(sub(b.p, a.p), m))
        };
        let count = if *closed { n } else { n - 1 };
        let ways: Vec<Option<P3>> = (0..count).map(outward).collect();
        // The most a corner turns between two places of the arc round it.
        let turn = (8.0 * sag / out).sqrt().clamp(0.02, 0.5);
        let mut pts: Vec<(OnFace, bool)> = Vec::new();
        let mut put = |at: OnFace, way: P3| {
            let p = add(at.p, way, out);
            let ok = near.to(p).is_none_or(|d| d >= 0.999 * out - 1e-9);
            pts.push((OnFace { p, ..at }, ok));
        };
        for (i, at) in l.iter().enumerate() {
            let before = if i > 0 {
                ways.get(i - 1).copied().flatten()
            } else if *closed {
                ways.last().copied().flatten()
            } else {
                None
            };
            let after = ways.get(i).copied().flatten();
            match (before, after) {
                (Some(a), Some(b)) => {
                    let steps = ((len(sub(b, a)) / turn).ceil() as usize).clamp(1, 200);
                    for k in 0..=steps {
                        let t = k as f64 / steps as f64;
                        // Evenly enough round the corner: halves of a chord, brought out to the arc.
                        if let Some(w) = unit(add([a[0] * (1.0 - t), a[1] * (1.0 - t), a[2] * (1.0 - t)], b, t)) {
                            put(*at, w);
                        }
                    }
                }
                (Some(w), None) | (None, Some(w)) => put(*at, w),
                (None, None) => {}
            }
        }
        // The kept stretches, joined across what an inside corner trimmed away.
        let kept: Vec<OnFace> = pts.iter().filter(|p| p.1).map(|p| p.0).collect();
        if kept.len() >= 2 {
            made.push((kept, *closed));
        }
    }
    made
}

/// The pass `line` with each end `free` takes run `out` straight on, in line with the face there.
/// Which of its ends, first and last, were.
pub(crate) fn run_on(line: &mut Vec<OnFace>, out: f64, free: &dyn Fn(P3) -> bool) -> [bool; 2] {
    let mut ran = [false; 2];
    for end in [1, 0] {
        // The last bit long enough to tell its way by. On a round face it cuts the corner: laid in
        // the face's own plane at the end.
        if let Some(e) = line.last().copied()
            && let Some(n) = e.n
            && let Some(w) = line.iter().rev().map(|o| sub(e.p, o.p)).find(|w| len(*w) > 1e-3)
            && let Some(w) = unit(add(w, n, -dot(w, n)))
            && free(e.p)
        {
            line.push(OnFace { p: add(e.p, w, out), ..e });
            ran[end] = true;
        }
        line.reverse();
    }
    ran
}

/// A pass as laid: its places, whether it closes on itself, how far in it is (in passes, less than
/// nought past the outline).
struct Laid {
    at: f64,
    line: Vec<OnFace>,
    closed: bool,
}

#[derive(Default)]
struct Notes {
    too_many: bool,
    /// The facets could be split no finer: places between their corners were not looked at.
    coarse: bool,
    undercut: bool,
    /// Where the passes came out this far apart after the last tightening.
    wide: Option<(P3, f64)>,
    /// A place on a picked face that the two curves aren't joined by.
    unjoined: Option<P3>,
    /// A place on a picked edge that is on none of the picked faces.
    off: Option<P3>,
    /// Where two picked faces come this near without meeting.
    gap: Option<(P3, f64)>,
}

/// The most distance between passes where a face met by `cutter` bulges by `k` (1/mm).
fn spacing_of(s: &Blend, cutter: &Piece, k: f64) -> f64 {
    match s.cusp.filter(|_| cutter.corner > 0.0) {
        Some(h) => cusp_spacing(h, cutter.corner, k),
        None => s.stepover,
    }
}

/// The distance between passes on a flat.
fn step_of(s: &Blend, cutters: &Cutters) -> f64 {
    spacing_of(s, cutters.widest(), 0.0)
}

/// The passes from the outside in.
fn laid(facets: &[GuideFacet], s: &Blend, cutters: &Cutters, notes: &mut Notes, stop: Stop) -> Result<Vec<Laid>, SurfaceError> {
    let spacing = |face: usize, k: f64| spacing_of(s, cutters.of(face), k);
    let step = step_of(s, cutters);
    notes.undercut = facets.iter().any(away);
    let f = field(facets, s, &spacing, step, stop)?;
    notes.coarse = f.m.p.len() >= MAX_CORNERS;
    notes.unjoined = f.d.iter().zip(&f.m.p).find(|(d, _)| !d.is_finite()).filter(|_| s.between.is_some()).map(|(_, p)| *p);
    notes.off = f.off;
    notes.gap = gap(&f.m, 2.0 * s.tolerance);
    let widest = f.apart.iter().copied().filter(|a| a.is_finite()).fold(0.0, f64::max);
    let end = f.d.iter().copied().filter(|v| v.is_finite()).fold(0.0, f64::max);
    let mut scale = 1.0;
    let mut out: Vec<Laid> = Vec::new();
    let flag = stop.flag();
    let lay = |scale: f64, at: &[(f64, &[u32])], out: &mut Vec<Laid>| -> Result<(), SurfaceError> {
        let made = solidcraft_cam_par::try_map(at.len(), |i| {
            Stop::quiet(flag).check()?;
            let (at, on) = at[i];
            let level = if at == 0.0 {
                FIRST
            } else if s.between.is_some() {
                (at / scale).min(end - FIRST)
            } else {
                at / scale
            };
            Ok::<_, SurfaceError>(lines(&f.m, &f.d, level, on).into_iter().map(|(line, closed)| Laid { at, line, closed }).collect::<Vec<_>>())
        })?;
        out.extend(made.into_iter().flatten());
        Ok(())
    };
    for round in 0..4 {
        stop.check()?;
        out.clear();
        if s.between.is_some() && end > 0.0 {
            // A whole number of passes from one curve to the other, the last one on it.
            scale = (end * scale - 1e-9).ceil().max(1.0) / end;
        }
        let top = end * scale;
        notes.too_many = top >= MAX_PASSES as f64;
        let count = ((top + 1e-9) as usize).min(MAX_PASSES) + 1;
        let whole = crossed(&f, scale, 0.0, count);
        lay(scale, &whole.iter().enumerate().map(|(k, on)| (k as f64, on.as_slice())).collect::<Vec<_>>(), &mut out)?;
        // Measured on the passes as laid, at every place: the marched distance is not trusted.
        let (share, mut worst, mut at) = left(&f, &out, widest)?;
        // Between two curves the passes are kept whole, and all moved closer, unless that ran out.
        if worst > 1.0 && (s.between.is_none() || round == 3) {
            let short = wanting(&f, &share, scale, &crossed(&f, scale, 0.5, count))?;
            lay(scale, &short.iter().map(|(k, on)| (*k as f64 + 0.5, on.as_slice())).collect::<Vec<_>>(), &mut out)?;
            out.sort_by(|a, b| a.at.total_cmp(&b.at));
            (_, worst, at) = left(&f, &out, widest)?;
        }
        if worst <= 1.005 {
            break;
        }
        if round == 3 {
            notes.wide = Some((at, worst * step));
            break;
        }
        scale *= worst.min(1.2);
    }
    if s.between.is_some() {
        for l in out.iter_mut().filter(|l| !l.closed && s.extension > 0.0) {
            run_on(&mut l.line, s.extension, &|_| true);
        }
    } else if s.extension > 0.0 {
        let outline: Vec<(Vec<OnFace>, bool)> = lines(&f.m, &f.d, FIRST, &(0..f.m.t.len() as u32).collect::<Vec<_>>());
        let near = Near::new(outline.iter().map(|l| l.0.as_slice()), 1.01 * s.extension);
        let count = ((s.extension / step - 1e-6).ceil().max(1.0) as usize).min(MAX_PASSES);
        let mut past = Vec::new();
        for k in (1..=count).rev() {
            stop.check()?;
            let by = s.extension * k as f64 / count as f64;
            past.extend(extended(&outline, &near, by + FIRST * step, 0.25 * s.tolerance).into_iter().map(|(line, closed)| Laid {
                at: -(k as f64),
                line,
                closed,
            }));
        }
        past.append(&mut out);
        out = past;
    }
    Ok(out)
}

/// The passes Blend lays on the faces, as places on them and whether each closes on itself, the
/// outside ones first. For checking the spacing.
pub fn lines_of(facets: &[GuideFacet], s: &Blend, cutters: &Cutters) -> Vec<(Vec<P3>, bool)> {
    laid(facets, s, cutters, &mut Notes::default(), Stop::NEVER)
        .unwrap_or_default()
        .into_iter()
        .map(|l| (l.line.into_iter().map(|p| p.p).collect(), l.closed))
        .collect()
}

/// The passes in cutting order, each turned the way it is cut and started nearest the last one's
/// end: from one pass on to the nearest a step further in, so one island is finished before the next.
fn in_order(mut laid: Vec<Laid>, s: &Blend, step: f64) -> Vec<Laid> {
    if s.order == BlendOrder::InsideOut {
        laid.reverse();
    }
    // As laid the inside is on the left. Climb cutting has the metal still to come on the right.
    let to_come_left = s.order == BlendOrder::OutsideIn;
    let mut out: Vec<Laid> = Vec::with_capacity(laid.len());
    let mut left: Vec<Option<Laid>> = laid.into_iter().map(Some).collect();
    let mut first = 0;
    let mut flip = false;
    while first < left.len() {
        if left[first].is_none() {
            first += 1;
            continue;
        }
        let end = out.last().and_then(|l: &Laid| l.line.last()).map(|p| p.p);
        // The nearest pass of the next few levels, if it is about a step away; else the first left.
        let mut pick = first;
        if let (Some(e), Some(last)) = (end, out.last()) {
            let mut best = 3.0 * step;
            for (i, l) in left.iter().enumerate().skip(first) {
                let Some(l) = l else { continue };
                if (l.at - last.at).abs() > 1.0 + 1e-9 {
                    if out.len() > 1 && (l.at - last.at) * (if to_come_left { 1.0 } else { -1.0 }) > 1.0 {
                        break;
                    }
                    continue;
                }
                let d = l.line.iter().map(|p| len(sub(p.p, e))).fold(f64::INFINITY, f64::min);
                if d < best {
                    (best, pick) = (d, i);
                }
            }
        }
        let Some(mut l) = left[pick].take() else { continue };
        let back = match s.direction {
            CutDirection::Conventional => !to_come_left,
            CutDirection::Both if !l.closed => {
                flip = !flip;
                flip
            }
            _ => to_come_left,
        };
        if back {
            l.line.reverse();
        }
        if l.closed
            && let Some(e) = end
        {
            l.line.dedup_by(|a, b| a.p == b.p && a.n == b.n);
            if l.line.first().map(|p| p.p) == l.line.last().map(|p| p.p) {
                l.line.pop();
            }
            let near = (0..l.line.len()).min_by(|&a, &b| len(sub(l.line[a].p, e)).total_cmp(&len(sub(l.line[b].p, e)))).unwrap_or(0);
            l.line.rotate_left(near);
        }
        if l.closed
            && let Some(&p) = l.line.first()
            && l.line.last().map(|q| q.p) != Some(p.p)
        {
            l.line.push(p);
        }
        out.push(l);
    }
    out
}

/// Blend passes over `part` with `stack`, following the outline of the faces `facets` are of;
/// `cutters` is the stack's round end as it meets each of them.
pub fn blend(part: &dyn Surface, facets: &[GuideFacet], stack: &Stack, cutters: &Cutters, s: &Blend, stop: Stop) -> Result<Planned, SurfaceError> {
    if !(s.extension.is_finite() && s.extension >= 0.0) {
        return Err(SurfaceError::Parameter { name: "tangent extension", value: s.extension });
    }
    let cut = Flow {
        along: FlowAlong::Longer,
        extension: 0.0,
        stepover: s.stepover,
        cusp: s.cusp,
        floor: s.floor,
        tolerance: s.tolerance,
        link_z: s.link_z,
        plunge_from: s.plunge_from,
        direction: s.direction,
        feed: s.feed,
        plunge_feed: s.plunge_feed,
        smoothing: s.smoothing,
    };
    cut.check()?;
    stop.check()?;
    stop.report(0.0);
    let mut notes = Notes::default();
    let passes = laid(facets, s, cutters, &mut notes, Stop::quiet(stop.flag()))?;
    let step = step_of(s, cutters);
    let passes: Vec<Pass> = in_order(passes, s, step)
        .into_iter()
        .map(|l| Pass { guide_ends: [s.between.is_some() && s.extension > 0.0 && !l.closed; 2], line: l.line, guide_only: l.at < 0.0 })
        .collect();
    let mut out = cut_passes(part, stack, cutters, &passes, &cut, stop)?;
    let at = out.moves.first().map_or([0.0; 3], |m| m.to);
    if notes.undercut && !out.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text == crate::flow::UNDERCUT_NOTE)) {
        out.findings.push(Finding { at, kind: FindingKind::note(crate::flow::UNDERCUT_NOTE, &[]) });
    }
    if notes.too_many {
        out.findings.push(Finding { at, kind: left_uncut(TOO_MANY_NOTE) });
    }
    if let Some(at) = notes.unjoined {
        out.findings.push(Finding { at, kind: left_uncut(UNJOINED_NOTE) });
    }
    if let Some(at) = notes.off {
        out.findings.push(Finding { at, kind: left_uncut(OFF_FACES_NOTE) });
    }
    if notes.coarse {
        out.findings.push(Finding { at, kind: FindingKind::note(COARSE_NOTE, &[]) });
    }
    if let Some((at, by)) = notes.wide {
        out.findings.push(Finding { at, kind: FindingKind::note(WIDE_NOTE, &[by, step]) });
    }
    if let Some((at, by)) = notes.gap {
        out.findings.push(Finding { at, kind: FindingKind::note(GAP_NOTE, &[by]) });
    }
    Ok(out)
}

/// Said once when there would be more passes than [`MAX_PASSES`].
pub const TOO_MANY_NOTE: &str =
    "the stepover is too small for the picked faces: the middle of them was left after the most passes one toolpath may have";
/// Said once when the passes from one curve to the other can't get to a picked face.
pub const UNJOINED_NOTE: &str = "a picked face doesn't join the two curves: it was left";
/// Said once when a picked edge of the start or end curve is on none of the picked faces.
pub const OFF_FACES_NOTE: &str = "an edge picked for Blend's start or end curve isn't on the picked faces: the passes don't follow it";
/// Said once when the faces are too much for one Blend to be measured as finely as it should.
pub const COARSE_NOTE: &str =
    "Too much area for one Blend at this stepover: the spacing where passes meet was only checked roughly. Split the faces between two toolpaths";
/// Said once where the passes stayed wider apart than asked.
pub const WIDE_NOTE: &str = "Blend's passes come {} apart here, more than the {} between passes asked for";
/// Said once where two picked faces nearly meet.
pub const GAP_NOTE: &str = "Two of the faces picked for Blend don't quite meet here (a gap of {}): the passes follow it as an edge";
