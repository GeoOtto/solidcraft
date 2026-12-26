//! 3D Blend finishing (Fusion's 3D Blend with "Offset Passes Using: Curve Selection"): passes that
//! run along one edge of the picked faces and turn evenly into the shape of the edge on the other
//! side, evenly spaced measured on the faces. Never in from the outline or out to it (George,
//! 2026-12-25: "i dont ever want inside to out or outside to in, i want one edge to the next").
//!
//! The two edges are picked, or worked out from the faces' outline ([`two_edges`]): a strip's or a
//! four-sided face's two long sides; a ring's two edges, the top one first; and on a round face with
//! one edge, two opposite quarters of it, so the passes go straight across.
//!
//! How far across a place is comes from distances marched from both edges over the picked faces' own
//! facets, joined where the faces meet, so a pass runs on from one face to the next. A pass is a line
//! of equal share of the way across. The spacing is then measured on the passes themselves, and
//! tightened where it came out wider than asked: the marched distance is close, not exact.
//!
//! With an extension, each pass's ends run straight on past the faces, in line with them, and where
//! Blend found the edges itself passes carry on past those two edges too. There they are only a guide
//! outside the faces: the tool keeps their height over open air and leaves them wherever the part is
//! in the way.
//!
//! From the lines on, everything is Flow's ([`crate::flow`]): the tool is set off along the
//! face's normal, stops where another face holds it off, is dropped, followed and checked.

use std::collections::{BTreeMap, BinaryHeap, HashMap, VecDeque};

use solidcraft_cam_model::{CutDirection, Finding, FindingKind};

use solidcraft_math::prelude::*;

use crate::flow::{Cutters, Flow, FlowAlong, OnFace, Pass, Planned, cross, cusp_spacing, cut_passes, dot, left_uncut, len, sub};
use crate::search::Surface;
use crate::stack::{Piece, Stack};
use crate::{Stop, SurfaceError};

type P3 = [f64; 3];

/// Most corners the picked faces' facets are split to.
const MAX_CORNERS: usize = 400_000;
/// How far in the first and last pass straight across a round face are, in passes: just near enough
/// to clean up its side, and not a dab at the very edge.
const HALF_IN: f64 = 0.45;
/// About how many corners even splitting aims for at most.
const EVEN_CORNERS: f64 = 50_000.0;
/// Most passes one Blend may have (as Flow's lines on one face).
pub const MAX_PASSES: usize = 20_000;
/// The first pass runs this share of a stepover in from the outline: exactly on it, it would run
/// along the facets' edges.
const FIRST: f64 = 1e-3;

/// A facet of a picked face, in the toolpath's frame: its corners (counter-clockwise seen from
/// outside) and the face's outward unit normal at each.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GuideFacet {
    pub face: usize,
    pub p: [P3; 3],
    pub n: [P3; 3],
}

/// Which of two picked curves is cut first.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BlendOrder {
    #[default]
    StartToEnd,
    EndToStart,
}

/// What a Blend finishing pass is asked for, in the toolpath's frame (mm).
#[derive(Clone, Debug, PartialEq)]
pub struct Blend {
    /// Most distance between neighbouring passes, measured on the faces.
    pub stepover: f64,
    /// A scallop height to leave instead of the stepover. Used with a round-ended cutter.
    pub cusp: Option<f64>,
    /// Two curves the passes run between, from the first to the second, each as lines of places
    /// along edges of the picked faces. `None`: Blend finds the two edges itself.
    pub between: Option<[Vec<Vec<P3>>; 2]>,
    /// How far past the faces the passes carry on, in line with them (0: not at all): each pass's
    /// ends, and past the two edges as well where Blend found those itself.
    pub extension: f64,
    /// Goes with `between`: on edges of its own finding, Blend starts at the first.
    pub order: BlendOrder,
    /// On edges of its own finding: between the other two edges instead, the strip's ends. A ring
    /// has no others.
    pub turned: bool,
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
/// The face of facets that close a hole in the picked faces: distances are marched over them, so the
/// passes run on straight past a hole, and nothing is laid on them.
const HOLE: u32 = u32::MAX;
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

    /// How long the outline `l` is all round.
    fn round(&self, l: &[u32]) -> f64 {
        (0..l.len()).map(|i| self.long((l[i], l[(i + 1) % l.len()]))).sum()
    }

    /// The middle of the outline `l`.
    fn middle(&self, l: &[u32]) -> P3 {
        let whole = self.round(l).max(f64::MIN_POSITIVE);
        (0..l.len()).fold([0.0; 3], |c, i| {
            let (a, b) = (l[i], l[(i + 1) % l.len()]);
            let h = 0.5 * self.long((a, b)) / whole;
            add(add(c, self.p[a as usize], h), self.p[b as usize], h)
        })
    }

    /// Which way the outline `l` faces, on the whole.
    fn facing(&self, l: &[u32]) -> Option<P3> {
        let c = self.middle(l);
        unit((0..l.len()).fold([0.0; 3], |n, i| {
            let (a, b) = (self.p[l[i] as usize], self.p[l[(i + 1) % l.len()] as usize]);
            add(n, cross(sub(a, c), sub(b, c)), 1.0)
        }))
    }

    /// Closes every hole in the faces but the outlines `but`, with facets from its middle.
    fn close(&mut self, holes: &[Vec<u32>], but: &[Vec<u32>]) {
        for l in holes.iter().filter(|l| !but.contains(l)) {
            let Some(up) = self.facing(l) else { continue };
            // The faces are on a hole's left, so it is gone round the other way from them.
            let up = up.map(|v| -v);
            let first = self.g.len() as u32;
            self.p.push(self.middle(l));
            for g in l.iter().copied().chain([self.p.len() as u32 - 1]) {
                self.g.push(g);
                self.n.push(up);
            }
            let n = l.len() as u32;
            for i in 0..n {
                self.t.push([first + (i + 1) % n, first + i, first + n]);
                self.face.push(HOLE);
            }
        }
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

/// How far each corner is from the corners `from`, themselves this far, in passes: marched outward over the facets, each
/// `slow` passes to the millimetre.
fn march(m: &Mesh, edges: &[((u32, u32), Sides)], from: &[(u32, f64)], slow: &[f64]) -> Vec<f64> {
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
    let mut d = vec![f64::INFINITY; m.p.len()];
    let mut heap = BinaryHeap::new();
    for &(g, at) in from {
        if d[g as usize] > at {
            d[g as usize] = at;
            heap.push(Next(at, g));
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

/// The facets each line at `at(k)` passes crosses, by k: a line then looks at its own few facets,
/// not at every one.
fn crossed(f: &Field, scale: f64, first: f64, most: usize) -> Vec<Vec<u32>> {
    let mut out: Vec<Vec<u32>> = vec![Vec::new(); most];
    for (i, t) in f.m.t.iter().enumerate().filter(|(i, _)| f.m.face.get(*i) != Some(&HOLE)) {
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

/// The faces marched.
struct Field {
    m: Mesh,
    d: Vec<f64>,
    /// Per corner, the most distance between passes there.
    apart: Vec<f64>,
    /// A place on a picked curve's edge that runs along none of the faces.
    off: Option<P3>,
    /// Whether the passes only go straight across: the outline has no two edges for them.
    across: bool,
    /// Where the outline nearly meets itself, before its holes were closed.
    gap: Option<(P3, f64)>,
    /// How far across the last pass is, in passes, if that is not all the way.
    end: Option<f64>,
}

fn done(m: Mesh, d: Vec<f64>, slow: &[f64]) -> Field {
    let mut apart = vec![f64::INFINITY; m.p.len()];
    for ((t, s), _) in m.t.iter().zip(slow).zip(&m.face).filter(|(_, f)| **f != HOLE) {
        for l in t {
            let a = &mut apart[m.g[*l as usize] as usize];
            *a = a.min(1.0 / s);
        }
    }
    Field { m, d, apart, off: None, across: false, end: None, gap: None }
}

/// The mesh's edges along the first edge the passes run between, and along the second.
type TwoEdges = [Vec<(u32, u32)>; 2];

/// A ring's two edges are this near each other at most, as a share of the shorter one's length, or
/// stand this far apart along the ring's axis, as a share of the way from one to the other: a washer
/// or a fillet round a boss, and not a plate with a hole in it.
const RING_WIDE: f64 = 0.2;
const RING_TALL: f64 = 0.3;
/// The least share of the outline each of the two edges is: a quarter on a round or square face.
const SIDE: f64 = 0.23;
/// How far two sides may bulge out together (radians) and still be edges to run along: a circle's
/// opposite quarters turn half a turn.
const ROUND: f64 = 1.8;
/// How sharp the outline turns where a side may end (radians), and how little it turns along a
/// straight one.
const TURNS: f64 = 0.35;
const STRAIGHT: f64 = 0.002;
/// About how many places round the outline a side may end at besides, and most corners tried.
const PLACES: usize = 48;

/// The outlines of joined faces for the passes to run between: a ring's two, or the longest alone.
/// Longest first.
fn outlines(m: &Mesh, edges: &[((u32, u32), Sides)]) -> Vec<Vec<u32>> {
    let mut loops = loops(m, edges);
    loops.sort_by(|a, b| m.round(b).total_cmp(&m.round(a)));
    let ring = match &loops[..] {
        [outer, inner, ..] => {
            let wide = 2.0 * m.area() / (m.round(outer) + m.round(inner));
            let tall = m.facing(outer).map_or(0.0, |n| dot(sub(m.middle(inner), m.middle(outer)), n).abs());
            wide < RING_WIDE * m.round(inner) || tall > RING_TALL * wide
        }
        _ => false,
    };
    loops.truncate(if ring { 2 } else { 1 });
    loops
}

/// The two edges of joined faces for the passes to run between (George, 2026-12-25: "i want one edge
/// to the next"), the higher first: a ring's two; else two opposite sides of the longest edge, so
/// that what is left between them, the strip's two ends, is short and turns right round (half a
/// turn each, corners and all: a square end, a round one, or a cut-off corner with it). A round face
/// leaves two quarters, and `true`: they curve too much to run along, so the passes go [`straight`]
/// across from one to the other. `turned`: the other two, which were left between them.
fn two_edges(m: &Mesh, edges: &[((u32, u32), Sides)], turned: bool) -> (TwoEdges, bool) {
    let whole = |l: &[u32]| (0..l.len()).map(|i| key(l[i], l[(i + 1) % l.len()])).collect::<Vec<_>>();
    let found = outlines(m, edges);
    let outer = match &found[..] {
        [] => {
            // Faces with no outline to go by: straight across, between the farthest two places along Y.
            let far = |out: f64| (0..m.p.len() as u32).max_by(|a, b| (out * m.p[*a as usize][1]).total_cmp(&(out * m.p[*b as usize][1])));
            return ([far(-1.0), far(1.0)].map(|g| g.map(|g| vec![(g, g)]).unwrap_or_default()), true);
        }
        [outer, inner, ..] => {
            let up = m.middle(inner)[2] > m.middle(outer)[2] + 1e-6;
            return (if up { [whole(inner), whole(outer)] } else { [whole(outer), whole(inner)] }, false);
        }
        [outer] => outer,
    };
    let run = |(from, to): (usize, usize)| {
        let n = outer.len();
        let count = (to + n - from) % n;
        if count == 0 {
            // The point of a wedge.
            return vec![(outer[from], outer[from])];
        }
        (0..count).map(|k| key(outer[(from + k) % n], outer[(from + k + 1) % n])).collect::<Vec<_>>()
    };
    let (mut a, mut b, round) = sides(m, outer);
    if turned {
        (a, b) = ((a.1, b.0), (b.1, a.0));
    }
    let height = |(from, to): (usize, usize)| {
        let n = outer.len();
        let count = (to + n - from) % n + 1;
        let sum = (0..count).fold([0.0; 3], |c, k| add(c, m.p[outer[(from + k) % n] as usize], 1.0));
        sum.map(|v| v / count as f64)
    };
    let (ha, hb) = (height(a), height(b));
    let first = if (ha[2] - hb[2]).abs() > 1e-3 { ha[2] > hb[2] } else { (ha[1], ha[0]) < (hb[1], hb[0]) };
    (if first { [run(a), run(b)] } else { [run(b), run(a)] }, round)
}

/// The outline as rounds of corners, the faces on the left.
fn loops(m: &Mesh, edges: &[((u32, u32), Sides)]) -> Vec<Vec<u32>> {
    let mut next: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (_, [(i, k), o]) in edges {
        if *o == NONE
            && let Some(t) = m.t.get(*i as usize)
        {
            let at = |k: usize| m.g[t[k % 3] as usize];
            next.entry(at(*k as usize)).or_default().push(at(*k as usize + 1));
        }
    }
    let mut out = Vec::new();
    while let Some(start) = next.keys().next().copied() {
        let mut round = vec![start];
        let mut at = start;
        while let Some(to) = next.get_mut(&at).and_then(Vec::pop) {
            if next.get(&at).is_some_and(Vec::is_empty) {
                next.remove(&at);
            }
            if to == start {
                break;
            }
            round.push(to);
            at = to;
        }
        if round.len() > 2 {
            out.push(round);
        }
    }
    out
}

/// Two opposite sides of the outline `l`, each from which of its corners to which, and whether they
/// bulge by more than [`ROUND`] together.
fn sides(m: &Mesh, l: &[u32]) -> ((usize, usize), (usize, usize), bool) {
    let n = l.len();
    let turn = turns(m, l);
    // Along the outline to each corner, and how far it has turned before it.
    let (mut s, mut t) = (vec![0.0; n + 1], vec![0.0; n + 1]);
    for i in 0..n {
        s[i + 1] = s[i] + m.long((l[i], l[(i + 1) % n]));
        t[i + 1] = t[i] + turn[i];
    }
    let whole = s[n].max(f64::MIN_POSITIVE);
    // On a dome the edge turns less than once round by itself; the dome does the rest, evenly.
    let rest = std::f64::consts::TAU - t[n];
    for (t, s) in t.iter_mut().zip(&s) {
        *t += rest * s / whole;
    }
    let mut tried: Vec<usize> = (0..PLACES).map(|k| s.partition_point(|v| *v < whole * k as f64 / PLACES as f64).min(n - 1)).collect();
    let mut sharp: Vec<usize> = (0..n).filter(|i| turn[*i].abs() > TURNS).collect();
    sharp.sort_by(|a, b| turn[*b].abs().total_cmp(&turn[*a].abs()).then(a.cmp(b)));
    tried.extend(sharp.into_iter().take(PLACES));
    // Where a straight run meets a round corner.
    let bends: Vec<usize> = (0..n).filter(|i| turn[*i].abs() > STRAIGHT).collect();
    let mut runs: Vec<(f64, usize, usize)> = (0..bends.len())
        .map(|k| (bends[k], bends[(k + 1) % bends.len()]))
        .map(|(a, b)| (if b > a { s[b] - s[a] } else { s[b] - s[a] + whole }, a, b))
        .filter(|r| r.0 > whole / PLACES as f64)
        .collect();
    runs.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    tried.extend(runs.iter().take(PLACES / 2).flat_map(|r| [r.1, r.2]));
    tried.sort_unstable();
    tried.dedup();
    // Every end there could be: its length, and how far it is off half a turn.
    let half = std::f64::consts::PI;
    let mut ends: Vec<(f64, f64, usize, usize)> = Vec::new();
    for &i in &tried {
        for &j in &tried {
            let (long, turned) = if i <= j { (s[j] - s[i], t[j + 1] - t[i]) } else { (s[j] - s[i] + whole, t[j + 1] - t[i] + t[n]) };
            if long <= (1.0 - 2.0 * SIDE) * whole {
                // Squared, so that on a round face the two ends come out alike.
                let off = turned / half - 1.0;
                ends.push((long / whole + 3.0 * off * off, long, i, j));
            }
        }
    }
    ends.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.2, a.3).cmp(&(b.2, b.3))));
    let on = |i: usize, j: usize| if j >= i { s[j] - s[i] } else { s[j] - s[i] + whole };
    let mut best: Option<(f64, [usize; 4])> = None;
    for (x, c) in ends.iter().enumerate() {
        if best.is_some_and(|b| 2.0 * c.0 >= b.0) {
            break;
        }
        for d in &ends[x + 1..] {
            if best.is_some_and(|b| c.0 + d.0 >= b.0) {
                break;
            }
            let (a, b) = (on(c.3, d.2), on(d.3, c.2));
            if a < SIDE * whole || b < SIDE * whole || (a + b + c.1 + d.1 - whole).abs() > 1e-6 * whole {
                continue;
            }
            // Between two as good, the passes that run along X.
            let w = sub(m.p[l[d.2] as usize], m.p[l[c.3] as usize]);
            let cost = c.0 + d.0 + 0.01 * w[1].abs() / len(w).max(f64::MIN_POSITIVE);
            if best.is_none_or(|b| cost < b.0) {
                best = Some((cost, [c.3, d.2, d.3, c.2]));
            }
        }
    }
    // An outline too ragged for that: opposite quarters by length.
    let quarter = |k: usize| s.partition_point(|v| *v < 0.25 * whole * k as f64).min(n - 1);
    let [a, b, c, d] = best.map_or_else(|| [0, 1, 2, 3].map(quarter), |b| b.1);
    let inside = |i: usize, j: usize| t[j] - t[i + 1] + if j > i { 0.0 } else { t[n] };
    ((a, b), (c, d), inside(a, b) + inside(c, d) > ROUND)
}

/// How far the outline `l` turns at each of its corners, on the faces: half a turn less the faces'
/// own angle there.
fn turns(m: &Mesh, l: &[u32]) -> Vec<f64> {
    let mut inside = vec![0.0; m.p.len()];
    for t in &m.t {
        let g = t.map(|l| m.g[l as usize] as usize);
        for k in 0..3 {
            let (o, a, b) = (m.p[g[k]], m.p[g[(k + 1) % 3]], m.p[g[(k + 2) % 3]]);
            let (u, v) = (sub(a, o), sub(b, o));
            inside[g[k]] += len(cross(u, v)).det_atan2(dot(u, v));
        }
    }
    l.iter().map(|g| std::f64::consts::PI - inside[*g as usize]).collect()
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

/// The edges of the mesh along each of the two picked `curves`, within `by`, and a place on a picked
/// edge that is along none.
fn picked(m: &Mesh, edges: &[((u32, u32), Sides)], curves: &[Vec<Vec<P3>>; 2], by: f64) -> Result<(TwoEdges, Option<P3>), SurfaceError> {
    let mut off = None;
    let mut sides = |curve: &[Vec<P3>], which| {
        let mut all = Vec::new();
        for line in curve {
            let found = along(m, edges, line, by);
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
    Ok(([start, end], off))
}

/// How far from the first edge to the second each corner is, in passes: as many as the widest
/// place between them needs, so no two passes are more than one apart there.
fn between(m: Mesh, edges: &[((u32, u32), Sides)], slow: &[f64], [start, end]: &TwoEdges) -> Field {
    let far = |from: &[(u32, u32)]| {
        let corners: Vec<(u32, f64)> = from.iter().flat_map(|e| [(e.0, 0.0), (e.1, 0.0)]).collect();
        march(&m, edges, &corners, slow)
    };
    let (a, b) = (far(start), far(end));
    let most = a.iter().zip(&b).map(|(a, b)| a + b).filter(|l| l.is_finite()).fold(0.0, f64::max);
    let d = a
        .iter()
        .zip(&b)
        .map(|(a, b)| match a + b {
            // Not joined to both edges.
            l if !l.is_finite() => f64::INFINITY,
            l if l > 0.0 => most * (a / l),
            _ => 0.0,
        })
        .collect();
    done(m, d, slow)
}

/// A place on each of two sides, across from each other: the farthest of each along X or Y, so that
/// on a round face the passes run square with the axes; else their middles.
fn opposite(m: &Mesh, sides: &TwoEdges) -> [u32; 2] {
    let middle = |side: &[(u32, u32)]| -> u32 {
        let whole: f64 = side.iter().map(|e| m.long(*e)).sum();
        let mut on = 0.0;
        for e in side {
            on += m.long(*e);
            if on >= 0.5 * whole {
                return e.0;
            }
        }
        0
    };
    let mid = [middle(&sides[0]), middle(&sides[1])];
    let at = |g: u32| m.p.get(g as usize).copied().unwrap_or_default();
    let way = sub(at(mid[1]), at(mid[0]));
    let k = usize::from(way[1].abs() >= way[0].abs());
    let out = [-way[k].signum(), way[k].signum()];
    let far = [0, 1].map(|i| {
        let side = &sides[i];
        let best = (0..side.len()).max_by(|a, b| (out[i] * at(side[*a].0)[k]).total_cmp(&(out[i] * at(side[*b].0)[k])));
        // At an end of the side the outline only goes on past it.
        best.filter(|b| *b > side.len() / 8 && *b < side.len() - side.len() / 8).map(|b| side[b].0)
    });
    if let [Some(a), Some(b)] = far { [a, b] } else { mid }
}

/// Straight across a round face, from side to side: how far each corner is from the straight line
/// midway between two opposite places of `sides`, the first side's first pass nearly half a pass in from the
/// farthest place on it. Every pass is the same distance on from the last, all along.
fn straight(m: Mesh, edges: &[((u32, u32), Sides)], slow: &[f64], sides: &TwoEdges) -> Field {
    let [a, b] = opposite(&m, sides).map(|g| march(&m, edges, &[(g, 0.0)], slow));
    let which: Vec<f64> = a.iter().zip(&b).map(|(a, b)| if a.is_finite() && b.is_finite() { a - b } else { 0.0 }).collect();
    // How far the corners by the line are from it.
    let mut by: Vec<(u32, f64)> = Vec::new();
    for (t, slow) in m.t.iter().zip(slow) {
        let g = t.map(|l| m.g[l as usize]);
        let mut cut: Vec<P3> = Vec::new();
        for k in 0..3 {
            let (i, j) = key(g[k], g[(k + 1) % 3]);
            let (u, v) = (which[i as usize], which[j as usize]);
            if (u < 0.0) != (v < 0.0) {
                cut.push(add(m.p[i as usize], sub(m.p[j as usize], m.p[i as usize]), u / (u - v)));
            }
        }
        if let [p, q] = cut[..] {
            for g in g {
                let (e, c) = (sub(q, p), sub(m.p[g as usize], p));
                let t = (dot(c, e) / dot(e, e).max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
                by.push((g, slow * len(add(c, e, -t))));
            }
        }
    }
    let far = march(&m, edges, &by, slow);
    let most = |first: bool| far.iter().zip(&which).filter(|(d, w)| d.is_finite() && (**w < 0.0) == first).map(|(d, _)| *d).fold(0.0, f64::max);
    let (before, after) = (most(true) - HALF_IN, most(false) - HALF_IN);
    let d = far.iter().zip(&which).map(|(d, w)| if *w < 0.0 { before - d } else { before + d }).collect();
    Field { across: true, end: Some(before + after), ..done(m, d, slow) }
}

/// `spacing(face, k)`: the most distance between passes where that face bulges by `k` (1/mm).
fn field(facets: &[GuideFacet], s: &Blend, spacing: &dyn Fn(usize, f64) -> f64, step: f64, stop: Stop) -> Result<Field, SurfaceError> {
    let mut m = Mesh::new(facets);
    let gap = gap(&m, 2.0 * s.tolerance);
    let edges = m.edges();
    let mut keep = outlines(&m, &edges);
    if let Some(curves) = &s.between {
        // A hole one of the picked edges runs round is an edge of the passes.
        keep = loops(&m, &edges);
        let longest = keep.iter().map(|l| m.round(l)).fold(0.0, f64::max);
        let on: std::collections::HashSet<_> = curves.iter().flatten().flat_map(|line| along(&m, &edges, line, 2.0 * s.tolerance)).collect();
        keep.retain(|l| m.round(l) >= longest || (0..l.len()).any(|i| on.contains(&key(l[i], l[(i + 1) % l.len()]))));
    }
    m.close(&loops(&m, &edges), &keep);
    let h = step.max(0.25).max((2.3 * m.area() / EVEN_CORNERS).sqrt());
    m.even(h, stop)?;
    let edges = m.edges();
    let slow = |m: &Mesh| -> Vec<f64> {
        m.t.iter()
            .zip(&m.face)
            .map(|(t, face)| {
                if *face == HOLE {
                    return 1.0 / step.max(1e-9);
                }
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
            .collect()
    };
    let Some(curves) = &s.between else {
        let (two, round) = two_edges(&m, &edges, s.turned);
        let f = if round {
            // Passes meet the edge at a slant here: it is looked at twice as finely.
            let rim: Vec<bool> = edges.iter().map(|(_, s)| s[1] == NONE).collect();
            m.split(&edges, &rim);
            let edges = m.edges();
            let slow = slow(&m);
            straight(m, &edges, &slow, &two)
        } else {
            let slow = slow(&m);
            between(m, &edges, &slow, &two)
        };
        return Ok(Field { gap, ..f });
    };
    let (two, off) = picked(&m, &edges, curves, 2.0 * s.tolerance)?;
    let slow = slow(&m);
    Ok(Field { off, gap, ..between(m, &edges, &slow, &two) })
}

/// How much farther than half a pass from any pass a place on the very edge of a round face may be,
/// between the ends of two passes that meet the edge at a slant: as much as the square corners of
/// passes that step in were let be, so the edge isn't dabbed at between every two.
const SLANT: f64 = 1.2;

/// Per corner, how far it is from the nearest of `lines`, as a share of the most allowed: half the
/// distance between passes there. With the worst.
fn left(f: &Field, lines: &[Laid], widest: f64) -> Result<(Vec<f64>, f64, P3), SurfaceError> {
    let near = Near::new(lines.iter().map(|l| l.line.as_slice()), 1.5 * widest);
    let share: Vec<f64> = solidcraft_cam_par::try_map(f.m.p.len(), |g| {
        let (d, a) = (f.d[g], f.apart[g]);
        if !d.is_finite() || !a.is_finite() {
            return Ok::<f64, SurfaceError>(0.0);
        }
        // Out of the search's reach: farther than any pass is wide.
        Ok(near.to(f.m.p[g]).unwrap_or(1.5 * widest) / (0.5 * a))
    })?;
    let (mut worst, mut at) = (0.0, [0.0; 3]);
    for (s, p) in share.iter().zip(&f.m.p) {
        if *s > worst {
            (worst, at) = (*s, *p);
        }
    }
    Ok((share, worst, at))
}

/// The facets a short pass half way between two others is wanted on: where moving all the passes
/// closer ran out before every place was near enough to one (Vera, 2026-12-22). Such a place is less
/// than half a pass from the line half way.
fn wanting(f: &Field, share: &[f64], let_be: f64, scale: f64, half: &[Vec<u32>]) -> Result<Vec<(usize, Vec<u32>)>, SurfaceError> {
    let band = |g: usize| (f.d[g] * scale).max(0.0).floor() as usize;
    let mut wide: f64 = 0.0;
    let mut places: BTreeMap<usize, Vec<(P3, f64)>> = BTreeMap::new();
    for (g, s) in share.iter().enumerate() {
        if *s > let_be {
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

/// A pass as laid: its places, whether it closes on itself, how far across it is (in passes), and
/// whether it runs beside the faces, past one of the two edges.
struct Laid {
    at: f64,
    past: bool,
    line: Vec<OnFace>,
    closed: bool,
    /// Which of its ends, first and last, run on past the faces.
    ran: [bool; 2],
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

/// The passes from the one edge to the other.
fn laid(facets: &[GuideFacet], s: &Blend, cutters: &Cutters, notes: &mut Notes, stop: Stop) -> Result<Vec<Laid>, SurfaceError> {
    let spacing = |face: usize, k: f64| spacing_of(s, cutters.of(face), k);
    let step = step_of(s, cutters);
    let f = field(facets, s, &spacing, step, stop)?;
    notes.coarse |= f.m.p.len() >= MAX_CORNERS;
    notes.unjoined = notes.unjoined.or(f.d.iter().zip(&f.m.p).find(|(d, _)| !d.is_finite()).map(|(_, p)| *p));
    notes.off = notes.off.or(f.off);
    if notes.gap.is_none() {
        notes.gap = f.gap.or(gap(&f.m, 2.0 * s.tolerance));
    }
    let widest = f.apart.iter().copied().filter(|a| a.is_finite()).fold(0.0, f64::max);
    let end = f.end.unwrap_or_else(|| f.d.iter().copied().filter(|v| v.is_finite()).fold(0.0, f64::max)).max(2.0 * FIRST);
    let mut scale = 1.0;
    let mut out: Vec<Laid> = Vec::new();
    let flag = stop.flag();
    let lay = |scale: f64, at: &[(f64, &[u32])], out: &mut Vec<Laid>| -> Result<(), SurfaceError> {
        let made = solidcraft_cam_par::try_map(at.len(), |i| {
            Stop::quiet(flag).check()?;
            let (at, on) = at[i];
            let level = if at == 0.0 { FIRST } else { (at / scale).min(end - FIRST) };
            Ok::<_, SurfaceError>(
                lines(&f.m, &f.d, level, on)
                    .into_iter()
                    .map(|(line, closed)| Laid { at, past: false, line, closed, ran: [false; 2] })
                    .collect::<Vec<_>>(),
            )
        })?;
        out.extend(made.into_iter().flatten());
        Ok(())
    };
    let let_be = if f.across { SLANT } else { 1.0 };
    let mut too_many = false;
    for round in 0..4 {
        stop.check()?;
        out.clear();
        if end > 0.0 {
            // A whole number of passes from one edge to the other, the last one on it.
            scale = (end * scale - 1e-9).ceil().max(1.0) / end;
        }
        let top = end * scale;
        too_many = top >= MAX_PASSES as f64;
        let count = ((top + 1e-9) as usize).min(MAX_PASSES) + 1;
        let whole = crossed(&f, scale, 0.0, count);
        lay(scale, &whole.iter().enumerate().map(|(k, on)| (k as f64, on.as_slice())).collect::<Vec<_>>(), &mut out)?;
        // Measured on the passes as laid, at every place: the marched distance is not trusted.
        let (share, mut worst, mut at) = left(&f, &out, widest)?;
        // The passes are kept whole, and all moved closer, unless that ran out. Straight across, only
        // places on the very edge between the ends of two passes can want: they get short ones.
        if worst > let_be && (f.across || round == 3) {
            let short = wanting(&f, &share, let_be, scale, &crossed(&f, scale, 0.5, count))?;
            lay(scale, &short.iter().map(|(k, on)| (*k as f64 + 0.5, on.as_slice())).collect::<Vec<_>>(), &mut out)?;
            out.sort_by(|a, b| a.at.total_cmp(&b.at));
            (_, worst, at) = left(&f, &out, widest)?;
        }
        if worst <= let_be + 0.005 {
            break;
        }
        if round == 3 {
            notes.wide = notes.wide.or(Some((at, worst * step)));
            break;
        }
        scale *= worst.min(1.2);
    }
    notes.too_many |= too_many;
    let ended = if f.across { Vec::new() } else { thin_out(&f, end * scale, &mut out)? };
    if s.extension > 0.0 {
        if s.between.is_none() && !f.across {
            beside(&f, s, step, end, &mut out, stop)?;
        }
        for l in out.iter_mut().filter(|l| !l.closed) {
            l.ran = run_on(&mut l.line, s.extension, &|p| !ended.contains(&p));
        }
    }
    Ok(out)
}

/// Passes nearer to the next than this share of the distance asked for are let end.
const BUNCHED: f64 = 0.25;

/// Where the faces narrow, passes laid for the widest place bunch up and only rub: every other one
/// ends there, every other one of those left where they are still too near, and so on. Those left are
/// never more than about half the distance asked for apart. The two on the edges stay whole. Gives
/// the places where passes were ended.
fn thin_out(f: &Field, last: f64, out: &mut Vec<Laid>) -> Result<Vec<P3>, SurfaceError> {
    let near_by = BUNCHED * f.apart.iter().copied().fold(f64::INFINITY, f64::min);
    let widest = f.apart.iter().copied().filter(|a| a.is_finite()).fold(0.0, f64::max);
    let mut ended = Vec::new();
    let mut every = 2.0;
    while near_by.is_finite() && every <= last {
        let on = |l: &Laid, every: f64| l.at % every < 1e-9 || l.at >= last - 1e-6;
        // Only whole passes: a short one stands where it is wanted.
        let near = Near::new(out.iter().filter(|l| on(l, every)).map(|l| l.line.as_slice()), widest);
        let keeps: Vec<Vec<bool>> = solidcraft_cam_par::try_map(out.len(), |i| {
            let l = &out[i];
            Ok::<_, SurfaceError>(if on(l, every) || !on(l, 0.5 * every) {
                Vec::new()
            } else {
                l.line.iter().map(|p| near.to(p.p).is_none_or(|d| d >= near_by)).collect()
            })
        })?;
        let mut made = Vec::with_capacity(out.len());
        let before = ended.len();
        for (l, keep) in std::mem::take(out).into_iter().zip(keeps) {
            if keep.iter().all(|k| *k) {
                made.push(l);
                continue;
            }
            // One that closes is opened where it is let go.
            let (mut line, mut keep) = (l.line, keep);
            if l.closed
                && let Some(gone) = keep.iter().position(|k| !k)
            {
                line.rotate_left(gone);
                keep.rotate_left(gone);
            }
            let n = line.len();
            let mut i = 0;
            while i < n {
                let run = keep[i..].iter().take_while(|k| **k).count();
                if run > 1 {
                    if i > 0 {
                        ended.push(line[i].p);
                    }
                    if i + run < n || l.closed {
                        ended.push(line[i + run - 1].p);
                    }
                    made.push(Laid { line: line[i..i + run].to_vec(), closed: false, ..l });
                }
                i += run + 1;
            }
        }
        *out = made;
        if ended.len() == before {
            break;
        }
        every *= 2.0;
    }
    Ok(ended)
}

/// The passes past the two edges, out to the extension, straight on in line with the faces.
fn beside(f: &Field, s: &Blend, step: f64, end: f64, out: &mut Vec<Laid>, stop: Stop) -> Result<(), SurfaceError> {
    let all: Vec<u32> = (0..).zip(&f.m.face).filter(|(_, face)| **face != HOLE).map(|(i, _)| i).collect();
    let first = lines(&f.m, &f.d, FIRST, &all);
    // The faces are on the left of the first edge's line, and to be on the left of the last's.
    let mut last = lines(&f.m, &f.d, end - FIRST, &all);
    last.iter_mut().for_each(|l| l.0.reverse());
    let near = Near::new(first.iter().chain(&last).map(|l| l.0.as_slice()), 1.01 * s.extension);
    let count = ((s.extension / step - 1e-6).ceil().max(1.0) as usize).min(MAX_PASSES);
    let top = out.last().map_or(0.0, |l| l.at);
    for k in 1..=count {
        stop.check()?;
        let by = s.extension * k as f64 / count as f64 + FIRST * step;
        for (edge, back) in [(&first, false), (&last, true)] {
            for (mut line, closed) in extended(edge, &near, by, 0.25 * s.tolerance) {
                if back {
                    line.reverse();
                }
                out.push(Laid { at: if back { top + k as f64 } else { -(k as f64) }, past: true, line, closed, ran: [true; 2] });
            }
        }
    }
    out.sort_by(|a, b| a.at.total_cmp(&b.at));
    Ok(())
}

/// The picked faces' facets by which are joined: Blend finds each its own two edges.
fn islands(facets: &[GuideFacet]) -> Vec<Vec<GuideFacet>> {
    let facets: Vec<GuideFacet> = facets.iter().filter(|f| !away(f)).copied().collect();
    let mut places: HashMap<[u64; 3], usize> = HashMap::new();
    let mut of: Vec<usize> = (0..facets.len()).collect();
    fn root(of: &mut [usize], mut i: usize) -> usize {
        while of[i] != i {
            of[i] = of[of[i]];
            i = of[i];
        }
        i
    }
    // Joined along an edge: faces that touch at a corner alone are two.
    let bits = |p: P3| p.map(|v| (v + 0.0).to_bits());
    let mut at = |p: P3| {
        let next = places.len();
        *places.entry(bits(p)).or_insert(next)
    };
    let mut seen: HashMap<(usize, usize), usize> = HashMap::new();
    for (i, f) in facets.iter().enumerate() {
        let c = f.p.map(&mut at);
        for k in 0..3 {
            let (a, b) = (c[k], c[(k + 1) % 3]);
            if a == b {
                continue;
            }
            let other = *seen.entry((a.min(b), a.max(b))).or_insert(i);
            let (x, y) = (root(&mut of, i), root(&mut of, other));
            // To the lower, so the islands come in the facets' own order.
            of[x.max(y)] = x.min(y);
        }
    }
    let mut out: BTreeMap<usize, Vec<GuideFacet>> = BTreeMap::new();
    for (i, f) in facets.iter().enumerate() {
        out.entry(root(&mut of, i)).or_default().push(*f);
    }
    out.into_values().collect()
}

/// The passes over all the picked faces: between the picked curves, or on each island of joined
/// faces from one of its edges to the other.
fn all_laid(facets: &[GuideFacet], s: &Blend, cutters: &Cutters, notes: &mut Notes, stop: Stop) -> Result<Vec<Laid>, SurfaceError> {
    notes.undercut = facets.iter().any(away);
    if s.between.is_some() {
        return laid(facets, s, cutters, notes, stop);
    }
    let islands = islands(facets);
    if islands.len() > 1 {
        // Two that nearly meet: looked for before they are taken apart.
        let mut m = Mesh::new(facets);
        m.even(step_of(s, cutters).max(0.25).max((2.3 * m.area() / EVEN_CORNERS).sqrt()), stop)?;
        notes.gap = gap(&m, 2.0 * s.tolerance);
    }
    let mut out = Vec::new();
    for island in &islands {
        stop.check()?;
        out.append(&mut laid(island, s, cutters, notes, stop)?);
    }
    Ok(out)
}

/// The passes Blend lays on the faces, as places on them and whether each closes on itself, the
/// one edge's first. For checking the spacing.
pub fn lines_of(facets: &[GuideFacet], s: &Blend, cutters: &Cutters) -> Vec<(Vec<P3>, bool)> {
    all_laid(facets, s, cutters, &mut Notes::default(), Stop::NEVER)
        .unwrap_or_default()
        .into_iter()
        .map(|l| (l.line.into_iter().map(|p| p.p).collect(), l.closed))
        .collect()
}

/// The passes in cutting order, each turned the way it is cut and started nearest the last one's
/// end: from one pass on to the nearest a step further on, so one island is finished before the next.
fn in_order(mut laid: Vec<Laid>, s: &Blend, step: f64) -> Vec<Laid> {
    let to_come_left = s.between.is_none() || s.order == BlendOrder::StartToEnd;
    if !to_come_left {
        laid.reverse();
    }
    // As laid the second edge is on the left. Climb cutting has the metal still to come on the right.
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
            l.ran.reverse();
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

/// Blend passes over `part` with `stack`, from one edge of the faces `facets` are of to the other;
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
    let passes = all_laid(facets, s, cutters, &mut notes, Stop::quiet(stop.flag()))?;
    let step = step_of(s, cutters);
    let passes: Vec<Pass> = in_order(passes, s, step).into_iter().map(|l| Pass { guide_ends: l.ran, line: l.line, guide_only: l.past }).collect();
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
    "the stepover is too small for the picked faces: the rest of them was left after the most passes one toolpath may have";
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
