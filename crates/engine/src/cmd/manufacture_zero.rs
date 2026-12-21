//! A setup's zero from picks (George, 2026-12-07: "sometimes a part of the fixture is the zero";
//! "select the origin as 3 planes or 2 axis or whatever combo"). Each pick is read here as exact
//! geometry in design coordinates, never from a display mesh, and `cam_model::zero::solve` says
//! where zero is. Plan: `cam-plan/Plan - Zero from picks on part, stock and fixture
//! (2026-12-07).md`, with Verify Vera's rulings.

use cad_geom::det::DetMath;
use solidcraft_kernel::api::eval::CurveEval as _;
use solidcraft_doc::manufacture::model::zero::{self, ZeroGeometry, ZeroPick, ZeroRule, ZeroSolve};
use solidcraft_doc::manufacture::model::{DatumKind, Finding, FindingKind, FixtureUse, PartRole, Setup, Stock, Wcs};
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_kernel::FaceSurface;
use solidcraft_kernel::api::record::brep::Curve;
use solidcraft_math::Vec3;

use super::manufacture::{from_wcs, stock_box};
use crate::Session;

/// What a setup's picks are resolved against: the setup as it stands (or as the form would make
/// it), before zero moves.
pub struct ZeroContext<'a> {
    pub wcs: &'a Wcs,
    pub stock: &'a Stock,
    /// The stock's box in the WCS when the stock is a body (the caller measures it); placing the
    /// fixtures needs it.
    pub stock_box: Option<([f64; 3], [f64; 3])>,
    pub part_bodies: &'a [String],
    pub fixture_bodies: &'a [String],
    pub workholding: &'a [FixtureUse],
}

fn arr(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// A direction given in the WCS axes, in design coordinates.
fn wcs_vector(w: &Wcs, v: [f64; 3]) -> [f64; 3] {
    let y = cross(w.z_axis, w.x_axis);
    std::array::from_fn(|i| v[0] * w.x_axis[i] + v[1] * y[i] + v[2] * w.z_axis[i])
}

fn plane_of(b: &ModelBody, name: &str) -> Result<([f64; 3], [f64; 3]), String> {
    let i = solidcraft_doc::naming::face_names(b).iter().position(|n| n == name).ok_or_else(|| format!("no face {name:?} on body {:?}", b.name))?;
    match solidcraft_kernel::face_surface(&b.body, i) {
        Some(FaceSurface::Plane { normal, point }) => Ok((arr(point), arr(normal.vec()))),
        _ => Err("pick a flat face: a curved face does not pin zero".into()),
    }
}

/// The exact geometry of `geometry` on design body `b`.
fn on_body(b: &ModelBody, geometry: &ZeroGeometry) -> Result<ZeroRule, String> {
    let edge = |name: &str| solidcraft_doc::naming::edge_names(b).iter().position(|n| n == name);
    match geometry {
        ZeroGeometry::Face { name } => plane_of(b, name).map(|(point, normal)| ZeroRule::Plane { point, normal }),
        ZeroGeometry::MidFaces { a, b: other } => {
            let (pa, na) = plane_of(b, a)?;
            let (pb, nb) = plane_of(b, other)?;
            let c = cross(na, nb);
            if dot(c, c).sqrt() > zero::ZERO_SAME_DIRECTION.det_sin() {
                return Err("the two faces are not parallel: the middle is taken between two parallel faces".into());
            }
            Ok(ZeroRule::Plane { point: std::array::from_fn(|i| (pa[i] + pb[i]) / 2.0), normal: na })
        }
        ZeroGeometry::Edge { name } => {
            let i = edge(name).ok_or_else(|| format!("no edge {name:?} on body {:?}", b.name))?;
            // The edge's own exact curve, never points sampled along it.
            let exact = b.body.edge_exact(i).ok_or_else(|| "the edge could not be read".to_string())?;
            if !matches!(exact.curve, Curve::Line { .. }) {
                return Err("pick a straight edge, or pick a round edge as an axis or its centre".into());
            }
            let c = solidcraft_kernel::record_curve(exact.parameters()).map_err(|_| "the edge could not be read".to_string())?;
            let [t0, t1] = exact.interval;
            let (Some(p), Some(q)) = (c.point(t0), c.point(t1)) else { return Err("the edge could not be read".into()) };
            Ok(ZeroRule::Line { point: arr(p), direction: arr(q - p) })
        }
        ZeroGeometry::Axis { name } => {
            if let Some(i) = solidcraft_doc::naming::face_names(b).iter().position(|n| n == name) {
                return match solidcraft_kernel::face_surface(&b.body, i) {
                    Some(FaceSurface::Cylinder { origin, axis, .. }) => Ok(ZeroRule::Line { point: arr(origin), direction: arr(axis.vec()) }),
                    Some(FaceSurface::Cone { apex, axis, .. }) => Ok(ZeroRule::Line { point: arr(apex), direction: arr(axis.vec()) }),
                    _ => Err("that face has no axis: pick the wall of a bore, boss or dowel".into()),
                };
            }
            let i = edge(name).ok_or_else(|| format!("no face or edge {name:?} on body {:?}", b.name))?;
            let circle =
                solidcraft_kernel::edge_circle(&b.body, i).ok_or_else(|| "that edge is not round: an axis is taken from a round edge".to_string())?;
            Ok(ZeroRule::Line { point: arr(circle.center), direction: arr(circle.axis.vec()) })
        }
        ZeroGeometry::Point { name } => {
            if let Some(i) = solidcraft_doc::naming::vertex_names(b).iter().position(|n| n == name) {
                return b.body.vertex_point(i).map(|p| ZeroRule::Point(arr(p))).ok_or_else(|| format!("corner {name:?} has no point"));
            }
            if let Some(i) = edge(name) {
                return solidcraft_kernel::edge_circle(&b.body, i)
                    .map(|c| ZeroRule::Point(arr(c.center)))
                    .ok_or_else(|| "pick a corner or a round edge: a straight edge has no one point".to_string());
            }
            Err(format!("no corner or round edge {name:?} on body {:?}", b.name))
        }
    }
}

/// A box stock's own names: a face is one side (`+x`, `-z`), an edge two (`-x+y`), a corner
/// three (`-x-y+z`). Each letter once, in any order.
fn box_sides(name: &str) -> Option<[Option<bool>; 3]> {
    let mut sides = [None; 3];
    let bytes = name.as_bytes();
    if bytes.is_empty() || bytes.len() > 6 || !bytes.len().is_multiple_of(2) {
        return None;
    }
    for pair in bytes.chunks(2) {
        let high = match pair[0] {
            b'+' => true,
            b'-' => false,
            _ => return None,
        };
        let axis = match pair[1] {
            b'x' => 0,
            b'y' => 1,
            b'z' => 2,
            _ => return None,
        };
        if sides[axis].replace(high).is_some() {
            return None;
        }
    }
    Some(sides)
}

/// The exact geometry of `geometry` on a box stock, in design coordinates.
fn on_box(w: &Wcs, min: [f64; 3], max: [f64; 3], geometry: &ZeroGeometry) -> Result<ZeroRule, String> {
    let bad = |name: &str| {
        format!("the stock has no {name:?}: its faces are +x, -x, +y, -y, +z, -z, its edges two of them (\"-x+y\") and its corners three")
    };
    let sides = |name: &str, count: usize| box_sides(name).filter(|s| s.iter().flatten().count() == count).ok_or_else(|| bad(name));
    // A point of the box with each named side on it and the rest in the middle.
    let at = |s: [Option<bool>; 3]| -> [f64; 3] {
        from_wcs(
            w,
            std::array::from_fn(|i| match s[i] {
                Some(true) => max[i],
                Some(false) => min[i],
                None => (min[i] + max[i]) / 2.0,
            }),
        )
    };
    let axis = |i: usize| wcs_vector(w, std::array::from_fn(|k| f64::from(u8::from(k == i))));
    let face = |name: &str| -> Result<([f64; 3], [f64; 3]), String> {
        let s = sides(name, 1)?;
        let i = s.iter().position(Option::is_some).ok_or_else(|| bad(name))?;
        Ok((at(s), axis(i)))
    };
    match geometry {
        ZeroGeometry::Face { name } => face(name).map(|(point, normal)| ZeroRule::Plane { point, normal }),
        ZeroGeometry::MidFaces { a, b } => {
            let ((pa, na), (pb, nb)) = (face(a)?, face(b)?);
            if dot(na, nb).abs() < 0.5 {
                return Err("the two faces are not parallel: the middle is taken between two parallel faces".into());
            }
            Ok(ZeroRule::Plane { point: std::array::from_fn(|i| (pa[i] + pb[i]) / 2.0), normal: na })
        }
        ZeroGeometry::Edge { name } => {
            let s = sides(name, 2)?;
            let i = s.iter().position(Option::is_none).ok_or_else(|| bad(name))?;
            Ok(ZeroRule::Line { point: at(s), direction: axis(i) })
        }
        ZeroGeometry::Point { name } => sides(name, 3).map(|s| ZeroRule::Point(at(s))),
        ZeroGeometry::Axis { .. } => Err("a box stock has no axis: pick its faces, edges or corners".into()),
    }
}

/// The exact geometry of a pick on the setup's stock.
fn on_stock(st: &ModelState, c: &ZeroContext, geometry: &ZeroGeometry) -> Result<ZeroRule, String> {
    match c.stock {
        // What an earlier setup left is only known as a box that is deliberately too big: a
        // zero on it would be a guess.
        Stock::FromSetup { .. } => Err("the stock from an earlier setup has no exact faces to put zero on: pick the part or the fixture".into()),
        Stock::Box { min, max, .. } => on_box(c.wcs, *min, *max, geometry),
        Stock::Body { body } => on_body(st.body(body).ok_or_else(|| format!("no body named {body:?}"))?, geometry),
        Stock::Cylinder { center, z_min, z_max, .. } | Stock::Tube { center, z_min, z_max, .. } => {
            let end = |high: bool| from_wcs(c.wcs, [center[0], center[1], if high { *z_max } else { *z_min }]);
            let z = wcs_vector(c.wcs, [0.0, 0.0, 1.0]);
            let face = |name: &str| match name {
                "+z" => Ok(end(true)),
                "-z" => Ok(end(false)),
                _ => Err(format!("a round stock has no {name:?}: its flat ends are +z and -z")),
            };
            match geometry {
                ZeroGeometry::Face { name } => Ok(ZeroRule::Plane { point: face(name)?, normal: z }),
                ZeroGeometry::MidFaces { a, b } => {
                    let (pa, pb) = (face(a)?, face(b)?);
                    Ok(ZeroRule::Plane { point: std::array::from_fn(|i| (pa[i] + pb[i]) / 2.0), normal: z })
                }
                ZeroGeometry::Axis { .. } => Ok(ZeroRule::Line { point: end(false), direction: z }),
                ZeroGeometry::Point { name } => face(name).map(ZeroRule::Point),
                ZeroGeometry::Edge { .. } => Err("a round stock has no straight edge: pick its axis or a flat end".into()),
            }
        }
    }
}

/// The exact geometry of a library fixture's datum, in design coordinates: the datum's frame in
/// the fixture's model, carried by where the fixture (or its moving jaw) is placed.
fn on_datum(c: &ZeroContext, fixture: &str, datum: &str) -> Result<ZeroRule, String> {
    let gone = || format!("fixture {fixture:?} is no longer in this setup");
    // By the fixture's own id in the setup, never its place in the list.
    let at = c.workholding.iter().position(|u| u.use_id() == fixture).ok_or_else(gone)?;
    let u = &c.workholding[at];
    let d = u.def.datums.iter().find(|d| d.id == datum).ok_or_else(|| format!("fixture {:?} has no datum {datum:?}", u.def.name))?;
    let placed = solidcraft_cam_fixture::place(c.workholding, c.stock, c.stock_box).map_err(|e| e.to_string())?;
    let frame = if d.moves_with_jaw {
        // A body of the moving jaw carries the datum.
        let moving = u.def.parts.iter().filter(|p| p.role == PartRole::MovingJaw).flat_map(|p| p.bodies.iter()).next();
        let body = moving.ok_or_else(|| format!("fixture {:?} has no moving jaw to carry datum {:?}", u.def.name, d.name))?;
        // Placed bodies carry their fixture's name. Until placing names them by the use id, a
        // fixture whose definition stands in the setup once is still known by the definition's
        // id; one of several like fixtures is never guessed at.
        let alone = c.workholding.iter().filter(|o| o.def.id == u.def.id).count() == 1;
        let of_this = |b: &&solidcraft_cam_fixture::place::PlacedBody| b.fixture == fixture || (alone && b.fixture == u.def.id);
        placed.bodies.iter().filter(of_this).find(|b| &b.body == body).map(|b| b.frame).ok_or_else(gone)?
    } else {
        // Placed fixtures come in the workholding's order.
        placed.fixtures.get(at).map(|f| f.frame).ok_or_else(gone)?
    };
    let to_wcs = solidcraft_cam_fixture::place::rigid(&frame, "fixture").map_err(|e| e.0)?;
    let own = solidcraft_cam_fixture::place::rigid(&d.frame, "datum").map_err(|e| e.0)?;
    let point = from_wcs(c.wcs, arr(to_wcs.point(own.shift)));
    let z = wcs_vector(c.wcs, arr(to_wcs.vector(own.z)));
    Ok(match d.kind {
        DatumKind::Plane => ZeroRule::Plane { point, normal: z },
        DatumKind::Axis => ZeroRule::Line { point, direction: z },
        DatumKind::Point => ZeroRule::Point(point),
    })
}

/// One pick as exact geometry in design coordinates, or why it does not resolve, in words.
pub fn rule(st: &ModelState, c: &ZeroContext, pick: &ZeroPick) -> Result<ZeroRule, String> {
    let body = |name: &str, among: &[String], what: &str| -> Result<&ModelBody, String> {
        if !among.iter().any(|b| b == name) {
            return Err(format!("body {name:?} is not {what} of this setup"));
        }
        st.body(name).ok_or_else(|| format!("no body named {name:?}"))
    };
    match pick {
        ZeroPick::Part { body: b, geometry } => on_body(body(b, c.part_bodies, "a part body")?, geometry),
        ZeroPick::DesignFixture { body: b, geometry } => on_body(body(b, c.fixture_bodies, "a fixture body")?, geometry),
        ZeroPick::Stock { geometry } => on_stock(st, c, geometry),
        ZeroPick::Datum { fixture, datum } => on_datum(c, fixture, datum),
        // The fixture's model is read by the fixture library's own exact reader, which is not
        // wired here yet: until then the pick does not resolve (never a guess from the mesh).
        ZeroPick::Fixture { fixture, .. } => {
            if c.workholding.iter().any(|u| u.use_id() == fixture) {
                Err("a face picked on a library fixture can not be read yet: use the fixture's named places (fixed jaw face, bed, center)".into())
            } else {
                Err(format!("fixture {fixture:?} is no longer in this setup"))
            }
        }
        ZeroPick::Unknown => Err("this pick was made by a newer version and can not be read here".into()),
    }
}

/// The WCS axis a direction runs along, as the letter a machinist reads; `None` when it runs
/// along none of them.
fn axis_letter(w: &Wcs, d: [f64; 3]) -> Option<&'static str> {
    let y = cross(w.z_axis, w.x_axis);
    let long = dot(d, d).sqrt();
    if !(long.is_finite() && long > 0.0) {
        return None;
    }
    [(w.x_axis, "X"), (y, "Y"), (w.z_axis, "Z")].into_iter().find(|(a, _)| dot(*a, d).abs() > long * zero::ZERO_SAME_DIRECTION.det_cos()).map(|(_, l)| l)
}

/// Where `picks` put zero, in design coordinates, or why they do not, in words a machinist reads
/// at the form.
pub fn solve(st: &ModelState, c: &ZeroContext, picks: &[ZeroPick]) -> Result<[f64; 3], String> {
    if picks.len() > zero::MAX_ZERO_PICKS {
        return Err(format!("a zero takes at most {} picks", zero::MAX_ZERO_PICKS));
    }
    let mut rules = Vec::with_capacity(picks.len());
    for (i, p) in picks.iter().enumerate() {
        rules.push(rule(st, c, p).map_err(|e| format!("zero pick {}: {e}", i + 1))?);
    }
    match zero::solve(&rules)? {
        ZeroSolve::Pinned(p) if p.iter().all(|v| v.is_finite()) => Ok(p),
        ZeroSolve::Pinned(_) => Err("the picks give no usable point".into()),
        ZeroSolve::Free(free) => {
            let mut letters: Vec<&str> = free.iter().filter_map(|d| axis_letter(c.wcs, *d)).collect();
            letters.sort_unstable();
            let ways = match (free.len(), letters.len()) {
                (3, _) => "anywhere".to_string(),
                (1, 1) => format!("along {}", letters[0]),
                (2, 2) => format!("along {} and {}", letters[0], letters[1]),
                (1, _) => "along one direction".to_string(),
                _ => "in two directions".to_string(),
            };
            Err(format!("zero can still slide {ways}: pick one more face, edge or corner"))
        }
        ZeroSolve::Clash { first, second, by } => {
            Err(format!("zero picks {} and {} do not agree: they are {by:.4} mm apart. Remove one of them", first + 1, second + 1))
        }
        ZeroSolve::NearlyParallel { first, second } => {
            Err(format!("zero picks {} and {} are nearly parallel: pick a face square to them", first + 1, second + 1))
        }
    }
}

/// How a setup's stored zero stands against its picks.
#[derive(Clone, Debug, PartialEq)]
pub enum ZeroCheck {
    /// No picks, or they still solve to the stored zero.
    Holds,
    /// The picks now solve `by` mm from the stored zero.
    Moved { by: f64 },
    /// The picks no longer give a point: the reason, in words.
    Unresolved(String),
}

/// Solve a setup's picks again and compare with its stored zero. Nothing is changed: a zero never
/// moves by itself.
pub fn check(st: &ModelState, c: &ZeroContext, picks: Option<&[ZeroPick]>) -> ZeroCheck {
    let Some(picks) = picks else { return ZeroCheck::Holds };
    match solve(st, c, picks) {
        Ok(p) => zero::zero_moved(c.wcs.origin, p).map_or(ZeroCheck::Holds, |by| ZeroCheck::Moved { by }),
        Err(why) => ZeroCheck::Unresolved(why),
    }
}

/// Run `f` with what `setup`'s picks are resolved against, in the open design as it stands.
fn with_context<R>(s: &Session, setup: &Setup, f: impl FnOnce(&ModelState, &ZeroContext) -> R) -> Result<R, String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    let measured = match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => stock_box("cam.setup.zero", s, &setup.wcs, &setup.stock, 0).ok(),
        _ => None,
    };
    let context = ZeroContext {
        wcs: &setup.wcs,
        stock: &setup.stock,
        stock_box: measured,
        part_bodies: &setup.part_bodies,
        fixture_bodies: &setup.fixture_bodies,
        workholding: &setup.workholding,
    };
    Ok(f(&st, &context))
}

/// [`check`] for a setup of the open design as it stands.
pub fn check_setup(s: &Session, setup: &Setup) -> ZeroCheck {
    let Some(picks) = setup.zero_from.as_deref() else { return ZeroCheck::Holds };
    with_context(s, setup, |st, c| check(st, c, Some(picks))).unwrap_or_else(ZeroCheck::Unresolved)
}

/// What a click on a design body picks for zero, read from the exact face or edge: a flat face
/// is a plane, the wall of a bore or boss its axis, a straight edge a line, a round edge its
/// center. Returns the body and the pick's geometry by persistent name.
///
/// # Errors
/// In words, when the face or edge is none of those.
pub fn clicked(st: &ModelState, clicked: super::manufacture_pick::Clicked) -> Result<(String, ZeroGeometry), String> {
    use super::manufacture_pick::Clicked;
    let (Clicked::Face { body, .. } | Clicked::Edge { body, .. }) = clicked;
    let b = st.body(body).ok_or_else(|| format!("no body named {body:?}"))?;
    let geometry = match clicked {
        Clicked::Face { index, .. } => {
            let name = solidcraft_doc::naming::face_names(b).get(index).cloned().ok_or("that face has no name to keep the pick by")?;
            match solidcraft_kernel::face_surface(&b.body, index) {
                Some(FaceSurface::Plane { .. }) => ZeroGeometry::Face { name },
                Some(FaceSurface::Cylinder { .. } | FaceSurface::Cone { .. }) => ZeroGeometry::Axis { name },
                _ => return Err("pick a flat face, or the wall of a bore or boss for its axis".into()),
            }
        }
        Clicked::Edge { index, .. } => {
            let name = solidcraft_doc::naming::edge_names(b).get(index).cloned().ok_or("that edge has no name to keep the pick by")?;
            if b.body.edge_exact(index).is_some_and(|e| matches!(e.curve, Curve::Line { .. })) {
                ZeroGeometry::Edge { name }
            } else if solidcraft_kernel::edge_circle(&b.body, index).is_some() {
                ZeroGeometry::Point { name }
            } else {
                return Err("pick a straight edge, or a round edge for its center".into());
            }
        }
    };
    Ok((body.to_string(), geometry))
}

/// What a form's picks give, before anything is saved.
#[derive(Clone, Debug, PartialEq)]
pub struct ZeroRead {
    /// For each pick, the WCS axes it pins zero along ("Y", "X Z", "X Y Z"; empty when it runs
    /// along none of them), or why it can not be read, in words.
    pub pins: Vec<Result<String, String>>,
    /// Where the picks put zero, in design coordinates, or what is still missing, in words.
    pub zero: Result<[f64; 3], String>,
}

/// The axes a rule pins zero along, as letters.
fn pins(w: &Wcs, rule: &ZeroRule) -> String {
    match rule {
        ZeroRule::Plane { normal, .. } => axis_letter(w, *normal).unwrap_or_default().to_string(),
        ZeroRule::Line { direction, .. } => axis_letter(w, *direction)
            .map_or_else(String::new, |along| ["X", "Y", "Z"].into_iter().filter(|l| *l != along).collect::<Vec<_>>().join(" ")),
        ZeroRule::Point(_) => "X Y Z".to_string(),
    }
}

/// Read `picks` against the setup the form's `cam.setup.create` or `cam.setup.update` parameters
/// `params` would make (sent without the picks, so the setup can be made while they are still
/// being gathered). Nothing changes.
///
/// # Errors
/// The command's own words when the parameters make no setup.
pub fn read(s: &Session, params: &serde_json::Value, picks: &[ZeroPick]) -> Result<ZeroRead, String> {
    let setup = super::manufacture::setup_preview(s, params).map_err(|e| e.to_string())?;
    with_context(s, &setup, |st, c| ZeroRead {
        pins: picks.iter().map(|p| rule(st, c, p).map(|r| pins(c.wcs, &r))).collect(),
        zero: solve(st, c, picks),
    })
}

/// The finding that holds Post for a setup whose zero picks no longer give its stored zero
/// ([`check_setup`]), placed at the origin of the toolpath it joins; `None` while the
/// picks hold or the setup has none. Generate adds it to every toolpath of the setup it hands
/// out, and Post must ask again itself before it writes a program: a kept toolpath says nothing
/// about a fixture or stock that changed after it was made.
pub fn finding(s: &Session, setup: &Setup) -> Option<Finding> {
    let kind = match check_setup(s, setup) {
        ZeroCheck::Holds => return None,
        ZeroCheck::Moved { by } => FindingKind::ZeroPicksMoved { by, why: String::new() },
        ZeroCheck::Unresolved(why) => FindingKind::ZeroPicksMoved { by: 0.0, why },
    };
    Some(Finding { at: [0.0; 3], kind })
}
