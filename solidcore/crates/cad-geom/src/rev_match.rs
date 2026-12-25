//! Which faces of one solid are faces of another: two versions of one part, with no history
//! between them, told apart face by face.
//!
//! The solids are given as plain numbers ([`Shape`]: each face's surface, its edges as points and a
//! few points inside it) and as the two exact questions only their kernel can answer
//! ([`Measured`]: how far a point is from an edge, and from a face as it is trimmed).
//!
//! A face is the other's when all of this holds, measured both ways round: their surfaces lie
//! within the limit of each other over both faces; the outlines lie on each other; and points
//! inside each lie inside the other with the material on the same side. An outline alone proves
//! nothing: the two halves of a cylinder have one outline, and so do a boss and a hole. Faces that
//! overlap on one surface are compared together, so a face that one program splits and the other
//! does not is still the same face.
//!
//! What could not be measured is [`State::Unsure`], never the same.
//!
//! Not upstream (Millmold's comparison of a customer's new revision). No recursion.

use crate::det;
use crate::rigid::Rigid3;
use crate::vec_geom::Vec3Geom;
use cad_values::Vec3;

/// Two outward directions at one place look the same way when their cosine is above this. Only the
/// side is asked: how far the surfaces are apart is measured in length.
const SAME_WAY: f64 = 0.5;

/// A face's surface. Directions are unit vectors.
#[derive(Clone, Debug, PartialEq)]
pub enum Form {
    /// A flat face.
    Plane {
        /// Out of the material.
        normal: Vec3,
        /// Any point of the plane.
        point: Vec3,
    },
    /// A round wall.
    Cylinder {
        /// Any point of the axis.
        origin: Vec3,
        /// Along the axis, either way.
        axis: Vec3,
        /// Its radius.
        radius: f64,
    },
    /// A cone.
    Cone {
        /// Its tip.
        apex: Vec3,
        /// From the tip into the cone.
        axis: Vec3,
        /// Between the axis and the wall, in radians.
        half_angle: f64,
    },
    /// A ball.
    Sphere {
        /// Its middle.
        center: Vec3,
        /// Its radius.
        radius: f64,
    },
    /// A ring.
    Torus {
        /// Its middle.
        center: Vec3,
        /// Square to the ring, either way.
        axis: Vec3,
        /// The ring's radius.
        major: f64,
        /// The tube's radius.
        minor: f64,
    },
    /// Any other surface: known by its points alone, or by its net.
    Free(Option<Net>),
    /// The kernel could not say what it is.
    Unread,
}

impl Form {
    /// The unit way off the surface at `p` on it: a plane's normal, and away from an axis, a center
    /// or a tube. Which side the material is on is the face's to say. `None` for a free-form one
    /// and where there is no such way.
    #[must_use]
    pub fn outward(&self, p: Vec3) -> Option<Vec3> {
        let across = |origin: Vec3, axis: Vec3| {
            let w = p - origin;
            (w - axis * w.dot(axis)).normalized()
        };
        match *self {
            Form::Plane { normal, .. } => Some(normal),
            Form::Cylinder { origin, axis, .. } => across(origin, axis),
            Form::Cone {
                apex,
                axis,
                half_angle,
            } => Some(across(apex, axis)? * det::cos(half_angle) - axis * det::sin(half_angle)),
            Form::Sphere { center, .. } => (p - center).normalized(),
            Form::Torus {
                center,
                axis,
                major,
                ..
            } => (p - center - across(center, axis)? * major).normalized(),
            Form::Free(_) | Form::Unread => None,
        }
    }

    /// 1 when [`Form::outward`] points out of the material at `i`, a point of the face, -1 when
    /// into it, 0 when it cannot be told.
    #[must_use]
    pub fn side(&self, i: &Inside) -> f64 {
        self.outward(i.at)
            .map_or(0.0, |way| way.dot(i.out).signum())
    }
}

impl Inside {
    /// `None` when `way` has no length.
    #[must_use]
    pub fn new(at: Vec3, way: Vec3) -> Option<Inside> {
        Some(Inside {
            at,
            out: way.normalized()?,
        })
    }
}

/// A free-form patch: points and weights in one order, and everything else that decides its shape
/// (degrees, knots, rows) as numbers in one order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Net {
    /// Degrees, knots and rows.
    pub shape: Vec<f64>,
    /// Each control point and its weight.
    pub points: Vec<(Vec3, f64)>,
}

impl Net {
    /// Boxes that together hold the whole patch: one for each step between its knots, round the
    /// control points that shape it there. Of points all of positive weight, a surface never
    /// leaves their hull. Empty where the numbers do not make a surface, or a weight is not
    /// positive.
    #[must_use]
    pub fn patches(&self) -> Vec<(Vec3, Vec3)> {
        self.boxes().unwrap_or_default()
    }

    fn boxes(&self) -> Option<Vec<(Vec3, Vec3)>> {
        let [rows, along, across, knots @ ..] = self.shape.as_slice() else {
            return None;
        };
        let [rows, along, across] = [rows, along, across].map(|n| *n as usize);
        let columns = self.points.len().checked_div(rows)?;
        let u = steps(knots.get(..along)?, rows)?;
        let v = steps(knots.get(along..along.checked_add(across)?)?, columns)?;
        if rows * columns != self.points.len() || !self.points.iter().all(|p| p.1 > 0.0) {
            return None;
        }
        let mut out = Vec::new();
        for i in &u {
            for j in &v {
                let mut here = i
                    .clone()
                    .flat_map(|r| j.clone().map(move |c| r * columns + c))
                    .filter_map(|k| self.points.get(k).map(|p| p.0));
                let first = here.next()?;
                out.push(here.fold((first, first), |(l, h), p| (l.min(p), h.max(p))));
            }
        }
        Some(out)
    }
}

/// The control points, of `points` along one way of a net, that shape each step between its
/// `knots`.
fn steps(knots: &[f64], points: usize) -> Option<Vec<std::ops::Range<usize>>> {
    let degree = knots.len().checked_sub(points.checked_add(1)?)?;
    let steps = knots.get(degree..=points)?.windows(2).enumerate();
    let real = steps.filter(|(_, w)| w.first() < w.last());
    Some(real.map(|(i, _)| i..i + degree + 1).collect())
}

/// A point inside a face, on its surface, and the way out of the material there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Inside {
    /// The point.
    pub at: Vec3,
    /// The unit way out of the material.
    pub out: Vec3,
}

/// One face.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceShape {
    /// Its surface.
    pub form: Form,
    /// Its edges, as indices into [`Shape::edges`].
    pub edges: Vec<usize>,
    /// Points well inside it. With none, the face is never the same as another.
    pub inside: Vec<Inside>,
    /// Its area, for how much of the part a lining up explains. An estimate will do.
    pub area: f64,
}

/// One edge.
#[derive(Clone, Debug, PartialEq)]
pub struct EdgeShape {
    /// Points along it in order, both ends included.
    pub points: Vec<Vec3>,
    /// The faces on its two sides: one face twice for a seam.
    pub faces: Vec<usize>,
}

/// A solid's faces and edges.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shape {
    /// Its faces.
    pub faces: Vec<FaceShape>,
    /// Its edges.
    pub edges: Vec<EdgeShape>,
}

/// A point carried onto a face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Foot {
    /// How far the point is from the face.
    pub distance: f64,
    /// The unit way out of the material there.
    pub out: Vec3,
}

/// What an exact question came back with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Answer<T> {
    /// The answer.
    Is(T),
    /// Farther than asked about, or off the trimmed face.
    Beyond,
    /// The kernel could not say.
    Unknown,
}

/// A solid to compare, and the exact questions asked of it.
pub trait Measured {
    /// Its faces and edges.
    fn shape(&self) -> &Shape;
    /// How far `p` is from edge `edge`, up to `reach`.
    fn to_edge(&self, edge: usize, p: Vec3, reach: f64) -> Answer<f64>;
    /// `p` carried onto face `face`, inside its outline, up to `reach` away.
    fn to_face(&self, face: usize, p: Vec3, reach: f64) -> Answer<Foot>;
}

/// How close is the same, in the solids' unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// Within this everywhere measured: the same.
    pub same: f64,
    /// Within this: the same face, changed by a little ([`State::Slight`]). At least `same`.
    pub near: f64,
}

/// What a face is in the other solid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// The same face, within [`Limits::same`].
    Same,
    /// The same face but for [`FaceMatch::apart`], within [`Limits::near`].
    Slight,
    /// A free-form face found the same at every point asked, [`FaceMatch::spacing`] apart at the
    /// most. Between those points nothing is known.
    AtPoints,
    /// The same surface with another outline: something beside it changed. The surface itself may
    /// be off too, by [`FaceMatch::apart`] ([`FaceMatch::off`]).
    Outline,
    /// No face there is this one.
    Changed,
    /// It could not be measured.
    Unsure,
}

impl State {
    /// Whether nothing is known to have changed on the face.
    #[must_use]
    pub fn unchanged(self) -> bool {
        matches!(self, State::Same | State::AtPoints)
    }
}

/// One face's answer.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceMatch {
    /// What it is there.
    pub state: State,
    /// The faces of the other solid it was compared with. [`State::Changed`] has some only for a
    /// free-form face that meets one of another shape.
    pub with: Vec<usize>,
    /// The largest distance found between the two; for [`State::Outline`] between the surfaces.
    pub apart: f64,
    /// How far apart the points asked about are at the most, where nothing better than points
    /// told: `apart` is then the largest at those points, not a limit.
    pub spacing: Option<f64>,
}

impl FaceMatch {
    /// Whether the surface itself is known to be another size or in another place, not only to
    /// end elsewhere.
    #[must_use]
    pub fn off(&self, limits: Limits) -> bool {
        match self.state {
            State::Same | State::AtPoints => false,
            State::Outline => self.apart > limits.same,
            State::Slight | State::Changed | State::Unsure => true,
        }
    }
}

/// [`Matches::share`] from the part of each face that is found again, the old solid's first.
fn share_of(parts: impl Iterator<Item = f64>, old: &Shape, new: &Shape) -> f64 {
    let (mut found, mut area, mut faces, mut count) = (0.0, 0.0, 0.0, 0.0);
    for (part, f) in parts.zip(old.faces.iter().chain(&new.faces)) {
        let own = if f.area.is_finite() {
            f.area.max(0.0)
        } else {
            0.0
        };
        area += own;
        count += 1.0;
        found += own * part;
        faces += part;
    }
    if area > 0.0 && count > 0.0 {
        0.5 * (found / area + faces / count)
    } else {
        0.0
    }
}

/// Both solids, face by face.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Matches {
    /// Each face of the old solid in the new one.
    pub old: Vec<FaceMatch>,
    /// Each face of the new solid in the old one.
    pub new: Vec<FaceMatch>,
}

impl Matches {
    /// How much of the two solids is found again: the mean of the part of their area and the part
    /// of their faces, so neither a big flat nor many small holes decide alone. A face with only
    /// another outline counts half.
    #[must_use]
    pub fn share(&self, old: &Shape, new: &Shape) -> f64 {
        let part = |m: &FaceMatch| match m.state {
            State::Same | State::Slight | State::AtPoints => 1.0,
            State::Outline => 0.5,
            State::Changed | State::Unsure => 0.0,
        };
        let parts = self.old.iter().chain(&self.new).map(part);
        share_of(parts, old, new)
    }
}

/// [`apart`] when it is no more than `near`.
fn gap_within(fa: &Form, a: &[Vec3], fb: &Form, b: &[Vec3], near: f64) -> Option<f64> {
    // Fewer points never say more, and one of each tells most faces apart.
    let first = |x: &[Vec3]| x.first().copied();
    let quick = apart(fa, first(a).as_slice(), fb, first(b).as_slice());
    (quick <= near)
        .then(|| apart(fa, a, fb, b))
        .filter(|d| *d <= near)
}

/// How far a point lies from the line through `origin` along the unit `axis`, and its station.
fn off_axis(p: Vec3, origin: Vec3, axis: Vec3) -> (f64, f64) {
    let s = (p - origin).dot(axis);
    ((p - origin - axis * s).len(), s)
}

/// A bound on how far the two surfaces are apart where the faces are, whose points are `a` and
/// `b`: [`f64::INFINITY`] for two of different kinds. Free-form surfaces answer 0, and are measured
/// at their points instead.
fn apart(fa: &Form, a: &[Vec3], fb: &Form, b: &[Vec3]) -> f64 {
    let both = || a.iter().chain(b).copied();
    let worst = |it: &mut dyn Iterator<Item = f64>| {
        it.fold(0.0_f64, |m, d| {
            if d.is_finite() {
                m.max(d)
            } else {
                f64::INFINITY
            }
        })
    };
    match (fa, fb) {
        (
            Form::Plane {
                normal: n,
                point: p,
            },
            Form::Plane {
                normal: m,
                point: q,
            },
        ) => {
            if n.dot(*m) < SAME_WAY {
                return f64::INFINITY;
            }
            let to = |x: Vec3, n: Vec3, p: Vec3| (x - p).dot(n).abs();
            worst(
                &mut a
                    .iter()
                    .map(|x| to(*x, *m, *q))
                    .chain(b.iter().map(|x| to(*x, *n, *p))),
            )
        }
        (
            Form::Cylinder {
                origin: p,
                axis: u,
                radius: r,
            },
            Form::Cylinder {
                origin: q,
                axis: v,
                radius: s,
            },
        ) => {
            let gap = (r - s).abs();
            // The first axis at each point's station, against the second axis.
            gap + worst(&mut both().map(|x| off_axis(*p + *u * off_axis(x, *p, *u).1, *q, *v).0))
        }
        (
            Form::Cone {
                apex: p,
                axis: u,
                half_angle: g,
            },
            Form::Cone {
                apex: q,
                axis: v,
                half_angle: h,
            },
        ) => {
            if u.dot(*v) < SAME_WAY {
                return f64::INFINITY;
            }
            let (tg, th) = (det::tan(*g), det::tan(*h));
            worst(&mut both().map(|x| {
                let s = off_axis(x, *p, *u).1;
                let (off, t) = off_axis(*p + *u * s, *q, *v);
                off + (s * tg - t * th).abs()
            }))
        }
        (
            Form::Sphere {
                center: p,
                radius: r,
            },
            Form::Sphere {
                center: q,
                radius: s,
            },
        ) => (*p - *q).len() + (r - s).abs(),
        (
            Form::Torus {
                center: p,
                axis: u,
                major: r,
                minor: s,
            },
            Form::Torus {
                center: q,
                axis: v,
                major: r2,
                minor: s2,
            },
        ) => {
            (*p - *q).len()
                + (r - r2).abs()
                + (s - s2).abs()
                + u.cross(*v).len() * (r.abs() + s.abs())
        }
        (Form::Free(_), Form::Unread) | (Form::Unread, _) => f64::INFINITY,
        (Form::Free(_), _) | (_, Form::Free(_)) => 0.0,
        _ => f64::INFINITY,
    }
}

/// How far apart two patches of one parametrization are at the most: their control points' largest
/// distance, a patch being a mean of them with the same weights. `None` when they are not two of
/// one kind.
fn nets_apart(a: &Net, b: &Net) -> Option<f64> {
    let alike = |x: f64, y: f64| (x - y).abs() <= 1e-9 * (1.0 + x.abs());
    let weights = |n: &Net| n.points.iter().all(|(_, w)| w.is_finite() && *w > 0.0);
    if a.points.is_empty()
        || a.points.len() != b.points.len()
        || a.shape.len() != b.shape.len()
        || !a.shape.iter().zip(&b.shape).all(|(x, y)| alike(*x, *y))
        || !weights(a)
        || !weights(b)
    {
        return None;
    }
    a.points
        .iter()
        .zip(&b.points)
        .try_fold(0.0_f64, |m, ((p, w), (q, v))| {
            alike(*w, *v).then(|| m.max((*p - *q).len()))
        })
        .filter(|d| d.is_finite())
}

/// A box round points, for leaving out what is nowhere near.
#[derive(Clone, Copy, Debug)]
struct Span {
    min: Vec3,
    max: Vec3,
}

impl Span {
    fn of(points: impl Iterator<Item = Vec3>) -> Option<Span> {
        points.fold(None, |s: Option<Span>, p| {
            Some(s.map_or(Span { min: p, max: p }, |s| Span {
                min: s.min.min(p),
                max: s.max.max(p),
            }))
        })
    }

    fn holds(&self, p: Vec3, by: f64) -> bool {
        p.x >= self.min.x - by
            && p.x <= self.max.x + by
            && p.y >= self.min.y - by
            && p.y <= self.max.y + by
            && p.z >= self.min.z - by
            && p.z <= self.max.z + by
    }
}

/// How far an edge's curve may bow out of the box of its points: the longest step between two.
fn bow(points: &[Vec3]) -> f64 {
    points
        .windows(2)
        .map(|w| if let [a, b] = w { (*b - *a).len() } else { 0.0 })
        .fold(0.0, f64::max)
}

/// One solid made ready, moved where the other lies.
struct Side<'a, M> {
    solid: &'a M,
    /// From the common place to the solid's own.
    back: Rigid3,
    forms: Vec<Form>,
    /// Each face's outline points and inside points, moved.
    points: Vec<Vec<Vec3>>,
    inside: Vec<Vec<Inside>>,
    edges: Vec<(Vec<Vec3>, Option<Span>, f64)>,
}

impl<'a, M: Measured> Side<'a, M> {
    fn new(solid: &'a M, to: &Rigid3) -> Self {
        let shape = solid.shape();
        let edges: Vec<(Vec<Vec3>, Option<Span>, f64)> = shape
            .edges
            .iter()
            .map(|e| {
                let p: Vec<Vec3> = e.points.iter().map(|p| to.point(*p)).collect();
                let (span, bow) = (Span::of(p.iter().copied()), bow(&p));
                (p, span, bow)
            })
            .collect();
        let inside: Vec<Vec<Inside>> = shape
            .faces
            .iter()
            .map(|f| {
                f.inside
                    .iter()
                    .map(|i| Inside {
                        at: to.point(i.at),
                        out: to.vector(i.out),
                    })
                    .collect()
            })
            .collect();
        let points = shape
            .faces
            .iter()
            .zip(&inside)
            .map(|(f, i)| {
                f.edges
                    .iter()
                    .filter_map(|e| edges.get(*e))
                    .flat_map(|e| e.0.iter().copied())
                    .chain(i.iter().map(|i| i.at))
                    .collect()
            })
            .collect();
        Side {
            solid,
            back: to.inverse(),
            forms: shape.faces.iter().map(|f| moved(&f.form, to)).collect(),
            points,
            inside,
            edges,
        }
    }

    /// Whether `i` lies on face `face`, with the material on the same side.
    fn on(&self, face: usize, i: Inside, reach: f64) -> Answer<f64> {
        match self.solid.to_face(face, self.back.point(i.at), reach) {
            Answer::Is(foot)
                if foot.distance <= reach && foot.out.dot(self.back.vector(i.out)) >= SAME_WAY =>
            {
                Answer::Is(foot.distance)
            }
            Answer::Is(_) | Answer::Beyond => Answer::Beyond,
            Answer::Unknown => Answer::Unknown,
        }
    }

    /// The edges `faces` together end at: those with none of them, or only one, on a side.
    fn outline(&self, faces: &[usize]) -> Vec<usize> {
        let shape = self.solid.shape();
        let mut out: Vec<usize> = faces
            .iter()
            .filter_map(|f| shape.faces.get(*f))
            .flat_map(|f| f.edges.iter().copied())
            .collect();
        out.sort_unstable();
        out.dedup();
        out.retain(|e| {
            shape
                .edges
                .get(*e)
                .is_some_and(|e| e.faces.iter().filter(|f| faces.contains(f)).count() < 2)
        });
        out
    }

    /// How far `p` is from the nearest of `edges`.
    fn to_edges(&self, edges: &[usize], p: Vec3, reach: f64) -> Answer<f64> {
        let here = self.back.point(p);
        let mut unknown = false;
        let mut best = f64::INFINITY;
        for e in edges {
            let Some((_, Some(span), bow)) = self.edges.get(*e) else {
                continue;
            };
            if !span.holds(p, reach + bow) {
                continue;
            }
            match self.solid.to_edge(*e, here, reach) {
                Answer::Is(d) if d <= reach => best = best.min(d),
                Answer::Is(_) | Answer::Beyond => {}
                Answer::Unknown => unknown = true,
            }
            // Exactly on one: no other is nearer.
            if best <= 0.0 {
                break;
            }
        }
        if best.is_finite() {
            Answer::Is(best)
        } else if unknown {
            Answer::Unknown
        } else {
            Answer::Beyond
        }
    }
}

fn moved(form: &Form, to: &Rigid3) -> Form {
    match form {
        Form::Plane { normal, point } => Form::Plane {
            normal: to.vector(*normal),
            point: to.point(*point),
        },
        Form::Cylinder {
            origin,
            axis,
            radius,
        } => Form::Cylinder {
            origin: to.point(*origin),
            axis: to.vector(*axis),
            radius: *radius,
        },
        Form::Cone {
            apex,
            axis,
            half_angle,
        } => Form::Cone {
            apex: to.point(*apex),
            axis: to.vector(*axis),
            half_angle: *half_angle,
        },
        Form::Sphere { center, radius } => Form::Sphere {
            center: to.point(*center),
            radius: *radius,
        },
        Form::Torus {
            center,
            axis,
            major,
            minor,
        } => Form::Torus {
            center: to.point(*center),
            axis: to.vector(*axis),
            major: *major,
            minor: *minor,
        },
        Form::Free(net) => Form::Free(net.as_ref().map(|n| Net {
            shape: n.shape.clone(),
            points: n.points.iter().map(|(p, w)| (to.point(*p), *w)).collect(),
        })),
        Form::Unread => Form::Unread,
    }
}

/// Every one of `points` found by `find` within reach: the largest distance.
fn all_found(points: impl Iterator<Item = Answer<f64>>) -> Answer<f64> {
    let mut worst = 0.0_f64;
    let mut unknown = false;
    for d in points {
        match d {
            Answer::Is(d) => worst = worst.max(d),
            Answer::Beyond => return Answer::Beyond,
            Answer::Unknown => unknown = true,
        }
    }
    if unknown {
        Answer::Unknown
    } else {
        Answer::Is(worst)
    }
}

/// Each face of `old` in `new` and the other way round, `old` moved by `to` onto `new`. `None` when
/// `stop`, asked for every face, says so.
#[must_use]
pub fn compare<A: Measured, B: Measured>(
    old: &A,
    new: &B,
    to: &Rigid3,
    limits: Limits,
    stop: &dyn Fn() -> bool,
) -> Option<Matches> {
    let a = Side::new(old, to);
    let b = Side::new(new, &Rigid3::IDENTITY);
    let mut out = Matches {
        old: (0..a.forms.len()).map(|i| alone(&a.forms, i)).collect(),
        new: (0..b.forms.len()).map(|j| alone(&b.forms, j)).collect(),
    };
    // Those that are the same first, the untouched ones before the rest, so a face is not taken together with the one its neighbor
    // runs into, which is as near it as a small change.
    for near in [
        0.01 * limits.same,
        limits.same,
        limits.near.max(limits.same),
    ] {
        pass(&a, &b, Limits { near, ..limits }, stop, &mut out)?;
    }
    Some(out)
}

/// The most [`Matches::share`] can be with `old` moved by `to`, from the surfaces and the boxes
/// round the flats alone: far quicker than [`compare`].
#[must_use]
pub fn share_at_most<A: Measured, B: Measured>(
    old: &A,
    new: &B,
    to: &Rigid3,
    limits: Limits,
) -> f64 {
    let near = limits.near.max(limits.same);
    let (a, b) = (Side::new(old, to), Side::new(new, &Rigid3::IDENTITY));
    let parts: Vec<f64> = most(&a, &b, near).chain(most(&b, &a, near)).collect();
    share_of(parts.into_iter(), old.shape(), new.shape())
}

/// The most of each face of `x` that can be found on `y`: nothing where no surface there is its
/// own, and half for a flat that reaches past all those there.
fn most<'s, X: Measured, Y: Measured>(
    x: &'s Side<'_, X>,
    y: &'s Side<'_, Y>,
    near: f64,
) -> impl Iterator<Item = f64> + 's {
    x.forms.iter().zip(&x.points).map(move |(form, points)| {
        let theirs: Vec<(usize, &Vec<Vec3>)> = y
            .forms
            .iter()
            .zip(&y.points)
            .enumerate()
            .filter(|(_, (f, p))| gap_within(form, points, f, p, near).is_some())
            .map(|(j, (_, p))| (j, p))
            .collect();
        if theirs.is_empty() {
            return 0.0;
        }
        // Their outlines may bow out of the box of the points along them.
        let bow = theirs
            .iter()
            .filter_map(|(j, _)| y.solid.shape().faces.get(*j))
            .flat_map(|f| &f.edges)
            .filter_map(|e| y.edges.get(*e))
            .fold(0.0_f64, |m, e| m.max(e.2));
        let round = Span::of(theirs.into_iter().flat_map(|(_, p)| p).copied());
        let past = |s: Span| points.iter().any(|p| !s.holds(*p, near + bow));
        match form {
            Form::Plane { .. } if round.is_none_or(past) => 0.5,
            _ => 1.0,
        }
    })
}

/// One pass of [`compare`] over the faces not yet found the same, with those within `limits.near`
/// of each other taken together.
fn pass<A: Measured, B: Measured>(
    a: &Side<'_, A>,
    b: &Side<'_, B>,
    limits: Limits,
    stop: &dyn Fn() -> bool,
    out: &mut Matches,
) -> Option<()> {
    let near = limits.near;
    let open = |m: Option<&FaceMatch>| m.is_some_and(|m| !m.state.unchanged());
    let left: (Vec<bool>, Vec<bool>) = (
        (0..a.forms.len()).map(|i| open(out.old.get(i))).collect(),
        (0..b.forms.len()).map(|j| open(out.new.get(j))).collect(),
    );
    let (na, nb) = (a.forms.len(), b.forms.len());
    // Faces that lie over each other, each group under one name: old faces first, then new.
    let mut group: Vec<usize> = (0..na + nb).collect();
    let mut gaps: Vec<(usize, f64)> = Vec::new();
    let mut unknown = vec![false; na + nb];
    let spans: Vec<Option<Span>> = b
        .points
        .iter()
        .map(|p| Span::of(p.iter().copied()))
        .collect();
    for i in (0..na).filter(|i| left.0.get(*i) == Some(&true)) {
        if stop() {
            return None;
        }
        let (Some(form), Some(points), Some(inside)) =
            (a.forms.get(i), a.points.get(i), a.inside.get(i))
        else {
            continue;
        };
        for j in (0..nb).filter(|j| left.1.get(*j) == Some(&true)) {
            // One face of the new version can mean proving a blend again.
            if stop() {
                return None;
            }
            let (Some(other), Some(theirs), Some(within)) =
                (b.forms.get(j), b.points.get(j), b.inside.get(j))
            else {
                continue;
            };
            // A flat face lies in its outline's box; a curved one can bulge past it.
            if let (Form::Plane { .. }, Form::Plane { .. }, Some(Some(span))) =
                (form, other, spans.get(j))
                && !points.iter().any(|p| span.holds(*p, near))
                && !Span::of(points.iter().copied())
                    .is_some_and(|s| theirs.iter().any(|p| s.holds(*p, near)))
            {
                continue;
            }
            let Some(gap) = gap_within(form, points, other, theirs, near) else {
                continue;
            };
            let mut over = false;
            for answer in inside
                .iter()
                .map(|p| b.on(j, *p, near))
                .chain(within.iter().map(|p| a.on(i, *p, near)))
            {
                match answer {
                    Answer::Is(_) => {
                        over = true;
                        break;
                    }
                    Answer::Beyond => {}
                    Answer::Unknown => {
                        for k in [i, na + j] {
                            if let Some(u) = unknown.get_mut(k) {
                                *u = true;
                            }
                        }
                    }
                }
            }
            if over {
                join(&mut group, i, na + j);
                gaps.push((i, gap));
            }
        }
    }
    for k in (0..na + nb).filter(|k| unknown.get(*k) == Some(&true)) {
        let m = if k < na {
            out.old.get_mut(k)
        } else {
            out.new.get_mut(k - na)
        };
        if let Some(m) = m.filter(|m| m.with.is_empty()) {
            m.state = State::Unsure;
        }
    }
    let mut groups: std::collections::BTreeMap<usize, (Vec<usize>, Vec<usize>)> =
        std::collections::BTreeMap::new();
    for k in 0..na + nb {
        let g = groups.entry(root(&mut group, k)).or_default();
        if k < na {
            g.0.push(k);
        } else {
            g.1.push(k - na);
        }
    }
    let mut worst: std::collections::BTreeMap<usize, f64> = std::collections::BTreeMap::new();
    for (i, gap) in gaps {
        let g = worst.entry(root(&mut group, i)).or_insert(0.0);
        *g = g.max(gap);
    }
    for (name, (ours, theirs)) in groups {
        if ours.is_empty() || theirs.is_empty() {
            continue;
        }
        if stop() {
            return None;
        }
        let (state, apart, spacing) = together(
            a,
            &ours,
            b,
            &theirs,
            worst.get(&name).copied().unwrap_or(0.0),
            limits,
        );
        let found = |m: &mut FaceMatch, with: &[usize]| {
            // A wider look takes more faces together: it only adds to an outline when it finds
            // the whole.
            if m.state == State::Outline && !matches!(state, State::Slight | State::Same) {
                return;
            }
            *m = FaceMatch {
                state,
                with: with.to_vec(),
                apart,
                spacing,
            };
        };
        for i in &ours {
            if let Some(m) = out.old.get_mut(*i) {
                found(m, &theirs);
            }
        }
        for j in &theirs {
            if let Some(m) = out.new.get_mut(*j) {
                found(m, &ours);
            }
        }
    }
    Some(())
}

fn alone(forms: &[Form], i: usize) -> FaceMatch {
    let unsure = matches!(forms.get(i), None | Some(Form::Unread));
    FaceMatch {
        state: if unsure {
            State::Unsure
        } else {
            State::Changed
        },
        with: Vec::new(),
        apart: 0.0,
        spacing: None,
    }
}

fn root(group: &mut [usize], mut k: usize) -> usize {
    while let Some(up) = group.get(k).copied()
        && up != k
    {
        // Shortens the way for the next one.
        let over = group.get(up).copied().unwrap_or(up);
        if let Some(g) = group.get_mut(k) {
            *g = over;
        }
        k = over;
    }
    k
}

fn join(group: &mut [usize], a: usize, b: usize) {
    let (a, b) = (root(group, a), root(group, b));
    if let Some(g) = group.get_mut(a.max(b)) {
        *g = a.min(b);
    }
}

/// What the faces `ours` and `theirs`, which lie over each other on surfaces `gap` apart, are to
/// each other.
fn together<A: Measured, B: Measured>(
    a: &Side<'_, A>,
    ours: &[usize],
    b: &Side<'_, B>,
    theirs: &[usize],
    gap: f64,
    limits: Limits,
) -> (State, f64, Option<f64>) {
    let near = limits.near;
    let forms = || {
        ours.iter()
            .filter_map(|i| a.forms.get(*i))
            .chain(theirs.iter().filter_map(|j| b.forms.get(*j)))
    };
    let free = forms().any(|f| matches!(f, Form::Free(_)));
    let spaced = || free.then(|| spacing(a, ours).max(spacing(b, theirs)));
    let (ea, eb) = (a.outline(ours), b.outline(theirs));
    let sum = |[x, y]: [Answer<f64>; 2]| all_found([x, y].into_iter());
    let surface = sum([
        inside_on(a, ours, b, theirs, near),
        inside_on(b, theirs, a, ours, near),
    ]);
    let outline = sum([
        outline_on(a, &ea, b, &eb, near),
        outline_on(b, &eb, a, &ea, near),
    ]);
    // Free-form surfaces are measured at the points alone: with some of them off, one that lies on
    // the other says nothing.
    if free && surface == Answer::Beyond {
        return (State::Changed, 0.0, None);
    }
    // Nothing else says that such a surface is the same.
    if free && surface == Answer::Unknown {
        return (State::Unsure, gap, spaced());
    }
    let on = match surface {
        Answer::Is(d) => gap.max(d),
        Answer::Beyond | Answer::Unknown => gap,
    };
    let worst = match (surface, outline) {
        (Answer::Beyond, _) | (_, Answer::Beyond) => return (State::Outline, on, spaced()),
        (Answer::Is(_), Answer::Is(d)) => on.max(d),
        _ => return (State::Unsure, on, spaced()),
    };
    if !free {
        return match on <= limits.same {
            _ if worst <= limits.same => (State::Same, worst, None),
            // The surface has not moved: a face beside it did, and says by how much.
            true => (State::Outline, on, None),
            false => (State::Slight, worst, None),
        };
    }
    if let ([i], [j]) = (ours, theirs)
        && let (Some(Form::Free(Some(m))), Some(Form::Free(Some(n)))) =
            (a.forms.get(*i), b.forms.get(*j))
        && let Some(d) = nets_apart(m, n).map(|d| d.max(worst))
        && d <= limits.same
    {
        return (State::Same, d, None);
    }
    let state = if worst <= limits.same {
        State::AtPoints
    } else {
        State::Slight
    };
    (state, worst, spaced())
}

/// The largest step from a point asked about to its nearest neighbor on the same face.
fn spacing<M: Measured>(x: &Side<'_, M>, faces: &[usize]) -> f64 {
    faces
        .iter()
        .filter_map(|f| x.inside.get(*f).zip(x.points.get(*f)))
        .flat_map(|(inside, all)| {
            inside.iter().map(move |p| {
                all.iter()
                    .map(|q| (*q - p.at).len())
                    .filter(|d| *d > 0.0)
                    .fold(f64::INFINITY, f64::min)
            })
        })
        .filter(|d| d.is_finite())
        .fold(0.0, f64::max)
}

/// How far each point inside `xs` is from the nearest of `ys`, the worst of them.
fn inside_on<X: Measured, Y: Measured>(
    x: &Side<'_, X>,
    xs: &[usize],
    y: &Side<'_, Y>,
    ys: &[usize],
    near: f64,
) -> Answer<f64> {
    let points: Vec<Inside> = xs
        .iter()
        .filter_map(|i| x.inside.get(*i))
        .flatten()
        .copied()
        .collect();
    // A face with no point inside it has not been looked at.
    if xs
        .iter()
        .any(|i| x.inside.get(*i).is_none_or(Vec::is_empty))
    {
        return Answer::Unknown;
    }
    all_found(points.into_iter().map(|p| {
        let (mut best, mut unknown) = (f64::INFINITY, false);
        for j in ys {
            match y.on(*j, p, near) {
                Answer::Is(d) => best = best.min(d),
                Answer::Beyond => {}
                Answer::Unknown => unknown = true,
            }
        }
        if best.is_finite() {
            Answer::Is(best)
        } else if unknown {
            Answer::Unknown
        } else {
            Answer::Beyond
        }
    }))
}

/// How far each outline point of the edges `xs` is from the edges `ys`, the worst of them.
fn outline_on<X: Measured, Y: Measured>(
    x: &Side<'_, X>,
    xs: &[usize],
    y: &Side<'_, Y>,
    ys: &[usize],
    near: f64,
) -> Answer<f64> {
    let points = xs
        .iter()
        .filter_map(|e| x.edges.get(*e))
        .flat_map(|e| e.0.iter().copied());
    all_found(points.map(|p| y.to_edges(ys, p, near)))
}
