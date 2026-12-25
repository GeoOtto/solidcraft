//! A body as the comparison of two revisions reads it ([`cad_geom::rev_match`]): its exact
//! surfaces, points along its edges and inside its faces, and the kernel's answers to how far a
//! point is from either. Nothing is read from the display mesh.

use cad_geom::rev_edge::Track;
use cad_geom::rev_match::{Answer, EdgeShape, FaceShape, Foot, Form, Inside, Measured, Net, Shape};
use cad_geom::vec_geom::Vec3Geom;
use solidcraft_kernel::query::{FaceSurface as Exact, Query};
use solidcraft_kernel::{Body, FaceSurface, face_surface};
use solidcraft_kernel_api::record::brep::Surface;
use solidcraft_kernel_api::{TrimmedFace, Vec3};
use std::sync::OnceLock;

/// The lines across a face that points inside it are taken from, and the points on each stretch
/// of a line, as parts of the whole.
const ACROSS: [f64; 5] = [0.07, 0.29, 0.5, 0.71, 0.93];
const ALONG: [f64; 3] = [0.15, 0.5, 0.85];
/// On a free-form face, known by its points alone, closer.
const ACROSS_FREE: [f64; 9] = [0.03, 0.12, 0.25, 0.38, 0.5, 0.62, 0.75, 0.88, 0.97];
const ALONG_FREE: [f64; 5] = [0.07, 0.29, 0.5, 0.71, 0.93];
/// The most points kept inside one face.
const MOST_INSIDE: usize = 60;
/// How far an edge may bow from the chords between its points: a thousandth of the body, no finer
/// than this (mm). Its distances are measured on the edge itself.
const LEAST_SAG: f64 = 0.02;
/// Where on each step between two of an edge's points three more are taken, and how much closer a
/// curve is walked that has no points to ask for.
const BETWEEN: [f64; 3] = [0.21, 0.47, 0.78];
const FINER: f64 = 0.01;
/// A face is told by its plane, cylinder, cone, sphere or torus only when its own points lie this
/// close to it (mm): an imported spline can be named after a torus it merely comes near.
const ON_FORM: f64 = 1e-4;
/// The most places a search for the nearest point of a free-form face starts from.
const STARTS: usize = 12;

/// A face's surface as [`FaceSurface`] gives it, and which side of it the material is on.
struct Known {
    surface: Option<(FaceSurface, Form)>,
    /// 1 when [`Form::outward`] points out of the material, -1 when into it, 0 when not known.
    side: f64,
    /// Boxes that together surely hold a free-form face; none when there is nothing to tell by.
    patches: Vec<(Vec3, Vec3)>,
    /// A free-form face's exact surface, made at the first point asked about and kept: making it
    /// can mean proving a blend again.
    exact: OnceLock<Option<Exact>>,
    /// The (u, v) of each point inside it: a search for the point nearest another starts at the
    /// nearest of them. From the middle of a face that runs all round, it can end on the far side.
    uv: Vec<[f64; 2]>,
}

impl Known {
    fn new(surface: Option<FaceSurface>, side: f64, patches: Vec<(Vec3, Vec3)>, uv: Vec<[f64; 2]>) -> Self {
        Self { surface: surface.map(|s| (s, form_of(&s))), side, patches, exact: OnceLock::new(), uv }
    }
}

/// A body ready to be compared with another revision of it.
pub struct RevSolid<'a> {
    query: Query<'a>,
    shape: Shape,
    known: Vec<Known>,
    /// A box that surely holds each edge, `None` for one that could not be read.
    around: Vec<Option<(Vec3, Vec3)>>,
    /// The straight and round edges.
    tracks: Vec<Option<Track>>,
    sag: f64,
    /// How far off its own surface the body lets its edges lie.
    slack: f64,
}

fn form_of(s: &FaceSurface) -> Form {
    match *s {
        FaceSurface::Plane { normal, point } => Form::Plane { normal: normal.vec(), point },
        FaceSurface::Cylinder { origin, axis, radius } => Form::Cylinder { origin, axis: axis.vec(), radius },
        FaceSurface::Cone { apex, axis, half_angle } => Form::Cone { apex, axis: axis.vec(), half_angle },
        FaceSurface::Sphere { center, radius } => Form::Sphere { center, radius },
        FaceSurface::Torus { center, axis, major, minor } => Form::Torus { center, axis: axis.vec(), major, minor },
    }
}

fn net_of(s: &Surface) -> Option<Net> {
    let head = |u: &[f64], v: &[f64], rows: usize| {
        let mut shape = vec![rows as f64, u.len() as f64, v.len() as f64];
        shape.extend(u.iter().chain(v));
        shape
    };
    match s {
        Surface::Spline { u_knots, v_knots, points } => {
            Some(Net { shape: head(u_knots, v_knots, points.len()), points: points.iter().flatten().map(|p| (Vec3::from(*p), 1.0)).collect() })
        }
        Surface::RationalSpline { u_knots, v_knots, homogeneous } => Some(Net {
            shape: head(u_knots, v_knots, homogeneous.len()),
            points: homogeneous.iter().flatten().map(|[x, y, z, w]| (Vec3::new(*x, *y, *z) * (1.0 / w), *w)).collect(),
        }),
        _ => None,
    }
}

/// What is read inside a trimmed face.
#[derive(Default)]
struct Within {
    points: Vec<Inside>,
    /// Each point's own (u, v) on the face.
    uv: Vec<[f64; 2]>,
    area: f64,
}

/// Points inside a trimmed face, and its area by the same lines.
fn inside(face: &mut dyn TrimmedFace, free: bool) -> Within {
    let (across, along): (&[f64], &[f64]) = if free { (&ACROSS_FREE, &ALONG_FREE) } else { (&ACROSS, &ALONG) };
    let [[u0, u1], _] = face.uv_bounds();
    let mut out = Vec::new();
    let mut area = 0.0;
    for a in across {
        let u = u0 + (u1 - u0) * a;
        for [v0, v1] in face.v_spans(u).unwrap_or_default() {
            for b in along {
                let uv = [u, v0 + (v1 - v0) * b];
                let Some(s) = face.sample(uv) else { continue };
                area += s.jacobian.abs() * (v1 - v0) / along.len() as f64;
                out.extend(Inside::new(Vec3::from(s.point), Vec3::from(s.normal)).map(|i| (i, uv)));
            }
        }
    }
    let step = out.len().div_ceil(MOST_INSIDE).max(1);
    let (points, uv) = out.into_iter().step_by(step).unzip();
    Within { points, uv, area: area * (u1 - u0).abs() / across.len() as f64 }
}

/// Points along edge `e`. Between two of the kernel's an arc may bow by as much as `sag`, and a
/// straight line has only its ends: a few more on the curve itself, unevenly spaced, tell a side
/// that bows from one that does not.
fn outline(query: &Query<'_>, e: usize, sag: f64) -> Vec<Vec3> {
    let coarse = query.edge_points(e, sag).unwrap_or_default();
    let between = |[(t, p), (u, _)]: &[(f64, Vec3); 2]| {
        let more = BETWEEN.map(|x| query.edge_at(e, t + (u - t) * x).map(|a| a.0));
        let [a, b, c] = more;
        Some([*p, a?, b?, c?])
    };
    let mut out = Vec::new();
    for step in coarse.windows(2) {
        let found = <&[(f64, Vec3); 2]>::try_from(step).ok().and_then(between);
        let Some(found) = found else {
            // A curve that can only be walked.
            let fine = query.edge_points(e, sag * FINER).unwrap_or_default();
            return fine.into_iter().map(|p| p.1).collect();
        };
        out.extend(found);
    }
    out.extend(coarse.last().map(|p| p.1));
    out
}

/// The box round `points`, larger by `by` on every side.
fn hull(points: impl Iterator<Item = Vec3>, by: f64) -> Option<(Vec3, Vec3)> {
    let by = Vec3::new(by, by, by);
    let (l, h) = points.fold(None, |b: Option<(Vec3, Vec3)>, p| Some(b.map_or((p, p), |(l, h)| (l.min(p), h.max(p)))))?;
    Some((l - by, h + by))
}

/// Whether `p` is farther than `reach` from the box.
fn beyond((l, h): (Vec3, Vec3), p: Vec3, reach: f64) -> bool {
    let by = Vec3::new(reach, reach, reach);
    p.min(l - by) != l - by || p.max(h + by) != h + by
}

/// What only the kernel can say of a face: its surface when that is a plain one, points inside it
/// and its area.
#[derive(Default)]
pub struct FaceRead {
    surface: Option<FaceSurface>,
    within: Within,
}

/// Every face of `body`: most of the time a comparison takes. The kernel answers for one face of a
/// body at a time, so two bodies can be read side by side, not two faces. `None` when `stop` says
/// so, asked before each face: one can mean proving a blend again.
#[must_use]
pub fn face_reads(body: &Body, stop: &dyn Fn() -> bool) -> Option<Vec<FaceRead>> {
    let read = |f: usize| {
        let surface = face_surface(body, f);
        let read = |free: bool| body.with_trimmed_face(f, |t| inside(t, free)).ok().flatten().unwrap_or_default();
        let within = read(surface.is_none());
        let on = |s: &FaceSurface, i: &Inside| s.nearest(i.at).is_some_and(|q| (q - i.at).len() <= ON_FORM);
        if surface.as_ref().is_some_and(|s| !within.points.iter().all(|i| on(s, i))) {
            return FaceRead { surface: None, within: read(true) };
        }
        FaceRead { surface, within }
    };
    (0..body.face_count()).map(|f| (!stop()).then(|| read(f))).collect()
}

impl<'a> RevSolid<'a> {
    /// `None` for a mesh body: it has no faces to compare. `reads` are its [`face_reads`].
    #[must_use]
    pub fn of(body: &'a Body, reads: Vec<FaceRead>) -> Option<Self> {
        if body.is_mesh() {
            return None;
        }
        let query = Query::of(body);
        let sag = (body.size() * 1e-3).max(LEAST_SAG);
        let slack = query.tolerance().max(body.size() * 1e-9).max(1e-6);
        let mut shape = Shape::default();
        let mut of_face = vec![Vec::new(); body.face_count()];
        for e in 0..body.edge_count() {
            let points = outline(&query, e, sag);
            let faces = query.edge_faces(e);
            for f in &faces {
                if let Some(list) = of_face.get_mut(*f)
                    && list.last() != Some(&e)
                {
                    list.push(e);
                }
            }
            shape.edges.push(EdgeShape { points, faces });
        }
        let mut known = Vec::new();
        for (f, (edges, FaceRead { surface, within })) in of_face.into_iter().zip(reads).enumerate() {
            let net = if surface.is_none() {
                query.record().faces.get(f).and_then(|f| net_of(&f.surface).or_else(|| f.nurbs.as_ref().and_then(net_of)))
            } else {
                None
            };
            let whole = edges.iter().all(|e| shape.edges.get(*e).is_some_and(|e| e.points.len() > 1));
            let Within { points: inside, uv, area } = within;
            let side = surface.as_ref().zip(inside.first()).map_or(0.0, |(s, i)| form_of(s).side(i));
            let patches = net.as_ref().map(Net::patches).unwrap_or_default();
            let form = match &surface {
                // An edge that could not be read leaves the face's outline open.
                _ if !whole || inside.is_empty() => Form::Unread,
                Some(s) => form_of(s),
                None => Form::Free(net),
            };
            shape.faces.push(FaceShape { form, edges, inside, area });
            known.push(Known::new(surface, side, patches, uv));
        }
        let track = |(e, s): (usize, &EdgeShape)| {
            if query.edge_is_line(e) {
                return Track::line(&s.points);
            }
            let (center, axis, radius) = solidcraft_kernel::datum::edge_circle(body, e).ok()?;
            Track::round(center, axis, radius, &s.points)
        };
        let tracks = shape.edges.iter().enumerate().map(track).collect();
        // Between its points an edge bows by no more than `sag`.
        let around = shape.edges.iter().map(|e| hull(e.points.iter().copied(), sag)).collect();
        Some(Self { query, shape, known, around, tracks, sag, slack })
    }
}

impl RevSolid<'_> {
    /// The point of free-form face `face`'s surface nearest `p`. The search is a walk that can stall
    /// at the end of a face, as where one that runs all round meets itself, or stop short: it starts
    /// at the nearest of the points inside the face, then at the next, until it ends no farther
    /// away than it began.
    fn nearest_on(&self, face: usize, known: &Known, p: Vec3) -> Option<Vec3> {
        let surface = known.exact.get_or_init(|| Exact::of(self.query.record(), face).ok()).as_ref()?;
        let inside = self.shape.faces.get(face).map(|f| f.inside.as_slice()).unwrap_or_default();
        let mut starts: Vec<(f64, [f64; 2])> = inside.iter().zip(&known.uv).map(|(i, uv)| ((i.at - p).len(), *uv)).collect();
        starts.sort_by(|a, b| a.0.total_cmp(&b.0));
        if starts.is_empty() {
            starts.push((f64::INFINITY, surface.domain().map(|[a, b]| 0.5 * (a + b))));
        }
        starts.iter().take(STARTS).find_map(|(far, uv)| {
            let at = Vec3::from(surface.closest_point(p.into(), *uv).ok()?.point);
            ((at - p).len() <= far + ON_FORM).then_some(at)
        })
    }
}

impl Measured for RevSolid<'_> {
    fn shape(&self) -> &Shape {
        &self.shape
    }

    fn to_edge(&self, edge: usize, p: Vec3, reach: f64) -> Answer<f64> {
        if self.around.get(edge).copied().flatten().is_some_and(|b| beyond(b, p, reach)) {
            return Answer::Beyond;
        }
        let track = self.tracks.get(edge).and_then(Option::as_ref);
        match track.map(|t| t.distance(p)).or_else(|| self.query.edge_distance(edge, p, self.sag)) {
            Some(d) if d <= reach => Answer::Is(d),
            Some(_) => Answer::Beyond,
            None => Answer::Unknown,
        }
    }

    fn to_face(&self, face: usize, p: Vec3, reach: f64) -> Answer<Foot> {
        let Some(known) = self.known.get(face) else { return Answer::Unknown };
        if !known.patches.is_empty() && known.patches.iter().all(|b| beyond(*b, p, reach)) {
            return Answer::Beyond;
        }
        let at = match &known.surface {
            Some((s, _)) => s.nearest(p),
            None => self.nearest_on(face, known, p),
        };
        let Some(at) = at else { return Answer::Unknown };
        let distance = (at - p).len();
        if distance > reach {
            return Answer::Beyond;
        }
        if !self.query.face_contains(face, at, self.slack) {
            return Answer::Beyond;
        }
        let out = match &known.surface {
            Some((_, form)) if known.side != 0.0 => form.outward(at).map(|n| n * known.side),
            _ => self.query.face_uv(face, at, self.slack.max(1e-4)).and_then(|uv| self.query.face_normal(face, uv)),
        };
        out.map_or(Answer::Unknown, |out| Answer::Is(Foot { distance, out }))
    }
}
