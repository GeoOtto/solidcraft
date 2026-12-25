//! What a probe touches besides the part (George, 2026-12-23: "i need to be able to select the
//! stock box or fixture with the probe"): faces of the setup's stock and of its fixtures, picked
//! in the view ([`stock_from_click`], [`fixture_from_click`]), drawn ([`pick_outlines`]) and read
//! back when the toolpath is made ([`read`]).
//!
//! A pick is saved as a setup's zero pick is ([`ZeroPick`], `Probe::picks`), so it names a place,
//! never a position: a stock side is the stock's side as it is now, a jaw's face is where the jaw
//! stands now. A fixture or a face that is no longer there leaves its pick out, in red, with why.
//!
//! Every decision reads exact geometry: the stock is made as a solid, the fixtures come from their
//! models, and the probe's moves are checked against both.

use std::path::Path;
use std::sync::Arc;

use solidcraft_cam_fixture::StockBox;
use solidcraft_cam_fixture::place::{place, rigid};
use solidcraft_cam_toolpath::probe::{self, Obstacle, ObstacleKind, ProbeTarget};
use solidcraft_cam_toolpath::{Geometry, Loop2, Region2, Vec2};
use solidcraft_doc::manufacture::model::{
    Finding, FindingKind, FixtureUse, Probe, Run, Setup, Stock, Tool, Vec3 as Point, Wcs, ZeroGeometry, ZeroPick,
};
use solidcraft_doc::naming::face_names;
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_kernel::affine::distance_along;
use solidcraft_kernel::{Body, BoolOp, FaceSurface, Solidcore};
use solidcraft_kernel_api::Vec3;

use super::manufacture::{from_wcs, stock_box};
use super::manufacture_fixture_solids::{FixtureSolids, box_stock_solid, design_to_wcs, fixture_solids, read_model_for_picture, solids_where};
use super::manufacture_fixture_view::wcs_to_design;
use super::manufacture_toolpath::{Frame, STOPPED, Window, fixture_stock_box, prisms_above, probe_target, probe_window, same_bore, stopped};
use crate::Session;

/// The round side of a cylinder or tube stock, as a pick's axis name.
pub const ROUND_SIDE: &str = "axis";
/// The hole of a tube stock, as a pick's axis name.
pub const TUBE_HOLE: &str = "hole";

/// Where a click lands on the stock.
#[derive(Clone, Debug, PartialEq)]
pub struct StockClick {
    /// The face: `+x -x +y -y +z -z` in the setup's axes, or a stock body's own face name. A round
    /// wall is [`ZeroGeometry::Axis`] ([`ROUND_SIDE`], [`TUBE_HOLE`], or the body's face name).
    pub geometry: ZeroGeometry,
    /// The stock's body it is on, for stock that is a body of the design.
    pub body: Option<String>,
    /// The spot, in design coordinates.
    pub at: Point,
}

/// Where a click lands on a fixture placed in the setup.
#[derive(Clone, Debug, PartialEq)]
pub struct FixtureClick {
    /// The use's id ([`FixtureUse::use_id`]).
    pub fixture: String,
    /// The body's name in its model, and the face there.
    pub body: String,
    pub face: usize,
    /// A flat face, or the axis of a round one, by its name.
    pub geometry: ZeroGeometry,
    /// The spot, in design coordinates.
    pub at: Point,
    /// Why this face can't be used by name, when it can't: another body has the same name.
    pub unusable: Option<String>,
}

fn v(p: Point) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}

fn p(q: Vec3) -> Point {
    [q.x, q.y, q.z]
}

/// The nearest face of `body` the ray meets: how far along `d`, the face and the spot.
pub(super) fn nearest(body: &Body, o: Vec3, d: Vec3) -> Option<(f64, usize, Vec3)> {
    let hit = body.fire_ray(o, d).ok().flatten()?;
    Some((distance_along(p(o), p(d), p(hit.point)), hit.face, hit.point))
}

/// Whether `face` is round (a bore, a boss, a pin).
fn is_round(body: &Body, face: usize) -> bool {
    matches!(super::manufacture_true_shape::face_surface(body, face), Some(FaceSurface::Cylinder { .. }))
}

fn by_name(body: &Body, face: usize, name: String) -> ZeroGeometry {
    if is_round(body, face) { ZeroGeometry::Axis { name } } else { ZeroGeometry::Face { name } }
}

/// One solid of the stock in design coordinates, and what each of its faces is called.
struct StockSolid {
    body: ModelBody,
    names: Vec<String>,
    /// A body of the design, not a shape the setup gives.
    own: bool,
}

/// The stock as exact solids. A box, a cylinder and a tube have their sides named in the setup's
/// axes; a face that is none of them (a dovetail's flank) has no name.
///
/// # Errors
/// In words: the stock comes from an earlier setup, a body of it is gone or is a mesh, or the
/// kernel's refusal.
fn stock_solids(st: &ModelState, stock: &Stock, wcs: &Wcs) -> Result<Vec<StockSolid>, String> {
    let round = |center: Point, radius: f64, low: f64, high: f64| {
        solidcraft_kernel::cylinder(Vec3::new(center[0], center[1], low), Vec3::new(0.0, 0.0, 1.0), radius, high - low)
            .map_err(|e| format!("the stock: {e}"))
    };
    let mut hole = None;
    let solid = match stock {
        Stock::FromSetup { .. } => {
            return Err("the stock from an earlier setup has no exact faces to probe: pick the part or the fixture".into());
        }
        Stock::Body { .. } => {
            return stock
                .bodies()
                .into_iter()
                .map(|name| {
                    let b = st.body(&name).ok_or_else(|| format!("the stock's body {name:?} is no longer in the design"))?;
                    if b.body.is_mesh() {
                        return Err(format!("the stock's body {name:?} is a mesh, which has no exact faces to probe"));
                    }
                    Ok(StockSolid { body: b.clone(), names: face_names(b).to_vec(), own: true })
                })
                .collect();
        }
        Stock::Box { .. } => box_stock_solid(stock)?.ok_or("the stock has no solid")?,
        Stock::Cylinder { center, radius, z_min, z_max } => round(*center, *radius, *z_min, *z_max)?,
        Stock::Tube { center, outer_radius, inner_radius, z_min, z_max } => {
            hole = Some(*inner_radius);
            let past = z_max - z_min;
            let (outer, inner) = (round(*center, *outer_radius, *z_min, *z_max)?, round(*center, *inner_radius, z_min - past, z_max + past)?);
            solidcraft_kernel::boolean(&outer, &inner, BoolOp::Cut)
                .map_err(|e| format!("the stock tube: {e}"))?
                .ok_or("the stock tube has no wall")?
        }
    };
    let names = (0..solid.face_count())
        .map(|f| match solidcraft_kernel::face_surface(&solid, f) {
            Some(FaceSurface::Plane { normal, .. }) => {
                let n = p(normal.vec());
                let sides = [("x", 0), ("y", 1), ("z", 2)];
                let side = sides.iter().find(|(_, i)| n[*i].abs() > 1.0 - 1e-9);
                side.map_or(String::new(), |(axis, i)| format!("{}{axis}", if n[*i] > 0.0 { '+' } else { '-' }))
            }
            Some(FaceSurface::Cylinder { radius, .. }) => {
                if hole.is_some_and(|h| (radius - h).abs() < 1e-6) {
                    TUBE_HOLE.into()
                } else {
                    ROUND_SIDE.into()
                }
            }
            _ => String::new(),
        })
        .collect();
    let placed = solidcraft_kernel::transform_matrix(&solid, wcs_to_design(wcs)).map_err(|e| format!("the stock: {e}"))?;
    Ok(vec![StockSolid { body: ModelBody::new("stock".into(), placed, 0), names, own: false }])
}

/// The stock's face where a ray from the view (`origin`, `direction`, in design coordinates) first
/// meets it; `None` where it meets none. What else is under the pointer is the caller's to weigh.
///
/// # Errors
/// The stock has no exact faces, or the ray meets one that has no name (a dovetail's flank), in
/// words.
pub fn stock_from_click(st: &ModelState, stock: &Stock, wcs: &Wcs, origin: Point, direction: Point) -> Result<Option<StockClick>, String> {
    let (o, d) = (v(origin), v(direction));
    let solids = stock_solids(st, stock, wcs)?;
    let hit = solids.iter().filter_map(|s| nearest(&s.body.body, o, d).map(|h| (s, h))).min_by(|(_, a), (_, b)| a.0.total_cmp(&b.0));
    let Some((s, (_, face, at))) = hit else { return Ok(None) };
    let name =
        s.names.get(face).filter(|n| !n.is_empty()).ok_or("the probe can't use this face of the stock: pick its top, a side or its round side")?;
    Ok(Some(StockClick { geometry: by_name(&s.body.body, face, name.clone()), body: s.own.then(|| s.body.name.clone()), at: p(at) }))
}

/// The fixture face where a ray from the view (`origin`, `direction`, in design coordinates) first
/// meets a library fixture of the setup, each where the setup puts it (a moving jaw where the jaw
/// is); `None` where it meets none. `stock_box` as for [`fixture_solids`]. For the view: a model
/// unchanged on disk is not read again.
///
/// # Errors
/// The fixtures can't be placed, in words.
pub fn fixture_from_click(
    workholding: &[FixtureUse],
    stock: &Stock,
    stock_box: Option<StockBox>,
    wcs: &Wcs,
    folder: &Path,
    origin: Point,
    direction: Point,
) -> Result<Option<FixtureClick>, String> {
    let placed = place(workholding, stock, stock_box).map_err(|e| e.to_string())?;
    let m = design_to_wcs(wcs);
    let turned = |d: Point| Vec3::new(row(&m, d, 0), row(&m, d, 1), row(&m, d, 2));
    let (from, along) = (turned(origin) + Vec3::new(m[3][0], m[3][1], m[3][2]), turned(direction));
    // Every body asked alone, and the nearest hit kept: distances are along the same ray.
    let mut best: Option<(f64, FixtureClick)> = None;
    for b in &placed.bodies {
        let Some(u) = workholding.iter().find(|u| u.use_id() == b.fixture) else { continue };
        let Some(import) = read_model_for_picture(folder, b.model.as_ref().unwrap_or(&u.def.model)) else { continue };
        let Some(body) = import.bodies.iter().find(|i| i.name == b.body).map(|i| &i.body) else { continue };
        let put = rigid(&b.frame, "body").map_err(|e| e.to_string())?;
        let back = put.inverse();
        let Some((far, face, spot)) = nearest(body, back.point(from), back.vector(along)) else { continue };
        if best.as_ref().is_some_and(|(t, _)| *t <= far) {
            continue;
        }
        let name = face_names(&ModelBody::new(b.body.clone(), body.clone(), 0)).get(face).cloned().unwrap_or_default();
        let twins = placed.bodies.iter().filter(|o| o.fixture == b.fixture && o.body == b.body).count();
        let click = FixtureClick {
            fixture: b.fixture.clone(),
            body: b.body.clone(),
            face,
            geometry: by_name(body, face, name),
            at: from_wcs(wcs, p(put.point(spot))),
            unusable: (twins > 1).then(|| same_name(&u.def.name, &b.body)),
        };
        best = Some((far, click));
    }
    Ok(best.map(|(_, c)| c))
}

/// Why a face on one of several like-named bodies of a fixture is not used.
fn same_name(fixture: &str, body: &str) -> String {
    format!(
        "fixture {fixture:?} has more than one body named {body:?}, so this face can't be told from the other's: give them names of their own in the fixture's model"
    )
}

/// Row `i` of the matrix's turn (by columns) times `d`.
fn row(m: &[[f64; 4]; 4], d: Point, i: usize) -> f64 {
    m[0][i] * d[0] + m[1][i] * d[1] + m[2][i] * d[2]
}

/// What a probing's clicks go to when they are not on the part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeOn {
    Stock,
    Fixture,
}

/// What the view of a probing's picks goes by, taken off the design so it can be read away from the
/// window's thread: a fixture's model may have to come from the shop drive first (Gus, 2026-12-24).
pub struct ProbeLook {
    st: Arc<ModelState>,
    setup: Setup,
    folder: Option<String>,
    stock_box: Option<StockBox>,
}

/// The read of [`probe_pick`], [`stock_edges`] and [`pick_outlines`], not made yet. `library`: the
/// library fixtures are looked at, which are placed round the stock.
///
/// # Errors
/// The design can't be read, in words.
pub fn begin_probe_look(s: &Session, setup: &Setup, library: bool) -> Result<ProbeLook, String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    let stock_box = if library && !setup.workholding.is_empty() { fixture_stock_box(s, setup) } else { None };
    Ok(ProbeLook { st, setup: setup.clone(), folder: s.cam_fixture_folder.clone(), stock_box })
}

/// The pick a click in the view makes for a probing in `setup`, from the ray under the pointer in
/// design coordinates; `None` where it meets no stock or fixture. Fixtures are the library's and
/// the design's bodies used as fixtures, whichever is nearer.
///
/// # Errors
/// Why what was clicked can't be probed, in words.
pub fn probe_pick(s: &Session, setup: &Setup, on: ProbeOn, origin: Point, direction: Point) -> Result<Option<ZeroPick>, String> {
    begin_probe_look(s, setup, on == ProbeOn::Fixture)?.click(on, origin, direction)
}

/// The edges of the setup's stock in design coordinates, to draw it while it is picked on; none
/// for stock with no exact faces.
pub fn stock_edges(s: &Session, setup: &Setup) -> Vec<Vec<Point>> {
    begin_probe_look(s, setup, false).map(|l| l.stock_edges()).unwrap_or_default()
}

/// The outline of each picked face as it stands now, in design coordinates, to draw; or why it
/// can't be probed, in words. Reads the fixtures' models: keep the answer until the setup, its
/// stock or the picks change.
pub fn pick_outlines(s: &Session, setup: &Setup, picks: &[ZeroPick]) -> Vec<Result<Vec<Vec<Point>>, String>> {
    match begin_probe_look(s, setup, picks.iter().any(|p| matches!(p, ZeroPick::Fixture { .. }))) {
        Ok(look) => look.outlines(picks, &|| false),
        Err(why) => picks.iter().map(|_| Err(why.clone())).collect(),
    }
}

impl ProbeLook {
    /// [`probe_pick`]'s answer.
    ///
    /// # Errors
    /// As there.
    pub fn click(&self, on: ProbeOn, origin: Point, direction: Point) -> Result<Option<ZeroPick>, String> {
        let (st, setup) = (&*self.st, &self.setup);
        if on == ProbeOn::Stock {
            let hit = stock_from_click(st, &setup.stock, &setup.wcs, origin, direction)?;
            return match hit {
                Some(StockClick { geometry: ZeroGeometry::Face { name }, body: None, .. }) if name == "-z" => {
                    Err("the probe can't reach the bottom of the stock".into())
                }
                hit => Ok(hit.map(|h| ZeroPick::Stock { geometry: h.geometry })),
            };
        }
        let (o, d) = (v(origin), v(direction));
        let along = |at: Point| distance_along(origin, direction, at);
        let library = match self.folder.as_deref() {
            Some(folder) if !setup.workholding.is_empty() => {
                fixture_from_click(&setup.workholding, &setup.stock, self.stock_box, &setup.wcs, Path::new(folder), origin, direction)?
            }
            _ => None,
        };
        let own = setup.fixture_bodies.iter().filter_map(|n| st.body(n)).filter(|b| !b.body.is_mesh());
        let own = own.filter_map(|b| nearest(&b.body, o, d).map(|(far, face, _)| (far, b, face))).min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((far, b, face)) = own
            && library.as_ref().is_none_or(|l| far < along(l.at))
        {
            let name = face_names(b).get(face).cloned().ok_or("that face has no name to keep")?;
            return Ok(Some(ZeroPick::DesignFixture { body: b.name.clone(), geometry: by_name(&b.body, face, name) }));
        }
        match library {
            Some(FixtureClick { unusable: Some(why), .. }) => Err(why),
            hit => Ok(hit.map(|h| ZeroPick::Fixture { fixture: h.fixture, body: h.body, geometry: h.geometry })),
        }
    }

    /// [`stock_edges`]' answer.
    pub fn stock_edges(&self) -> Vec<Vec<Point>> {
        let solids = stock_solids(&self.st, &self.setup.stock, &self.setup.wcs).unwrap_or_default();
        solids.iter().flat_map(|x| x.body.body.edge_faces_and_points()).map(|(_, pts)| pts.into_iter().map(p).collect()).collect()
    }

    /// [`pick_outlines`]' answer; once `cancel` says so, the fixtures not read yet are not.
    pub fn outlines(&self, picks: &[ZeroPick], cancel: &dyn Fn() -> bool) -> Vec<Result<Vec<Vec<Point>>, String>> {
        let standing = Standing::of_picks(self, picks, cancel);
        picks
            .iter()
            .map(|pick| {
                let f = standing.find(pick)?;
                let edges = f.body.body.edge_faces_and_points();
                Ok(edges
                    .into_iter()
                    .filter(|(on, _)| on.iter().any(|i| *i as usize == f.face))
                    .map(|(_, pts)| pts.into_iter().map(p).collect())
                    .collect())
            })
            .collect()
    }
}

/// The bodies a setup's picks are on, read once for all of them.
struct Standing<'a> {
    st: &'a ModelState,
    setup: &'a Setup,
    stock: Result<Vec<StockSolid>, String>,
    fixtures: Result<FixtureSolids, String>,
    to_design: [[f64; 4]; 4],
}

/// A picked face found: the body it is on, its index, what the finding calls it, and the fixture
/// (its use id, or the design body's name) it belongs to.
struct Found {
    body: ModelBody,
    face: usize,
    name: String,
    fixture: Option<String>,
}

impl<'a> Standing<'a> {
    fn new(st: &'a ModelState, setup: &'a Setup, folder: Option<&Path>, stock_box: Option<StockBox>, cancel: &dyn Fn() -> bool) -> Self {
        let fixtures = fixture_solids(setup, folder, stock_box, cancel);
        Standing { st, setup, stock: stock_solids(st, &setup.stock, &setup.wcs), fixtures, to_design: wcs_to_design(&setup.wcs) }
    }

    /// Only what `picks` are on, for the view: a model unchanged on disk is not read again.
    fn of_picks(look: &'a ProbeLook, picks: &[ZeroPick], cancel: &dyn Fn() -> bool) -> Self {
        let (st, setup) = (&*look.st, &look.setup);
        let on_stock = picks.iter().any(|p| matches!(p, ZeroPick::Stock { .. }));
        let wanted = |u: &FixtureUse| picks.iter().any(|p| matches!(p, ZeroPick::Fixture { fixture, .. } if fixture == u.use_id()));
        let fixtures = if setup.workholding.iter().any(wanted) {
            let folder = look.folder.as_deref().map(Path::new);
            solids_where(&setup.workholding, &setup.stock, folder, look.stock_box, cancel, true, &wanted, &[])
        } else {
            Err("it has no fixture".into())
        };
        let stock = if on_stock { stock_solids(st, &setup.stock, &setup.wcs) } else { Ok(Vec::new()) };
        Standing { st, setup, stock, fixtures, to_design: wcs_to_design(&setup.wcs) }
    }

    fn placed(&self, body: &str, solid: &Body) -> Result<ModelBody, String> {
        let b = solidcraft_kernel::transform_matrix(solid, self.to_design).map_err(|e| format!("fixture body {body:?}: {e}"))?;
        Ok(ModelBody::new(body.to_string(), b, 0))
    }

    /// Adds the library fixtures in `solids` to `around`. One that can't be read near the probe is
    /// named as not checked, with why; what could be read of it still counts, and the cycle is made.
    ///
    /// # Errors
    /// [`STOPPED`] only.
    fn keep_clear_of(
        &self,
        solids: &FixtureSolids,
        around: &mut Around,
        kind: &dyn Fn(&String) -> ObstacleKind,
        stop: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<Vec<FindingKind>, String> {
        let mut unread: Vec<(&String, String)> = Vec::new();
        for x in &solids.solids {
            if stopped(stop) {
                return Err(STOPPED.into());
            }
            let added = self.placed(&x.body, &x.solid).and_then(|b| around.add_exact(&b, kind(&x.fixture)));
            if let Err(why) = added
                && !unread.iter().any(|(id, _)| *id == &x.fixture)
            {
                unread.push((&x.fixture, why));
            }
        }
        Ok(unread.into_iter().map(|(id, reason)| FindingKind::FixtureUnchecked { fixture: id.clone(), reason }).collect())
    }

    /// Adds what stands round the probe in every other vise the setup runs in (`Setup::runs`), as
    /// seen from the vise the cycles are planned in: each copy is the same part in the same vise,
    /// only moved, so what is near the probe there is what is near it here once that is moved
    /// back. That is the library's fixtures, the design's fixture bodies, and the stock (as the
    /// box it is before anything is cut) and parallels of the other copies. Each is named with the
    /// vise the probe is in, so a line about it says where to look.
    ///
    /// Answers one finding for each vise that can't be placed, and for each fixture that can't be
    /// read near the probe there: not checked.
    ///
    /// # Errors
    /// [`STOPPED`] only.
    fn keep_clear_in_other_vises(
        &self,
        s: &Session,
        around: &mut Around,
        stop: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<Vec<FindingKind>, String> {
        let runs = self.setup.runs();
        // With no cycle to make, nothing goes near the other vises.
        if runs.len() < 2 || around.idle {
            return Ok(Vec::new());
        }
        let named = |r: &Run| format!("{} ({})", if r.use_id.is_empty() { "the setup's own place" } else { &r.use_id }, r.offset.name());
        let placed = solidcraft_cam_fixture::place_setup(self.setup, fixture_stock_box(s, self.setup));
        let motion = |r: &Run| {
            let run = placed.as_ref().ok().and_then(|p| p.runs.iter().find(|x| x.fixture == r.use_id));
            run.and_then(|x| rigid(&x.motion, "vise").ok())
        };
        // The holding vise's own place first: it does not move.
        let places: Vec<_> = runs.iter().enumerate().map(|(i, r)| (r, (i > 0).then(|| motion(r)))).collect();
        // What each copy has in it, as boxes: its stock before anything is cut, and the parallels
        // under it.
        let mut said = Vec::new();
        let stock = super::manufacture_part_check::stock_box_wcs(s, self.setup);
        if stock.is_none() {
            let reason = "how big its stock is isn't known, so the probe was not checked against it".to_string();
            said.extend(runs.iter().skip(1).map(|r| FindingKind::FixtureUnchecked { fixture: r.use_id.clone(), reason: reason.clone() }));
        }
        let parallels = self.fixtures.iter().flat_map(|f| &f.parallels).map(|x| ("the parallel", x.min, x.max));
        let copied: Vec<_> = stock.map(|(low, high)| ("the stock", low, high)).into_iter().chain(parallels).collect();
        for (i, (run, moved)) in places.iter().enumerate() {
            let back = match moved {
                None => None,
                Some(Some(m)) => Some(m.inverse()),
                Some(None) => {
                    let reason = "it could not be placed, so the probe was not checked there".to_string();
                    said.push(FindingKind::FixtureUnchecked { fixture: run.use_id.clone(), reason });
                    continue;
                }
            };
            let seen = |q: Point| from_wcs(&self.setup.wcs, back.as_ref().map_or(q, |b| p(b.point(v(q)))));
            let here = named(run);
            // What is in the other copies, wherever the probe is.
            for (k, (_, other)) in places.iter().enumerate().filter(|(k, _)| *k != i) {
                let to = match other {
                    None => None,
                    Some(Some(m)) => Some(m),
                    Some(None) => continue,
                };
                for (what, low, high) in &copied {
                    let at = corners(*low, *high).map(|q| seen(to.map_or(q, |m| p(m.point(v(q))))));
                    let name = format!("{what} in {}, probing in {here}", named(places[k].0));
                    around.obstacles.extend(boxed(around.frame, at, ObstacleKind::Fixture, &name));
                }
            }
            // The rest was looked at from the holding vise already.
            let Some(back) = back else { continue };
            let columns = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].map(|d| p(back.vector(v(d))));
            let shift = p(back.point(v([0.0; 3])));
            let back = [
                [columns[0][0], columns[0][1], columns[0][2], 0.0],
                [columns[1][0], columns[1][1], columns[1][2], 0.0],
                [columns[2][0], columns[2][1], columns[2][2], 0.0],
                [shift[0], shift[1], shift[2], 1.0],
            ];
            // This vise stands where the holding one does once moved back: it is there already.
            let library = self.fixtures.iter().flat_map(|f| &f.solids).filter(|x| x.fixture != run.use_id);
            let library = library.map(|x| (x.fixture.clone(), x.body.clone(), Ok(x.solid.clone())));
            let own = self.setup.fixture_bodies.iter().filter_map(|n| self.st.body(n));
            let own = own.map(|b| (b.name.clone(), b.name.clone(), solidcraft_kernel::transform_matrix(&b.body, design_to_wcs(&self.setup.wcs))));
            for (id, body, solid) in library.chain(own) {
                if stopped(stop) {
                    return Err(STOPPED.into());
                }
                let moved = solid.and_then(|x| solidcraft_kernel::transform_matrix(&x, back)).map_err(|e| e.to_string());
                let added = moved
                    .and_then(|x| self.placed(&format!("{body}, probing in {here}"), &x))
                    .and_then(|b| around.add_exact(&b, ObstacleKind::Fixture));
                let known = |k: &FindingKind| matches!(k, FindingKind::FixtureUnchecked { fixture, .. } if *fixture == id);
                if let Err(why) = added
                    && !said.iter().any(known)
                {
                    said.push(FindingKind::FixtureUnchecked { fixture: id, reason: format!("{why}, probing in {here}") });
                }
            }
        }
        Ok(said)
    }

    /// The face `pick` names, as it stands now.
    ///
    /// # Errors
    /// Why there is none, in words.
    fn find(&self, pick: &ZeroPick) -> Result<Found, String> {
        let name = Probe::pick_name(pick).ok_or("a probe touches a face or a round wall: pick one")?;
        let on = |b: &ModelBody| {
            let gone = || format!("that face is no longer on {:?}: pick it again", b.name);
            if b.body.is_mesh() {
                Err(format!("{:?} is a mesh, which has no exact faces to probe", b.name))
            } else {
                face_names(b).iter().position(|n| n == name).ok_or_else(gone)
            }
        };
        match pick {
            ZeroPick::Stock { .. } => {
                let solids = self.stock.as_ref().map_err(Clone::clone)?;
                let mut found = solids.iter().filter_map(|s| s.names.iter().position(|n| n == name).map(|f| (s, f)));
                match (found.next(), found.next()) {
                    (Some((s, face)), None) => {
                        let called = if s.own { format!("stock {}", s.body.name) } else { format!("stock {}", name.to_uppercase()) };
                        Ok(Found { body: s.body.clone(), face, name: called, fixture: None })
                    }
                    (Some(_), Some(_)) => Err("more than one of the stock's bodies has this face: make the stock one body to probe it".into()),
                    (None, _) => Err(match &self.setup.stock {
                        Stock::Body { .. } => "that face is no longer on the stock: pick it again".into(),
                        _ => format!("the stock has no {name:?} side now: pick it again"),
                    }),
                }
            }
            ZeroPick::DesignFixture { body, .. } => {
                if !self.setup.fixture_bodies.contains(body) {
                    return Err(format!("body {body:?} is no longer a fixture of this setup"));
                }
                let b = self.st.body(body).ok_or_else(|| format!("body {body:?} is no longer in the design"))?;
                Ok(Found { face: on(b)?, body: b.clone(), name: format!("fixture {body}"), fixture: Some(body.clone()) })
            }
            ZeroPick::Fixture { fixture, body, .. } => {
                let Some(u) = self.setup.workholding.iter().find(|u| u.use_id() == fixture) else {
                    return Err(format!("fixture {fixture:?} is no longer in this setup"));
                };
                let called = &u.def.name;
                let solids = self.fixtures.as_ref().map_err(Clone::clone)?;
                if let Some(why) = solids.unchecked.iter().find(|x| &x.fixture == fixture) {
                    return Err(format!("fixture {called:?} can't be read: {}", why.reason));
                }
                let mut bodies = solids.solids.iter().filter(|s| &s.fixture == fixture && &s.body == body);
                let solid = match (bodies.next(), bodies.next()) {
                    (Some(s), None) => &s.solid,
                    (Some(_), Some(_)) => return Err(same_name(called, body)),
                    (None, _) => return Err(format!("fixture {called:?} has no body {body:?} in this setup now")),
                };
                let b = self.placed(body, solid)?;
                Ok(Found { face: on(&b)?, body: b, name: format!("{called} {body}"), fixture: Some(fixture.clone()) })
            }
            _ => Err("a probe's picks here are on the stock or a fixture".into()),
        }
    }
}

/// A box as a prism in the toolpath's frame, from corners in design coordinates; `None` for no
/// corner that is a number.
fn boxed(frame: &Frame, corners: impl IntoIterator<Item = Point>, kind: ObstacleKind, name: &str) -> Option<Obstacle> {
    let (mut low, mut high) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for c in corners {
        let q = frame.point_in(c);
        low = std::array::from_fn(|i| low[i].min(q[i]));
        high = std::array::from_fn(|i| high[i].max(q[i]));
    }
    if !low.iter().chain(&high).all(|x| x.is_finite()) {
        return None;
    }
    let outer = Loop2::polygon(&[Vec2::new(low[0], low[1]), Vec2::new(high[0], low[1]), Vec2::new(high[0], high[1]), Vec2::new(low[0], high[1])]);
    Some(Obstacle { kind, name: name.into(), regions: vec![Region2 { outer, holes: Vec::new() }], bottom: low[2], top: high[2] })
}

fn corners(low: Point, high: Point) -> impl Iterator<Item = Point> {
    (0..8).map(move |c| std::array::from_fn(|i| if c >> i & 1 == 0 { low[i] } else { high[i] }))
}

/// What a probing keeps clear of, gathered for the space its tip goes in.
struct Around<'a> {
    frame: &'a Frame,
    /// Seen from above, where the probe can be: the tip's box and the probe's widest part.
    reach: Option<Window>,
    /// The lowest the tip goes: nothing below it is met.
    floor: f64,
    /// Whether no cycle can be made, so nothing moves and boxes, for their heights, are enough.
    idle: bool,
    /// Asked while a body is read, which can take long where the kernel refuses its sections.
    stop: Option<&'a std::sync::atomic::AtomicBool>,
    obstacles: Vec<Obstacle>,
}

impl Around<'_> {
    /// Adds `b`: as it is where the probe comes near it, as the box round it elsewhere (its height
    /// still counts) and where the kernel can't section it. The box holds all of the body, so it
    /// can only leave a cycle out, never let one through.
    fn add(&mut self, b: &ModelBody, kind: ObstacleKind) -> Result<(), String> {
        self.add_or(b, kind, |s, whole, _| {
            s.obstacles.push(whole);
            Ok(())
        })
    }

    /// Adds `b` of a library fixture: as [`Self::add`], but never as its box where the probe comes
    /// near it. The box of a one-piece vise holds the space between its jaws, and would take a
    /// good cycle away (Verify Vera).
    ///
    /// # Errors
    /// It can't be measured or sectioned, in words: the fixture is then not checked.
    fn add_exact(&mut self, b: &ModelBody, kind: ObstacleKind) -> Result<(), String> {
        self.add_or(b, kind, |_, _, why| Err(why))
    }

    /// Adds `b`; `refused` answers for one the probe comes near and the kernel can't section, from
    /// its box and why.
    fn add_or(
        &mut self,
        b: &ModelBody,
        kind: ObstacleKind,
        refused: impl FnOnce(&mut Self, Obstacle, String) -> Result<(), String>,
    ) -> Result<(), String> {
        let faces = b.body.face_boxes().ok_or_else(|| format!("body {:?} could not be measured", b.name))?;
        let all = faces.iter().flat_map(|f| corners(p(f.min), p(f.max)));
        let Some(whole) = boxed(self.frame, all, kind, &b.name) else { return Ok(()) };
        if whole.top <= self.floor {
            return Ok(());
        }
        let near = self.reach.is_none_or(|(low, high)| {
            use solidcraft_math::prelude::*;
            let xs = || whole.regions.iter().flat_map(|r| r.outer.segs.iter().map(|s| s.start()));
            xs().any(|q| q.x >= low[0]) && xs().any(|q| q.x <= high[0]) && xs().any(|q| q.y >= low[1]) && xs().any(|q| q.y <= high[1])
        });
        if self.idle || !near {
            self.obstacles.push(whole);
            return Ok(());
        }
        match prisms_above(self.frame, b, kind, self.floor, self.reach, self.stop) {
            Ok(exact) => self.obstacles.extend(exact),
            Err(why) => refused(self, whole, why)?,
        }
        Ok(())
    }
}

/// Reads a probing's picks on the stock and the fixtures into `g.probe_targets`, and everything
/// round them into `g.obstacles`:
/// - with a pick on the stock, the stock, which the probe may touch; with picks on fixtures alone,
///   the stock too, since it sits in them; with part faces picked beside fixtures, the part;
/// - the setup's fixtures, from the design and from the library, those with a pick on them as
///   [`ObstacleKind::Picked`]. Each library fixture read, and each fixture body of the design, is
///   named in `g.probe_checked`. A library fixture whose solid the kernel can't section near the
///   probe is in a finding as not checked, with why; the others are named as unchecked by the
///   strategy, as before.
///
/// A probing with no such pick only gets the library fixtures. A pick whose face is not there
/// any more is a red finding.
///
/// # Errors
/// None of the picks is there, or a body the probe must keep clear of can't be read, in words.
#[allow(clippy::too_many_arguments)]
pub(super) fn read(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    frame: &Frame,
    settings: &Probe,
    tool: &Tool,
    g: &mut Geometry,
    used: &mut Vec<String>,
    stop: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Vec<Finding>, String> {
    // The design's fixture bodies are always among the obstacles, or nothing was made.
    let own = setup.fixture_bodies.iter().filter(|n| st.body(n).is_some() && setup.workholding.iter().all(|u| u.use_id() != n.as_str()));
    g.probe_checked.extend(own.cloned());
    if settings.picks.is_empty() && setup.workholding.is_empty() {
        return Ok(Vec::new());
    }
    let folder = s.cam_fixture_folder.as_deref().map(Path::new);
    let standing = Standing::new(st, setup, folder, fixture_stock_box(s, setup), &|| stopped(stop));
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    let mut left: Vec<String> = Vec::new();
    let mut picked: Vec<String> = Vec::new();
    let mut said = Vec::new();
    for pick in &settings.picks {
        let read = standing.find(pick).and_then(|f| Ok((probe_target(frame, &f.body, f.face, "this pick")?, f)));
        match read {
            Ok((feature, f)) => {
                picked.extend(f.fixture);
                if !g.probe_targets.iter().any(|t| same_bore(&t.feature, &feature)) {
                    g.probe_targets.push(ProbeTarget { name: f.name, feature });
                }
            }
            Err(why) => left.push(why.replace("`this pick`", "this pick")),
        }
    }
    if g.probe_targets.is_empty() && !settings.picks.is_empty() {
        return Err(left.first().cloned().unwrap_or_else(|| "nothing is picked to probe".into()));
    }
    let bands = probe::tool_bands(tool).map_err(|e| e.to_string())?;
    let whole_stock = settings.from_stock && settings.picks.is_empty();
    let touched = if whole_stock {
        probe::onto_stock(settings.probe, &g.probe_targets, &[], &setup.stock).map(|(t, _)| t).unwrap_or_default()
    } else {
        g.probe_targets.clone()
    };
    let tip = probe::tip_box(&Solidcore, settings, &touched, &bands);
    // Asked again with what stands round it, the plan is the same one: a cycle is only ever left
    // out for that. A blank asked for as a whole may still be found further on, where it is known.
    // Without this, a wall too short for the probe had the whole vise read at every height before
    // it was said: 127.6 s (2026-12-24).
    let idle = tip.is_none() && !whole_stock;
    let mut around = Around {
        frame,
        reach: tip.map(|(low, high)| probe_window(low, high, &bands)),
        floor: tip.map_or(f64::NEG_INFINITY, |(low, _)| low[2]),
        idle,
        stop,
        obstacles: Vec::new(),
    };
    let at = tip.map_or([0.0; 3], |(low, _)| low);
    if !settings.picks.is_empty() {
        if settings.on_stock() || settings.target.is_empty() {
            match &standing.stock {
                Ok(solids) => {
                    for b in solids {
                        around.add(&b.body, ObstacleKind::Part)?;
                        used.extend(b.own.then(|| b.body.name.clone()));
                    }
                }
                // Only its box is known, which holds all of it.
                Err(why) => match stock_box("cam.operation.generate", s, &setup.wcs, &setup.stock, 0) {
                    Ok((min, max)) => {
                        let out = |q: Point| from_wcs(&setup.wcs, q);
                        around.obstacles.extend(boxed(frame, corners(min, max).map(out), ObstacleKind::Part, "stock"));
                    }
                    // Not even that: nothing says the probe is clear of it.
                    _ if settings.only_workholding() => said.push(FindingKind::ProbeEmptyFixture),
                    _ => return Err(why.clone()),
                },
            }
        } else {
            for b in setup.part_bodies.iter().filter_map(|n| st.body(n)) {
                around.add(b, ObstacleKind::Part)?;
                used.push(b.name.clone());
            }
        }
        for b in setup.fixture_bodies.iter().filter_map(|n| st.body(n)) {
            around.add(b, if picked.contains(&b.name) { ObstacleKind::Picked } else { ObstacleKind::Fixture })?;
            used.push(b.name.clone());
        }
    }
    if let Ok(solids) = &standing.fixtures {
        let kind = |id: &String| if picked.contains(id) { ObstacleKind::Picked } else { ObstacleKind::Fixture };
        said.extend(standing.keep_clear_of(solids, &mut around, &kind, stop)?);
        for x in &solids.parallels {
            let out = |q: Point| from_wcs(&setup.wcs, q);
            around.obstacles.extend(boxed(frame, corners(x.min, x.max).map(out), ObstacleKind::Fixture, "parallel"));
        }
        let ids = setup.workholding.iter().map(|u| u.use_id());
        let read = ids.filter(|id| solids.solids.iter().any(|x| x.fixture == *id) && !solids.unchecked.iter().any(|x| x.fixture == *id));
        g.probe_checked.extend(read.map(str::to_owned));
    }
    said.extend(standing.keep_clear_in_other_vises(s, &mut around, stop)?);
    g.obstacles.extend(around.obstacles);
    said.extend(left.into_iter().map(|why| FindingKind::PickLeftOut { pick: String::new(), why }));
    Ok(said.into_iter().map(|kind| Finding { at, kind }).collect())
}

#[cfg(test)]
#[path = "manufacture_probe_picks_tests.rs"]
mod tests;
