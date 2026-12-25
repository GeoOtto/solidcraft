//! Lining up two versions of one part before they are compared face by face
//! ([`crate::rev_match`]): the turn and shift that lays the old one on the new.
//!
//! The way they already lie is tried first. Others come from faces that are rare on the part: three
//! of the old solid's and three of the new's of the same kinds and sizes, the same distances from
//! each other, give one motion. Each is judged by how much of the two parts it explains. Only turns
//! and shifts are tried: a part of another scale, or its mirror image, does not line up.
//!
//! Not upstream (Millmold's comparison of a customer's new revision). No recursion.

use std::cmp::Ordering;
use std::collections::BTreeMap;

use crate::det;
use crate::rev_match::{
    FaceMatch, Form, Limits, Matches, Measured, Shape, State, compare, share_at_most,
};
use crate::rigid::Rigid3;
use crate::vec_geom::Vec3Geom;
use cad_values::Vec3;

/// How far two sizes or places may be apart and still suggest a motion. Only a suggestion: what
/// lines up is measured afterwards.
const ALIKE: f64 = 0.02;
/// The most faces of one kind and size worth trying: more say little about where a part lies.
const COMMON: usize = 8;
/// The most rare faces used, and the most motions scored and then compared in full.
const RARE: usize = 14;
const SCORED: usize = 20_000;
const COMPARED: usize = 6;
/// Three places closer to one line than this do not say how a part is turned.
const OFF_LINE: f64 = 1.0;
/// Motions this near each other are one: a turn in radians, and a shift.
const ONE_TURN: f64 = 1e-3;
const ONE_SHIFT: f64 = 0.1;
/// Lying as they are is taken when its share is this close to the best.
const TIE: f64 = 0.02;

/// Two shares this close say nothing of which way round a part lies that has only edges to go by.
const HARDLY: f64 = 0.002;

/// Two solids of which less than this is found again are not lined up.
const LINED_UP: f64 = 0.4;
/// With one size of the block changed, this much of it must lie where it lay.
const MOSTLY: f64 = 0.5;

/// How well two solids lie on each other.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Fit {
    /// The largest distance between two faces called the same: how much of the limit the lining up
    /// and the files' own rounding used up.
    pub apart: f64,
    /// Faces of the two solids that are the same, also those the same at every point asked.
    pub same: usize,
    /// Faces that are the same but for a little.
    pub slight: usize,
    /// Faces that end elsewhere.
    pub outline: usize,
}

impl Fit {
    fn of(m: &Matches) -> Fit {
        let mut out = Fit::default();
        for m in m.old.iter().chain(&m.new) {
            match m.state {
                State::Same | State::AtPoints => {
                    out.same += 1;
                    out.apart = out.apart.max(m.apart);
                }
                State::Slight => out.slight += 1,
                State::Outline => out.outline += 1,
                State::Changed | State::Unsure => {}
            }
        }
        out
    }

    /// Nothing is the same and faces are only nearly so: the two do not lie well on each other,
    /// which says nothing about what changed.
    #[must_use]
    pub fn loose(&self) -> bool {
        self.same == 0 && self.slight > 0
    }
}

/// A way the old solid lies on the new one.
#[derive(Clone, Debug, PartialEq)]
pub struct Placing {
    /// The motion of the old solid.
    pub motion: Rigid3,
    /// The faces that lie on each other then.
    pub matches: Matches,
    /// The part of the two solids it explains ([`Matches::share`]).
    pub share: f64,
    /// How well they lie on each other.
    pub fit: Fit,
    /// Every flat the part ends at lies where it lay, and they face enough ways to hold it still:
    /// the same block, whatever changed in it.
    pub same_outside: bool,
    /// So does every such flat but those that face one way or its opposite: the same block, made
    /// thinner, longer or wider. At least half of its other faces lie where they lay too, or are
    /// round ones moved by less than their radius: another part cut from a bar of that size has
    /// holes of its own.
    pub one_size: bool,
    /// The part of the two solids' area whose surfaces lie on each other, wherever they end.
    pub in_place: f64,
}

impl Placing {
    /// Whether enough is found again for a list of what changed to mean anything. Of a round part
    /// that also moved, or of two different parts, it is not.
    #[must_use]
    pub fn lined_up(&self) -> bool {
        self.share >= LINED_UP
            || self.same_outside && self.in_place >= LINED_UP
            || self.one_size && self.in_place >= MOSTLY
    }
}

/// The ways the old solid lies on the new, best first: as they are when that is nearly as good as
/// any, then the one that explains the most, of equal ones the one with the most faces the same, then
/// the least turned. The first is always there, however little it explains
/// ([`Placing::lined_up`]); the rest are those that explain nearly as much (`within` of the best
/// share), such as a symmetric part turned over. Where the outside of the part can stay as it was,
/// it does: a pattern of holes that moved is not a block that moved round its holes. `None` when `stop` says so.
#[must_use]
pub fn placings<A: Measured, B: Measured>(
    old: &A,
    new: &B,
    limits: Limits,
    within: f64,
    stop: &dyn Fn() -> bool,
) -> Option<Vec<Placing>> {
    let reach = reach_of(old.shape());
    let mut known = vec![Rigid3::IDENTITY];
    let mut out: Vec<Placing> = Vec::new();
    // A plate that got thinner has hardly a face of the size it had, but the edges of one side of
    // it are as they were: only where the faces do not say how the two lie.
    let mut by_edges = false;
    for edges in [false, true] {
        if edges && out.iter().any(Placing::lined_up) {
            break;
        }
        by_edges = edges;
        let marks = |s: &Shape| {
            if edges {
                Marks::with_edges(s)
            } else {
                Marks::of(s)
            }
        };
        let (a, b) = (marks(old.shape()), marks(new.shape()));
        let from = if edges { known.len() } else { 0 };
        more_ways(&mut known, (&a, &b), reach, limits.same, stop)?;
        let ways = known.get(from..).unwrap_or_default();
        compared(&mut out, (old, new), ways, limits, within, stop)?;
    }
    let best = out.iter().map(|p| p.share).fold(0.0, f64::max);
    out.retain(|p| p.share >= best - within.max(TIE) || p.same_outside);
    let block = out.iter().filter(|p| p.same_outside).map(|p| p.share);
    let block = block.fold(0.0, f64::max);
    out.retain(|p| !p.same_outside || p.share >= block - within.max(TIE));
    let best = if block > 0.0 { block } else { best };
    let turn = |p: &Placing| p.motion.angle_to(&Rigid3::IDENTITY);
    let stays = |p: &Placing| p.motion == Rigid3::IDENTITY && p.share >= best - TIE;
    // With so little to go by a hole that moved tells two ways round apart by hardly anything.
    let near = |p: &Placing| by_edges && p.share >= best - HARDLY;
    let slant = |p: &Placing| (turn(p) * 1e6).round();
    out.sort_by(|p, q| {
        let level = |p: &Placing| (p.share * 1e9).round();
        q.same_outside
            .cmp(&p.same_outside)
            .then(stays(q).cmp(&stays(p)))
            .then(near(q).cmp(&near(p)))
            .then(if near(p) {
                slant(p).total_cmp(&slant(q))
            } else {
                Ordering::Equal
            })
            .then(level(q).total_cmp(&level(p)))
            .then(q.fit.same.cmp(&p.fit.same))
            .then(turn(p).total_cmp(&turn(q)))
            .then(p.motion.shift.len().total_cmp(&q.motion.shift.len()))
    });
    // Two that lie within `same` of each other are one fit, offered once: the better of them.
    let mut apart: Vec<Placing> = Vec::new();
    for p in out {
        let known = |q: &Placing| moves(&q.motion, &p.motion, reach) <= limits.same;
        if !apart.iter().any(known) {
            apart.push(p);
        }
    }
    Some(apart)
}

/// Adds the motions that landmarks `a` and `b` suggest to `known`, but for those there already.
fn more_ways(
    known: &mut Vec<Rigid3>,
    (a, b): (&Marks, &Marks),
    reach: f64,
    same: f64,
    stop: &dyn Fn() -> bool,
) -> Option<()> {
    let found = suggested(a, b, stop)?;
    let halves = found.first().map(|m| halves(a, b, m)).unwrap_or_default();
    let refined = found.iter().map(|m| refined(a, b, m));
    let most = known.len() + COMPARED;
    for m in halves.into_iter().chain(refined) {
        let m = settled(m, reach, same);
        let there = |t: &Rigid3| moves(t, &m, reach) <= 0.1 * same;
        if known.len() < most && !known.iter().any(there) {
            known.push(m);
        }
    }
    Some(())
}

/// Adds the two parts compared in full the ways `tried` to `out`: the first, then the most
/// promising. One that can't come near the best so far is left out.
fn compared<A: Measured, B: Measured>(
    out: &mut Vec<Placing>,
    (old, new): (&A, &B),
    tried: &[Rigid3],
    limits: Limits,
    within: f64,
    stop: &dyn Fn() -> bool,
) -> Option<()> {
    let mut tried: Vec<(f64, Rigid3)> = tried
        .iter()
        .map(|m| (share_at_most(old, new, m, limits), *m))
        .collect();
    if let Some((_, rest)) = tried.split_first_mut() {
        rest.sort_by(|a, b| b.0.total_cmp(&a.0));
    }
    for (most, motion) in tried {
        let best = out.iter().map(|p| p.share).fold(0.0, f64::max);
        if !out.is_empty() && most < best - within.max(TIE) {
            continue;
        }
        let matches = compare(old, new, &motion, limits, stop)?;
        let (same_outside, one_size, in_place) =
            outside((old.shape(), new.shape()), &matches, &motion, limits);
        out.push(Placing {
            motion,
            same_outside,
            one_size,
            in_place,
            share: matches.share(old.shape(), new.shape()),
            fit: Fit::of(&matches),
            matches,
        });
    }
    Some(())
}

/// [`Placing::same_outside`], [`Placing::one_size`] and [`Placing::in_place`].
fn outside(
    (old, new): (&Shape, &Shape),
    m: &Matches,
    motion: &Rigid3,
    limits: Limits,
) -> (bool, bool, f64) {
    let there = |m: &FaceMatch| m.state.unchanged() || m.state == State::Outline && !m.off(limits);
    let (mut found, mut area) = (0.0, 0.0);
    let mut held = true;
    // The faces but for the outer flats, and those of them in place.
    let (mut inner, mut kept) = (0_usize, 0_usize);
    // The way the first flat that lies elsewhere faces, and whether all of them do.
    let (mut off, mut one_way): (Option<Vec3>, bool) = (None, true);
    let back = motion.inverse();
    let sides = [
        (old, &m.old, new, motion, motion),
        (new, &m.new, old, &back, &Rigid3::IDENTITY),
    ];
    for (shape, m, other, to, faced) in sides {
        let mut ways: Vec<Vec3> = Vec::new();
        for (f, m) in shape.faces.iter().zip(m) {
            let own = if f.area.is_finite() {
                f.area.max(0.0)
            } else {
                0.0
            };
            area += own;
            if there(m) {
                found += own;
            }
            let outer = match f.form {
                Form::Plane { normal, point } => {
                    let past = |p: &Vec3| (*p - point).dot(normal) > limits.same;
                    let inside = shape.edges.iter().flat_map(|e| &e.points).any(past);
                    (!inside).then_some(normal)
                }
                _ => None,
            };
            let Some(normal) = outer else {
                inner += 1;
                kept += usize::from(there(m) || beside(&f.form, other, to, limits));
                continue;
            };
            if there(m) {
                ways.push(normal);
            } else {
                // Both solids' as the new one lies.
                let faces = faced.vector(normal);
                one_way &= faces.cross(*off.get_or_insert(faces)).len() <= 0.01;
            }
        }
        // Flats in place that face three ways, no one in the plane of the others.
        let first = ways.first().copied();
        let across = first.and_then(|a| ways.iter().map(|b| a.cross(*b)).find(|c| c.len() > 0.1));
        held &= across.is_some_and(|c| ways.iter().any(|w| w.dot(c).abs() > 0.01));
    }
    let in_place = if area > 0.0 { found / area } else { 0.0 };
    let one_size = held && one_way && 2 * kept >= inner;
    (held && off.is_none(), one_size, in_place)
}

/// Whether a round face, carried `to` where `other` lies, has one of its size there within its
/// radius: the same hole, moved a little.
fn beside(form: &Form, other: &Shape, to: &Rigid3, limits: Limits) -> bool {
    let Form::Cylinder {
        origin,
        axis,
        radius,
    } = form
    else {
        return false;
    };
    let (at, along) = (to.point(*origin), to.vector(*axis));
    other.faces.iter().any(|f| match f.form {
        Form::Cylinder {
            origin,
            axis,
            radius: r,
        } => {
            (r - radius).abs() <= limits.same
                && axis.cross(along).len() <= 1e-6
                && (origin - at).cross(along).len() <= *radius
        }
        _ => false,
    })
}

/// A face as a landmark: its kind and size, and a place that goes with it.
#[derive(Clone, Copy, Debug)]
struct Mark {
    kind: u8,
    size: [f64; 3],
    at: Vec3,
    /// Its normal or axis, for telling a side from its opposite. Zero for none.
    way: Vec3,
}

impl Mark {
    fn like(&self, o: &Mark) -> bool {
        self.kind == o.kind
            && self
                .size
                .iter()
                .zip(&o.size)
                .all(|(a, b)| (a - b).abs() <= ALIKE)
    }
}

struct Marks(Vec<Mark>);

impl Marks {
    /// The faces, and every edge by its length and its middle.
    fn with_edges(shape: &Shape) -> Marks {
        let mut out = Marks::of(shape);
        let edges = shape.edges.iter().filter_map(|e| {
            let (sum, length) = e.points.windows(2).fold((Vec3::ZERO, 0.0), |(s, n), w| {
                let [a, b] = [w.first(), w.last()].map(|p| p.copied().unwrap_or(Vec3::ZERO));
                let l = (b - a).len();
                (s + (a + b) * (0.5 * l), n + l)
            });
            if !(length.is_finite() && length > ALIKE) {
                return None;
            }
            let at = sum * (1.0 / length);
            let far = e.points.iter().map(|p| (*p - at).len());
            Some(Mark {
                kind: 6,
                size: [0.0, length, far.fold(0.0, f64::max)],
                at,
                way: Vec3::ZERO,
            })
        });
        out.0.extend(edges);
        out
    }

    fn of(shape: &Shape) -> Marks {
        Marks(
            shape
                .faces
                .iter()
                .filter_map(|f| {
                    // The outline's own middle, by length: the same wherever its points are.
                    let (mut sum, mut length) = (Vec3::ZERO, 0.0);
                    for e in f
                        .edges
                        .iter()
                        .filter_map(|e| shape.edges.get(*e))
                        .filter(|e| !matches!(e.faces.as_slice(), [a, b] if a == b))
                    {
                        for w in e.points.windows(2) {
                            if let [a, b] = w {
                                let l = (*b - *a).len();
                                sum += (*a + *b) * (0.5 * l);
                                length += l;
                            }
                        }
                    }
                    if !(length.is_finite() && length > ALIKE) {
                        return None;
                    }
                    let (kind, size, way) = match &f.form {
                        Form::Plane { normal, .. } => (0, 0.0, *normal),
                        Form::Cylinder { radius, .. } => (1, *radius, Vec3::ZERO),
                        Form::Cone {
                            half_angle, axis, ..
                        } => (2, *half_angle, *axis),
                        Form::Sphere { radius, .. } => (3, *radius, Vec3::ZERO),
                        Form::Torus { major, minor, .. } => (4, *major + *minor, Vec3::ZERO),
                        Form::Free(_) => (5, 0.0, Vec3::ZERO),
                        Form::Unread => return None,
                    };
                    let at = sum * (1.0 / length);
                    // How far the outline reaches, so a square and a long flat of one length differ.
                    let far = f
                        .edges
                        .iter()
                        .filter_map(|e| shape.edges.get(*e))
                        .flat_map(|e| &e.points)
                        .map(|p| (*p - at).len())
                        .fold(0.0, f64::max);
                    Some(Mark {
                        kind,
                        size: [size, length, far],
                        at,
                        way,
                    })
                })
                .collect(),
        )
    }
}

/// The largest distance of the solid's points from the origin.
fn reach_of(shape: &Shape) -> f64 {
    shape
        .edges
        .iter()
        .flat_map(|e| &e.points)
        .map(|p| p.len())
        .fold(0.0, f64::max)
}

fn one(a: &Rigid3, b: &Rigid3) -> bool {
    let apart = |u: Vec3, v: Vec3| (u - v).len() <= ONE_TURN;
    apart(a.x, b.x) && apart(a.y, b.y) && apart(a.z, b.z) && (a.shift - b.shift).len() <= ONE_SHIFT
}

/// Motions worth comparing in full, those that carry the most landmarks onto one like them first.
fn suggested(a: &Marks, b: &Marks, stop: &dyn Fn() -> bool) -> Option<Vec<Rigid3>> {
    // The old faces with few like them, and which those are.
    let mut rare: Vec<(usize, &Mark, Vec<&Mark>)> = a
        .0
        .iter()
        .map(|m| {
            (
                a.0.iter().filter(|o| m.like(o)).count(),
                m,
                b.0.iter().filter(|o| m.like(o)).collect::<Vec<_>>(),
            )
        })
        .filter(|(own, _, theirs)| *own <= COMMON && !theirs.is_empty() && theirs.len() <= COMMON)
        .collect();
    rare.sort_by(|x, y| {
        (x.0 * x.2.len())
            .cmp(&(y.0 * y.2.len()))
            .then(size(y.1).total_cmp(&size(x.1)))
    });
    rare.truncate(RARE);
    let grid = Grid::of(b);
    let mut found: Vec<(usize, Rigid3)> = Vec::new();
    let mut left = SCORED;
    'all: for (i, p) in rare.iter().enumerate() {
        for (j, q) in rare.iter().enumerate().skip(i + 1) {
            for r in rare.iter().skip(j + 1) {
                if stop() {
                    return None;
                }
                let Some(from) = frame(p.1.at, q.1.at, r.1.at) else {
                    continue;
                };
                for u in &p.2 {
                    for v in q.2.iter().filter(|v| alike(p.1.at, q.1.at, u.at, v.at)) {
                        for w in r.2.iter().filter(|w| {
                            alike(p.1.at, r.1.at, u.at, w.at) && alike(q.1.at, r.1.at, v.at, w.at)
                        }) {
                            let Some(to) = frame(u.at, v.at, w.at) else {
                                continue;
                            };
                            if left == 0 {
                                break 'all;
                            }
                            left -= 1;
                            let m = from.inverse().then(&to);
                            if !found.iter().any(|(_, f)| one(f, &m)) {
                                found.push((grid.carried(a, &m), m));
                            }
                        }
                    }
                }
            }
        }
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found.truncate(COMPARED);
    Some(found.into_iter().map(|(_, m)| m).collect())
}

fn size(m: &Mark) -> f64 {
    let [_, length, _] = m.size;
    length
}

fn alike(a: Vec3, b: Vec3, c: Vec3, d: Vec3) -> bool {
    ((a - b).len() - (c - d).len()).abs() <= 2.0 * ALIKE
}

fn frame(o: Vec3, p: Vec3, q: Vec3) -> Option<Rigid3> {
    let x = (p - o).normalized()?;
    let off = (q - o) - x * (q - o).dot(x);
    if off.len() < OFF_LINE || (p - o).len() < OFF_LINE {
        return None;
    }
    Rigid3::frame(o, x, off.normalized()?)
}

/// The new solid's landmarks by place.
struct Grid<'a>(BTreeMap<[i64; 3], Vec<&'a Mark>>);

const CELL: f64 = 1.0;

impl<'a> Grid<'a> {
    fn cell(p: Vec3) -> [i64; 3] {
        [p.x, p.y, p.z].map(|x| (x / CELL).floor() as i64)
    }

    fn of(marks: &'a Marks) -> Self {
        let mut out: BTreeMap<[i64; 3], Vec<&Mark>> = BTreeMap::new();
        for m in &marks.0 {
            out.entry(Self::cell(m.at)).or_default().push(m);
        }
        Grid(out)
    }

    /// The landmark like `m` where the motion carries it.
    fn at(&self, m: &Mark, to: &Rigid3) -> Option<&'a Mark> {
        let (p, way) = (to.point(m.at), to.vector(m.way));
        let near = [-ALIKE, ALIKE].map(|d| Self::cell(p + Vec3::new(d, d, d)));
        let [low, high] = near;
        for x in low[0]..=high[0] {
            for y in low[1]..=high[1] {
                for z in low[2]..=high[2] {
                    let here = self.0.get(&[x, y, z]).into_iter().flatten();
                    if let Some(o) = here.copied().find(|o| {
                        m.like(o) && (o.at - p).len() <= 2.0 * ALIKE && (o.way - way).len() <= 0.1
                    }) {
                        return Some(o);
                    }
                }
            }
        }
        None
    }

    fn carried(&self, marks: &Marks, to: &Rigid3) -> usize {
        marks.0.iter().filter(|m| self.at(m, to).is_some()).count()
    }
}

/// `m` made the best fit of the landmarks it carries onto one like it, then of those that agree
/// with each other: one a revision moved by a little does not pull the rest along.
fn refined(a: &Marks, b: &Marks, m: &Rigid3) -> Rigid3 {
    let grid = Grid::of(b);
    let mut pairs: Vec<(Vec3, Vec3)> =
        a.0.iter()
            .filter_map(|p| grid.at(p, m).map(|q| (p.at, q.at)))
            .collect();
    let mut best = fitted(&pairs, m);
    for _ in 0..4 {
        let off = |t: &Rigid3, (p, q): &(Vec3, Vec3)| (t.point(*p) - *q).len();
        let mut all: Vec<f64> = pairs.iter().map(|p| off(&best, p)).collect();
        all.sort_by(f64::total_cmp);
        let limit = (3.0 * all.get(all.len() / 2).copied().unwrap_or(0.0)).max(1e-6);
        let kept: Vec<(Vec3, Vec3)> = pairs
            .iter()
            .filter(|p| off(&best, p) <= limit)
            .copied()
            .collect();
        if kept.len() == pairs.len() || kept.len() < 4 {
            break;
        }
        pairs = kept;
        best = fitted(&pairs, &best);
    }
    best
}

/// `m` fitted to each half of its landmarks when they pull two ways: what a revision moved by a
/// little, and the rest. The fit of all of them lies between and is right for neither.
fn halves(a: &Marks, b: &Marks, m: &Rigid3) -> Vec<Rigid3> {
    let grid = Grid::of(b);
    let pairs: Vec<(Vec3, Vec3)> =
        a.0.iter()
            .filter_map(|p| grid.at(p, m).map(|q| (p.at, q.at)))
            .collect();
    let all = fitted(&pairs, m);
    let off = |(p, q): &(Vec3, Vec3)| *q - all.point(*p);
    let Some(way) = pairs
        .iter()
        .map(off)
        .max_by(|u, v| u.len2().total_cmp(&v.len2()))
        .filter(|v| v.len() > 1e-5)
    else {
        return Vec::new();
    };
    let (one, other): (Vec<_>, Vec<_>) = pairs.iter().partition(|p| off(p).dot(way) > 0.0);
    [one, other]
        .into_iter()
        .filter(|h| h.len() >= 4)
        .map(|h| fitted(&h, &all))
        .collect()
}

/// The motion nearest `m` that carries each pair's first point nearest its second, by the least
/// sum of squares.
fn fitted(pairs: &[(Vec3, Vec3)], m: &Rigid3) -> Rigid3 {
    let n = pairs.len() as f64;
    if pairs.len() < 3 {
        return *m;
    }
    let middle = |f: fn(&(Vec3, Vec3)) -> Vec3| {
        pairs.iter().map(f).fold(Vec3::ZERO, |s, p| s + p) * (1.0 / n)
    };
    let (from, to) = (middle(|p| p.0), middle(|p| p.1));
    let mut turn = Rigid3 {
        shift: Vec3::ZERO,
        ..*m
    };
    for _ in 0..3 {
        // The small turn w with (sum of |p|² - p pᵀ) w = sum of p × q, p turned so far.
        let mut rows = [[0.0_f64; 3]; 3];
        let mut right = Vec3::ZERO;
        for (p, q) in pairs {
            let (p, q) = (turn.vector(*p - from), *q - to);
            let (v, l) = ([p.x, p.y, p.z], p.len2());
            for (i, row) in rows.iter_mut().enumerate() {
                for (j, x) in row.iter_mut().enumerate() {
                    *x += if i == j { l } else { 0.0 }
                        - v.get(i).zip(v.get(j)).map_or(0.0, |(a, b)| a * b);
                }
            }
            right += p.cross(q);
        }
        let [r0, r1, r2] = rows.map(Vec3::from);
        let whole = r0.dot(r1.cross(r2));
        if whole.is_nan() || whole == 0.0 {
            return *m;
        }
        let w = (r1.cross(r2) * right.x + r2.cross(r0) * right.y + r0.cross(r1) * right.z)
            * (1.0 / whole);
        let Some(axis) = w.normalized() else { break };
        let (s, c) = det::sin_cos(w.len());
        let rotated = |v: Vec3| v * c + axis.cross(v) * s + axis * (axis.dot(v) * (1.0 - c));
        turn = squared(rotated(turn.x), rotated(turn.y)).unwrap_or(turn);
        if w.len() < 1e-14 {
            break;
        }
    }
    Rigid3 {
        shift: to - turn.vector(from),
        ..turn
    }
}

/// The turn whose axes are nearly `x` and `y`, made square.
fn squared(x: Vec3, y: Vec3) -> Option<Rigid3> {
    let x = x.normalized()?;
    let y = (y - x * y.dot(x)).normalized()?;
    Some(Rigid3 {
        x,
        y,
        z: x.cross(y),
        shift: Vec3::ZERO,
    })
}

/// A bound on how far apart two motions put any point within `reach` of the origin.
fn moves(a: &Rigid3, b: &Rigid3, reach: f64) -> f64 {
    let turned = [(a.x, b.x), (a.y, b.y), (a.z, b.z)]
        .iter()
        .map(|(u, v)| (*u - *v).len())
        .fold(0.0, f64::max);
    turned * reach * 1.8 + (a.shift - b.shift).len()
}

/// `m`, with what is left of the measuring taken out of it: no motion where it moves nothing on the
/// part by more than `same`, and square turns made exactly square where that moves nothing by a
/// tenth of it.
fn settled(m: Rigid3, reach: f64, same: f64) -> Rigid3 {
    if moves(&m, &Rigid3::IDENTITY, reach) <= same {
        return Rigid3::IDENTITY;
    }
    let whole = |v: Vec3| Vec3::new(v.x.round(), v.y.round(), v.z.round());
    match squared(whole(m.x), whole(m.y)) {
        Some(s)
            if moves(
                &Rigid3 {
                    shift: m.shift,
                    ..s
                },
                &m,
                reach,
            ) <= 0.1 * same =>
        {
            Rigid3 {
                shift: m.shift,
                ..s
            }
        }
        _ => m,
    }
}
