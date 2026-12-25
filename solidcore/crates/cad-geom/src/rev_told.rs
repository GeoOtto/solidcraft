//! Everything that is different about one feature of the old version and its partner in the new:
//! where it is, how big, how deep, whether it goes through ([`crate::rev_changes`] picks the
//! partners). What the measures here do not account for is told as another shape, never left out.
//!
//! Not upstream (Millmold's comparison of a customer's new revision). No recursion.

use crate::rev_changes::{Also, Kind, PARALLEL, Side, WHOLE_TURN, What, one_axis};
use crate::rev_match::Form;
use crate::vec_geom::Vec3Geom;
use cad_values::Vec3;

/// A flat this square to a direction faces along it.
const SQUARE: f64 = 1e-6;
/// A round this near its farthest point is taken to reach it, whatever points its edge is given by.
const REACHES: f64 = 0.02;

/// A way that no part is likely to be drawn along.
const UNEVEN: Vec3 = Vec3::new(0.5377, 0.6841, 0.4929);

/// A round wall: a point of its axis, the axis, the radius, whether hollow, how much of a turn.
type Round = (Vec3, Vec3, f64, bool, f64);

/// What is different, each on its own.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Told {
    /// It lies this much elsewhere.
    by: Vec3,
    /// The diameters that changed, from and to.
    sizes: Vec<[f64; 2]>,
    /// It is this much deeper, and which way and how far that end went.
    deeper: Option<(f64, Vec3)>,
    /// Something in it lies deeper or less deep, by no one amount.
    depth: bool,
    /// It goes through now, or no longer does.
    through: Option<bool>,
    /// It is longer or wider, or less so.
    sides: bool,
    /// Something else.
    shape: bool,
}

impl Told {
    /// The row: the first thing to say, and the rest. `None` when nothing here is different.
    pub(crate) fn row(self) -> Option<(What, Vec<Also>)> {
        let mut also: Vec<Also> = Vec::new();
        let mut what = (self.by != Vec3::ZERO).then_some(What::Moved(self.by));
        for [from, to] in self.sizes {
            if what.is_none() {
                what = Some(What::Resized(from, to));
            } else {
                also.push(Also::Size(from, to));
            }
        }
        if self.sides {
            if what.is_none() {
                what = Some(What::Reshaped);
            } else {
                also.push(Also::Sides);
            }
        }
        if let Some(through) = self.through {
            if what.is_none() {
                what = Some(What::Through(through));
            } else {
                also.push(Also::Through(through));
            }
        }
        if let Some((d, by)) = self.deeper {
            if what.is_none() {
                what = Some(What::Offset { out: -d, by });
            } else {
                also.push(Also::Depth(Some(d)));
            }
        }
        if self.depth {
            also.push(Also::Depth(None));
        }
        if self.shape {
            also.push(Also::Shape);
        }
        match what {
            Some(w) => Some((w, also)),
            None if also.is_empty() => None,
            // "Changed shape" is what the row itself says then.
            None => {
                also.retain(|a| *a != Also::Shape);
                Some((What::Reshaped, also))
            }
        }
    }
}

/// What is different about the feature `x` of `a` as the feature `y` of `b`: two holes, two bosses
/// or two pockets. `None` for any other two.
pub(crate) fn told(
    a: &Side<'_>,
    x: &[usize],
    b: &Side<'_>,
    y: &[usize],
    same: f64,
) -> Option<Told> {
    match (a.kind(x), b.kind(y)) {
        (Kind::Hole(_), Kind::Hole(_)) => Some(round(a, x, b, y, same, true)),
        (Kind::Boss(_), Kind::Boss(_)) => Some(round(a, x, b, y, same, false)),
        (Kind::Slot(..) | Kind::Pocket(..), Kind::Slot(..) | Kind::Pocket(..)) => {
            Some(hollow(a, x, b, y, [a.down(x), b.down(y)], same))
        }
        (Kind::Pad(..), Kind::Pad(..)) => {
            let (p, q) = (a.pad(x)?, b.pad(y)?);
            let ways = [Some(p.ways), Some(q.ways)];
            let mut out = hollow(a, &p.walls, b, &q.walls, ways, same);
            out.shape |= beside_walls(a, x, &p.walls, b, y, &q.walls, same);
            Some(out)
        }
        _ => None,
    }
}

fn differ(x: f64, y: f64, same: f64) -> bool {
    (x - y).abs() > same
}

/// Whether two lists of measures are not each other's, one for one.
fn unlike<const N: usize>(x: &[[f64; N]], y: &[[f64; N]], same: f64) -> bool {
    let mut left = y.to_vec();
    let all = x.iter().all(|p| {
        let found = left
            .iter()
            .position(|q| p.iter().zip(q).all(|(p, q)| !differ(*p, *q, same)));
        found.map(|i| left.swap_remove(i)).is_some()
    });
    !(all && left.is_empty())
}

/// The runs of `points` along the unit `way` from `origin`, and square to it.
fn reach(points: &[Vec3], origin: Vec3, way: Vec3) -> ([f64; 2], [f64; 2]) {
    let wide = |[l, h]: [f64; 2], x: f64| [l.min(x), h.max(x)];
    let none = [f64::INFINITY, f64::NEG_INFINITY];
    points.iter().fold((none, none), |(along, off), p| {
        let w = *p - origin;
        let s = w.dot(way);
        (wide(along, s), wide(off, (w - way * s).len()))
    })
}

/// Holes and bosses.
fn round(a: &Side<'_>, x: &[usize], b: &Side<'_>, y: &[usize], same: f64, hole: bool) -> Told {
    let mut out = Told::default();
    // The walls all the way round, and the rest of what is round.
    let walls = |s: &Side<'_>, faces: &[usize]| {
        s.rounds(faces)
            .into_iter()
            .partition::<Vec<_>, _>(|r| r.3 == hole && r.4 >= WHOLE_TURN)
    };
    let ((mut p, others), (mut q, theirs)) = (walls(a, x), walls(b, y));
    p.sort_by(|m, n| m.2.total_cmp(&n.2));
    q.sort_by(|m, n| m.2.total_cmp(&n.2));
    let (Some(first), Some(second)) = (p.first().copied(), q.first().copied()) else {
        out.shape = true;
        return out;
    };
    let (origin, way) = (first.0, first.1);
    let one = |list: &[Round], o: Vec3| {
        list.iter()
            .all(|r| one_axis((o, way), (r.0, r.1), 1e-6 * (1.0 + r.2)))
    };
    let ([low, high], _) = reach(&a.points(x), origin, way);
    let tilt = way.cross(second.1).len() * (high - low);
    if !(one(&p, origin) && one(&q, second.0)) || tilt > same {
        out.shape = true;
        return out;
    }
    // A keyway's or a flat's corners, and its walls: where they lie round the hole's own axis.
    // Both from one place on the axis.
    let there = second.0 - way * (second.0 - origin).dot(way);
    let beside = |l: &[Round], o: Vec3| -> Vec<[f64; 5]> {
        let place = |r: &Round| {
            let off = r.0 - o;
            let off = off - r.1 * off.dot(r.1);
            // How far along the hole one across it lies is its end's place, below.
            let off = off - way * off.dot(way);
            [r.2, f64::from(r.3), off.x, off.y, off.z]
        };
        l.iter().map(place).collect()
    };
    out.shape |= unlike(&beside(&others, origin), &beside(&theirs, there), same);
    let along = |s: &Side<'_>, faces: &[usize], o: Vec3| -> Vec<[f64; 4]> {
        planes(s, faces, same)
            .into_iter()
            .filter(|(n, _)| n.dot(way).abs() <= 0.01)
            .map(|(n, at)| {
                // A turn as far as it goes at the part's own size.
                let turn = n * (high - low + first.2);
                [turn.x, turn.y, turn.z, at - o.dot(n)]
            })
            .collect()
    };
    out.shape |= unlike(&along(a, x, origin), &along(b, y, there), same);
    let off = second.0 - origin;
    let across = off - way * off.dot(way);
    if across.len() > same {
        out.by = across;
    }
    out.shape |= rest(a, x, b, y, way, same);
    let closed =
        |s: &Side<'_>, faces: &[usize], o: Vec3| faces.iter().any(|f| closes(s, *f, o, way, same));
    let ends = [closed(a, x, origin), closed(b, y, second.0)];
    if hole && ends[0] != ends[1] {
        out.through = Some(ends[0]);
    }
    out.shape |= cones(a, x, b, y, [origin, second.0], way, same);
    if p.len() != q.len() {
        if differ(first.2, second.2, same) {
            out.sizes.push([2.0 * first.2, 2.0 * second.2]);
        }
        out.shape = true;
        return out;
    }
    // Nothing in it to stop at: it is as deep as the part is thick there.
    let stops = |s: &Side<'_>, faces: &[usize], o: Vec3| {
        let forms = faces.iter().filter_map(|f| s.shape.faces.get(*f));
        closed(s, faces, o)
            || forms.map(|f| &f.form).any(|f| match f {
                Form::Plane { normal, .. } => s.to.vector(*normal).dot(way).abs() >= PARALLEL,
                Form::Cone { .. } => true,
                _ => false,
            })
    };
    if hole && !stops(a, x, origin) && !stops(b, y, second.0) {
        for (m, n) in p.iter().zip(&q) {
            if differ(m.2, n.2, same) {
                out.sizes.push([2.0 * m.2, 2.0 * n.2]);
            }
        }
        return out;
    }
    // How much longer each wall is, and where its ends went.
    let mut went: Vec<f64> = Vec::new();
    let mut longer: Vec<(f64, Vec3)> = Vec::new();
    let mut stands: Vec<f64> = Vec::new();
    for (m, n) in p.iter().zip(&q) {
        if differ(m.2, n.2, same) {
            out.sizes.push([2.0 * m.2, 2.0 * n.2]);
        }
        let from = a.ends(x, (origin, way, m.2), same);
        // Both from one place on the axis.
        let to = b
            .ends(y, (second.0, way, n.2), same)
            .map(|e| e.map(|e| e + off.dot(way)));
        let [lo, hi] = [0, 1].map(|i| from[i].zip(to[i]).map(|(p, q)| q - p));
        // An end cut square on the one and not on the other lies elsewhere by no one amount.
        if out.through.is_none() && (0..2).any(|i| from[i].is_some() != to[i].is_some()) {
            out.depth = true;
        }
        went.extend(lo.iter().chain(&hi));
        stands.extend(from.iter().flatten());
        let d = hi.unwrap_or(0.0) - lo.unwrap_or(0.0);
        if d.abs() > same {
            let end = hi.filter(|h| h.abs() > same).or(lo).unwrap_or(0.0);
            longer.push((d, way * end));
        }
    }
    let together = |d: &f64| went.iter().all(|e| !differ(*d, *e, same));
    if let Some(d) = went
        .first()
        .filter(|d| went.len() > 1 && d.abs() > same && together(d))
    {
        out.by += way * *d;
        longer.clear();
    }
    // A keyway may stop short of the hole's ends: every flat square to the axis, and every round
    // across it, stays, or goes with the ends when all of them went.
    let across = |s: &Side<'_>, faces: &[usize], rounds: &[Round], o: Vec3| -> Vec<[f64; 2]> {
        let open: Vec<usize> = faces
            .iter()
            .copied()
            .filter(|f| !(out.through.is_some() && closes(s, *f, o, way, same)))
            .collect();
        let flats = planes(s, &open, same).into_iter();
        let flats = flats
            .map(|(n, at)| (n.dot(way), at))
            .filter(|(c, _)| c.abs() >= PARALLEL)
            .map(|(c, at)| [c.signum(), c.signum() * at - origin.dot(way)]);
        let ends = rounds.iter().filter(|r| r.1.dot(way).abs() < 0.1);
        flats
            .chain(ends.map(|r| [2.0 + r.2, (r.0 - origin).dot(way)]))
            .collect()
    };
    let mut left = across(b, y, &theirs, second.0);
    let mine = across(a, x, &others, origin);
    let sorts = |l: &[[f64; 2]]| l.iter().map(|e| [e[0]]).collect::<Vec<_>>();
    // One more or one fewer is another shape, not another depth.
    let sorted = !unlike(&sorts(&mine), &sorts(&left), same);
    let gone = went.iter().all(|d| d.abs() > same);
    let mut stray: Vec<[f64; 2]> = Vec::new();
    for [kind, at] in mine {
        let found = left.iter().position(|[k, to]| {
            let d = to - at;
            let may = gone || stands.iter().any(|e| !differ(at, *e, same));
            !differ(kind, *k, same)
                && (d.abs() <= same || may && went.iter().any(|e| !differ(d, *e, same)))
        });
        if found.map(|i| left.swap_remove(i)).is_none() {
            stray.push([kind, at]);
        }
    }
    out.shape |= !sorted;
    // Nothing but the one flat, a keyway's end say, went elsewhere in a hole that goes through.
    let one = match (stray.as_slice(), left.as_slice()) {
        ([[side, at]], [[_, to]])
            if hole && *side < 2.0 && ends == [false; 2] && longer.is_empty() && !out.depth =>
        {
            Some((side * (at - to), way * (to - at)))
        }
        _ => None,
    };
    out.depth |= sorted && one.is_none() && !stray.is_empty();
    if sorted && let Some(one) = one {
        longer.push(one);
    }
    match longer.as_slice() {
        [] => {}
        _ if !hole => out.shape = true,
        // Its far end came away with the floor.
        _ if out.through.is_some() => {}
        [one] => out.deeper = Some(*one),
        _ => out.depth = true,
    }
    out
}

/// Whether face `f` shuts a hole round the axis `way` through `origin`, as a floor, a drill's point
/// or a ball's end does: it comes to the axis, or its edge is one ring. A step or a chamfer has two.
fn closes(s: &Side<'_>, f: usize, origin: Vec3, way: Vec3, same: f64) -> bool {
    let Some(face) = s.shape.faces.get(f) else {
        return false;
    };
    match face.form {
        Form::Cylinder { .. } | Form::Torus { .. } => return false,
        // A keyway's own floor lies along the hole.
        Form::Plane { normal, .. } if s.to.vector(normal).dot(way).abs() < 0.1 => return false,
        _ => {}
    }
    if let Form::Plane { .. } = face.form {
        return covers(s, f, origin, way);
    }
    let (_, [near, ring]) = reach(&s.points(&[f]), origin, way);
    ring > same && (near <= same || !differ(near, ring, 0.01 * ring))
}

/// Whether the axis `way` through `origin` goes through the flat `f`, not past it or through a hole
/// in it: a line from there crosses its outline an odd number of times.
fn covers(s: &Side<'_>, f: usize, origin: Vec3, way: Vec3) -> bool {
    let edges = s.shape.faces.get(f).map_or(&[][..], |f| &f.edges);
    let Some(u) = (UNEVEN - way * UNEVEN.dot(way)).normalized() else {
        return false;
    };
    let v = way.cross(u);
    let flat = |p: &Vec3| {
        let w = s.to.point(*p) - origin;
        [w.dot(u), w.dot(v)]
    };
    let mut odd = false;
    for e in edges.iter().filter_map(|e| s.shape.edges.get(*e)) {
        for w in e.points.windows(2) {
            let [[x, y], [z, t]] = [w.first(), w.last()].map(|p| p.map_or([0.0; 2], flat));
            odd ^= (y > 0.0) != (t > 0.0) && x + (z - x) * (y / (y - t)) > 0.0;
        }
    }
    odd
}

/// Whether the cones of two holes are not each other's: a drill's point or a chamfer more or
/// fewer, at another angle, or a chamfer of another size.
fn cones(
    a: &Side<'_>,
    x: &[usize],
    b: &Side<'_>,
    y: &[usize],
    origins: [Vec3; 2],
    way: Vec3,
    same: f64,
) -> bool {
    let of = |s: &Side<'_>, faces: &[usize], o: Vec3| -> Vec<(bool, f64, f64, f64)> {
        faces
            .iter()
            .filter_map(|f| {
                let Form::Cone {
                    axis, half_angle, ..
                } = s.shape.faces.get(*f)?.form
                else {
                    return None;
                };
                let point = closes(s, *f, o, way, same);
                let ([l, h], _) = reach(&s.points(&[*f]), o, way);
                // A point is as long as its hole is wide.
                let long = if point { 0.0 } else { h - l };
                Some((point, half_angle, s.to.vector(axis).dot(way), long))
            })
            .collect()
    };
    let (p, mut q) = (of(a, x, origins[0]), of(b, y, origins[1]));
    // One that opens the hole up took its floor with it.
    let open = |l: &[(bool, f64, f64, f64)]| !l.iter().any(|c| c.0);
    let skip = |l: Vec<(bool, f64, f64, f64)>, other: bool| -> Vec<_> {
        l.into_iter().filter(|c| !(c.0 && other)).collect()
    };
    let shut =
        |s: &Side<'_>, faces: &[usize], o: Vec3| faces.iter().any(|f| closes(s, *f, o, way, same));
    let went = [
        open(&q) && !shut(b, y, origins[1]),
        open(&p) && !shut(a, x, origins[0]),
    ];
    let p = skip(p, went[0]);
    q = skip(q, went[1]);
    let all = p.iter().all(|c| {
        let found = q.iter().position(|d| {
            c.0 == d.0
                && !differ(c.1, d.1, 1e-6)
                && !differ(c.2, d.2, SQUARE)
                && !differ(c.3, d.3, same)
        });
        found.map(|i| q.swap_remove(i)).is_some()
    });
    !(all && q.is_empty())
}

/// Whether the faces that are neither flats square to or along `way`, nor walls, nor cones, are not
/// each other's: their sizes, and a flat's slant.
fn rest(a: &Side<'_>, x: &[usize], b: &Side<'_>, y: &[usize], way: Vec3, same: f64) -> bool {
    let of = |s: &Side<'_>, faces: &[usize]| -> Vec<[f64; 3]> {
        faces
            .iter()
            .filter_map(|f| s.shape.faces.get(*f))
            .filter_map(|f| match f.form {
                Form::Plane { normal, .. } => {
                    let c = s.to.vector(normal).dot(way).abs();
                    (c > 0.01 && c < 1.0 - SQUARE).then_some([1.0, 1000.0 * c, 0.0])
                }
                Form::Sphere { radius, .. } => Some([3.0, radius, 0.0]),
                Form::Torus { minor, .. } => Some([5.0, minor.abs(), 0.0]),
                Form::Free(_) | Form::Unread => Some([7.0, 0.0, 0.0]),
                Form::Cylinder { .. } | Form::Cone { .. } => None,
            })
            .collect()
    };
    let free = |s: &Side<'_>, faces: &[usize]| {
        faces
            .iter()
            .filter_map(|f| s.shape.faces.get(*f))
            .any(|f| matches!(f.form, Form::Free(_) | Form::Unread))
    };
    unlike(&of(a, x), &of(b, y), same) || free(a, x) || free(b, y)
}

/// The planes among `faces`, one for flats that lie in one: the way out of the material and how far
/// along it.
fn planes(s: &Side<'_>, faces: &[usize], same: f64) -> Vec<(Vec3, f64)> {
    let mut out: Vec<(Vec3, f64)> = Vec::new();
    for f in faces.iter().filter_map(|f| s.shape.faces.get(*f)) {
        if let Form::Plane { normal, point } = f.form {
            let n = s.to.vector(normal);
            let at = s.to.point(point).dot(n);
            let known = |(m, e): &(Vec3, f64)| m.dot(n) >= PARALLEL && !differ(*e, at, same);
            if !out.iter().any(known) {
                out.push((n, at));
            }
        }
    }
    out
}

/// How far `faces` reach along the unit `way`. A round's edge points may stop short of its farthest.
pub(crate) fn spread(s: &Side<'_>, faces: &[usize], way: Vec3) -> [f64; 2] {
    let points = s.points(faces);
    let [mut lo, mut hi] = points
        .iter()
        .map(|p| p.dot(way))
        .fold([f64::INFINITY, f64::NEG_INFINITY], |[l, h], x| {
            [l.min(x), h.max(x)]
        });
    for (o, axis, r, ..) in s.rounds(faces) {
        if axis.dot(way).abs() < SQUARE {
            let c = o.dot(way);
            if c + r > hi && c + r - hi < REACHES * r {
                hi = c + r;
            }
            if c - r < lo && lo - c + r < REACHES * r {
                lo = c - r;
            }
        }
    }
    [lo, hi]
}

/// Slots, pockets and pads: a box of walls, corners and floors. `ways` is the way down into each and
/// the way across it ([`Side::down`]).
fn hollow(
    a: &Side<'_>,
    x: &[usize],
    b: &Side<'_>,
    y: &[usize],
    ways: [Option<(Vec3, Vec3)>; 2],
    same: f64,
) -> Told {
    let mut out = Told::default();
    let [Some((down, wide)), Some((other, _))] = ways else {
        out.shape = true;
        return out;
    };
    let long = down.cross(wide);
    let size = [down, wide, long]
        .map(|w| a.extent(x, w))
        .into_iter()
        .fold(0.0, f64::max);
    if down.cross(other).len() * size > same {
        out.shape = true;
        return out;
    }
    // Along and across: where both sides are, so what it moved by and what it grew by.
    let ways = [wide, long];
    let went = ways.map(|w| {
        let ([l, h], [m, n]) = (spread(a, x, w), spread(b, y, w));
        [m - l, n - h]
    });
    for (w, [lo, hi]) in ways.into_iter().zip(went) {
        let middle = 0.5 * (lo + hi);
        // One side where it was is a longer slot, not a moved one.
        if lo.abs() > same && hi.abs() > same && middle.abs() > same {
            out.by += w * middle;
        }
        out.sides |= differ(lo, hi, same);
    }
    // The floors, by how far along `down` each went.
    let (p, q) = (planes(a, x, same), planes(b, y, same));
    let floors = |l: &[(Vec3, f64)]| {
        let mut out: Vec<[f64; 2]> = l
            .iter()
            .filter(|(n, _)| n.dot(down).abs() >= PARALLEL)
            .map(|(n, at)| [n.dot(down).signum(), at * n.dot(down).signum()])
            .collect();
        out.sort_by(|m, n| m[0].total_cmp(&n[0]).then(m[1].total_cmp(&n[1])));
        out
    };
    let (f, g) = (floors(&p), floors(&q));
    let sides = |l: &[[f64; 2]]| l.iter().map(|f| f[0]).collect::<Vec<_>>();
    if f.is_empty() != g.is_empty() {
        out.through = Some(!f.is_empty());
        out.shape |= f.len() + g.len() > 1;
    } else if sides(&f) != sides(&g) {
        out.shape = true;
    } else if let Some([side, _]) = f.first() {
        let fell: Vec<f64> = f.iter().zip(&g).map(|(f, g)| g[1] - f[1]).collect();
        let first = fell.first().copied().unwrap_or(0.0);
        let level = fell.iter().all(|d| !differ(*d, first, same));
        let facing = f.iter().any(|f| f[0] != *side);
        match (level, facing) {
            (true, _) if first.abs() <= same => {}
            (true, true) => out.by += down * first,
            (true, false) => out.deeper = Some((-side * first, down * first)),
            _ => out.depth = true,
        }
    }
    let fell = out.deeper.map_or(Vec3::ZERO, |d| d.1);
    // Every other flat must have gone along with the whole, or be one of the four sides.
    let mut left: Vec<(Vec3, f64)> = walls_of(&q, down);
    let at_side = |n: Vec3, at: f64| {
        ways.into_iter()
            .zip(went)
            .find(|(w, _)| w.dot(n).abs() >= PARALLEL)
            .map(|(w, [lo, hi])| {
                let up = w.dot(n) > 0.0;
                let [l, h] = spread(a, x, w);
                let here = if up { at } else { -at };
                let gone = |d: f64| if up { d } else { -d };
                let mut may = Vec::new();
                if !differ(here, l, same) {
                    may.push(gone(lo));
                }
                if !differ(here, h, same) {
                    may.push(gone(hi));
                }
                may
            })
            .unwrap_or_default()
    };
    let by = out.by;
    let mut lost = false;
    for (n, at) in walls_of(&p, down) {
        let mut may = at_side(n, at);
        if may.is_empty() {
            may = vec![by.dot(n), (by + fell).dot(n)];
        }
        let found = left.iter().position(|(m, to)| {
            m.dot(n) >= PARALLEL && may.iter().any(|d| !differ(at + d, *to, 2.0 * same))
        });
        lost |= found.map(|i| left.swap_remove(i)).is_none();
    }
    out.shape |= lost || !left.is_empty();
    out.shape |= rounds(a, x, b, y, (down, ways), (by, went), same);
    out.shape |= rest_of(a, x, b, y, same);
    out
}

/// Whether what goes with a pad's walls, such as a round or a chamfer at its foot, is not the
/// other's.
fn beside_walls(
    a: &Side<'_>,
    x: &[usize],
    p: &[usize],
    b: &Side<'_>,
    y: &[usize],
    q: &[usize],
    same: f64,
) -> bool {
    let but = |all: &[usize], walls: &[usize]| -> Vec<usize> {
        all.iter().copied().filter(|f| !walls.contains(f)).collect()
    };
    let (x, y) = (but(x, p), but(y, q));
    // A flat by the way it faces and about how wide it is.
    let flats = |s: &Side<'_>, faces: &[usize]| -> Vec<[f64; 4]> {
        let faces = faces.iter().filter_map(|f| s.shape.faces.get(*f));
        faces
            .filter_map(|f| {
                let Form::Plane { normal, .. } = f.form else {
                    return None;
                };
                let edges = f.edges.iter().filter_map(|e| s.shape.edges.get(*e));
                let round: f64 = edges
                    .flat_map(|e| e.points.windows(2))
                    .filter_map(|w| Some((*w.last()? - *w.first()?).len()))
                    .sum();
                let n = s.to.vector(normal);
                Some([n.x, n.y, n.z, 2.0 * f.area / round.max(f64::MIN_POSITIVE)])
            })
            .collect()
    };
    let round = |s: &Side<'_>, faces: &[usize]| -> Vec<[f64; 1]> {
        s.rounds(faces).iter().map(|r| [r.2]).collect()
    };
    unlike(&flats(a, &x), &flats(b, &y), same)
        || unlike(&round(a, &x), &round(b, &y), same)
        || rest_of(a, &x, b, &y, same)
}

/// The planes that are not floors.
fn walls_of(l: &[(Vec3, f64)], down: Vec3) -> Vec<(Vec3, f64)> {
    let mut out = l.to_vec();
    out.retain(|(n, _)| n.dot(down).abs() < PARALLEL);
    out
}

/// Whether the rounds of a pocket are not each other's: of another radius, or gone neither with the
/// whole nor with one of its sides.
fn rounds(
    a: &Side<'_>,
    x: &[usize],
    b: &Side<'_>,
    y: &[usize],
    (down, ways): (Vec3, [Vec3; 2]),
    (by, went): (Vec3, [[f64; 2]; 2]),
    same: f64,
) -> bool {
    // The round ends of a slot are as wide as it is.
    let half = |s: &Side<'_>, faces: &[usize]| {
        ways.map(|w| spread(s, faces, w))
            .map(|[l, h]| 0.5 * (h - l))
    };
    let (ha, hb) = (half(a, x), half(b, y));
    let mut left = b.rounds(y);
    for (o, axis, r, hollow, _) in a.rounds(x) {
        let upright = axis.dot(down).abs() >= PARALLEL;
        let found = left.iter().position(|(q, way, s, h, _)| {
            let ends = ha
                .iter()
                .zip(&hb)
                .any(|(m, n)| !differ(r, *m, same) && !differ(*s, *n, same));
            let sized = !differ(r, *s, same) || upright && ends;
            let along = |(w, [lo, hi]): (Vec3, [f64; 2])| {
                let d = (*q - o).dot(w);
                // A corner's middle also goes by what its radius grew.
                let grew = s - r;
                [by.dot(w), lo, hi, lo + grew, hi - grew]
                    .iter()
                    .any(|e| !differ(d, *e, 2.0 * same))
            };
            hollow == *h
                && axis.dot(*way).abs() >= PARALLEL
                && sized
                && (!upright || ways.into_iter().zip(went).all(along))
        });
        if found.map(|i| left.swap_remove(i)).is_none() {
            return true;
        }
    }
    !left.is_empty()
}

/// Whether the faces of a pocket that are neither flat nor round walls are not each other's.
fn rest_of(a: &Side<'_>, x: &[usize], b: &Side<'_>, y: &[usize], same: f64) -> bool {
    let of = |s: &Side<'_>, faces: &[usize]| -> Vec<[f64; 3]> {
        faces
            .iter()
            .filter_map(|f| s.shape.faces.get(*f).map(|face| (*f, face)))
            .filter_map(|(f, face)| match face.form {
                Form::Cone {
                    half_angle, axis, ..
                } => {
                    let way = s.to.vector(axis);
                    Some([2.0, 1000.0 * half_angle, s.extent(&[f], way)])
                }
                Form::Sphere { radius, .. } => Some([3.0, radius, 0.0]),
                Form::Torus { major, minor, .. } => Some([5.0, major, minor.abs()]),
                Form::Free(_) | Form::Unread => Some([7.0, 0.0, 0.0]),
                Form::Plane { .. } | Form::Cylinder { .. } => None,
            })
            .collect()
    };
    let (p, q) = (of(a, x), of(b, y));
    unlike(&p, &q, same) || p.iter().chain(&q).any(|f| f[0] > 6.0)
}
