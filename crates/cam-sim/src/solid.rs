//! A stock as a closed triangle mesh, for turning into a solid body (`cam.stock.to_body`,
//! `cam-plan/Plan - Stock to a solid body (2026-12-06).md`).
//!
//! Each column's material intervals are boxes over its cell. The mesh is their outside: tops and
//! bottoms, and the walls between neighbouring columns where one has material the other has
//! not. Faces of one kind in one plane are merged into rectangles, so a flat floor is one
//! rectangle, not one per column. Every rectangle is triangulated over its corners and every
//! other rectangle's corner lying on its edges, so two faces meeting along an edge split it at
//! the same points: no gaps and no T-junctions. The mesh is exactly the dexel solid (same volume,
//! same bounds); what it means for the real stock is the caller's to say (a grown copy,
//! [`crate::snapshot_growth`], holds the real stock with room to spare).

use std::collections::HashMap as StdHashMap;
use std::hash::{BuildHasherDefault, Hasher};

use serde::{Deserialize, Serialize};
use solidcraft_math::{Rigid3, Vec3};

use crate::{DexelStock, SimError};

/// The maps the mesh is built with, keyed by grid numbers and height bits only: hashed with a
/// plain multiply-and-rotate rather than the default keyed hash, which took most of the time of
/// meshing a stock (its order is the same on every run, so the mesh is too).
type HashMap<K, V> = StdHashMap<K, V, BuildHasherDefault<GridHasher>>;

/// See [`HashMap`]: one word of state, each number folded in by a rotate, an exclusive or and a
/// multiply by an odd constant.
#[derive(Clone, Copy, Debug, Default)]
struct GridHasher(u64);

impl GridHasher {
    fn add(&mut self, n: u64) {
        self.0 = (self.0.rotate_left(5) ^ n).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for GridHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.add(u64::from(b));
        }
    }
    fn write_u8(&mut self, n: u8) {
        self.add(u64::from(n));
    }
    fn write_u32(&mut self, n: u32) {
        self.add(u64::from(n));
    }
    fn write_u64(&mut self, n: u64) {
        self.add(n);
    }
}

/// A closed triangle mesh: triangles counter-clockwise seen from outside, sharing their vertices.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ClosedMesh {
    pub positions: Vec<[f64; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// The solid touches itself along an edge (two blocks meeting only at an edge, or diagonally
    /// across a corner), so some edges have four triangles; a mesh-to-solid conversion has to
    /// repair those.
    pub self_touching: bool,
}

impl ClosedMesh {
    /// How many triangles it takes to draw.
    #[must_use]
    pub fn drawn_size(&self) -> usize {
        self.triangles.len()
    }

    /// The mesh moved by `frame`.
    #[must_use]
    pub fn moved(mut self, frame: &Rigid3) -> ClosedMesh {
        for p in &mut self.positions {
            let q = frame.point(Vec3::new(p[0], p[1], p[2]));
            *p = [q.x, q.y, q.z];
        }
        self
    }

    /// The volume it encloses, mm³ (the divergence theorem over its triangles).
    #[must_use]
    pub fn volume(&self) -> f64 {
        let at = |k: u32| self.positions.get(k as usize).copied().unwrap_or([0.0; 3]);
        self.triangles
            .iter()
            .map(|t| {
                let (a, b, c) = (at(t[0]), at(t[1]), at(t[2]));
                a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0]) + a[2] * (b[0] * c[1] - b[1] * c[0])
            })
            .sum::<f64>()
            / 6.0
    }
}

/// A lattice point: the column corner (I, J) at height z. Corner I stands at the left edge of
/// column I (column I − 1's right edge).
#[derive(Clone, Copy, PartialEq)]
struct Corner {
    i: u32,
    j: u32,
    z: f64,
}

fn bits(z: f64) -> u64 {
    // −0 and +0 are the same height.
    if z == 0.0 { 0 } else { z.to_bits() }
}

/// The corners of every face, by the line they lie on, to split each face's edges where another
/// face's corner lies on them.
#[derive(Default)]
struct Lines {
    along_x: HashMap<(u32, u64), Vec<u32>>,
    along_y: HashMap<(u32, u64), Vec<u32>>,
    along_z: HashMap<(u32, u32), Vec<f64>>,
}

impl Lines {
    fn add(&mut self, c: Corner) {
        self.along_x.entry((c.j, bits(c.z))).or_default().push(c.i);
        self.along_y.entry((c.i, bits(c.z))).or_default().push(c.j);
        self.along_z.entry((c.i, c.j)).or_default().push(c.z);
    }

    fn sort(&mut self) {
        for v in self.along_x.values_mut().chain(self.along_y.values_mut()) {
            v.sort_unstable();
            v.dedup();
        }
        for v in self.along_z.values_mut() {
            v.sort_by(f64::total_cmp);
            v.dedup_by(|a, b| bits(*a) == bits(*b));
        }
    }

    /// The corners strictly between `a` and `b` (which differ in one of I, J, z), from `a`.
    fn between(&self, a: Corner, b: Corner, out: &mut Vec<Corner>) {
        if a.i != b.i {
            let (lo, hi) = (a.i.min(b.i), a.i.max(b.i));
            let Some(v) = self.along_x.get(&(a.j, bits(a.z))) else { return };
            let start = out.len();
            let inside = v.get(v.partition_point(|&i| i <= lo)..v.partition_point(|&i| i < hi)).unwrap_or(&[]);
            out.extend(inside.iter().map(|&i| Corner { i, ..a }));
            if b.i < a.i {
                out[start..].reverse();
            }
        } else if a.j != b.j {
            let (lo, hi) = (a.j.min(b.j), a.j.max(b.j));
            let Some(v) = self.along_y.get(&(a.i, bits(a.z))) else { return };
            let start = out.len();
            let inside = v.get(v.partition_point(|&j| j <= lo)..v.partition_point(|&j| j < hi)).unwrap_or(&[]);
            out.extend(inside.iter().map(|&j| Corner { j, ..a }));
            if b.j < a.j {
                out[start..].reverse();
            }
        } else {
            let (lo, hi) = if a.z < b.z { (a.z, b.z) } else { (b.z, a.z) };
            let Some(v) = self.along_z.get(&(a.i, a.j)) else { return };
            let start = out.len();
            // Sorted by `total_cmp` with no NaN (heights), so both tests split it in two.
            let inside = v.get(v.partition_point(|&z| z <= lo)..v.partition_point(|&z| z < hi)).unwrap_or(&[]);
            out.extend(inside.iter().map(|&z| Corner { z, ..a }));
            if b.z < a.z {
                out[start..].reverse();
            }
        }
    }
}

/// `a` less `b`, both sorted disjoint intervals.
fn difference(a: &[(f64, f64)], b: &[(f64, f64)], out: &mut Vec<(f64, f64)>) {
    out.clear();
    for &(lo, hi) in a {
        let mut from = lo;
        for &(c, d) in b {
            if d <= from || c >= hi {
                continue;
            }
            if c > from {
                out.push((from, c));
            }
            from = from.max(d);
            if from >= hi {
                break;
            }
        }
        if from < hi {
            out.push((from, hi));
        }
    }
}

/// Merges cells (row, col), sorted by row then col, into rectangles (col0, col1, row0, row1),
/// inclusive: runs along each row, then runs of the same span in rows one after another.
fn rectangles(cells: &[(u32, u32)]) -> Vec<(u32, u32, u32, u32)> {
    let mut out = Vec::new();
    // Open rectangles by their column span: (first row, last row).
    let mut open: HashMap<(u32, u32), (u32, u32)> = HashMap::default();
    let mut k = 0;
    while k < cells.len() {
        let row = cells[k].0;
        let mut runs = Vec::new();
        while k < cells.len() && cells[k].0 == row {
            let c0 = cells[k].1;
            let mut c1 = c0;
            k += 1;
            while k < cells.len() && cells[k].0 == row && cells[k].1 == c1 + 1 {
                c1 += 1;
                k += 1;
            }
            runs.push((c0, c1));
        }
        let mut next: HashMap<(u32, u32), (u32, u32)> = HashMap::default();
        for span in runs {
            match open.remove(&span) {
                Some((r0, last)) if last + 1 == row => {
                    next.insert(span, (r0, row));
                }
                Some((r0, last)) => {
                    out.push((span.0, span.1, r0, last));
                    next.insert(span, (row, row));
                }
                None => {
                    next.insert(span, (row, row));
                }
            }
        }
        for (span, (r0, last)) in open.drain() {
            out.push((span.0, span.1, r0, last));
        }
        open = next;
    }
    for (span, (r0, last)) in open {
        out.push((span.0, span.1, r0, last));
    }
    out.sort_unstable();
    out
}

/// [`rectangles`] of `cells` (row, col), those `apart` names each on its own.
fn rectangles_apart(mut cells: Vec<(u32, u32)>, apart: impl Fn(u32, u32) -> bool) -> Vec<(u32, u32, u32, u32)> {
    let mut alone = Vec::new();
    cells.retain(|&(row, col)| {
        let own = apart(row, col);
        if own {
            alone.push((col, col, row, row));
        }
        !own
    });
    let mut out = rectangles(&cells);
    out.extend(alone);
    out
}

/// A cell at which a stock of `triangles` at `cell` comes to at most `max` triangles. Walls grow
/// as 1/cell and 3D-finished floors as 1/cell², so scaling the cell by the whole ratio is enough
/// for both; rounded up to the next hundredth of a millimetre.
#[must_use]
pub fn coarser_cell(cell: f64, triangles: usize, max: usize) -> f64 {
    let ratio = (triangles as f64 / max.max(1) as f64).max(1.0);
    (cell * ratio * 100.0).ceil() / 100.0
}

/// The parts of `[z0, z1]` where both of `solid` have material and neither of `open` has.
fn both_and_neither(solid: [&[(f64, f64)]; 2], open: [&[(f64, f64)]; 2], out: &mut Vec<(f64, f64)>) {
    out.clear();
    for &(a0, a1) in solid[0] {
        for &(b0, b1) in solid[1] {
            let (z0, z1) = (a0.max(b0), a1.min(b1));
            if z0 >= z1 {
                continue;
            }
            // What is left of it between the open columns' material.
            let mut at = z0;
            let mut cuts: Vec<(f64, f64)> = open.iter().flat_map(|c| c.iter()).copied().filter(|&(lo, hi)| hi > z0 && lo < z1).collect();
            cuts.sort_unstable_by(|p, q| p.0.total_cmp(&q.0));
            for (lo, hi) in cuts {
                if lo > at {
                    out.push((at, lo));
                }
                at = at.max(hi);
            }
            if at < z1 {
                out.push((at, z1));
            }
        }
    }
}

/// The steps the heights of a stock made ready to be a solid are rounded to, to a cell.
const HEIGHT_STEPS: f64 = 4.0;

/// The most rounds [`DexelStock::joined_where_it_touches`] takes: each only adds material beside
/// what the one before added, and a real stock is done in a few.
const MAX_JOIN_ROUNDS: usize = 64;

/// Material no thicker than this is a last digit's difference between two heights, mm.
const NO_MATERIAL: f64 = 1e-6;

impl DexelStock {
    /// A copy without the pieces of columns that have none of `real`'s material within `reach` mm,
    /// in any direction. For a stock whose cuts were made with the flutes shrunk all round: two
    /// levels a flute length apart leave a flat skin between them that way, far from any stock.
    /// Where `real` holds all the real material, whatever is that near to it stays.
    #[must_use]
    pub fn without_what_is_far_from(&self, real: &DexelStock, reach: f64) -> DexelStock {
        let mut out = self.clone();
        let (nx, ny) = real.dims();
        let (x0, y0) = real.center(0, 0);
        let cell = real.cell();
        // The first and last of `real`'s columns within reach of `at`, along a side of `n`.
        let near = |at: f64, first: f64, n: usize| {
            let index = |v: f64| ((v - first) / cell).clamp(0.0, n.saturating_sub(1) as f64) as usize;
            (index(at - reach), index(at + reach + cell))
        };
        let meets = |i: usize, j: usize, (lo, hi): (f64, f64)| {
            real.column(i, j).iter().any(|&(a, b)| b - a > NO_MATERIAL && a <= hi + reach && b >= lo - reach)
        };
        for j in 0..self.dims().1 {
            for i in 0..self.dims().0 {
                let (x, y) = self.center(i, j);
                let nearest = |at: f64, first: f64, n: usize| ((at - first) / cell).round().clamp(0.0, n.saturating_sub(1) as f64) as usize;
                let own = (nearest(x, x0, nx), nearest(y, y0, ny));
                let within = |p: usize, q: usize| {
                    let (a, b) = real.center(p, q);
                    (a - x).hypot(b - y) <= reach
                };
                let stays = |span: (f64, f64)| {
                    // Nearly every column has its own real stock right beside it.
                    if within(own.0, own.1) && meets(own.0, own.1, span) {
                        return true;
                    }
                    let ((p0, p1), (q0, q1)) = (near(x, x0, nx), near(y, y0, ny));
                    (q0..=q1).any(|q| (p0..=p1).any(|p| within(p, q) && meets(p, q, span)))
                };
                out.keep_spans(i, j, stays);
            }
        }
        out
    }

    /// A copy with a little material added wherever the stock only touches itself along an edge,
    /// so that its mesh ([`Self::solid_mesh`]) has two triangles at every edge, as a solid body
    /// needs. A sloping or rounded surface has such places all over it: two columns that meet
    /// only at a corner, or one whose material ends at the very height its neighbour's starts.
    /// The first is filled by the column beside them, the second by a step at most a cell high, and
    /// a gap under a cell high that filling leaves in a column is filled with it. No material is
    /// taken away, and what is added is within a cell of the stock's own.
    ///
    /// The heights are first rounded to a quarter of a cell, outward: two cuts to one depth differ
    /// in a last digit, which left walls too low to be a face.
    #[must_use]
    pub fn joined_where_it_touches(&self) -> DexelStock {
        let mut out = self.clone();
        out.round_heights_out(self.cell() / HEIGHT_STEPS);
        let (nx, ny) = self.dims();
        let mut spans = Vec::new();
        for _ in 0..MAX_JOIN_ROUNDS {
            let mut add: Vec<(usize, usize, (f64, f64))> = Vec::new();
            for j in 0..ny {
                for i in 0..nx {
                    // The columns meeting only along the upright line at this column's far corner.
                    if i + 1 < nx && j + 1 < ny {
                        let [a, b, c, d] = [(i, j), (i + 1, j), (i, j + 1), (i + 1, j + 1)].map(|(i, j)| out.column(i, j));
                        both_and_neither([a, d], [b, c], &mut spans);
                        add.extend(spans.iter().map(|&s| (i + 1, j, s)));
                        both_and_neither([b, c], [a, d], &mut spans);
                        add.extend(spans.iter().map(|&s| (i, j, s)));
                    }
                    // One column's material ending where its neighbour's starts: the lower one goes on up.
                    for (p, q) in [(i + 1, j), (i, j + 1)] {
                        if p >= nx || q >= ny {
                            continue;
                        }
                        for (at, other) in [((i, j), (p, q)), ((p, q), (i, j))] {
                            for &(_, top) in out.column(at.0, at.1) {
                                if let Some(&(z0, z1)) = out.column(other.0, other.1).iter().find(|(z0, _)| bits(*z0) == bits(top)) {
                                    add.push((at.0, at.1, (z0, z1.min(z0 + self.cell()))));
                                }
                            }
                        }
                    }
                }
            }
            if add.is_empty() {
                break;
            }
            for (i, j, span) in add {
                out.fill(i, j, span);
            }
        }
        out
    }

    /// The material as a closed mesh in the stock's own frame ([`crate::solid`]). Refuses before
    /// building it when it would hold more than `max_triangles`.
    ///
    /// # Errors
    /// [`SimError::Stock`] for an empty stock or a grid too large to index;
    /// [`SimError::TooMuchWork`] for a mesh past `max_triangles`, naming its size and a cell that
    /// fits ([`coarser_cell`]).
    pub fn solid_mesh(&self, max_triangles: usize) -> Result<ClosedMesh, SimError> {
        self.solid_mesh_apart(max_triangles, &|_, _| false, false)
    }

    /// [`DexelStock::solid_mesh`] for the view, which only asks whether it is too much: refused as soon
    /// as that is known, without the size or the cell that fits.
    ///
    /// # Errors
    /// As [`DexelStock::solid_mesh`].
    pub fn mesh_to_show(&self, max_triangles: usize) -> Result<ClosedMesh, SimError> {
        self.solid_mesh_apart(max_triangles, &|_, _| false, true)
    }

    /// [`DexelStock::solid_mesh`] with the faces of every column `apart` names (column, row) left
    /// one column wide, so each of their corners can be moved without bending a long rectangle.
    /// `at_once` refuses as soon as the faces found so far are too many, and says neither how many
    /// there would be nor which cell fits.
    pub(crate) fn solid_mesh_apart(&self, max_triangles: usize, apart: &dyn Fn(u32, u32) -> bool, at_once: bool) -> Result<ClosedMesh, SimError> {
        // A face takes two triangles or more.
        let refused = |faces: usize| {
            (at_once && faces.saturating_mul(2) > max_triangles)
                .then(|| SimError::TooMuchWork(format!("the stock as a solid would have more than {max_triangles} triangles")))
        };
        let (nx, ny) = self.dims();
        let (Ok(nx32), Ok(ny32)) = (u32::try_from(nx), u32::try_from(ny)) else {
            return Err(SimError::Stock("the stock's grid is too large".into()));
        };
        let empty: &[(f64, f64)] = &[];
        let col = |i: i64, j: i64| -> &[(f64, f64)] {
            if i < 0 || j < 0 || i >= nx as i64 || j >= ny as i64 { empty } else { self.column(i as usize, j as usize) }
        };
        let mut faces: Vec<[Corner; 4]> = Vec::new();
        // Tops and bottoms, merged by height.
        let mut flats: HashMap<(u64, bool), Vec<(u32, u32)>> = HashMap::default();
        for j in 0..ny32 {
            for i in 0..nx32 {
                for &(a, b) in self.column(i as usize, j as usize) {
                    flats.entry((bits(b), true)).or_default().push((j, i));
                    flats.entry((bits(a), false)).or_default().push((j, i));
                }
            }
        }
        if let Some(e) = refused(flats.len()) {
            return Err(e);
        }
        for ((zb, up), cells) in flats {
            let z = f64::from_bits(zb);
            for (i0, i1, j0, j1) in rectangles_apart(cells, |j, i| apart(i, j)) {
                let c = |i, j| Corner { i, j, z };
                faces.push(if up {
                    [c(i0, j0), c(i1 + 1, j0), c(i1 + 1, j1 + 1), c(i0, j1 + 1)]
                } else {
                    [c(i0, j0), c(i0, j1 + 1), c(i1 + 1, j1 + 1), c(i1 + 1, j0)]
                });
            }
        }
        // Walls on the lines between columns, merged along the line where the heights match.
        let mut piece = Vec::new();
        let mut walls: HashMap<(bool, u32, bool, u64, u64), Vec<(u32, u32)>> = HashMap::default();
        for line in 0..=nx32 {
            // Each of them is one face or more.
            if let Some(e) = refused(faces.len() + walls.len()) {
                return Err(e);
            }
            for j in 0..ny32 {
                let (left, right) = (col(i64::from(line) - 1, i64::from(j)), col(i64::from(line), i64::from(j)));
                for (from, to, facing) in [(left, right, true), (right, left, false)] {
                    difference(from, to, &mut piece);
                    for &(z0, z1) in &piece {
                        walls.entry((true, line, facing, bits(z0), bits(z1))).or_default().push((0, j));
                    }
                }
            }
        }
        for line in 0..=ny32 {
            if let Some(e) = refused(faces.len() + walls.len()) {
                return Err(e);
            }
            for i in 0..nx32 {
                let (below, above) = (col(i64::from(i), i64::from(line) - 1), col(i64::from(i), i64::from(line)));
                for (from, to, facing) in [(below, above, true), (above, below, false)] {
                    difference(from, to, &mut piece);
                    for &(z0, z1) in &piece {
                        walls.entry((false, line, facing, bits(z0), bits(z1))).or_default().push((0, i));
                    }
                }
            }
        }
        for ((across_x, line, facing, z0b, z1b), mut cells) in walls {
            cells.sort_unstable();
            let (z0, z1) = (f64::from_bits(z0b), f64::from_bits(z1b));
            // Beside one named on either side.
            let beside = |_, at: u32| {
                let near = line.saturating_sub(1);
                if across_x { apart(near, at) || apart(line, at) } else { apart(at, near) || apart(at, line) }
            };
            for (a, b, _, _) in rectangles_apart(cells, beside) {
                let b = b + 1;
                faces.push(match (across_x, facing) {
                    // On the line I = `line`, from row a to b: material on the low side faces +X.
                    (true, true) => [
                        Corner { i: line, j: a, z: z0 },
                        Corner { i: line, j: b, z: z0 },
                        Corner { i: line, j: b, z: z1 },
                        Corner { i: line, j: a, z: z1 },
                    ],
                    (true, false) => [
                        Corner { i: line, j: a, z: z0 },
                        Corner { i: line, j: a, z: z1 },
                        Corner { i: line, j: b, z: z1 },
                        Corner { i: line, j: b, z: z0 },
                    ],
                    // On the line J = `line`, from column a to b: material below faces +Y.
                    (false, true) => [
                        Corner { i: a, j: line, z: z0 },
                        Corner { i: a, j: line, z: z1 },
                        Corner { i: b, j: line, z: z1 },
                        Corner { i: b, j: line, z: z0 },
                    ],
                    (false, false) => [
                        Corner { i: a, j: line, z: z0 },
                        Corner { i: b, j: line, z: z0 },
                        Corner { i: b, j: line, z: z1 },
                        Corner { i: a, j: line, z: z1 },
                    ],
                });
            }
        }
        if faces.is_empty() {
            return Err(SimError::Stock("the stock has no material".into()));
        }
        if let Some(e) = refused(faces.len()) {
            return Err(e);
        }
        // Each face's outline: its corners and every other corner on its edges.
        let mut lines = Lines::default();
        for f in &faces {
            for &c in f {
                lines.add(c);
            }
        }
        lines.sort();
        let mut outlines: Vec<Vec<Corner>> = Vec::with_capacity(faces.len());
        let mut triangles = 0usize;
        for f in &faces {
            let mut o = Vec::with_capacity(4);
            for k in 0..4 {
                o.push(f[k]);
                lines.between(f[k], f[(k + 1) % 4], &mut o);
            }
            triangles += if o.len() == 4 { 2 } else { o.len() };
            // Past the cap the rest are only counted, to say which cell would fit.
            if triangles <= max_triangles {
                outlines.push(o);
            }
        }
        if triangles > max_triangles {
            return Err(SimError::TooMuchWork(format!(
                "the stock as a solid would have {triangles} triangles, more than {max_triangles}: a cell of {:.2} mm or coarser fits",
                coarser_cell(self.cell(), triangles, max_triangles)
            )));
        }
        // The mesh: shared corners, and a centre point for an outline of more than four.
        let (x0, y0) = self.center(0, 0);
        let h = self.cell() / 2.0;
        let cell = self.cell();
        let place = |c: Corner| [x0 - h + f64::from(c.i) * cell, y0 - h + f64::from(c.j) * cell, c.z];
        let mut index: HashMap<(u32, u32, u64), u32> = HashMap::default();
        let mut mesh = ClosedMesh::default();
        let mut vertex = |mesh: &mut ClosedMesh, c: Corner| -> Result<u32, SimError> {
            if let Some(&k) = index.get(&(c.i, c.j, bits(c.z))) {
                return Ok(k);
            }
            let k = u32::try_from(mesh.positions.len()).map_err(|_| SimError::Stock("too many vertices".into()))?;
            mesh.positions.push(place(c));
            index.insert((c.i, c.j, bits(c.z)), k);
            Ok(k)
        };
        for o in &outlines {
            let ks = o.iter().map(|&c| vertex(&mut mesh, c)).collect::<Result<Vec<u32>, SimError>>()?;
            if ks.len() == 4 {
                mesh.triangles.push([ks[0], ks[1], ks[2]]);
                mesh.triangles.push([ks[0], ks[2], ks[3]]);
                continue;
            }
            // The rectangle's centre: halfway between its first corner and the outline point
            // farthest from it, the opposite corner.
            let a = place(o[0]);
            let far = o.iter().map(|&p| place(p)).fold(a, |best, p| {
                let d = |q: [f64; 3]| (q[0] - a[0]).powi(2) + (q[1] - a[1]).powi(2) + (q[2] - a[2]).powi(2);
                if d(p) > d(best) { p } else { best }
            });
            let centre = [(a[0] + far[0]) / 2.0, (a[1] + far[1]) / 2.0, (a[2] + far[2]) / 2.0];
            let k = u32::try_from(mesh.positions.len()).map_err(|_| SimError::Stock("too many vertices".into()))?;
            mesh.positions.push(centre);
            for n in 0..ks.len() {
                mesh.triangles.push([k, ks[n], ks[(n + 1) % ks.len()]]);
            }
        }
        // An edge of more than two triangles: the solid touches itself there.
        // (Each corner's sides gathered by their other corner, counted first, then placed.)
        let mut start = vec![0usize; mesh.positions.len() + 1];
        let sides = |t: &[u32; 3]| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])].map(|(a, b)| (a.min(b), a.max(b)));
        for t in &mesh.triangles {
            for (a, _) in sides(t) {
                if let Some(c) = start.get_mut(a as usize + 1) {
                    *c += 1;
                }
            }
        }
        for k in 1..start.len() {
            start[k] += start[k - 1];
        }
        let mut others = vec![0u32; start.last().copied().unwrap_or(0)];
        let mut next = start.clone();
        for t in &mesh.triangles {
            for (a, b) in sides(t) {
                if let Some(at) = next.get_mut(a as usize)
                    && let Some(o) = others.get_mut(*at)
                {
                    *o = b;
                    *at += 1;
                }
            }
        }
        mesh.self_touching = start.windows(2).any(|w| {
            others.get_mut(w[0]..w[1]).is_some_and(|g| {
                g.sort_unstable();
                g.windows(3).any(|x| x[0] == x[2])
            })
        });
        Ok(mesh)
    }
}
