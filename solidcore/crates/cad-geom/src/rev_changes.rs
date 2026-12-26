//! What changed between two versions of one part, as a person would list it: a hole that moved, a
//! bore that grew, a face that sits higher, a pocket that is new ([`crate::rev_match`] says which
//! faces are the same; this only puts words to the rest).
//!
//! Every face that is not the same ends up in a row or beside one. A wrong pair here makes a wrong
//! sentence; it cannot turn a change into "the same".
//!
//! Not upstream (Millmold's comparison of a customer's new revision). No recursion.

use std::collections::BTreeSet;

use crate::det;
use crate::rev_match::{FaceMatch, Form, Limits, Matches, Shape, State};
use crate::rev_told::{Told, spread, told};
use crate::rigid::Rigid3;
use crate::vec_geom::Vec3Geom;
use cad_values::Vec3;

/// Unit directions this parallel are one.
pub(crate) const PARALLEL: f64 = 1.0 - 1e-6;
/// A round wall covering this much of its full turn is a hole or a boss, not a corner.
pub(crate) const WHOLE_TURN: f64 = 0.7;
/// A pocket this many times as long as it is wide is a slot.
const SLOT: f64 = 2.0;
/// A bore whose keyway comes this many times its radius from its axis is still told as a bore.
const KEYED: f64 = 1.6;
/// The most ways a raised block is looked for along.
const WAYS: usize = 4;
/// Of two possible partners the nearer is taken when the other is this many times as far.
const CLEARLY: f64 = 2.0;

/// What a row is about.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// A round hole or bore: its diameter, the smallest of a stepped one.
    Hole(f64),
    /// A round boss or pin: its diameter.
    Boss(f64),
    /// A hollow about twice as long as it is wide, or more: its width and length.
    Slot(f64, f64),
    /// Any other hollow: its width and length.
    Pocket(f64, f64),
    /// A raised block: its width and length.
    Pad(f64, f64),
    /// Part of a round: its radius.
    Round(f64),
    /// A cone: a chamfer round a hole, a taper.
    Cone,
    /// A flat face.
    Flat,
    /// Anything else.
    Surface,
}

/// What became of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    /// The same shape somewhere else, by this much.
    Moved(Vec3),
    /// The same axis with another diameter, from and to.
    Resized(f64, f64),
    /// A flat that moved this far out of the material (into it when negative).
    Offset {
        /// How far.
        out: f64,
        /// The same as a shift, in the new version's place.
        by: Vec3,
    },
    /// It goes all the way through now, or no longer does.
    Through(bool),
    /// Its shape changed: the row's two kinds say from what to what.
    Reshaped,
    /// The same but for this much, more than counts as the same; the largest at the points asked
    /// about where `points` says so.
    Slight {
        /// The largest distance found.
        by: f64,
        /// A free-form face: between the points asked about it may be more.
        points: bool,
    },
    /// Only where the face ends changed, and nothing listed beside it explains it.
    Outline,
    /// Only the new version has it.
    New,
    /// Only the old version has it.
    Gone,
    /// It could not be measured.
    Unsure,
}

/// What else changed on a feature.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Also {
    /// Its diameter, from and to.
    Size(f64, f64),
    /// Its depth: by how much it is deeper where one amount says it.
    Depth(Option<f64>),
    /// Its length or width: the row's two kinds say from what to what.
    Sides,
    /// It goes all the way through now, or no longer does.
    Through(bool),
    /// Anything else of its shape.
    Shape,
}

/// One version's side of a row.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// What it is.
    pub kind: Kind,
    /// The faces that changed, ascending.
    pub faces: Vec<usize>,
    /// Where to point at it: the middle of a hole, else a point on its largest face.
    pub at: Vec3,
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    /// What became of it.
    pub what: What,
    /// What changed on it besides.
    pub also: Vec<Also>,
    /// In the old version, in its own place.
    pub old: Option<Part>,
    /// In the new version.
    pub new: Option<Part>,
}

/// Faces that go together as one feature, some of them changed.
struct Group {
    /// The changed ones.
    main: Vec<usize>,
    /// The whole feature.
    whole: Vec<usize>,
}

/// A raised block.
pub(crate) struct Pad {
    /// Its walls, without what they stand on.
    pub(crate) walls: Vec<usize>,
    /// Its width and length.
    size: [f64; 2],
    /// The way its walls run and the way across it.
    pub(crate) ways: (Vec3, Vec3),
}

/// One version, moved where the other lies.
pub(crate) struct Side<'a> {
    pub(crate) shape: &'a Shape,
    pub(crate) to: Rigid3,
}

impl Side<'_> {
    pub(crate) fn points(&self, faces: &[usize]) -> Vec<Vec3> {
        faces
            .iter()
            .filter_map(|f| self.shape.faces.get(*f))
            .flat_map(|f| &f.edges)
            .filter_map(|e| self.shape.edges.get(*e))
            .flat_map(|e| &e.points)
            .map(|p| self.to.point(*p))
            .collect()
    }

    /// The middle of the outlines of `faces`, by length.
    fn middle(&self, faces: &[usize]) -> Option<Vec3> {
        let (mut sum, mut length) = (Vec3::ZERO, 0.0);
        for e in faces
            .iter()
            .filter_map(|f| self.shape.faces.get(*f))
            .flat_map(|f| &f.edges)
            .filter_map(|e| self.shape.edges.get(*e))
        {
            for w in e.points.windows(2) {
                if let [a, b] = w {
                    let l = (*b - *a).len();
                    sum += (*a + *b) * (0.5 * l);
                    length += l;
                }
            }
        }
        (length > 0.0).then(|| self.to.point(sum * (1.0 / length)))
    }

    /// `faces` as extents along the unit `way`.
    pub(crate) fn extent(&self, faces: &[usize], way: Vec3) -> f64 {
        let [lo, hi] = self
            .points(faces)
            .into_iter()
            .map(|p| p.dot(way))
            .fold([f64::INFINITY, f64::NEG_INFINITY], |[l, h], x| {
                [l.min(x), h.max(x)]
            });
        (hi - lo).max(0.0)
    }

    /// The round walls among `faces`: axis point, axis, radius, whether hollow, and how much of
    /// a full turn all the faces on that wall cover.
    pub(crate) fn rounds(&self, faces: &[usize]) -> Vec<(Vec3, Vec3, f64, bool, f64)> {
        let mut out: Vec<(Vec3, Vec3, f64, bool, Vec<Vec3>)> = Vec::new();
        for f in faces.iter().filter_map(|f| self.shape.faces.get(*f)) {
            let Form::Cylinder {
                origin,
                axis,
                radius,
            } = f.form
            else {
                continue;
            };
            let Some(inside) = f.inside.first() else {
                continue;
            };
            let hollow = f.form.side(inside) < 0.0;
            let points = f
                .edges
                .iter()
                .filter_map(|e| self.shape.edges.get(*e))
                .flat_map(|e| &e.points);
            let own: Vec<Vec3> = points.map(|p| self.to.point(*p)).collect();
            let (o, a) = (self.to.point(origin), self.to.vector(axis));
            if let Some(r) = out.iter_mut().find(|r| {
                r.3 == hollow
                    && (r.2 - radius).abs() <= 1e-9 * (1.0 + radius)
                    && one_axis((r.0, r.1), (o, a), 1e-6 * (1.0 + radius))
            }) {
                r.4.extend(own);
            } else {
                out.push((o, a, radius, hollow, own));
            }
        }
        out.into_iter()
            .map(|(o, a, radius, hollow, rims)| (o, a, radius, hollow, turn(o, a, &rims)))
            .collect()
    }

    /// Where the round wall of `radius` among `faces` starts and ends along `axis` from `origin`.
    /// `None` for an end that is not cut square, within `flat`.
    pub(crate) fn ends(
        &self,
        faces: &[usize],
        (origin, axis, radius): (Vec3, Vec3, f64),
        flat: f64,
    ) -> [Option<f64>; 2] {
        let on_it = |f: &&crate::rev_match::FaceShape| match f.form {
            Form::Cylinder {
                origin: o,
                axis: a,
                radius: r,
            } => {
                let own = (self.to.point(o), self.to.vector(a));
                (r - radius).abs() <= 1e-9 * (1.0 + radius)
                    && one_axis((origin, axis), own, 1e-6 * (1.0 + radius))
            }
            _ => false,
        };
        let runs: Vec<[f64; 2]> = faces
            .iter()
            .filter_map(|f| self.shape.faces.get(*f))
            .filter(on_it)
            .flat_map(|f| &f.edges)
            .filter_map(|e| self.shape.edges.get(*e))
            .map(|e| {
                let along = e
                    .points
                    .iter()
                    .map(|p| (self.to.point(*p) - origin).dot(axis));
                along.fold([f64::INFINITY, f64::NEG_INFINITY], |[l, h], x| {
                    [l.min(x), h.max(x)]
                })
            })
            .collect();
        let lo = runs.iter().map(|r| r[0]).fold(f64::INFINITY, f64::min);
        let hi = runs.iter().map(|r| r[1]).fold(f64::NEG_INFINITY, f64::max);
        let square = |at: f64| {
            runs.iter()
                .any(|[l, h]| (l - at).abs() <= flat && (h - at).abs() <= flat)
                .then_some(at)
        };
        [square(lo), square(hi)]
    }

    /// What the feature `whole` is.
    pub(crate) fn kind(&self, whole: &[usize]) -> Kind {
        let found = self.rounds(whole);
        let rounds = &found;
        let full = move |hollow: bool| {
            rounds
                .iter()
                .filter(move |r| r.3 == hollow && r.4 >= WHOLE_TURN)
                .map(|r| 2.0 * r.2)
        };
        let forms = || {
            whole
                .iter()
                .filter_map(|f| self.shape.faces.get(*f))
                .map(|f| &f.form)
        };
        let flats: Vec<Vec3> = forms()
            .filter_map(|f| match f {
                Form::Plane { normal, .. } => Some(self.to.vector(*normal)),
                _ => None,
            })
            .collect();
        let holes: Vec<f64> = full(true).collect();
        if let Some(d) = holes.iter().copied().reduce(f64::min) {
            // A pocket with a hole in its floor has walls that are not round.
            let axis = rounds.iter().find(|r| r.3).map_or(Vec3::Z, |r| r.1);
            if !flats.iter().any(|n| n.dot(axis).abs() < 0.1) || self.keyed(whole, rounds) {
                return Kind::Hole(d);
            }
        }
        if let ([_], Some(f)) = (whole, forms().next()) {
            return match f {
                Form::Plane { .. } => Kind::Flat,
                Form::Cylinder { radius, .. } => {
                    full(false).next().map_or(Kind::Round(*radius), Kind::Boss)
                }
                Form::Sphere { radius, .. } => Kind::Round(*radius),
                Form::Torus { minor, .. } => Kind::Round(minor.abs()),
                Form::Cone { .. } => Kind::Cone,
                Form::Free(_) | Form::Unread => Kind::Surface,
            };
        }
        if let Some(d) = full(false).reduce(f64::max) {
            return Kind::Boss(d);
        }
        // A step is a floor and the wall on one side of it: nothing faces that wall, so it has no
        // width of its own.
        let mut ways: Vec<Vec3> = Vec::new();
        for n in &flats {
            if !ways.iter().any(|w| w.dot(*n) >= PARALLEL) {
                ways.push(*n);
            }
        }
        let faces_none = |w: &Vec3| ways.iter().all(|v| v.dot(*w) > -PARALLEL);
        if matches!(ways.len(), 1 | 2) && ways.iter().all(faces_none) {
            return Kind::Flat;
        }
        if let Some(Pad { size: [w, l], .. }) = self.pad(whole) {
            return Kind::Pad(w, l);
        }
        let along = self.down(whole).map(|(d, n)| {
            let size = |way: Vec3| {
                let [lo, hi] = spread(self, whole, way);
                hi - lo
            };
            (size(n), size(d.cross(n)))
        });
        match along {
            // Sizes read off a model are not exactly what was typed.
            Some((w, l)) if l >= SLOT * w * (1.0 - 1e-6) => Kind::Slot(w, l),
            Some((w, l)) => Kind::Pocket(w, l),
            None => Kind::Surface,
        }
    }

    /// The walls of a raised block, without the floor it stands on, and how far apart they are both
    /// ways: material lies between each two that face away from each other. `None` when any lie
    /// across a gap, or there are not two pairs.
    pub(crate) fn pad(&self, whole: &[usize]) -> Option<Pad> {
        let forms = whole.iter().filter_map(|f| self.shape.faces.get(*f));
        let flats: Vec<Vec3> = forms
            .filter_map(|f| match f.form {
                Form::Plane { normal, .. } => Some(self.to.vector(normal)),
                _ => None,
            })
            .collect();
        // The walls may come without the floor: they all run along what is square to two of them.
        let mut tried: Vec<Vec3> = Vec::new();
        for n in &flats {
            for m in flats.iter().filter(|m| m.dot(*n).abs() < 0.01) {
                let Some(down) = m.cross(*n).normalized() else {
                    continue;
                };
                if tried.len() >= WAYS || tried.iter().any(|d| d.dot(down).abs() >= PARALLEL) {
                    continue;
                }
                tried.push(down);
                if let Some(pad) = self.pad_down(whole, down, *n) {
                    return Some(pad);
                }
            }
        }
        None
    }

    /// The raised block that stands along `down`, with walls that face along `across`.
    fn pad_down(&self, whole: &[usize], down: Vec3, across: Vec3) -> Option<Pad> {
        let upright = |f: &usize| match self.shape.faces.get(*f).map(|f| &f.form) {
            Some(Form::Plane { normal, .. }) => self.to.vector(*normal).dot(down).abs() < 0.01,
            Some(Form::Cylinder { axis, .. }) => self.to.vector(*axis).dot(down).abs() >= PARALLEL,
            _ => false,
        };
        let walls: Vec<usize> = whole.iter().copied().filter(upright).collect();
        let mut wide = [None, None];
        for f in walls.iter().filter_map(|f| self.shape.faces.get(*f)) {
            let Form::Plane { normal, point } = f.form else {
                continue;
            };
            let (n, p) = (self.to.vector(normal), self.to.point(point));
            for g in walls.iter().filter_map(|f| self.shape.faces.get(*f)) {
                let Form::Plane {
                    normal: m,
                    point: q,
                } = g.form
                else {
                    continue;
                };
                if n.dot(self.to.vector(m)) > -PARALLEL {
                    continue;
                }
                let between = (p - self.to.point(q)).dot(n);
                if between <= 0.0 {
                    return None;
                }
                let way = usize::from(n.dot(across).abs() < PARALLEL);
                if let Some(w) = wide.get_mut(way) {
                    *w = Some(w.unwrap_or(0.0_f64).max(between));
                }
            }
        }
        let [Some(w), Some(l)] = wide else {
            return None;
        };
        let across = if w <= l { across } else { across.cross(down) };
        Some(Pad {
            walls,
            size: [w.min(l), w.max(l)],
            ways: (down, across),
        })
    }

    /// Whether the hollow `whole` is a bore with a keyway or a flat: walls that cut into its round,
    /// and hardly wider than it.
    fn keyed(&self, whole: &[usize], rounds: &[(Vec3, Vec3, f64, bool, f64)]) -> bool {
        let full = rounds.iter().filter(|r| r.3 && r.4 >= WHOLE_TURN);
        let Some((o, axis, r, ..)) = full.max_by(|a, b| a.2.total_cmp(&b.2)) else {
            return false;
        };
        let across = |f: &usize| match self.shape.faces.get(*f)?.form {
            Form::Plane { normal, point } => {
                let n = self.to.vector(normal);
                (n.dot(*axis).abs() < 0.1).then(|| (self.to.point(point) - *o).dot(n).abs())
            }
            _ => None,
        };
        let away = |p: &Vec3| {
            let w = *p - *o;
            (w - *axis * w.dot(*axis)).len()
        };
        whole.iter().filter_map(across).any(|d| d < 0.99 * r)
            && self.points(whole).iter().all(|p| away(p) <= KEYED * r)
    }

    /// The way one looks down the hollow `whole`, along a corner's axis, else square to the most
    /// walls; and square to the two walls nearest each other.
    pub(crate) fn down(&self, whole: &[usize]) -> Option<(Vec3, Vec3)> {
        let faces = whole.iter().filter_map(|f| self.shape.faces.get(*f));
        let flats: Vec<Vec3> = faces
            .filter_map(|f| match f.form {
                Form::Plane { normal, .. } => Some(self.to.vector(normal)),
                _ => None,
            })
            .collect();
        let rounds = self.rounds(whole);
        let square = |d: Vec3| flats.iter().filter(|n| n.dot(d).abs() < 0.01).count();
        let ways = rounds.iter().map(|r| r.1).chain(flats.iter().copied());
        let down = ways.fold(None, |best: Option<Vec3>, d| match best {
            Some(b) if square(b) >= square(d) => Some(b),
            _ => Some(d),
        })?;
        let mut best: Option<(f64, Vec3)> = None;
        for n in flats.iter().filter(|n| n.dot(down).abs() < 0.01) {
            let w = self.extent(whole, *n);
            if best.is_none_or(|(b, _)| w < b) {
                best = Some((w, *n));
            }
        }
        best.map(|(_, n)| (down, n))
    }

    /// The row's side for `g`, in the version's own place.
    fn part(&self, g: &Group, faces: Vec<usize>) -> Part {
        let kind = self.kind(&g.whole);
        let middle = self.middle(&g.whole).unwrap_or(Vec3::ZERO);
        let largest = faces
            .iter()
            .filter_map(|f| self.shape.faces.get(*f))
            .filter(|f| !f.inside.is_empty())
            .max_by(|a, b| a.area.total_cmp(&b.area));
        let at = match (kind, largest) {
            (Kind::Hole(_), _) | (_, None) => middle,
            (_, Some(f)) => {
                let own = f.inside.iter().fold(Vec3::ZERO, |s, i| s + i.at)
                    * (1.0 / f.inside.len() as f64);
                f.inside
                    .iter()
                    .min_by(|a, b| (a.at - own).len2().total_cmp(&(b.at - own).len2()))
                    .map_or(middle, |i| self.to.point(i.at))
            }
        };
        Part {
            kind,
            faces,
            at: self.to.inverse().point(at),
        }
    }
}

/// How much of a full turn the outlines `rims` of a round wall go about its axis: a wall cut off
/// at a slant or broken into by a cross hole still goes all the way.
fn turn(origin: Vec3, axis: Vec3, rims: &[Vec3]) -> f64 {
    let Some(x) = rims.iter().find_map(|p| {
        let off = *p - origin;
        (off - axis * off.dot(axis)).normalized()
    }) else {
        return 0.0;
    };
    let y = axis.cross(x);
    let angle = |p: &Vec3| det::atan2((*p - origin).dot(y), (*p - origin).dot(x));
    let mut angles: Vec<f64> = rims.iter().map(angle).collect();
    angles.sort_by(f64::total_cmp);
    let round = angles.first().map(|a| a + std::f64::consts::TAU);
    let next = angles.iter().skip(1).copied().chain(round);
    let widest = angles
        .iter()
        .zip(next)
        .map(|(a, b)| b - a)
        .fold(0.0, f64::max);
    1.0 - widest / std::f64::consts::TAU
}

pub(crate) fn one_axis(a: (Vec3, Vec3), b: (Vec3, Vec3), within: f64) -> bool {
    let off = b.0 - a.0;
    a.1.dot(b.1).abs() >= PARALLEL && (off - a.1 * off.dot(a.1)).len() <= within
}

/// The faces of `state` in features, by what [`features`](changes) says goes with each.
fn groups(
    matches: &[FaceMatch],
    feature: &dyn Fn(usize) -> Vec<usize>,
    wanted: impl Fn(&FaceMatch) -> bool,
) -> Vec<Group> {
    let is = |f: usize| matches.get(f).is_some_and(&wanted);
    let mut out: Vec<Group> = Vec::new();
    let mut done = BTreeSet::new();
    for f in (0..matches.len()).filter(|f| is(*f)) {
        if done.contains(&f) {
            continue;
        }
        let mut whole = feature(f);
        whole.push(f);
        whole.sort_unstable();
        whole.dedup();
        let main: Vec<usize> = whole
            .iter()
            .copied()
            .filter(|g| is(*g) && !done.contains(g))
            .collect();
        done.extend(main.iter().copied());
        // The face a hole breaks out through can come with the hole, a sloped one say: it is no
        // part of it where it has not changed and the hole does not come with it.
        whole.retain(|g| main.contains(g) || feature(*g).iter().any(|h| main.contains(h)));
        out.push(Group { main, whole });
    }
    out
}

/// The shift that lays every face of `a` on one of `b` of the same kind and nearly the same size,
/// and those pairs.
fn shift(
    a: &Side<'_>,
    ga: &Group,
    b: &Side<'_>,
    gb: &Group,
    within: f64,
) -> Option<(Vec3, Vec<(usize, usize)>)> {
    if ga.whole.len() != gb.whole.len() {
        return None;
    }
    let by = b.middle(&gb.whole)? - a.middle(&ga.whole)?;
    let tight = 10.0 * within;
    // The middle of a flat's outline also goes by the holes in it: one over the other lies further
    // out or in, and any other must have gone with its whole outline.
    if let [f] = ga.whole.as_slice()
        && matches!(a.shape.faces.get(*f)?.form, Form::Plane { .. })
        && (offset(a, ga, b, gb).is_some() || !same_outline(a, ga, b, gb, by, tight))
    {
        return None;
    }
    let mut left: Vec<usize> = gb.whole.clone();
    let mut pairs = Vec::new();
    for f in &ga.whole {
        let (fa, ma) = (a.shape.faces.get(*f)?, a.middle(&[*f])?);
        let i = left.iter().position(|g| {
            b.shape
                .faces
                .get(*g)
                .zip(b.middle(&[*g]))
                .is_some_and(|(fb, mb)| {
                    (mb - ma - by).len() <= tight
                        && alike(&fa.form, &a.to, &fb.form, &b.to, tight)
                        && (fa.area - fb.area).abs() <= 0.01 * (fa.area + fb.area)
                })
        })?;
        pairs.push((*f, left.swap_remove(i)));
    }
    Some((by, pairs))
}

/// What a feature told as [`What::Moved`] is besides: the pairing allows for a little, and a little
/// more on a diameter is a change.
fn besides_moved(
    a: &Side<'_>,
    ga: &Group,
    b: &Side<'_>,
    gb: &Group,
    (by, pairs): &(Vec3, Vec<(usize, usize)>),
    same: f64,
) -> Vec<Also> {
    let mut out: Vec<Also> = Vec::new();
    let mut shape = false;
    let theirs = b.rounds(&gb.whole);
    for x in a.rounds(&ga.whole) {
        let from = (x.0 + *by, x.1);
        let Some(y) = theirs
            .iter()
            .filter(|y| y.3 == x.3 && one_axis(from, (y.0, y.1), 20.0 * same))
            .min_by(|p, q| (p.2 - x.2).abs().total_cmp(&(q.2 - x.2).abs()))
        else {
            shape = true;
            continue;
        };
        let whole = x.4 >= WHOLE_TURN && y.4 >= WHOLE_TURN;
        if (x.2 - y.2).abs() > same {
            if whole {
                out.push(Also::Size(2.0 * x.2, 2.0 * y.2));
            } else {
                shape = true;
            }
        }
        // Each square end along the axis, from one place. Both on together only says where the
        // whole wall now is.
        let off = (y.0 - x.0).dot(x.1);
        let p = a.ends(&ga.whole, (x.0, x.1, x.2), same);
        let q = b.ends(&gb.whole, (y.0, x.1, y.2), same);
        let [lo, hi] = [0, 1].map(|n| p[n].zip(q[n]).map(|(p, q)| q + off - p));
        let longer = match (lo, hi) {
            (Some(lo), Some(hi)) => hi - lo,
            (one, other) => one.or(other).unwrap_or(0.0),
        };
        if longer.abs() > same {
            if whole && x.3 {
                out.push(Also::Depth(Some(longer)));
            } else {
                shape = true;
            }
        }
    }
    let form = |s: &Side<'_>, f: usize| s.shape.faces.get(f).map(|f| moved_plane(&f.form, &s.to));
    // How far each flat is from its partner out of the material, and which way that is.
    let mut flats: Vec<(Vec3, f64)> = Vec::new();
    for (f, g) in pairs {
        if let (Some(Some((n, p))), Some(Some((_, q)))) = (form(a, *f), form(b, *g)) {
            flats.push((n, (q - p).dot(n)));
        }
        let (Some(x), Some(y)) = (a.shape.faces.get(*f), b.shape.faces.get(*g)) else {
            continue;
        };
        let round = matches!(x.form, Form::Cylinder { .. });
        shape |= !round && !alike(&x.form, &a.to, &y.form, &b.to, same);
    }
    // Two walls that face each other moved alike when nothing between them grew.
    shape |= flats.iter().enumerate().any(|(i, (n, d))| {
        let rest = flats.iter().skip(i + 1);
        rest.into_iter()
            .any(|(m, e)| n.dot(*m) <= -PARALLEL && (d + e).abs() > same)
    });
    out.dedup();
    if shape {
        out.push(Also::Shape);
    }
    out
}

/// A flat's way out of the material and a point of it.
fn moved_plane(form: &Form, to: &Rigid3) -> Option<(Vec3, Vec3)> {
    match form {
        Form::Plane { normal, point } => Some((to.vector(*normal), to.point(*point))),
        _ => None,
    }
}

/// How far the one end of a hole that lies elsewhere moved, all its walls being where they were:
/// into the material is negative, as for [`What::Offset`].
fn deeper(
    a: &Side<'_>,
    ga: &Group,
    b: &Side<'_>,
    gb: &Group,
    limits: Limits,
) -> Option<(f64, Vec3)> {
    let hole = |s: &Side<'_>, g: &Group| {
        matches!(s.kind(&g.whole), Kind::Hole(_)) && s.rounds(&g.main).is_empty()
    };
    let (ra, rb) = (a.rounds(&ga.whole), b.rounds(&gb.whole));
    if !hole(a, ga) || !hole(b, gb) || ra.len() != rb.len() {
        return None;
    }
    let mut found = None;
    for x in &ra {
        let y = rb.iter().find(|y| {
            y.3 == x.3
                && (y.2 - x.2).abs() <= limits.same
                && one_axis((x.0, x.1), (y.0, y.1), limits.near)
        })?;
        let off = (y.0 - x.0).dot(x.1);
        let p = a.ends(&ga.whole, (x.0, x.1, x.2), limits.same);
        let q = b.ends(&gb.whole, (y.0, x.1, y.2), limits.same);
        for ((p, q), way) in p.into_iter().zip(q).zip([-1.0, 1.0]) {
            let d = match (p, q) {
                (None, None) => continue,
                (Some(p), Some(q)) => q + off - p,
                _ => return None,
            };
            if d.abs() > limits.same && found.replace((-way * d, x.1 * d)).is_some() {
                return None;
            }
        }
    }
    found
}

/// Whether two surfaces are of one kind and size, the same way round.
fn alike(a: &Form, ta: &Rigid3, b: &Form, tb: &Rigid3, within: f64) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() <= within;
    let way = |x: Vec3, y: Vec3| ta.vector(x).dot(tb.vector(y));
    match (a, b) {
        (Form::Plane { normal: x, .. }, Form::Plane { normal: y, .. }) => way(*x, *y) >= PARALLEL,
        (
            Form::Cylinder {
                axis: x, radius: r, ..
            },
            Form::Cylinder {
                axis: y, radius: s, ..
            },
        ) => near(*r, *s) && way(*x, *y).abs() >= PARALLEL,
        (
            Form::Cone {
                axis: x,
                half_angle: g,
                ..
            },
            Form::Cone {
                axis: y,
                half_angle: h,
                ..
            },
        ) => (g - h).abs() <= 1e-6 && way(*x, *y) >= PARALLEL,
        (Form::Sphere { radius: r, .. }, Form::Sphere { radius: s, .. }) => near(*r, *s),
        (
            Form::Torus {
                major: r,
                minor: m,
                axis: x,
                ..
            },
            Form::Torus {
                major: s,
                minor: n,
                axis: y,
                ..
            },
        ) => near(*r, *s) && near(*m, *n) && way(*x, *y).abs() >= PARALLEL,
        (Form::Free(_), Form::Free(_)) => true,
        _ => false,
    }
}

/// The diameters of the round walls that changed on one axis, from and to.
fn resized(a: &Side<'_>, ga: &Group, b: &Side<'_>, gb: &Group, within: f64) -> Option<[f64; 2]> {
    let (ra, rb) = (a.rounds(&ga.main), b.rounds(&gb.main));
    let ([x], [y]) = (ra.as_slice(), rb.as_slice()) else {
        return None;
    };
    let whole = x.4 >= WHOLE_TURN && y.4 >= WHOLE_TURN;
    (whole && x.3 == y.3 && one_axis((x.0, x.1), (y.0, y.1), within))
        .then_some([2.0 * x.2, 2.0 * y.2])
}

/// How far a single flat moved out of the material, one lying over the other.
fn offset(a: &Side<'_>, ga: &Group, b: &Side<'_>, gb: &Group) -> Option<(f64, Vec3)> {
    let ([f], [g]) = (ga.main.as_slice(), gb.main.as_slice()) else {
        return None;
    };
    let (
        Form::Plane { normal, point },
        Form::Plane {
            normal: n,
            point: q,
        },
    ) = (&a.shape.faces.get(*f)?.form, &b.shape.faces.get(*g)?.form)
    else {
        return None;
    };
    let (n, m) = (b.to.vector(*n), a.to.vector(*normal));
    (n.dot(m) >= PARALLEL && over(&a.points(&ga.main), &b.points(&gb.main), n))
        .then(|| (b.to.point(*q) - a.to.point(*point)).dot(n))
        .map(|d| (d, n * d))
}

/// Whether the outline of `ga`, gone `by`, is that of `gb`.
fn same_outline(a: &Side<'_>, ga: &Group, b: &Side<'_>, gb: &Group, by: Vec3, within: f64) -> bool {
    let lines = |s: &Side<'_>, g: &Group, by: Vec3| -> Vec<Vec<Vec3>> {
        let edges = g.whole.iter().filter_map(|f| s.shape.faces.get(*f));
        edges
            .flat_map(|f| &f.edges)
            .filter_map(|e| s.shape.edges.get(*e))
            .map(|e| e.points.iter().map(|p| s.to.point(*p) + by).collect())
            .collect()
    };
    let (p, q) = (lines(a, ga, by), lines(b, gb, Vec3::ZERO));
    let on = |p: &[Vec<Vec3>], q: &[Vec<Vec3>]| {
        let close = |x: &Vec3| q.iter().any(|l| near_line(*x, l, within));
        p.iter().flatten().all(close)
    };
    on(&p, &q) && on(&q, &p)
}

/// Whether `x` lies `within` the curve given by `points`, which may bow out between two of them by
/// what its turn there says.
fn near_line(x: Vec3, points: &[Vec3], within: f64) -> bool {
    let turn = |i: usize| -> f64 {
        let at = |i: usize| points.get(i).copied();
        let step = |i: usize| Some((at(i + 1)? - at(i)?).normalized()?);
        let Some(before) = i.checked_sub(1) else {
            return 0.0;
        };
        step(before)
            .zip(step(i))
            .map_or(0.0, |(m, n)| m.cross(n).len())
    };
    points.windows(2).enumerate().any(|(i, w)| {
        let [p, q] = w else { return false };
        let run = *q - *p;
        let share = (x - *p).dot(run) / run.dot(run).max(f64::MIN_POSITIVE);
        let off = (x - (*p + run * share.clamp(0.0, 1.0))).len();
        // A round's arc rises an eighth of its chord times its turn.
        off <= within || off <= within + 0.15 * run.len() * turn(i).max(turn(i + 1)).min(1.0)
    })
}

/// Whether two sets of points lie over each other, seen along the unit `way`.
fn over(a: &[Vec3], b: &[Vec3], way: Vec3) -> bool {
    let Some(x) = [Vec3::X, Vec3::Y, Vec3::Z]
        .into_iter()
        .min_by(|p, q| p.dot(way).abs().total_cmp(&q.dot(way).abs()))
        .and_then(|e| (e - way * e.dot(way)).normalized())
    else {
        return false;
    };
    [x, way.cross(x)].into_iter().all(|d| meet(a, b, d))
}

fn meet(a: &[Vec3], b: &[Vec3], d: Vec3) -> bool {
    let run = |p: &[Vec3]| {
        p.iter()
            .map(|p| p.dot(d))
            .fold([f64::INFINITY, f64::NEG_INFINITY], |[l, h], x| {
                [l.min(x), h.max(x)]
            })
    };
    let ([a0, a1], [b0, b1]) = (run(a), run(b));
    a0 <= b1 && b0 <= a1
}

/// Whether two features take up some of the same room and are of one sort.
fn reshaped(a: &Side<'_>, ga: &Group, b: &Side<'_>, gb: &Group) -> bool {
    let (p, q) = (a.points(&ga.main), b.points(&gb.main));
    sort(a.kind(&ga.whole)) == sort(b.kind(&gb.whole))
        && [Vec3::X, Vec3::Y, Vec3::Z]
            .into_iter()
            .all(|d| meet(&p, &q, d))
}

/// How far two features are from being partners one way, and what that way is.
type Score<'s> = &'s dyn Fn(&Group, &Group) -> Option<(f64, What)>;

/// Pairs of `a` and `b` that are each other's nearest by `score`, clearly nearer than any other.
fn nearest(
    a: &[Option<Group>],
    b: &[Option<Group>],
    score: impl Fn(&Group, &Group) -> Option<(f64, What)>,
) -> Vec<(usize, usize, What)> {
    let mut all: Vec<(f64, usize, usize, What)> = Vec::new();
    for (i, x) in a.iter().enumerate() {
        for (j, y) in b.iter().enumerate() {
            if let (Some(x), Some(y)) = (x, y)
                && let Some((d, w)) = score(x, y)
            {
                all.push((d, i, j, w));
            }
        }
    }
    all.iter()
        .filter(|(d, i, j, _)| {
            all.iter()
                .filter(|(_, k, l, _)| (k == i) != (l == j))
                .all(|(e, ..)| *e >= CLEARLY * d && *e > *d)
        })
        .map(|(_, i, j, w)| (*i, *j, *w))
        .collect()
}

/// The rows: first what could not be measured, then what grew, moved, sits elsewhere, changed,
/// came and went, then small changes. `motion` carries the old version onto the new; `old_feature` and `new_feature` give the faces that go
/// with a face as one hole, slot or pocket.
#[must_use]
pub fn changes(
    old: &Shape,
    new: &Shape,
    matches: &Matches,
    motion: &Rigid3,
    limits: Limits,
    old_feature: &dyn Fn(usize) -> Vec<usize>,
    new_feature: &dyn Fn(usize) -> Vec<usize>,
) -> Vec<Change> {
    let a = Side {
        shape: old,
        to: *motion,
    };
    let b = Side {
        shape: new,
        to: Rigid3::IDENTITY,
    };
    let gone = |m: &FaceMatch| m.state == State::Changed;
    let wrap = |s: &Side<'_>, g: Vec<Group>| -> Vec<Option<Group>> {
        g.into_iter()
            .flat_map(|g| pads_apart(s, g))
            .map(Some)
            .collect()
    };
    let mut ours = wrap(&a, groups(&matches.old, old_feature, gone));
    let mut theirs = wrap(&b, groups(&matches.new, new_feature, gone));
    let mut out = Vec::new();
    unsure(&a, &b, matches, old_feature, new_feature, &mut out);
    let outline = |m: &[FaceMatch], f: usize| m.get(f).is_some_and(|m| m.state == State::Outline);
    let partners = |x: &Group, y: &Group| one_feature(&a, x, &b, y, &matches.old);
    let scores: [Score<'_>; 5] = [
        &|x, y| {
            resized(&a, x, &b, y, limits.near).map(|[d, e]| ((d - e).abs(), What::Resized(d, e)))
        },
        &|x, y| shift(&a, x, &b, y, limits.same).map(|(v, _)| (v.len(), What::Moved(v))),
        &|x, y| {
            offset(&a, x, &b, y)
                .or_else(|| deeper(&a, x, &b, y, limits))
                .map(|(out, by)| (out.abs(), What::Offset { out, by }))
        },
        &|x, y| {
            let d = a.middle(&x.whole).zip(b.middle(&y.whole));
            partners(x, y).then(|| (d.map_or(0.0, |(p, q)| (p - q).len()), What::Reshaped))
        },
        &|x, y| {
            let d = a.middle(&x.main).zip(b.middle(&y.main));
            let met = |f: &usize| {
                let with = matches.old.get(*f).map(|m| m.with.as_slice());
                with.unwrap_or_default().iter().any(|g| y.main.contains(g))
            };
            (x.main.iter().any(met) || reshaped(&a, x, &b, y))
                .then(|| (d.map_or(0.0, |(p, q)| (p - q).len()), What::Reshaped))
        },
    ];
    for score in scores {
        for (i, j, what) in nearest(&ours, &theirs, score) {
            let (Some(x), Some(y)) = (
                ours.get_mut(i).and_then(Option::take),
                theirs.get_mut(j).and_then(Option::take),
            ) else {
                continue;
            };
            let row = told(&a, &x.whole, &b, &y.whole, limits.same).and_then(Told::row);
            let (what, also) = match (what, row) {
                (What::Moved(_), Some((What::Moved(by), also))) => (What::Moved(by), also),
                (What::Moved(_), _) => {
                    let found = shift(&a, &x, &b, &y, limits.same);
                    let also = found.map(|f| besides_moved(&a, &x, &b, &y, &f, limits.same));
                    (what, also.unwrap_or_default())
                }
                (what, row) => row.unwrap_or((what, Vec::new())),
            };
            // A moved pocket's floor may lie on the plane it lay on.
            let with = |g: &Group, m: &[FaceMatch]| -> Vec<usize> {
                let moved = matches!(what, What::Moved(_));
                g.whole
                    .iter()
                    .copied()
                    .filter(|f| g.main.contains(f) || moved && outline(m, *f))
                    .collect()
            };
            out.push(Change {
                what,
                also,
                old: Some(a.part(&x, with(&x, &matches.old))),
                new: Some(b.part(&y, with(&y, &matches.new))),
            });
        }
    }
    let same = limits.same;
    with_their_tops(&a, &b, same, &mut out);
    ours.retain(|g| {
        let still = g.as_ref().and_then(|g| {
            still_there(
                (&a, g, old_feature),
                (&b, new_feature),
                [&matches.old, &matches.new],
                same,
            )
        });
        out.extend(still.clone());
        still.is_none()
    });
    theirs.retain(|g| {
        let still = g.as_ref().and_then(|g| {
            still_there(
                (&b, g, new_feature),
                (&a, old_feature),
                [&matches.new, &matches.old],
                same,
            )
        });
        out.extend(still.clone().map(turned));
        still.is_none()
    });
    for g in theirs.iter().flatten() {
        out.push(Change {
            what: What::New,
            also: Vec::new(),
            old: None,
            new: Some(b.part(g, g.main.clone())),
        });
    }
    for g in ours.iter().flatten() {
        out.push(Change {
            what: What::Gone,
            also: Vec::new(),
            old: Some(a.part(g, g.main.clone())),
            new: None,
        });
    }
    close(
        &a,
        &b,
        matches,
        limits,
        [old_feature, new_feature],
        &mut out,
    );
    for c in &mut out {
        if let (Some(old), Some(new)) = (&c.old, &mut c.new) {
            new.kind = named_as(old.kind, new.kind);
        }
    }
    out
}

/// `g` with each raised block in it as a group of its own: blocks that stand on one face come as one
/// feature with it. A block nothing changed on is left out.
fn pads_apart(s: &Side<'_>, mut g: Group) -> Vec<Group> {
    let Some((down, _)) = s.down(&g.whole) else {
        return flats_apart(s, g);
    };
    let square = |f: usize| {
        let form = s.shape.faces.get(f).map(|f| &f.form);
        matches!(form, Some(Form::Plane { normal, .. }) if s.to.vector(*normal).dot(down).abs() >= PARALLEL)
    };
    let mut left: Vec<usize> = g.whole.iter().copied().filter(|f| !square(*f)).collect();
    let mut pads = Vec::new();
    while let Some(f) = left.pop() {
        let mut one = vec![f];
        let mut next = 0;
        while let Some(f) = one.get(next).copied() {
            next += 1;
            for e in s.shape.edges.iter().filter(|e| e.faces.contains(&f)) {
                for h in &e.faces {
                    if let Some(i) = left.iter().position(|l| l == h) {
                        one.push(left.swap_remove(i));
                    }
                }
            }
        }
        one.sort_unstable();
        if s.pad(&one).is_some() {
            pads.push(one);
        }
    }
    let mut out = Vec::new();
    for whole in pads {
        let (main, rest) = g.main.iter().partition(|f| whole.contains(f));
        g.main = rest;
        g.whole.retain(|f| !whole.contains(f));
        out.push(Group { main, whole });
    }
    out.extend(flats_apart(s, g));
    out.retain(|g| !g.main.is_empty());
    out
}

/// `g` with each changed face as a group of its own when all of it is flats that face one way: the
/// tops of blocks and the face they stand on are one feature by nothing else.
fn flats_apart(s: &Side<'_>, g: Group) -> Vec<Group> {
    let mut ways = g.whole.iter().map(|f| match s.shape.faces.get(*f)?.form {
        Form::Plane { normal, .. } => Some(s.to.vector(normal)),
        _ => None,
    });
    let first = ways.next().flatten();
    if !first.is_some_and(|n| ways.all(|m| m.is_some_and(|m| m.dot(n) >= PARALLEL))) {
        return vec![g];
    }
    let alone = |f: usize| Group {
        main: vec![f],
        whole: vec![f],
    };
    g.main.into_iter().map(alone).collect()
}

/// The top of a boss or a pad that moved goes with it: it is no change of its own.
fn with_their_tops(a: &Side<'_>, b: &Side<'_>, same: f64, out: &mut Vec<Change>) {
    let raised = |c: &Change| {
        let kind = c.old.as_ref().map(|p| p.kind);
        match (kind, c.what) {
            (Some(Kind::Boss(_) | Kind::Pad(..)), What::Moved(by)) => Some(by),
            _ => None,
        }
    };
    let meets = |s: &Side<'_>, x: Option<&Part>, y: Option<&Part>| {
        x.zip(y).is_some_and(|(x, y)| {
            let on = |e: &crate::rev_match::EdgeShape, p: &Part| {
                e.faces.iter().any(|f| p.faces.contains(f))
            };
            s.shape.edges.iter().any(|e| on(e, x) && on(e, y))
        })
    };
    let (tops, mut rest): (Vec<Change>, Vec<Change>) =
        std::mem::take(out).into_iter().partition(|c| {
            matches!(
                (c.what, c.old.as_ref().map(|p| p.kind)),
                (What::Moved(_), Some(Kind::Flat))
            ) && c.also.is_empty()
        });
    for top in tops {
        let What::Moved(to) = top.what else { continue };
        // The walls do not say how high the top is: along its own way out it goes within `same`.
        let up = top.new.as_ref().and_then(|p| {
            let (n, _) = moved_plane(&b.shape.faces.get(*p.faces.first()?)?.form, &b.to)?;
            Some(n)
        });
        let with = |by: Vec3| {
            let off = by - to;
            off.len() <= 10.0 * same && up.is_some_and(|n| off.dot(n).abs() <= same)
        };
        let its = rest.iter_mut().find(|c| {
            raised(c).is_some_and(with)
                && meets(a, c.old.as_ref(), top.old.as_ref())
                && meets(b, c.new.as_ref(), top.new.as_ref())
        });
        let Some(c) = its else {
            rest.push(top);
            continue;
        };
        for (p, t) in [(&mut c.old, top.old), (&mut c.new, top.new)] {
            if let (Some(p), Some(t)) = (p, t) {
                p.faces.extend(t.faces);
            }
        }
    }
    *out = rest;
}

/// A hollow keeps the word it had when it only got longer or shorter.
fn named_as(old: Kind, new: Kind) -> Kind {
    match (old, new) {
        (Kind::Slot(..), Kind::Pocket(w, l)) => Kind::Slot(w, l),
        (Kind::Pocket(..), Kind::Slot(w, l)) => Kind::Pocket(w, l),
        _ => new,
    }
}

/// Of one sort: two holes, two pockets.
fn sort(k: Kind) -> usize {
    match k {
        Kind::Hole(_) => 0,
        Kind::Boss(_) => 1,
        Kind::Slot(..) | Kind::Pocket(..) => 2,
        Kind::Round(_) => 3,
        Kind::Cone => 4,
        Kind::Flat => 5,
        Kind::Surface => 6,
        Kind::Pad(..) => 7,
    }
}

/// The faces of the other version that those of `whole` are, but for where they end.
fn found_again<'m>(
    whole: &'m [usize],
    matches: &'m [FaceMatch],
) -> impl Iterator<Item = usize> + 'm {
    whole
        .iter()
        .filter_map(|f| matches.get(*f))
        .filter(|m| m.state == State::Outline || m.state.unchanged())
        .flat_map(|m| m.with.iter().copied())
}

/// Whether a part of the one hole, boss or pocket is a part of the other: a slot whose one end
/// moved still has its walls.
fn one_feature(a: &Side<'_>, ga: &Group, b: &Side<'_>, gb: &Group, old: &[FaceMatch]) -> bool {
    let kind = sort(a.kind(&ga.whole));
    (kind <= 2 || kind == 7)
        && kind == sort(b.kind(&gb.whole))
        && found_again(&ga.whole, old).any(|f| gb.whole.contains(&f))
}

/// The row of the feature `g` of `a`, whose changed faces have no partner, when the rest of it is
/// still a feature of `b`: a hole whose floor went is still a hole.
fn still_there(
    (a, g, own): (&Side<'_>, &Group, &dyn Fn(usize) -> Vec<usize>),
    (b, feature): (&Side<'_>, &dyn Fn(usize) -> Vec<usize>),
    [ours, theirs]: [&Vec<FaceMatch>; 2],
    same: f64,
) -> Option<Change> {
    let walls = |f: &usize| {
        let form = b.shape.faces.get(*f).map(|f| &f.form);
        form.is_some_and(|f| !matches!(f, Form::Plane { .. })) || g.whole.len() > 2
    };
    let found: Vec<usize> = found_again(&g.whole, ours).filter(walls).collect();
    let mut whole: Vec<usize> = found.iter().flat_map(|f| feature(*f)).collect();
    whole.extend(&found);
    whole.sort_unstable();
    whole.dedup();
    let is = |f: usize, s: State| theirs.get(f).is_some_and(|m| m.state == s);
    let main: Vec<usize> = found
        .iter()
        .copied()
        .filter(|f| is(*f, State::Outline))
        .collect();
    // One whose own faces changed too has a row of its own.
    if main.is_empty() || whole.iter().any(|f| is(*f, State::Changed)) {
        return None;
    }
    let y = Group { main, whole };
    let other = sort(b.kind(&y.whole));
    let mut whole = g.whole.clone();
    // A keyway that stops partway down its bore is a feature of its own, with its floor; one that
    // goes through is part of the bore: the bore with its keyway in both.
    if other == 0 && sort(a.kind(&whole)) == 2 {
        whole.extend(found_again(&y.whole, theirs).flat_map(own));
        whole.sort_unstable();
        whole.dedup();
    }
    let kind = sort(a.kind(&whole));
    if kind > 2 || kind != other {
        return None;
    }
    let x = Group {
        main: g.main.clone(),
        whole,
    };
    let (what, also) = told(a, &x.whole, b, &y.whole, same)?
        .row()
        .unwrap_or((What::Reshaped, Vec::new()));
    Some(Change {
        what,
        also,
        old: Some(a.part(&x, x.main.clone())),
        new: Some(b.part(&y, y.main.clone())),
    })
}

/// A row told from the new version to the old, the other way round.
fn turned(c: Change) -> Change {
    let what = match c.what {
        What::Moved(v) => What::Moved(v * -1.0),
        What::Resized(x, y) => What::Resized(y, x),
        What::Offset { out, by } => What::Offset {
            out: -out,
            by: by * -1.0,
        },
        What::Through(t) => What::Through(!t),
        w => w,
    };
    let also = c.also.into_iter().map(|a| match a {
        Also::Size(x, y) => Also::Size(y, x),
        Also::Depth(d) => Also::Depth(d.map(|d| -d)),
        Also::Through(t) => Also::Through(!t),
        a => a,
    });
    Change {
        what,
        also: also.collect(),
        old: c.new,
        new: c.old,
    }
}

/// The rows of faces that are the same but for a little, a feature a row, and of faces whose
/// outline alone changed with nothing listed beside them.
fn close(
    a: &Side<'_>,
    b: &Side<'_>,
    matches: &Matches,
    limits: Limits,
    [old_feature, new_feature]: [&dyn Fn(usize) -> Vec<usize>; 2],
    out: &mut Vec<Change>,
) {
    // A surface of another size that also ends elsewhere is told by its size.
    let little =
        |m: &FaceMatch| m.state == State::Slight || m.state == State::Outline && m.off(limits);
    let theirs = |main: &[usize]| {
        let mut to: Vec<usize> = main
            .iter()
            .filter_map(|f| matches.old.get(*f))
            .flat_map(|m| m.with.iter().copied())
            .collect();
        to.sort_unstable();
        to.dedup();
        let whole = to
            .iter()
            .flat_map(|f| new_feature(*f))
            .chain(to.iter().copied());
        let whole: BTreeSet<usize> = whole.collect();
        Group {
            main: to,
            whole: whole.into_iter().collect(),
        }
    };
    for g in groups(&matches.old, old_feature, little) {
        let told = g.main.iter().filter_map(|f| matches.old.get(*f));
        let (by, points) = told.fold((0.0_f64, false), |(d, p), m| {
            (d.max(m.apart), p || m.spacing.is_some())
        });
        let to = theirs(&g.main);
        out.push(Change {
            what: What::Slight { by, points },
            also: Vec::new(),
            old: Some(a.part(&g, g.main.clone())),
            new: Some(b.part(&to, to.main.clone())),
        });
    }
    // A face beside one that changed, or that a row tells of, ends where that one now is.
    let listed = |new: bool| -> BTreeSet<usize> {
        let parts = out
            .iter()
            .filter_map(|c| if new { c.new.as_ref() } else { c.old.as_ref() });
        parts.flat_map(|p| p.faces.iter().copied()).collect()
    };
    let (told_old, told_new) = (listed(false), listed(true));
    let explained = |shape: &Shape, m: &[FaceMatch], told: &BTreeSet<usize>, f: usize| {
        shape.edges.iter().any(|e| {
            e.faces.contains(&f)
                && e.faces.iter().any(|g| {
                    let state = m.get(*g).map(|m| m.state);
                    told.contains(g) || matches!(state, Some(State::Changed | State::Unsure))
                })
        })
    };
    for (f, m) in matches.old.iter().enumerate() {
        // One row for a face the other version splits, told from the first of its pieces.
        if m.state != State::Outline
            || m.off(limits)
            || m.with
                .first()
                .and_then(|g| matches.new.get(*g))
                .and_then(|n| n.with.first())
                != Some(&f)
        {
            continue;
        }
        let ours: Vec<usize> = m
            .with
            .first()
            .and_then(|g| matches.new.get(*g))
            .map(|n| n.with.clone())
            .unwrap_or_default();
        if ours
            .iter()
            .any(|f| explained(a.shape, &matches.old, &told_old, *f))
            || m.with
                .iter()
                .any(|g| explained(b.shape, &matches.new, &told_new, *g))
        {
            continue;
        }
        let alone = |main: Vec<usize>| Group {
            whole: main.clone(),
            main,
        };
        let (x, y) = (alone(ours), alone(m.with.clone()));
        out.push(Change {
            what: What::Outline,
            also: Vec::new(),
            old: Some(a.part(&x, x.main.clone())),
            new: Some(b.part(&y, y.main.clone())),
        });
    }
}

/// The rows of what could not be measured, each version on its own.
fn unsure(
    a: &Side<'_>,
    b: &Side<'_>,
    matches: &Matches,
    old_feature: &dyn Fn(usize) -> Vec<usize>,
    new_feature: &dyn Fn(usize) -> Vec<usize>,
    out: &mut Vec<Change>,
) {
    let is = |m: &FaceMatch| m.state == State::Unsure;
    for g in groups(&matches.old, old_feature, is) {
        out.push(Change {
            what: What::Unsure,
            also: Vec::new(),
            old: Some(a.part(&g, g.main.clone())),
            new: None,
        });
    }
    for g in groups(&matches.new, new_feature, is) {
        out.push(Change {
            what: What::Unsure,
            also: Vec::new(),
            old: None,
            new: Some(b.part(&g, g.main.clone())),
        });
    }
}
