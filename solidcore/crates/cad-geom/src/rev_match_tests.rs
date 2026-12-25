//! Two versions of a plate told apart, on a small exact solid of this file's own: a box with round
//! holes and bosses, which can be asked everything the comparison asks.

use crate::det;
use crate::rev_match::*;
use crate::rev_place::{Placing, placings};
use crate::rigid::Rigid3;
use crate::vec_geom::Vec3Geom;
use cad_values::Vec3;

const LIMITS: Limits = Limits {
    same: 0.00254,
    near: 0.0254,
};
const TURN: f64 = std::f64::consts::TAU;

/// Where a face is on its surface.
#[derive(Clone, Debug)]
enum Trim {
    /// A rectangle `[u0, u1, v0, v1]` along two directions, less round openings `(u, v, radius)`.
    Flat {
        u: Vec3,
        v: Vec3,
        rect: [f64; 4],
        out: Vec<[f64; 3]>,
    },
    /// A round wall between two levels, from one angle to another.
    Round {
        z: [f64; 2],
        angle: [f64; 2],
        hollow: bool,
    },
}

#[derive(Clone, Debug)]
enum Curve {
    Line(Vec3, Vec3),
    Arc {
        center: Vec3,
        radius: f64,
        angle: [f64; 2],
    },
}

impl Curve {
    fn at(&self, t: f64) -> Vec3 {
        match self {
            Curve::Line(a, b) => a.lerp(*b, t),
            Curve::Arc {
                center,
                radius,
                angle,
            } => {
                let a = angle[0] + (angle[1] - angle[0]) * t;
                *center + Vec3::new(det::cos(a), det::sin(a), 0.0) * *radius
            }
        }
    }

    fn distance(&self, p: Vec3) -> f64 {
        match self {
            Curve::Line(a, b) => p.dist_to_segment(*a, *b),
            Curve::Arc {
                center,
                radius,
                angle,
            } => {
                let d = p - *center;
                let mut a = det::atan2(d.y, d.x);
                while a < angle[0] - 1e-9 {
                    a += TURN;
                }
                if a <= angle[1] + 1e-9 {
                    det::hypot(det::hypot(d.x, d.y) - radius, d.z)
                } else {
                    (self.at(0.0) - p).len().min((self.at(1.0) - p).len())
                }
            }
        }
    }
}

/// A round hole through the plate, or a boss on it.
#[derive(Clone, Copy, Debug)]
struct Round {
    at: [f64; 2],
    radius: f64,
    boss: bool,
}

struct Plate {
    shape: Shape,
    trims: Vec<Trim>,
    curves: Vec<Curve>,
    deaf: Option<usize>,
}

impl Plate {
    fn edge(&mut self, c: Curve, faces: [usize; 2]) {
        let n = if matches!(c, Curve::Line(..)) { 4 } else { 24 };
        let e = self.shape.edges.len();
        self.shape.edges.push(EdgeShape {
            points: (0..=n).map(|k| c.at(f64::from(k) / f64::from(n))).collect(),
            faces: faces.to_vec(),
        });
        self.curves.push(c);
        for f in faces {
            if !self.shape.faces[f].edges.contains(&e) {
                self.shape.faces[f].edges.push(e);
            }
        }
    }

    fn face(&mut self, form: Form, trim: Trim, inside: Vec<Inside>, area: f64) -> usize {
        self.shape.faces.push(FaceShape {
            form,
            edges: Vec::new(),
            inside,
            area,
        });
        self.trims.push(trim);
        self.trims.len() - 1
    }

    /// A plate `size` with `rounds`, its top cut in two at `split` when given.
    fn new(size: [f64; 3], rounds: &[Round], split: Option<f64>) -> Plate {
        let mut p = Plate {
            shape: Shape::default(),
            trims: Vec::new(),
            curves: Vec::new(),
            deaf: None,
        };
        let [l, w, h] = size;
        let (x, y, z) = (Vec3::X, Vec3::Y, Vec3::Z);
        let flat = |p: &mut Plate,
                    n: Vec3,
                    at: Vec3,
                    u: Vec3,
                    v: Vec3,
                    rect: [f64; 4],
                    out: Vec<[f64; 3]>| {
            // A few points of a grid that miss the openings.
            let mut inside = Vec::new();
            for i in 1..8 {
                for j in 1..8 {
                    let (a, b) = (
                        rect[0] + (rect[1] - rect[0]) * f64::from(i) / 8.0,
                        rect[2] + (rect[3] - rect[2]) * f64::from(j) / 8.0,
                    );
                    if out
                        .iter()
                        .all(|o| det::hypot(a - o[0], b - o[1]) > o[2] + 0.1)
                    {
                        inside.push(Inside {
                            at: at + u * a + v * b,
                            out: n,
                        });
                    }
                }
            }
            let area = (rect[1] - rect[0]) * (rect[3] - rect[2]);
            p.face(
                Form::Plane {
                    normal: n,
                    point: at,
                },
                Trim::Flat { u, v, rect, out },
                inside,
                area,
            )
        };
        let holes = |a: f64, b: f64, top: bool| -> Vec<[f64; 3]> {
            rounds
                .iter()
                .filter(|r| (top || !r.boss) && r.at[0] > a && r.at[0] < b)
                .map(|r| [r.at[0], r.at[1], r.radius])
                .collect()
        };
        let bottom = flat(
            &mut p,
            -z,
            Vec3::ZERO,
            x,
            y,
            [0.0, l, 0.0, w],
            holes(0.0, l, false),
        );
        let cut = split.unwrap_or(l);
        let top = flat(
            &mut p,
            z,
            z * h,
            x,
            y,
            [0.0, cut, 0.0, w],
            holes(0.0, cut, true),
        );
        let top2 = split.map(|s| flat(&mut p, z, z * h, x, y, [s, l, 0.0, w], holes(s, l, true)));
        let tops = [top, top2.unwrap_or(top)];
        let front = flat(&mut p, -y, Vec3::ZERO, x, z, [0.0, l, 0.0, h], vec![]);
        let back = flat(&mut p, y, y * w, x, z, [0.0, l, 0.0, h], vec![]);
        let left = flat(&mut p, -x, Vec3::ZERO, y, z, [0.0, w, 0.0, h], vec![]);
        let right = flat(&mut p, x, x * l, y, z, [0.0, w, 0.0, h], vec![]);
        let c = |a: f64, b: f64, c: f64| Vec3::new(a, b, c);
        for (level, faces) in [(0.0, [bottom, bottom]), (h, tops)] {
            for (at, side) in [(0.0, front), (w, back)] {
                p.edge(
                    Curve::Line(c(0.0, at, level), c(cut, at, level)),
                    [faces[0], side],
                );
                if split.is_some() {
                    p.edge(
                        Curve::Line(c(cut, at, level), c(l, at, level)),
                        [faces[1], side],
                    );
                }
            }
            p.edge(
                Curve::Line(c(0.0, 0.0, level), c(0.0, w, level)),
                [faces[0], left],
            );
            p.edge(
                Curve::Line(c(l, 0.0, level), c(l, w, level)),
                [faces[1], right],
            );
        }
        if let Some(t) = top2 {
            p.edge(Curve::Line(c(cut, 0.0, h), c(cut, w, h)), [top, t]);
        }
        for (a, b, faces) in [
            (0.0, 0.0, [left, front]),
            (0.0, w, [left, back]),
            (l, 0.0, [right, front]),
            (l, w, [right, back]),
        ] {
            p.edge(Curve::Line(c(a, b, 0.0), c(a, b, h)), faces);
        }
        for r in rounds {
            let zs = if r.boss { [h, 2.0 * h] } else { [0.0, h] };
            let o = c(r.at[0], r.at[1], 0.0);
            let inside = (0..6)
                .map(|k| {
                    let a = 0.3 + TURN * f64::from(k) / 6.0;
                    let way = c(det::cos(a), det::sin(a), 0.0);
                    Inside {
                        at: o + way * r.radius + z * (0.5 * (zs[0] + zs[1])),
                        out: if r.boss { way } else { -way },
                    }
                })
                .collect();
            let form = Form::Cylinder {
                origin: o,
                axis: z,
                radius: r.radius,
            };
            let wall = p.face(
                form,
                Trim::Round {
                    z: zs,
                    angle: [0.0, TURN],
                    hollow: !r.boss,
                },
                inside,
                TURN * r.radius * h,
            );
            let t = if r.at[0] > cut { tops[1] } else { tops[0] };
            let cap = if r.boss {
                flat(
                    &mut p,
                    z,
                    z * (2.0 * h),
                    x,
                    y,
                    [
                        r.at[0] - 0.5 * r.radius,
                        r.at[0] + 0.5 * r.radius,
                        r.at[1] - 0.5 * r.radius,
                        r.at[1] + 0.5 * r.radius,
                    ],
                    vec![],
                )
            } else {
                bottom
            };
            let arc = |level: f64| Curve::Arc {
                center: o + z * level,
                radius: r.radius,
                angle: [0.0, TURN],
            };
            p.edge(arc(h), [wall, t]);
            p.edge(arc(if r.boss { 2.0 * h } else { 0.0 }), [wall, cap]);
        }
        p
    }

    fn face_at(&self, k: usize, p: Vec3) -> Option<Foot> {
        match (&self.shape.faces[k].form, &self.trims[k]) {
            (Form::Plane { normal, point }, Trim::Flat { u, v, rect, out }) => {
                let (a, b) = ((p - *point).dot(*u), (p - *point).dot(*v));
                let within = a >= rect[0] - 1e-9
                    && a <= rect[1] + 1e-9
                    && b >= rect[2] - 1e-9
                    && b <= rect[3] + 1e-9;
                (within
                    && out
                        .iter()
                        .all(|o| det::hypot(a - o[0], b - o[1]) >= o[2] - 1e-9))
                .then(|| Foot {
                    distance: (p - *point).dot(*normal).abs(),
                    out: *normal,
                })
            }
            (Form::Cylinder { origin, radius, .. }, Trim::Round { z, angle, hollow }) => {
                let d = p - *origin;
                let r = det::hypot(d.x, d.y);
                let mut a = det::atan2(d.y, d.x);
                if a < angle[0] - 1e-9 {
                    a += TURN;
                }
                let way = Vec3::new(d.x / r, d.y / r, 0.0);
                (p.z >= z[0] - 1e-9 && p.z <= z[1] + 1e-9 && a <= angle[1] + 1e-9).then(|| Foot {
                    distance: (r - radius).abs(),
                    out: if *hollow { -way } else { way },
                })
            }
            _ => None,
        }
    }
}

impl Measured for Plate {
    fn shape(&self) -> &Shape {
        &self.shape
    }
    fn to_edge(&self, edge: usize, p: Vec3, reach: f64) -> Answer<f64> {
        let d = self.curves[edge].distance(p);
        if d <= reach {
            Answer::Is(d)
        } else {
            Answer::Beyond
        }
    }
    fn to_face(&self, face: usize, p: Vec3, reach: f64) -> Answer<Foot> {
        if self.deaf == Some(face) {
            return Answer::Unknown;
        }
        self.face_at(face, p)
            .filter(|f| f.distance <= reach)
            .map_or(Answer::Beyond, Answer::Is)
    }
}

const SIZE: [f64; 3] = [100.0, 60.0, 20.0];
const fn hole(x: f64, y: f64, radius: f64) -> Round {
    Round {
        at: [x, y],
        radius,
        boss: false,
    }
}
const HOLES: [Round; 2] = [hole(20.0, 20.0, 5.0), hole(70.0, 30.0, 8.0)];

fn whole(a: &impl Measured, b: &impl Measured) -> Matches {
    compare(a, b, &Rigid3::IDENTITY, LIMITS, &|| false).unwrap()
}

/// Compared both ways round, which must agree.
fn told(a: &Plate, b: &Plate) -> Matches {
    let m = whole(a, b);
    let back = whole(b, a);
    assert_eq!((&m.old, &m.new), (&back.new, &back.old));
    m
}

fn states(m: &[FaceMatch]) -> Vec<State> {
    m.iter().map(|m| m.state).collect()
}

#[test]
fn a_plate_is_itself_also_when_one_program_splits_a_face() {
    let a = Plate::new(SIZE, &HOLES, None);
    let m = told(&a, &Plate::new(SIZE, &HOLES, None));
    assert!(
        m.old
            .iter()
            .chain(&m.new)
            .all(|m| m.state == State::Same && m.with.len() == 1),
        "{m:?}"
    );
    let split = Plate::new(SIZE, &HOLES, Some(45.0));
    let m = told(&a, &split);
    assert!(
        m.old.iter().chain(&m.new).all(|m| m.state == State::Same),
        "{m:?}"
    );
    assert_eq!(m.old[1].with, [1, 2]);
}

/// Area and volume are the same before and after.
#[test]
fn a_moved_hole_is_changed_and_the_faces_it_goes_through_have_another_outline() {
    let a = Plate::new(SIZE, &HOLES, None);
    let b = Plate::new(SIZE, &[hole(20.05, 20.0, 5.0), HOLES[1]], None);
    let m = told(&a, &b);
    let same = State::Same;
    let want = [
        State::Outline,
        State::Outline,
        same,
        same,
        same,
        same,
        State::Changed,
        same,
    ];
    assert_eq!(states(&m.old), want);
    assert_eq!(states(&m.new), want);
}

#[test]
fn a_small_change_says_how_much() {
    let a = Plate::new(SIZE, &HOLES, None);
    let m = told(
        &a,
        &Plate::new(SIZE, &[hole(20.0, 20.0, 5.00635), HOLES[1]], None),
    );
    assert!(
        m.old[6].state == State::Slight && (m.old[6].apart - 0.00635).abs() < 1e-6,
        "{:?}",
        m.old[6]
    );
    // The flat it goes through has not moved: only its edge has.
    assert_eq!(
        (m.old[1].state, m.old[1].off(LIMITS)),
        (State::Outline, false)
    );
    let m = told(&a, &Plate::new([100.0, 60.0, 20.01], &HOLES, None));
    assert!(
        m.old[1].state == State::Slight && (m.old[1].apart - 0.01).abs() < 1e-6,
        "{:?}",
        m.old[1]
    );
    assert_eq!(m.old[0].state, State::Same);
    // Below the limit it is the same.
    let m = told(&a, &Plate::new([100.0, 60.0, 20.002], &HOLES, None));
    assert!(m.old.iter().all(|m| m.state == State::Same));
}

#[test]
fn a_new_hole_and_one_gone_are_changed() {
    let a = Plate::new(SIZE, &HOLES, None);
    let m = told(
        &a,
        &Plate::new(SIZE, &[HOLES[0], HOLES[1], hole(90.0, 50.0, 0.8)], None),
    );
    assert_eq!(
        m.new[8],
        FaceMatch {
            state: State::Changed,
            with: vec![],
            apart: 0.0,
            spacing: None,
        }
    );
    assert_eq!(
        (m.old[0].state, m.old[1].state),
        (State::Outline, State::Outline)
    );
    assert!(m.old[2..].iter().all(|m| m.state == State::Same));
}

/// The same cylinder with the material on the other side of it.
#[test]
fn a_boss_is_not_the_hole_with_its_outline() {
    let mut a = Plate::new(SIZE, &[HOLES[0]], None);
    let mut b = Plate::new(SIZE, &[HOLES[0]], None);
    if let Trim::Round { hollow, .. } = &mut b.trims[6] {
        *hollow = false;
    }
    for i in &mut b.shape.faces[6].inside {
        i.out = -i.out;
    }
    assert_eq!(told(&a, &b).old[6].state, State::Changed);
    // Nor is one half of a cylinder the other half, which ends at the same edges.
    for (p, angle) in [(&mut a, [0.0, 0.5 * TURN]), (&mut b, [0.5 * TURN, TURN])] {
        let r = 5.0;
        let o = Vec3::new(20.0, 20.0, 0.0);
        let mid = 0.5 * (angle[0] + angle[1]);
        let way = Vec3::new(det::cos(mid), det::sin(mid), 0.0);
        p.trims[6] = Trim::Round {
            z: [0.0, 20.0],
            angle,
            hollow: true,
        };
        p.shape.faces[6].inside = vec![Inside {
            at: o + way * r + Vec3::Z * 10.0,
            out: -way,
        }];
    }
    let m = told(&a, &b);
    assert_eq!(
        (m.old[6].state, m.new[6].state),
        (State::Changed, State::Changed)
    );
}

#[test]
fn what_could_not_be_measured_is_never_the_same() {
    let a = Plate::new(SIZE, &HOLES, None);
    let mut b = Plate::new(SIZE, &HOLES, None);
    b.deaf = Some(6);
    let m = told(&a, &b);
    assert_eq!(
        (m.old[6].state, m.new[6].state),
        (State::Unsure, State::Unsure)
    );
    b.deaf = None;
    b.shape.faces[6].inside.clear();
    assert_eq!(told(&a, &b).old[6].state, State::Unsure);
    b.shape.faces[7].form = Form::Unread;
    let m = told(&a, &b);
    assert_eq!(m.new[7].state, State::Unsure);
    assert!(!m.old[7].state.unchanged());
}

/// A free-form face is only known at its points, unless its net says it all.
#[test]
fn a_free_form_face_is_the_same_only_by_its_net() {
    let a0 = Plate::new(SIZE, &HOLES, None);
    let net = |d: f64| Net {
        shape: vec![1.0, 1.0, 0.0, 0.0, 1.0, 1.0],
        points: [(0.0, 0.0), (100.0, 0.0), (0.0, 60.0), (100.0, 60.0 + d)]
            .iter()
            .map(|(x, y)| (Vec3::new(*x, *y, 20.0), 1.0))
            .collect(),
    };
    let with = |n: Option<Net>| {
        let mut p = Plate::new(SIZE, &HOLES, None);
        p.shape.faces[1].form = Form::Free(n);
        Free(p)
    };
    let m = whole(&with(None), &with(None));
    assert!(
        m.old[1].state == State::AtPoints
            && m.old[1].apart < 1e-9
            && m.old[1].spacing.unwrap() > 1.0,
        "{:?}",
        m.old[1]
    );
    let m = whole(&a0, &with(None));
    assert!(
        m.old[1].state == State::AtPoints,
        "a flat against a free-form face"
    );
    assert_eq!(
        whole(&with(Some(net(0.0))), &with(Some(net(0.001)))).old[1].state,
        State::Same
    );
    let m = whole(&with(Some(net(0.0))), &with(Some(net(1.0))));
    assert_eq!(m.old[1].state, State::AtPoints);
}

/// A plate whose free-form top answers as the flat it is.
struct Free(Plate);
impl Measured for Free {
    fn shape(&self) -> &Shape {
        &self.0.shape
    }
    fn to_edge(&self, edge: usize, p: Vec3, reach: f64) -> Answer<f64> {
        self.0.to_edge(edge, p, reach)
    }
    fn to_face(&self, face: usize, p: Vec3, reach: f64) -> Answer<Foot> {
        if !matches!(self.0.shape.faces[face].form, Form::Free(_)) {
            return self.0.to_face(face, p, reach);
        }
        let d = (p.z - 20.0).abs();
        if d <= reach {
            Answer::Is(Foot {
                distance: d,
                out: Vec3::Z,
            })
        } else {
            Answer::Beyond
        }
    }
}

/// A plate whose free-form top the kernel can say nothing about.
struct Blind(Plate);
impl Measured for Blind {
    fn shape(&self) -> &Shape {
        &self.0.shape
    }
    fn to_edge(&self, edge: usize, p: Vec3, reach: f64) -> Answer<f64> {
        self.0.to_edge(edge, p, reach)
    }
    fn to_face(&self, face: usize, p: Vec3, reach: f64) -> Answer<Foot> {
        if matches!(self.0.shape.faces[face].form, Form::Free(_)) {
            return Answer::Unknown;
        }
        self.0.to_face(face, p, reach)
    }
}

/// Another outline explains nothing about a surface that could not be measured.
#[test]
fn a_free_form_face_that_ends_elsewhere_and_was_not_measured_is_unsure() {
    let made = |size: [f64; 3]| {
        let mut p = Plate::new(size, &HOLES, None);
        p.shape.faces[1].form = Form::Free(None);
        Blind(p)
    };
    for longer in [0.0, 0.5, 2.54] {
        let m = whole(&made(SIZE), &made([SIZE[0] + longer, SIZE[1], SIZE[2]]));
        assert_eq!(m.old[1].state, State::Unsure, "{longer}");
        assert_eq!(m.new[1].state, State::Unsure, "{longer}");
    }
}

/// A round flat alone, its outline known at points from `start` on.
struct Disc(Shape);
impl Disc {
    fn new(start: f64) -> Disc {
        let at = |k: usize| {
            let a = start + TURN * k as f64 / 8.0;
            Vec3::new(50.0 * det::cos(a), 50.0 * det::sin(a), 0.0)
        };
        Disc(Shape {
            faces: vec![FaceShape {
                form: Form::Plane {
                    normal: Vec3::Z,
                    point: Vec3::ZERO,
                },
                edges: vec![0],
                inside: vec![Inside {
                    at: Vec3::ZERO,
                    out: Vec3::Z,
                }],
                area: 7854.0,
            }],
            edges: vec![EdgeShape {
                points: (0..=8).map(at).collect(),
                faces: vec![0],
            }],
        })
    }
}
impl Measured for Disc {
    fn shape(&self) -> &Shape {
        &self.0
    }
    fn to_edge(&self, _: usize, p: Vec3, _: f64) -> Answer<f64> {
        Answer::Is((p.len() - 50.0).abs())
    }
    fn to_face(&self, _: usize, p: Vec3, _: f64) -> Answer<Foot> {
        Answer::Is(Foot {
            distance: p.z.abs(),
            out: Vec3::Z,
        })
    }
}

/// The most a lining up can explain is never less than what it does.
#[test]
fn a_round_flat_known_at_other_points_is_not_ruled_out() {
    let (a, b) = (Disc::new(0.0), Disc::new(TURN / 16.0));
    for (a, b) in [(&a, &b), (&b, &a)] {
        let found = whole(a, b).share(&a.0, &b.0);
        assert_eq!(found, 1.0);
        assert!(share_at_most(a, b, &Rigid3::IDENTITY, LIMITS) >= found);
    }
}

/// A plate somewhere else.
struct Moved {
    plate: Plate,
    shape: Shape,
    back: Rigid3,
    to: Rigid3,
}

impl Moved {
    fn new(plate: Plate, to: Rigid3) -> Moved {
        let mut shape = plate.shape.clone();
        for f in &mut shape.faces {
            match &mut f.form {
                Form::Plane { normal, point } => {
                    (*normal, *point) = (to.vector(*normal), to.point(*point));
                }
                Form::Cylinder { origin, axis, .. } => {
                    (*origin, *axis) = (to.point(*origin), to.vector(*axis));
                }
                _ => {}
            }
            for i in &mut f.inside {
                *i = Inside {
                    at: to.point(i.at),
                    out: to.vector(i.out),
                };
            }
        }
        for p in shape.edges.iter_mut().flat_map(|e| &mut e.points) {
            *p = to.point(*p);
        }
        Moved {
            plate,
            shape,
            back: to.inverse(),
            to,
        }
    }
}

impl Measured for Moved {
    fn shape(&self) -> &Shape {
        &self.shape
    }
    fn to_edge(&self, edge: usize, p: Vec3, reach: f64) -> Answer<f64> {
        self.plate.to_edge(edge, self.back.point(p), reach)
    }
    fn to_face(&self, face: usize, p: Vec3, reach: f64) -> Answer<Foot> {
        match self.plate.to_face(face, self.back.point(p), reach) {
            Answer::Is(f) => Answer::Is(Foot {
                out: self.to.vector(f.out),
                ..f
            }),
            a => a,
        }
    }
}

fn turn(axis: Vec3, angle: f64, shift: Vec3) -> Rigid3 {
    let axis = axis.normalized().unwrap();
    let (s, c) = det::sin_cos(angle);
    let r = |v: Vec3| v * c + axis.cross(v) * s + axis * (axis.dot(v) * (1.0 - c));
    Rigid3 {
        x: r(Vec3::X),
        y: r(Vec3::Y),
        z: r(Vec3::Z),
        shift,
    }
}

fn best(a: &impl Measured, b: &impl Measured) -> Placing {
    let mut all = placings(a, b, LIMITS, 0.05, &|| false).unwrap();
    // No fit is offered twice.
    let at = |p: &Placing| [Vec3::X, Vec3::Y, Vec3::Z].map(|v| p.motion.point(v * 100.0));
    for (i, p) in all.iter().enumerate() {
        let twice = |q: &Placing| {
            at(p)
                .iter()
                .zip(at(q))
                .all(|(x, y)| (*x - y).len() < LIMITS.same * 0.1)
        };
        assert!(!all[i + 1..].iter().any(twice));
    }
    all.remove(0)
}

fn all_same(p: &Placing) -> bool {
    p.matches
        .old
        .iter()
        .chain(&p.matches.new)
        .all(|m| m.state == State::Same)
}

#[test]
fn a_part_that_did_not_move_stays_where_it_is() {
    let p = best(
        &Plate::new(SIZE, &HOLES, None),
        &Plate::new(SIZE, &HOLES, None),
    );
    assert!(p.motion == Rigid3::IDENTITY && all_same(&p) && p.share == 1.0);
    // Written a hair off, still not moved.
    let off = Rigid3 {
        shift: Vec3::new(0.0005, -0.0005, 0.0),
        ..Rigid3::IDENTITY
    };
    let p = best(
        &Plate::new(SIZE, &HOLES, None),
        &Moved::new(Plate::new(SIZE, &HOLES, None), off),
    );
    assert!(p.motion == Rigid3::IDENTITY && all_same(&p));
}

#[test]
fn a_part_shifted_or_turned_is_laid_on_the_old_one() {
    let holes = [HOLES[0], HOLES[1], hole(50.0, 10.0, 3.0)];
    for (size, to) in [
        (
            SIZE,
            Rigid3 {
                shift: Vec3::new(300.0, -20.0, 7.5),
                ..Rigid3::IDENTITY
            },
        ),
        (
            SIZE,
            turn(Vec3::new(1.0, 2.0, -0.5), 2.1, Vec3::new(12.0, 0.3, -400.0)),
        ),
        (SIZE, turn(Vec3::X, 0.25 * TURN, Vec3::ZERO)),
        // 30 in long, turned by so little that its far end moves .004 in.
        ([762.0, 60.0, 20.0], turn(Vec3::Z, 0.0001333, Vec3::ZERO)),
    ] {
        let p = best(
            &Plate::new(size, &holes, None),
            &Moved::new(Plate::new(size, &holes, Some(35.0)), to),
        );
        assert!(all_same(&p), "{to:?}: {p:?}");
        assert!(
            (p.motion.point(Vec3::new(100.0, 60.0, 20.0)) - to.point(Vec3::new(100.0, 60.0, 20.0)))
                .len()
                < 1e-4
        );
    }
}

/// What changed on a part that also came in elsewhere is told by its own amount.
#[test]
fn a_change_does_not_pull_the_lining_up_along() {
    let holes = |d: f64| {
        [
            hole(20.0 + d, 20.0, 5.0),
            HOLES[1],
            hole(50.0, 10.0, 3.0),
            hole(12.0, 45.0, 4.0),
            hole(90.0, 50.0, 2.0),
        ]
    };
    let to = turn(Vec3::new(1.0, 2.0, -0.5), 2.1, Vec3::new(12.0, 0.3, -400.0));
    let p = best(
        &Plate::new(SIZE, &holes(0.0), None),
        &Moved::new(Plate::new(SIZE, &holes(0.015), None), to),
    );
    let changed: Vec<usize> = (0..11)
        .filter(|i| p.matches.old[*i].state != State::Same)
        .collect();
    assert_eq!(changed, [0, 1, 6], "{p:?}");
    assert!(
        p.matches.old[6].state == State::Slight && (p.matches.old[6].apart - 0.015).abs() < 1e-3,
        "{:?}",
        p.matches.old[6]
    );
}

#[test]
fn an_end_made_longer_leaves_the_rest_where_it_was() {
    let p = best(
        &Plate::new(SIZE, &HOLES, None),
        &Plate::new([102.54, 60.0, 20.0], &HOLES, None),
    );
    assert_eq!(p.motion, Rigid3::IDENTITY);
    assert_eq!(
        (p.matches.old[6].state, p.matches.old[5].state),
        (State::Same, State::Changed)
    );
}

/// A plate that is the same turned half round says so, as it lies first.
#[test]
fn a_symmetric_part_says_its_other_ways_round() {
    let holes = [hole(20.0, 30.0, 5.0), hole(80.0, 30.0, 5.0)];
    let all = placings(
        &Plate::new(SIZE, &holes, None),
        &Plate::new(SIZE, &holes, None),
        LIMITS,
        0.05,
        &|| false,
    )
    .unwrap();
    assert_eq!(all[0].motion, Rigid3::IDENTITY);
    assert!(
        all.len() == 4 && all.iter().all(all_same),
        "{:?}",
        all.iter().map(|p| (p.motion, p.share)).collect::<Vec<_>>()
    );
}

#[test]
fn another_part_explains_little() {
    let p = best(
        &Plate::new(SIZE, &HOLES, None),
        &Plate::new([81.0, 43.0, 12.0], &[hole(10.0, 11.0, 2.0)], None),
    );
    assert!(p.share < 1.0 / 3.0 && !p.lined_up(), "{}", p.share);
}

/// A bore a little bigger that a new hole also breaks into: its size is still told.
#[test]
fn another_outline_does_not_hide_another_size() {
    let a = Plate::new(SIZE, &HOLES, None);
    let b = Plate::new(
        [100.0, 60.0, 21.0],
        &[hole(20.0, 20.0, 5.0127), HOLES[1]],
        None,
    );
    let m = told(&a, &b);
    assert_eq!(
        (m.old[6].state, m.old[7].state),
        (State::Outline, State::Outline)
    );
    assert!((m.old[6].apart - 0.0127).abs() < 1e-6, "{:?}", m.old[6]);
    assert!(m.old[6].off(LIMITS) && !m.old[7].off(LIMITS));
}

/// Twelve holes, eight of them moved together, on a part that also came in turned: as much pulls
/// one way as the other, and the fit is of one of them, not between the two.
#[test]
fn when_half_moved_the_other_half_is_the_same() {
    let holes = |d: f64| {
        let at = |i: usize| {
            let x = 6.0 + 8.0 * i as f64;
            let y = 8.0 + 4.0 * ((i * 5) % 12) as f64;
            let by = if i.is_multiple_of(3) { 0.0 } else { d };
            hole(x + by, y, 1.0 + 0.1 * i as f64)
        };
        (0..12).map(at).collect::<Vec<_>>()
    };
    let to = turn(Vec3::new(1.0, 2.0, -0.5), 2.1, Vec3::new(12.0, 0.3, -400.0));
    let p = best(
        &Plate::new(SIZE, &holes(0.0), None),
        &Moved::new(Plate::new(SIZE, &holes(0.0249), None), to),
    );
    let same = |stayed: bool| {
        (0..12_usize)
            .filter(|i| i.is_multiple_of(3) == stayed)
            .all(|i| p.matches.old[6 + i].state == State::Same)
    };
    assert!(
        same(true) || same(false),
        "{:?} {:?}",
        p.fit,
        states(&p.matches.old)
    );
    assert!(p.fit.apart <= LIMITS.same && !p.fit.loose() && p.lined_up());
}

#[test]
fn it_stops_when_told() {
    let (a, b) = (
        Plate::new(SIZE, &HOLES, None),
        Plate::new(SIZE, &HOLES, None),
    );
    let asked = std::cell::Cell::new(0);
    let stop = || {
        asked.set(asked.get() + 1);
        asked.get() > 3
    };
    assert_eq!(compare(&a, &b, &Rigid3::IDENTITY, LIMITS, &stop), None);
    assert_eq!(asked.get(), 4);
    assert_eq!(placings(&a, &b, LIMITS, 0.05, &|| true), None);
}

#[test]
fn a_net_is_held_by_a_box_for_each_step_between_its_knots() {
    // Straight across two steps, bowed along: (rows, knots along, knots across).
    let z = [0.0, 1.0, 5.0];
    let points = (0..3)
        .flat_map(|r| [0.0, 4.0].map(|y| (Vec3::new(f64::from(r) * 10.0, y, z[r as usize]), 1.0)));
    let mut net = Net {
        shape: vec![3.0, 5.0, 4.0, 0.0, 0.0, 0.5, 1.0, 1.0, 0.0, 0.0, 1.0, 1.0],
        points: points.collect(),
    };
    let first = (Vec3::new(0.0, 0.0, 0.0), Vec3::new(10.0, 4.0, 1.0));
    let second = (Vec3::new(10.0, 0.0, 1.0), Vec3::new(20.0, 4.0, 5.0));
    assert_eq!(net.patches(), [first, second]);
    // A weight below zero lets a surface out of its hull, and numbers that don't fit tell nothing.
    net.points[1].1 = -1.0;
    assert!(net.patches().is_empty());
    net.points[1].1 = 1.0;
    net.shape[1] = 50.0;
    assert!(net.patches().is_empty());
    assert!(Net::default().patches().is_empty());
}
