//! Lengths of the part's outline, for print dimensions between things no flat face or hole center
//! is at: from the outermost point of a round end, or from an edge where a taper starts.
//!
//! A print gives such a size as readily as one between two faces, but the part has many edges, so
//! two of them are easily the right distance apart by chance. [`Outline::near`] is only asked for a
//! callout no face, round or hole fits, and what it gives is for a person or the print's own lines
//! to settle, never a match by itself. [`between`] measures what a person picked.
//!
//! All from exact edges.

use std::collections::BTreeMap;

use solidcraft_doc::ModelState;
use solidcraft_kernel::affine;
use solidcraft_kernel::api::record::Vec3;
use solidcraft_kernel::{Body, EdgeCurveKind, FaceSurface};

type Point = [f64; 3];

/// What an outline size is called.
pub(super) const OUTLINE: &str = "outline";
/// Two levels this close are one, mm.
const SAME_MM: f64 = 1e-4;
/// A direction is across another when their cosine is below this.
const ACROSS: f64 = 1e-6;
/// Two directions are one when their cosine is this close to one either way.
const PARALLEL: f64 = 1.0 - 1e-9;
/// The most ways the part is measured along.
const MAX_WAYS: usize = 24;
/// The most edges of a body read, and the most levels kept one way.
const MAX_EDGES: usize = 20_000;
const MAX_LEVELS: usize = 2_000;
/// How many edges are read between two looks at whether to go on.
const ASK_EVERY: usize = 64;

fn arr(v: Vec3) -> Point {
    [v.x, v.y, v.z]
}

fn dot(a: Point, b: Point) -> f64 {
    affine::distance_along([0.0; 3], a, b)
}

fn step(from: Point, way: Point, far: f64) -> Point {
    [from[0] + way[0] * far, from[1] + way[1] * far, from[2] + way[2] * far]
}

/// What of an edge a print measures to, read once for every way.
enum Shape {
    Line { ends: [Point; 2], middle: Point },
    Round { center: Point, axis: Point, radius: f64 },
}

fn shape(body: &Body, edge: usize) -> Option<Shape> {
    let curve = body.edge_curve(edge)?;
    match curve.kind() {
        EdgeCurveKind::Line => {
            let [t0, t1] = curve.interval();
            let at = |t: f64| curve.point(t).map(arr);
            Some(Shape::Line { ends: [at(t0)?, at(t1)?], middle: at(0.5 * (t0 + t1))? })
        }
        EdgeCurveKind::Circle { center, axis, radius, .. } => Some(Shape::Round { center: arr(center), axis: arr(axis.into()), radius }),
        _ => None,
    }
}

/// The points an edge is dimensioned from along `way`: a straight edge square to it, from its
/// middle; a round one facing along it, from its center; an arc, from its outermost points there.
fn marks(body: &Body, edge: usize, way: Point) -> Vec<Point> {
    shape(body, edge).map(|of| marks_of(&of, body, edge, way)).unwrap_or_default()
}

fn marks_of(of: &Shape, body: &Body, edge: usize, way: Point) -> Vec<Point> {
    match *of {
        Shape::Line { ends: [a, b], middle } => {
            if (dot(way, b) - dot(way, a)).abs() <= SAME_MM {
                vec![middle]
            } else {
                Vec::new()
            }
        }
        Shape::Round { center, axis, radius } => {
            let along = dot(axis, way).abs();
            if along >= PARALLEL {
                return vec![center];
            }
            if along > ACROSS {
                return Vec::new();
            }
            let on_it = |p: &Point| {
                let at = Vec3::new(p[0], p[1], p[2]);
                solidcraft_kernel::edge_distance(body, edge, at).ok().flatten().is_some_and(|d| d <= SAME_MM)
            };
            [radius, -radius].map(|r| step(center, way, r)).into_iter().filter(on_it).collect()
        }
    }
}

/// Whether an edge is only where a flat face runs smoothly into a round one: nothing to see there,
/// and nothing a print measures to.
fn smooth(body: &Body, edge: usize) -> bool {
    let faces: Vec<FaceSurface> = body.topology().edge_faces(edge).into_iter().filter_map(|f| solidcraft_kernel::face_surface(body, f)).collect();
    let tangent = |flat: &FaceSurface, round: &FaceSurface| match (flat, round) {
        (FaceSurface::Plane { normal, point }, FaceSurface::Cylinder { origin, axis, radius }) => {
            let n = arr((*normal).into());
            dot(n, arr((*axis).into())).abs() <= ACROSS && (affine::distance_along(arr(*point), n, arr(*origin)).abs() - radius).abs() <= SAME_MM
        }
        _ => false,
    };
    matches!(&faces[..], [a, b] if tangent(a, b) || tangent(b, a))
}

/// One level of the part along a way: a point there, and whether a flat face is.
struct Level {
    at: f64,
    point: Point,
    flat: bool,
}

/// Where the part's flat faces, edges and round ends stand, along each way it is measured.
pub(super) struct Outline {
    ways: Vec<(Point, Vec<Level>)>,
}

impl Outline {
    /// Of the bodies `wanted`. Along the model's axes, and square to its flat faces. A part has
    /// thousands of edges, so `go_on` is asked all the way through: its error ends the reading.
    pub(super) fn of(st: &ModelState, wanted: &[String], go_on: impl Fn() -> crate::Result<()>) -> crate::Result<Self> {
        let bodies: Vec<&Body> = st.bodies.iter().filter(|b| wanted.contains(&b.name) && !b.body.is_mesh()).map(|b| &b.body).collect();
        let mut ways: Vec<Point> = vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let mut flats: Vec<(Point, Point)> = Vec::new();
        for body in &bodies {
            for face in 0..body.face_count().min(MAX_EDGES) {
                if let Some(FaceSurface::Plane { normal, point }) = solidcraft_kernel::face_surface(body, face) {
                    let n = arr(normal.into());
                    flats.push((n, arr(point)));
                    if ways.len() < MAX_WAYS && !ways.iter().any(|w| dot(*w, n).abs() >= PARALLEL) {
                        ways.push(n);
                    }
                }
            }
        }
        let mut edges: Vec<(&Body, usize, Shape)> = Vec::new();
        for body in &bodies {
            for edge in 0..body.edge_count().min(MAX_EDGES) {
                if edge % ASK_EVERY == 0 {
                    go_on()?;
                }
                if let Some(of) = shape(body, edge).filter(|_| !smooth(body, edge)) {
                    edges.push((body, edge, of));
                }
            }
        }
        let ways = ways.into_iter().map(|way| Ok((way, levels(way, &flats, &edges, &go_on)?))).collect::<crate::Result<_>>()?;
        Ok(Self { ways })
    }

    /// The lengths between `low` and `high` with an edge or a round end at one side, nearest to
    /// `value` first: each with where it is, two points a place. Those between two flat faces are
    /// the ones already looked at.
    pub(super) fn near(&self, value: f64, [low, high]: [f64; 2], most: usize, places: usize) -> Vec<(f64, Vec<Point>)> {
        let mut found: BTreeMap<i64, (f64, Vec<Point>)> = BTreeMap::new();
        for (_, levels) in &self.ways {
            for (i, a) in levels.iter().enumerate() {
                let from = levels.partition_point(|b| b.at - a.at < low);
                for b in levels.iter().skip(from.max(i + 1)).take_while(|b| b.at - a.at <= high) {
                    if a.flat && b.flat {
                        continue;
                    }
                    let far = b.at - a.at;
                    #[allow(clippy::cast_possible_truncation, reason = "a length within the limits asked for")]
                    let key = (far / SAME_MM).round() as i64;
                    let (_, at) = found.entry(key).or_insert_with(|| (far, Vec::new()));
                    // One more than fit says there are others.
                    if at.len() < 2 * places {
                        at.extend([a.point, b.point]);
                    }
                }
            }
        }
        let mut found: Vec<(f64, Vec<Point>)> = found.into_values().collect();
        found.sort_by(|(a, _), (b, _)| (a - value).abs().total_cmp(&(b - value).abs()));
        found.truncate(most);
        found
    }
}

fn levels(
    way: Point,
    flats: &[(Point, Point)],
    edges: &[(&Body, usize, Shape)],
    go_on: &impl Fn() -> crate::Result<()>,
) -> crate::Result<Vec<Level>> {
    let level = |point: Point, flat: bool| Level { at: dot(way, point), point, flat };
    let mut all: Vec<Level> = flats.iter().filter(|(n, _)| dot(*n, way).abs() >= PARALLEL).map(|(_, p)| level(*p, true)).collect();
    for some in edges.chunks(ASK_EVERY) {
        go_on()?;
        all.extend(some.iter().flat_map(|(body, edge, of)| marks_of(of, body, *edge, way)).map(|p| level(p, false)));
    }
    all.retain(|l| l.at.is_finite());
    all.sort_by(|a, b| a.at.total_cmp(&b.at).then(b.flat.cmp(&a.flat)));
    all.dedup_by(|next, kept| {
        let same = next.at - kept.at <= SAME_MM;
        if same && next.flat && !kept.flat {
            // The flat face's level stands for the edges round it.
            (kept.at, kept.point, kept.flat) = (next.at, next.point, true);
        }
        same
    });
    all.truncate(MAX_LEVELS);
    Ok(all)
}

/// Something a person picked an end of a length at.
#[derive(Clone, Copy)]
pub(super) enum Pick<'a> {
    Face(&'a Body, usize),
    Edge(&'a Body, usize),
}

impl Pick<'_> {
    /// The points it is dimensioned from along `way`: a flat face square to it, a round one's
    /// outermost points and its center line, an edge.
    fn marks(self, way: Point) -> Vec<Point> {
        let (body, face) = match self {
            Self::Edge(body, edge) => return marks(body, edge, way),
            Self::Face(body, face) => (body, face),
        };
        match solidcraft_kernel::face_surface(body, face) {
            Some(FaceSurface::Plane { normal, point }) if dot(arr(normal.into()), way).abs() >= PARALLEL => vec![arr(point)],
            Some(FaceSurface::Cylinder { origin, axis, .. }) if dot(arr(axis.into()), way).abs() <= ACROSS => {
                let loops = body.topology().face_edge_loops(face).unwrap_or_default();
                let edges = loops.iter().flatten().filter_map(|(e, _)| usize::try_from(*e).ok());
                edges.flat_map(|e| marks(body, e, way)).chain([arr(origin)]).collect()
            }
            _ => Vec::new(),
        }
    }

    /// The way it says a length from it goes, if it does.
    fn way(self) -> Option<Point> {
        match self {
            Self::Face(body, face) => match solidcraft_kernel::face_surface(body, face)? {
                FaceSurface::Plane { normal, .. } => Some(arr(normal.into())),
                _ => None,
            },
            Self::Edge(..) => None,
        }
    }

    /// The way a straight edge runs, or a round face's or edge's axis.
    fn runs(self) -> Option<Point> {
        match self {
            Self::Face(body, face) => match solidcraft_kernel::face_surface(body, face)? {
                FaceSurface::Cylinder { axis, .. } => Some(arr(axis.into())),
                _ => None,
            },
            Self::Edge(body, edge) => {
                let curve = body.edge_curve(edge)?;
                if let EdgeCurveKind::Circle { axis, .. } = curve.kind() {
                    return Some(arr(axis.into()));
                }
                let [t0, t1] = curve.interval();
                let (a, b) = (arr(curve.point(t0)?), arr(curve.point(t1)?));
                affine::unit_axis_direction([b[0] - a[0], b[1] - a[1], b[2] - a[2]], 0.0)
            }
        }
    }

    /// A point of it.
    fn point(self) -> Option<Point> {
        match self {
            Self::Edge(body, edge) => {
                let curve = body.edge_curve(edge)?;
                let [t0, t1] = curve.interval();
                curve.point(0.5 * (t0 + t1)).map(arr)
            }
            Self::Face(body, face) => match solidcraft_kernel::face_surface(body, face)? {
                FaceSurface::Plane { point, .. } => Some(arr(point)),
                FaceSurface::Cylinder { origin, .. } => Some(arr(origin)),
                _ => None,
            },
        }
    }
}

/// The lengths two picks can be dimensioned at, each with its two points: square to a flat face
/// picked, else along the model's axes and straight across from one to the other.
pub(super) fn between(a: Pick, b: Pick) -> Vec<(f64, [Point; 2])> {
    let mut ways: Vec<Point> = [a.way(), b.way()].into_iter().flatten().collect();
    if ways.is_empty() {
        ways = vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        if let (Some(run), Some(p), Some(q)) = (a.runs().or_else(|| b.runs()), a.point(), b.point()) {
            let v = [q[0] - p[0], q[1] - p[1], q[2] - p[2]];
            ways.extend(affine::unit_axis_direction(step(v, run, -dot(run, v)), SAME_MM));
        }
    }
    let mut found = Vec::new();
    for way in ways {
        for p in a.marks(way) {
            for q in b.marks(way) {
                let far = (dot(way, q) - dot(way, p)).abs();
                if far.is_finite() && far > SAME_MM {
                    found.push((far, [p, q]));
                }
            }
        }
    }
    found
}
