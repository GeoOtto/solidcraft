//! What changed between two versions of one part, as a person would list it: a hole that moved, a
//! bore that grew, a face that sits higher, a pocket that is new ([`crate::rev_match`] says which
//! faces are the same; this only puts words to the rest).
//!
//! Every face that is not the same ends up in a row or beside one. A wrong pair here makes a wrong
//! sentence; it cannot turn a change into "the same".
//!
//! Not upstream (Millmold's comparison of a customer's new revision). No recursion.

use std::collections::BTreeSet;

use crate::rev_match::{FaceMatch, Form, Limits, Matches, Shape, State};
use crate::rigid::Rigid3;
use crate::vec_geom::Vec3Geom;
use cad_values::Vec3;

/// Unit directions this parallel are one.
const PARALLEL: f64 = 1.0 - 1e-6;
/// A round wall covering this much of its full turn is a hole or a boss, not a corner.
const WHOLE_TURN: f64 = 0.7;
/// A pocket this many times as long as it is wide is a slot.
const SLOT: f64 = 2.0;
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

/// One version, moved where the other lies.
struct Side<'a> {
    shape: &'a Shape,
    to: Rigid3,
}

impl Side<'_> {
    fn points(&self, faces: &[usize]) -> Vec<Vec3> {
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
    fn extent(&self, faces: &[usize], way: Vec3) -> f64 {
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
    fn rounds(&self, faces: &[usize]) -> Vec<(Vec3, Vec3, f64, bool, f64)> {
        let mut out: Vec<(Vec3, Vec3, f64, bool, f64)> = Vec::new();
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
            let own: Vec<f64> = f
                .edges
                .iter()
                .filter_map(|e| self.shape.edges.get(*e))
                .flat_map(|e| &e.points)
                .map(|p| (*p - origin).dot(axis))
                .collect();
            let long = own.iter().copied().fold(f64::NEG_INFINITY, f64::max)
                - own.iter().copied().fold(f64::INFINITY, f64::min);
            let turn = if long > 0.0 && radius > 0.0 {
                f.area / (std::f64::consts::TAU * radius * long)
            } else {
                0.0
            };
            let (o, a) = (self.to.point(origin), self.to.vector(axis));
            if let Some(r) = out.iter_mut().find(|r| {
                r.3 == hollow
                    && (r.2 - radius).abs() <= 1e-9 * (1.0 + radius)
                    && one_axis((r.0, r.1), (o, a), 1e-6 * (1.0 + radius))
            }) {
                r.4 += turn;
            } else {
                out.push((o, a, radius, hollow, turn));
            }
        }
        out
    }

    /// What the feature `whole` is.
    fn kind(&self, whole: &[usize]) -> Kind {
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
            if !flats.iter().any(|n| n.dot(axis).abs() < 0.1) {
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
        // Looking down it: along a corner's axis, else square to the most walls.
        let square = |d: Vec3| flats.iter().filter(|n| n.dot(d).abs() < 0.01).count();
        let down = rounds
            .iter()
            .map(|r| r.1)
            .chain(flats.iter().copied())
            .fold(None, |best: Option<Vec3>, d| match best {
                Some(b) if square(b) >= square(d) => Some(b),
                _ => Some(d),
            });
        let along = down.and_then(|d| {
            let wall = |n: &&Vec3| n.dot(d).abs() < 0.01;
            let (mut wide, mut long) = (f64::INFINITY, 0.0);
            for n in flats.iter().filter(wall) {
                let (w, l) = (self.extent(whole, *n), self.extent(whole, d.cross(*n)));
                if w < wide {
                    (wide, long) = (w, l);
                }
            }
            wide.is_finite().then_some((wide, long))
        });
        match along {
            Some((w, l)) if l >= SLOT * w => Kind::Slot(w, l),
            Some((w, l)) => Kind::Pocket(w, l),
            None => Kind::Surface,
        }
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

fn one_axis(a: (Vec3, Vec3), b: (Vec3, Vec3), within: f64) -> bool {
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
        out.push(Group { main, whole });
    }
    out
}

/// The shift that lays every face of `a` on one of `b` of the same kind and size.
fn shift(a: &Side<'_>, ga: &Group, b: &Side<'_>, gb: &Group, within: f64) -> Option<Vec3> {
    if ga.whole.len() != gb.whole.len() {
        return None;
    }
    let by = b.middle(&gb.whole)? - a.middle(&ga.whole)?;
    let tight = 10.0 * within;
    let mut left: Vec<usize> = gb.whole.clone();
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
        left.swap_remove(i);
    }
    Some(by)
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
    let sort = |k: Kind| match k {
        Kind::Hole(_) => 0,
        Kind::Boss(_) => 1,
        Kind::Slot(..) | Kind::Pocket(..) => 2,
        Kind::Round(_) => 3,
        Kind::Cone => 4,
        Kind::Flat => 5,
        Kind::Surface => 6,
    };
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

/// The rows: what moved, grew, changed, came and went, largest first within each sort. `motion`
/// carries the old version onto the new; `old_feature` and `new_feature` give the faces that go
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
    let wrap = |g: Vec<Group>| g.into_iter().map(Some).collect::<Vec<_>>();
    let mut ours = wrap(groups(&matches.old, old_feature, gone));
    let mut theirs = wrap(groups(&matches.new, new_feature, gone));
    let mut out = Vec::new();
    let outline = |m: &[FaceMatch], f: usize| m.get(f).is_some_and(|m| m.state == State::Outline);
    let scores: [Score<'_>; 4] = [
        &|x, y| {
            resized(&a, x, &b, y, limits.near).map(|[d, e]| ((d - e).abs(), What::Resized(d, e)))
        },
        &|x, y| shift(&a, x, &b, y, limits.same).map(|v| (v.len(), What::Moved(v))),
        &|x, y| offset(&a, x, &b, y).map(|(out, by)| (out.abs(), What::Offset { out, by })),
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
                old: Some(a.part(&x, with(&x, &matches.old))),
                new: Some(b.part(&y, with(&y, &matches.new))),
            });
        }
    }
    for g in theirs.iter().flatten() {
        out.push(Change {
            what: What::New,
            old: None,
            new: Some(b.part(g, g.main.clone())),
        });
    }
    for g in ours.iter().flatten() {
        out.push(Change {
            what: What::Gone,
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
    unsure(&a, &b, matches, old_feature, new_feature, &mut out);
    out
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
            old: Some(a.part(&g, g.main.clone())),
            new: Some(b.part(&to, to.main.clone())),
        });
    }
    // A face beside one that changed ends where that one now is.
    let explained = |shape: &Shape, m: &[FaceMatch], f: usize| {
        shape.edges.iter().any(|e| {
            e.faces.contains(&f)
                && e.faces
                    .iter()
                    .filter_map(|g| m.get(*g))
                    .any(|m| little(m) || matches!(m.state, State::Changed | State::Unsure))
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
        if ours.iter().any(|f| explained(a.shape, &matches.old, *f))
            || m.with.iter().any(|g| explained(b.shape, &matches.new, *g))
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
            old: Some(a.part(&g, g.main.clone())),
            new: None,
        });
    }
    for g in groups(&matches.new, new_feature, is) {
        out.push(Change {
            what: What::Unsure,
            old: None,
            new: Some(b.part(&g, g.main.clone())),
        });
    }
}
