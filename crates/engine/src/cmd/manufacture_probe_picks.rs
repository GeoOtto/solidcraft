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
//!
//! Stock an earlier setup left is the bar that setup's own stock was ([`Bar`]): its sides, where
//! they are and what they are called, are exact. How much of a side the toolpaths before the
//! probing left is only in the simulation, which never shows less than is there; a side is touched
//! only where it surely still stands ([`left_of`]), for past its end the probe would touch the
//! part instead and call it the bar. A side they took so little off that the simulated stock can't
//! show it is asked for again close up ([`Skims`]).

use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use cad_geom::det::DetMath;
use solidcraft_cam_fixture::StockBox;
use solidcraft_cam_fixture::place::{place, rigid};
use solidcraft_cam_fixture::reversed;
use solidcraft_cam_surface::{Stop, stage_times};
use solidcraft_cam_toolpath::probe::{self, Obstacle, ObstacleKind, ProbeFeature, ProbeTarget};
use solidcraft_cam_toolpath::remaining::Remaining;
use solidcraft_cam_toolpath::{Geometry, Loop2, Region2, Vec2};
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{
    Finding, FindingKind, FixtureUse, Operation, OperationKind, PieceRead, Probe, ProbeAxis, ProbeKind, Run, SawCut, Setup, Stock, Strategy, Tool,
    TypedStock, Vec3 as Point, Wcs, ZeroGeometry, ZeroPick,
};
use solidcraft_doc::naming::face_names;
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_geom::Vec3Geom as _;
use solidcraft_kernel::affine::distance_along;
use solidcraft_kernel::{Body, BoolOp, FaceSurface, Solidcore};
use solidcraft_kernel_api::Vec3;
use solidcraft_kernel_api::regions::Regions as _;

use super::manufacture::{from_wcs, stock_as_box};
use super::manufacture_fixture_solids::{
    FixtureSolids, box_stock_solid, copy_vises, design_to_wcs, fixture_solids, read_model_for_picture, solids_in_memory, solids_where,
};
use super::manufacture_fixture_view::wcs_to_design;
use super::manufacture_plane::Plane;
use super::manufacture_soft_jaws as soft_jaws;
use super::manufacture_surface::StockLeft;
use super::manufacture_toolpath::{
    Frame, ProbeFaces, RefKind, STOPPED, Window, block_before_operation, fixture_stock_box, locate, prisms_above, probe_shape, probe_target,
    probe_window, same_bore, stock_before_operation, stopped,
};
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
    /// The jaw version fitted in the fixture, by its name.
    pub fitted: Option<String>,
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

/// What a setup's stock is cut from: its own stock, or for one an earlier setup left the stock the
/// first of them started with, and what was sawn off by hand on the way.
struct Bar {
    stock: Stock,
    /// The axes `stock` is given in.
    wcs: Wcs,
    /// In design coordinates.
    cuts: Vec<SawCut>,
    /// The stock as typed, when `stock` is what a person made of it in Design.
    typed: Option<TypedStock>,
}

impl Bar {
    /// The stock of `setup`; still [`Stock::FromSetup`] when the setup it comes from is not one
    /// before it in the program.
    fn of(mfg: &Manufacture, setup: &Setup) -> Bar {
        let mut bar = Bar { stock: setup.stock.clone(), wcs: setup.wcs.clone(), cuts: Vec::new(), typed: setup.stock_typed.clone() };
        let mut at = mfg.setups.iter().position(|x| x.id == setup.id).unwrap_or(mfg.setups.len());
        while let Stock::FromSetup { setup: earlier, cuts, .. } = &bar.stock {
            let Some(k) = mfg.setups.iter().take(at).position(|x| x.id == *earlier) else { break };
            let Some(from) = mfg.setups.get(k) else { break };
            bar.cuts.extend(cuts.iter().cloned());
            (bar.stock, bar.wcs, at) = (from.stock.clone(), from.wcs.clone(), k);
            bar.typed.clone_from(&from.stock_typed);
        }
        bar
    }

    /// A typed stock changed in Design as the shape its sides are named on
    /// ([`Setup::named_stock`]), sawn like the bar; `None` for any other.
    fn named(&self, st: &ModelState) -> Option<Bar> {
        let stock = super::manufacture_zero::typed_reach(st, self.typed.as_ref()?, &self.stock, &self.wcs)?;
        Some(Bar { stock, wcs: self.wcs.clone(), cuts: self.cuts.clone(), typed: None })
    }
}

/// `solid` without what is on the far side of a saw cut.
///
/// # Errors
/// The cut's direction is no direction, the kernel's refusal, or nothing is left, in words.
fn sawn(solid: &Body, cut: &SawCut) -> Result<Body, String> {
    let failed = |e: &dyn std::fmt::Display| format!("the stock's saw cut: {e}");
    let n = v(cut.normal);
    if !(n.len().is_finite() && n.len() > 1e-9) {
        return Err(failed(&"it has no direction"));
    }
    let (n, at) = (n / n.len(), v(cut.point));
    let b = solid.exact_bounds().map_err(|e| failed(&e))?;
    // Far enough past every corner of it, seen from the cut.
    let far = (b.max - b.min).len() + ((b.min + b.max) * 0.5 - at).len() + 1.0;
    let side = if n.x.abs() < 0.9 { Vec3::X } else { Vec3::Y };
    let x = side.cross(n);
    let axes = Wcs { origin: cut.point, x_axis: p(x / x.len()), z_axis: p(n), offset: Default::default() };
    let away = solidcraft_kernel::box_solid(Vec3::new(-far, -far, 0.0), Vec3::new(far, far, far)).map_err(|e| failed(&e))?;
    let away = solidcraft_kernel::transform_matrix(&away, wcs_to_design(&axes)).map_err(|e| failed(&e))?;
    solidcraft_kernel::boolean(solid, &away, BoolOp::Cut).map_err(|e| failed(&e))?.ok_or_else(|| failed(&"nothing is left of the stock"))
}

/// The stock as exact solids. A box, a cylinder and a tube have their sides named in the axes of
/// `wcs`, the setup that asks; a face that is none of them (a dovetail's flank) has no name.
///
/// # Errors
/// In words: the setup the stock comes from is gone, a body of it is gone or is a mesh, or the
/// kernel's refusal.
fn stock_solids(st: &ModelState, Bar { stock, wcs: given_in, cuts, .. }: &Bar, wcs: &Wcs) -> Result<Vec<StockSolid>, String> {
    let round = |center: Point, radius: f64, low: f64, high: f64| {
        solidcraft_kernel::cylinder(Vec3::new(center[0], center[1], low), Vec3::new(0.0, 0.0, 1.0), radius, high - low)
            .map_err(|e| format!("the stock: {e}"))
    };
    let mut hole = None;
    let solid = match stock {
        Stock::FromSetup { .. } => {
            return Err("the setup this stock comes from is not in the program before this one: pick the part or the fixture".into());
        }
        Stock::Body { .. } if !cuts.is_empty() => {
            return Err("the stock is a body of the design sawn between the setups, so its faces are not known: pick the part or the fixture".into());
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
    let mut solid = solidcraft_kernel::transform_matrix(&solid, wcs_to_design(given_in)).map_err(|e| format!("the stock: {e}"))?;
    for cut in cuts {
        solid = sawn(&solid, cut)?;
    }
    let turned = design_to_wcs(wcs);
    let names = (0..solid.face_count())
        .map(|f| match solidcraft_kernel::face_surface(&solid, f) {
            Some(FaceSurface::Plane { normal, .. }) => {
                let n: Point = std::array::from_fn(|i| row(&turned, p(normal.vec()), i));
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
    Ok(vec![StockSolid { body: ModelBody::new("stock".into(), solid, 0), names, own: false }])
}

/// The stock's face where a ray from the view (`origin`, `direction`, in design coordinates) first
/// meets it; `None` where it meets none. What else is under the pointer is the caller's to weigh.
///
/// # Errors
/// The stock has no exact faces, or the ray meets one that has no name (a dovetail's flank), in
/// words.
pub fn stock_from_click(st: &ModelState, stock: &Stock, wcs: &Wcs, origin: Point, direction: Point) -> Result<Option<StockClick>, String> {
    let bar = Bar { stock: stock.clone(), wcs: wcs.clone(), cuts: Vec::new(), typed: None };
    bar_from_click(st, &bar, wcs, origin, direction)
}

/// [`stock_from_click`] on `bar`, its faces named in the axes of `wcs`.
fn bar_from_click(st: &ModelState, bar: &Bar, wcs: &Wcs, origin: Point, direction: Point) -> Result<Option<StockClick>, String> {
    let (o, d) = (v(origin), v(direction));
    let solids = stock_solids(st, bar, wcs)?;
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
            fitted: placed.fixtures.iter().find(|f| f.id == b.fixture).and_then(|f| f.jaw_set.clone()),
            unusable: (twins > 1).then(|| same_name(&u.def.name, &b.body)),
        };
        best = Some((far, click));
    }
    Ok(best.map(|(_, c)| c))
}

/// Why a face on one of several like-named bodies of a fixture is not used.
fn cut_jaw(fixture: &str, body: &str) -> String {
    format!(
        "{body:?} of {fixture:?} is a soft jaw cut to the part here, so its faces are not known: pick another face, or probe with the jaws not cut"
    )
}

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

/// A picked face's outline in design coordinates, or why it can't be probed, in words.
pub type Outline = Result<Vec<Vec<Point>>, String>;

/// What the view of a probing's picks goes by, taken off the design so it can be read away from the
/// window's thread: a fixture's model may have to come from the shop drive first (Gus, 2026-12-24).
pub struct ProbeLook {
    pub(super) st: Arc<ModelState>,
    /// Its joined vises where they stand now.
    pub(super) setup: Setup,
    bar: Bar,
    pub(super) folder: Option<String>,
    pub(super) stock_box: Option<StockBox>,
}

/// The read of [`probe_pick`], [`stock_edges`] and [`pick_outlines`], not made yet. `library`: the
/// library fixtures are looked at, which are placed round the stock.
///
/// # Errors
/// The design can't be read, in words.
pub fn begin_probe_look(s: &Session, setup: &Setup, library: bool) -> Result<ProbeLook, String> {
    let st = s.world_state().map_err(|e| e.to_string())?;
    let setup = super::manufacture_stock_joint::follow(s, setup).into_owned();
    let stock_box = if library && !setup.workholding.is_empty() { fixture_stock_box(s, &setup) } else { None };
    let bar = Bar::of(&s.doc.manufacture, &setup);
    let files = super::manufacture_fixture_files::stamps_now(s);
    let folder = super::manufacture_fixture_files::folder_of(s, files.as_deref()).map(|p| p.to_string_lossy().into_owned());
    Ok(ProbeLook { st, setup, bar, folder, stock_box })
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
            let hit = bar_from_click(st, &self.bar, &setup.wcs, origin, direction)?;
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
            Some(h) if setup.workholding.iter().any(|u| u.use_id() == h.fixture && soft_jaws::is_cut(u, h.fitted.as_deref(), &h.body)) => {
                let name = setup.workholding.iter().find(|u| u.use_id() == h.fixture).map_or("", |u| u.def.name.as_str());
                Err(cut_jaw(name, &h.body))
            }
            hit => Ok(hit.map(|h| ZeroPick::Fixture { fixture: h.fixture, body: h.body, geometry: h.geometry })),
        }
    }

    /// A point and the normal of the flat fixture face `pick` names, as it stands now, in design
    /// coordinates; `None` when it is gone, not flat or can't be read. `as_drawn`: a model unchanged
    /// on disk is not read again.
    pub(super) fn flat_face(&self, pick: &ZeroPick, as_drawn: bool, cancel: &dyn Fn() -> bool) -> Option<(Vec3, Vec3)> {
        let standing = if as_drawn {
            Standing::of_picks(self, std::slice::from_ref(pick), cancel)
        } else {
            Standing::new(&self.st, &self.setup, &self.bar, self.folder.as_deref().map(Path::new), self.stock_box, cancel)
        };
        let f = standing.find(pick).ok()?;
        match solidcraft_kernel::face_surface(&f.body.body, f.face)? {
            FaceSurface::Plane { normal, point } => Some((point, normal.vec())),
            _ => None,
        }
    }

    /// The body each of `picks` is on, as it stands now, in design coordinates; or why it can't be
    /// used, in words. A model unchanged on disk is not read again; `in_memory`: no file is looked at.
    pub(super) fn bodies_of(&self, picks: &[ZeroPick], in_memory: bool) -> Vec<Result<ModelBody, String>> {
        let standing = Standing::of_picks_from(self, picks, in_memory, &|| false);
        picks.iter().map(|pick| standing.find(pick).map(|f| f.body)).collect()
    }

    /// [`stock_edges`]' answer.
    pub fn stock_edges(&self) -> Vec<Vec<Point>> {
        let solids = stock_solids(&self.st, &self.bar, &self.setup.wcs).unwrap_or_default();
        solids.iter().flat_map(|x| x.body.body.edge_faces_and_points()).map(|(_, pts)| pts.into_iter().map(p).collect()).collect()
    }

    /// [`pick_outlines`]' answer; once `cancel` says so, the fixtures not read yet are not.
    pub fn outlines(&self, picks: &[ZeroPick], cancel: &dyn Fn() -> bool) -> Vec<Outline> {
        self.seen(picks, None, cancel).0
    }

    /// [`Self::outlines`], and the faces for the type of probing that measures them in `plane`
    /// (`None` = the setup's WCS), as [`super::manufacture_toolpath::probe_faces`] gives the part's.
    pub fn seen(&self, picks: &[ZeroPick], plane: Option<&Plane>, cancel: &dyn Fn() -> bool) -> (Vec<Outline>, Option<ProbeFaces>) {
        let standing = Standing::of_picks(self, picks, cancel);
        let found: Vec<Result<Found, String>> = picks.iter().map(|pick| standing.find(pick)).collect();
        let faces = ProbeFaces::on(&self.setup, plane, found.iter().map(|f| f.as_ref().ok().map(|f| (&f.body, f.face))));
        let outlines = found
            .into_iter()
            .map(|f| {
                let f = f?;
                let edges = f.body.body.edge_faces_and_points();
                Ok(edges
                    .into_iter()
                    .filter(|(on, _)| on.iter().any(|i| *i as usize == f.face))
                    .map(|(_, pts)| pts.into_iter().map(p).collect())
                    .collect())
            })
            .collect();
        (outlines, faces)
    }
}

/// The bodies a setup's picks are on, read once for all of them.
struct Standing<'a> {
    st: &'a ModelState,
    setup: &'a Setup,
    stock: Result<Vec<StockSolid>, String>,
    /// What the sides of a typed stock changed in Design are found on ([`Bar::named`]).
    named: Option<StockSolid>,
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
    /// A side of a typed stock that was changed in Design: the metal there may be gone.
    side: bool,
}

/// [`Standing::named`] for `bar`, in the axes of `wcs`.
fn named_sides(st: &ModelState, bar: &Bar, wcs: &Wcs) -> Option<StockSolid> {
    stock_solids(st, &bar.named(st)?, wcs).ok()?.pop()
}

impl<'a> Standing<'a> {
    fn new(st: &'a ModelState, setup: &'a Setup, bar: &Bar, folder: Option<&Path>, stock_box: Option<StockBox>, cancel: &dyn Fn() -> bool) -> Self {
        let mut fixtures = fixture_solids(setup, folder, stock_box, cancel);
        // Soft jaws are as they are cut, or the blank would stand in the pocket the part sits in.
        if let Ok(solids) = &mut fixtures
            && soft_jaws::wanted(&setup.workholding)
        {
            soft_jaws::cut_to_part(solids, setup, &soft_jaws::held(setup, st), cancel);
        }
        let named = named_sides(st, bar, &setup.wcs);
        Standing { st, setup, stock: stock_solids(st, bar, &setup.wcs), named, fixtures, to_design: wcs_to_design(&setup.wcs) }
    }

    /// Only what `picks` are on, for the view: a model unchanged on disk is not read again.
    fn of_picks(look: &'a ProbeLook, picks: &[ZeroPick], cancel: &dyn Fn() -> bool) -> Self {
        Self::of_picks_from(look, picks, false, cancel)
    }

    /// [`Self::of_picks`], `in_memory` with no look at the disk.
    fn of_picks_from(look: &'a ProbeLook, picks: &[ZeroPick], in_memory: bool, cancel: &dyn Fn() -> bool) -> Self {
        let (st, setup) = (&*look.st, &look.setup);
        let on_stock = picks.iter().any(|p| matches!(p, ZeroPick::Stock { .. }));
        let wanted = |u: &FixtureUse| picks.iter().any(|p| matches!(p, ZeroPick::Fixture { fixture, .. } if fixture == u.use_id()));
        let fixtures = if setup.workholding.iter().any(wanted) {
            let folder = look.folder.as_deref().map(Path::new);
            if in_memory {
                solids_in_memory(setup, folder, look.stock_box, &wanted)
            } else {
                solids_where(&setup.workholding, &setup.stock, folder, look.stock_box, cancel, true, &wanted, &copy_vises(setup))
            }
        } else {
            Err("it has no fixture".into())
        };
        let stock = if on_stock { stock_solids(st, &look.bar, &setup.wcs) } else { Ok(Vec::new()) };
        let named = if on_stock { named_sides(st, &look.bar, &setup.wcs) } else { None };
        Standing { st, setup, stock, named, fixtures, to_design: wcs_to_design(&setup.wcs) }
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
        kind: &dyn Fn(&str, &str) -> ObstacleKind,
        stop: Stop<'_>,
    ) -> Result<Vec<FindingKind>, String> {
        let mut unread: Vec<(&String, String)> = Vec::new();
        for x in &solids.solids {
            if stopped(stop) {
                return Err(STOPPED.into());
            }
            let added = self.placed(&x.body, &x.solid).and_then(|b| around.add_exact(&b, kind(&x.fixture, &x.body)));
            if let Err(why) = added
                && !unread.iter().any(|(id, _)| *id == &x.fixture)
            {
                unread.push((&x.fixture, why));
            }
        }
        if stopped(stop) {
            return Err(STOPPED.into());
        }
        Ok(unread.into_iter().map(|(id, reason)| FindingKind::FixtureUnchecked { fixture: id.clone(), reason }).collect())
    }

    /// Whether `f`, read as `feature`, is a wall of a jaw the setup turns end for end that looks
    /// away from the jaw across from it: the stock is not there now.
    fn turned_away(&self, f: &Found, feature: &ProbeFeature, frame: &Frame) -> bool {
        let ProbeFeature::Side { axis, outward, .. } = feature else { return false };
        let along = if *axis == ProbeAxis::X { frame.x } else { frame.y };
        let (Some(id), Ok(solids)) = (&f.fixture, &self.fixtures) else { return false };
        let Some(u) = self.setup.workholding.iter().find(|u| u.use_id() == id) else { return false };
        let fitted = solids.fitted.iter().find(|(x, _)| x == id).and_then(|(_, j)| u.def.jaw_sets.iter().find(|s| &s.name == j));
        let Some(others) = reversed::across_from(u, fitted, &f.body.name) else { return false };
        let middle = |b: &Body| b.exact_bounds().ok().map(|b| p((b.min + b.max) * 0.5));
        let across = solids.solids.iter().find(|s| &s.fixture == id && others.contains(&s.body.as_str()));
        let across = across.and_then(|s| self.placed(&s.body, &s.solid).ok()).and_then(|b| middle(&b.body));
        let (Some(here), Some(across)) = (middle(&f.body.body), across) else { return false };
        reversed::looks_away(along.map(|x| x * outward), here, across)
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
    fn keep_clear_in_other_vises(&self, s: &Session, around: &mut Around, stop: Stop<'_>) -> Result<Vec<FindingKind>, String> {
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
        let stock = super::manufacture_runs::stock_box_wcs(s, self.setup);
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
                // A side of the stock as typed, before any face of the body that is called the same.
                if let Some((s, face)) = self.named.as_ref().and_then(|s| Some((s, s.names.iter().position(|n| n == name)?))) {
                    return Ok(Found { body: s.body.clone(), face, name: format!("stock {}", name.to_uppercase()), fixture: None, side: true });
                }
                let mut found = solids.iter().filter_map(|s| s.names.iter().position(|n| n == name).map(|f| (s, f)));
                match (found.next(), found.next()) {
                    (Some((s, face)), None) => {
                        let called = if s.own { format!("stock {}", s.body.name) } else { format!("stock {}", name.to_uppercase()) };
                        Ok(Found { body: s.body.clone(), face, name: called, fixture: None, side: false })
                    }
                    (Some(_), Some(_)) => Err("more than one of the stock's bodies has this face: make the stock one body to probe it".into()),
                    (None, _) => Err(match solids.first() {
                        // What the whole stock is asked for by ([`by_sides`]); a body has no such side.
                        Some(s) if s.own && ["+x", "-x", "+y", "-y", "+z", ROUND_SIDE].contains(&name) => {
                            "the stock is a body of the design, so say where to probe it: click its face".into()
                        }
                        Some(s) if s.own => "that face is no longer on the stock: pick it again".into(),
                        _ => format!("the stock has no {name:?} side now: pick it again"),
                    }),
                }
            }
            ZeroPick::DesignFixture { body, .. } => {
                if !self.setup.fixture_bodies.contains(body) {
                    return Err(format!("body {body:?} is no longer a fixture of this setup"));
                }
                let b = self.st.body(body).ok_or_else(|| format!("body {body:?} is no longer in the design"))?;
                Ok(Found { face: on(b)?, body: b.clone(), name: format!("fixture {body}"), fixture: Some(body.clone()), side: false })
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
                let fitted = solids.fitted.iter().find(|(f, _)| f == fixture).map(|(_, j)| j.as_str());
                if soft_jaws::is_cut(u, fitted, body) {
                    return Err(cut_jaw(called, body));
                }
                let mut bodies = solids.solids.iter().filter(|s| &s.fixture == fixture && &s.body == body);
                let solid = match (bodies.next(), bodies.next()) {
                    (Some(s), None) => &s.solid,
                    (Some(_), Some(_)) => return Err(same_name(called, body)),
                    (None, _) if matches!(u.piece.as_ref().and_then(|p| p.read.as_ref()), Some(PieceRead::Read { edited: true, .. })) => {
                        return Err(format!("fixture {called:?} was changed in the design: pick that face on it again"));
                    }
                    (None, _) => return Err(format!("fixture {called:?} has no body {body:?} in this setup now")),
                };
                let b = self.placed(body, solid)?;
                Ok(Found { face: on(&b)?, body: b, name: format!("{called} {body}"), fixture: Some(fixture.clone()), side: false })
            }
            _ => Err("a probe's picks here are on the stock or a fixture".into()),
        }
    }
}

/// An operation that probes the stock as a whole (`Probe::from_stock`), in a setup whose stock an
/// earlier one left or a person changed in Design, as the same operation with that stock's sides
/// picked. The box round such a stock is the whole bar, and a side of the bar may be cut away for
/// most of its height or where the probe comes to it ([`left_of`], [`metal_of`]). Any other operation
/// as it is.
pub(super) fn by_sides<'a>(st: &ModelState, setup: &Setup, op: &'a Operation) -> Cow<'a, Operation> {
    let as_it_is = Cow::Borrowed(op);
    if !(matches!(setup.stock, Stock::FromSetup { .. }) || setup.stock_typed.is_some()) {
        return as_it_is;
    }
    let (OperationKind::ThreeAxis(Strategy::Probe(p)) | OperationKind::Positional { strategy: Strategy::Probe(p), .. }) = &op.kind else {
        return as_it_is;
    };
    if !p.from_stock || !p.picks.is_empty() {
        return as_it_is;
    }
    let sides: Vec<&str> = match p.probe {
        ProbeKind::SurfaceZ => vec!["+z"],
        ProbeKind::WebX => vec!["-x", "+x"],
        ProbeKind::WebY => vec!["-y", "+y"],
        ProbeKind::RectBoss => vec!["-x", "+x", "-y", "+y"],
        ProbeKind::Boss => Vec::new(),
        ProbeKind::SurfaceX | ProbeKind::SurfaceY | ProbeKind::CornerExternal | ProbeKind::AngleX | ProbeKind::AngleY => {
            match sides_faced(st, setup, &p.target) {
                Some(sides) => sides,
                None => return as_it_is,
            }
        }
        _ => return as_it_is,
    };
    let round = p.probe == ProbeKind::Boss;
    let mut op = op.clone();
    if let OperationKind::ThreeAxis(Strategy::Probe(p)) | OperationKind::Positional { strategy: Strategy::Probe(p), .. } = &mut op.kind {
        // The part's faces only said to measure the stock: left in, they would be probed as well.
        p.target.clear();
        p.picks = sides.iter().map(|name| ZeroPick::Stock { geometry: ZeroGeometry::Face { name: (*name).into() } }).collect();
        if round {
            p.picks.push(ZeroPick::Stock { geometry: ZeroGeometry::Axis { name: ROUND_SIDE.into() } });
        }
    }
    Cow::Owned(op)
}

/// The sides of the stock the part's faces `target` look the same way as, each once; `None` where one
/// of them is gone or square to none of the sides.
fn sides_faced(st: &ModelState, setup: &Setup, target: &[String]) -> Option<Vec<&'static str>> {
    let frame = Frame::of_wcs(&setup.wcs).ok()?;
    let mut sides = Vec::new();
    for reference in target {
        let (b, face) = locate(st, &setup.part_bodies, reference, RefKind::Face).ok()?;
        let side = match probe_shape(&frame, b, face, reference, false).ok()? {
            ProbeFeature::Side { axis: ProbeAxis::X, outward, .. } => ["-x", "+x"][usize::from(outward > 0.0)],
            ProbeFeature::Side { axis: ProbeAxis::Y, outward, .. } => ["-y", "+y"][usize::from(outward > 0.0)],
            ProbeFeature::Top { .. } => "+z",
            _ => return None,
        };
        if !sides.contains(&side) {
            sides.push(side);
        }
    }
    (!sides.is_empty()).then_some(sides)
}

/// How far (mm) inside a wall the stock behind it is asked for.
const INSIDE: f64 = 1e-3;

/// Where a probing touches a wall: spots on it seen from above, and the way into the material.
struct Touch {
    spots: Vec<(f64, f64)>,
    inward: (f64, f64),
}

impl Touch {
    /// The spots `deep` mm inside the wall.
    fn inside(&self, deep: f64) -> impl Iterator<Item = (f64, f64)> + '_ {
        self.spots.iter().map(move |&(x, y)| (x + self.inward.0 * deep, y + self.inward.1 * deep))
    }
}

/// How a probing comes to the walls it touches.
struct Reach {
    probe: ProbeKind,
    /// The ball's radius, mm.
    ball: f64,
    /// Its cycle's clearance, mm.
    clearance: f64,
    /// The flat walls picked: the axis each is square to, its place and the way it looks.
    walls: Vec<(ProbeAxis, f64, f64)>,
}

impl Reach {
    fn new(settings: &Probe, ball: f64, features: &[ProbeFeature]) -> Reach {
        let wall = |f: &ProbeFeature| if let ProbeFeature::Side { axis, at, outward, .. } = f { Some((*axis, *at, *outward)) } else { None };
        Reach { probe: settings.probe, ball, clearance: settings.clearance, walls: features.iter().filter_map(wall).collect() }
    }

    /// Where along a flat wall square to `axis`, from `along.0` to `along.1`, the ball touches it.
    fn along(&self, axis: ProbeAxis, along: (f64, f64)) -> Vec<f64> {
        let middle = (along.0 + along.1) / 2.0;
        match self.probe {
            // So far from the other wall.
            ProbeKind::CornerExternal | ProbeKind::CornerInternal => {
                let way = if self.probe == ProbeKind::CornerInternal { 1.0 } else { -1.0 };
                let from = |(_, at, outward): &(ProbeAxis, f64, f64)| at + way * outward * (self.ball + self.clearance);
                self.walls.iter().find(|(a, ..)| *a != axis).map_or_else(|| vec![along.0, middle, along.1], |w| vec![from(w)])
            }
            // Near both ends.
            ProbeKind::AngleX | ProbeKind::AngleY => {
                let half = ((along.1 - along.0) / 2.0 - self.ball - probe::WALL_MARGIN).max(0.0);
                vec![middle - half, middle + half]
            }
            _ => vec![middle],
        }
    }
}

/// Where the ball of `reach` touches `feature`: a side in one place (which may be two spots apart), a
/// round wall in four, a top nowhere.
fn touches(feature: &ProbeFeature, reach: &Reach) -> Vec<Touch> {
    match feature {
        ProbeFeature::Side { axis, outward, at, along, .. } => {
            let (low, high) = (along.0 + INSIDE, along.1 - INSIDE);
            let ball = reach.ball;
            let on_x = *axis == ProbeAxis::X;
            let near = |place: f64| {
                let (from, to) = ((place - ball).min(high).max(low), (place + ball).max(low).min(high));
                let steps = ((to - from) / ball.max(1.0)).ceil().clamp(2.0, 1000.0);
                (0..=steps as usize).map(move |i| from + (to - from) * i as f64 / steps)
            };
            let spots = reach.along(*axis, *along).into_iter().flat_map(near).map(|q| if on_x { (*at, q) } else { (q, *at) }).collect();
            vec![Touch { spots, inward: if on_x { (-outward, 0.0) } else { (0.0, -outward) } }]
        }
        ProbeFeature::Cylinder { center, diameter, internal, .. } => {
            let (r, into) = (diameter / 2.0, if *internal { 1.0 } else { -1.0 });
            let touch = |(x, y): (f64, f64)| Touch { spots: vec![(center.x + x * r, center.y + y * r)], inward: (x * into, y * into) };
            [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)].map(touch).into()
        }
        ProbeFeature::Top { .. } => Vec::new(),
    }
}

/// `feature`, a wall, from `bottom` to `top`; a top as it is.
fn between(feature: ProbeFeature, (low, high): (f64, f64)) -> ProbeFeature {
    match feature {
        ProbeFeature::Side { axis, outward, at, along, .. } => ProbeFeature::Side { axis, outward, at, along, bottom: low, top: high },
        ProbeFeature::Cylinder { center, diameter, internal, .. } => ProbeFeature::Cylinder { center, diameter, internal, bottom: low, top: high },
        top @ ProbeFeature::Top { .. } => top,
    }
}

/// The most (mm; 1/32 in) a toolpath may have taken off a side or the top of the bar for it to be
/// probed still, with a red line that says how much: more, and that side of the bar is gone.
const SKIMMED: f64 = 0.79375;

/// What the toolpaths before a probing surely left of `feature`, a side or the top of the bar,
/// where the ball of `reach` comes to it; `None` for nothing. A wall keeps its place and
/// loses height, a top keeps its height and loses room. `skims` for a wall they may have cut by
/// less than `left` can show: such heights are passed over while there are others to touch, and
/// else what was taken off at each of [`touches`] is the second answer.
///
/// # Errors
/// The simulated stock can't be read, in words; [`STOPPED`].
fn left_of(left: &StockLeft<'_>, feature: &ProbeFeature, reach: &Reach, skims: &Skims<'_>) -> Result<Option<(ProbeFeature, Taken)>, String> {
    /// The squares (mm) the stock's section under a top is read in.
    const SQUARE: f64 = 0.1;
    match feature.clone() {
        ProbeFeature::Side { bottom, top, .. } | ProbeFeature::Cylinder { bottom, top, .. } => {
            let ends = (bottom, top);
            let places = touches(feature, reach);
            let skin = left.wall_skin();
            let at = |deep: f64| {
                let spots = places.iter().flat_map(|t| t.inside(deep));
                spots.fold(vec![ends], |spans, (x, y)| both(&spans, &surely(&left.upright(x, y), left.floor_skin(), ends)))
            };
            // A wall cut by less than the skin shows or not by where the grid's rows fall: one that
            // is gone is asked for deeper, and what came off it is said. Up to the same cut on any
            // grid, or the same .010 in is said on one side and leaves nothing to probe on the next
            // (Bill on small-46, 2026-12-25).
            let most = skin.max(SKIMMED);
            let looks = [INSIDE, skin, most + skin].into_iter().map(|deep| (deep, at(deep)));
            let Some((deep, stands)) = looks.into_iter().find(|(_, spans)| !spans.is_empty()) else { return Ok(None) };
            let Some(found) = tallest(&stands) else { return Ok(None) };
            let began = web_time::Instant::now();
            let close = skims.close_up(&places, ends, (2.0 * skin).max(most + Skims::PAST * Skims::CELL));
            stage_times::print("probe: sides of the stock close up", began.elapsed().as_secs_f64());
            let close = match close {
                Ok(close) => close,
                Err(why) if why == STOPPED => return Err(why),
                Err(_) => return Ok(Some((between(feature.clone(), found), Taken::Unread(deep + skin)))),
            };
            let whole = close.iter().fold(stands, |spans, c| both(&spans, &c.whole));
            Ok(Some(match tallest(&whole).filter(fits) {
                Some(span) => {
                    let widest = close.iter().map(|c| c.cell).fold(0.0, f64::max);
                    let seen = if widest > Skims::CELL { Taken::LessThan(widest) } else { Taken::By(vec![0.0; places.len()]) };
                    (between(feature.clone(), span), seen)
                }
                None => {
                    let off: Vec<f64> = close.iter().map(|c| c.off(found)).collect();
                    if off.iter().zip(&close).any(|(off, c)| *off > most + c.cell) {
                        return Ok(None);
                    }
                    (between(feature.clone(), found), Taken::By(off))
                }
            }))
        }
        ProbeFeature::Top { z, .. } => {
            // Shown up to this much wider than it is, so its holes that much smaller.
            let wide = left.wall_skin() + left.section_spread(SQUARE);
            let at = |z: f64| -> Result<Vec<Region2>, String> {
                let there = left.section(z - INSIDE, z, SQUARE)?;
                solidcraft_cam_toolpath::offset::offset_regions(&Solidcore, &there, -wide).map_err(|e| e.to_string())
            };
            // A hole cut from under right up to the top still shows a skin over it: what stands at
            // the top stands that much under it too. As a wall is, a top that is gone is asked for
            // deeper.
            let skin = left.floor_skin();
            let (mut outline, mut unread) = (Vec::new(), 0.0);
            let most = skin.max(SKIMMED);
            for deep in [0.0, skin, most + skin] {
                unread = deep + skin;
                let (top, under) = (at(z - deep)?, at(z - unread - INSIDE)?);
                outline = Solidcore.region_boolean(&top, &under, BoolOp::Intersect, 1e-6).map_err(|e| e.to_string())?;
                if !outline.is_empty() {
                    break;
                }
            }
            if outline.is_empty() {
                return Ok(None);
            }
            let taken = match probe::point_inside(&Solidcore, &outline, reach.ball).map_err(|e| e.to_string())? {
                Some(place) => match skims.top(place, z, (2.0 * skin).max(most + Skims::PAST * Skims::CELL)) {
                    Ok(off) if off > most + Skims::CELL => return Ok(None),
                    Ok(off) => Taken::By(vec![off]),
                    Err(why) if why == STOPPED => return Err(why),
                    Err(_) => Taken::Unread(unread),
                },
                // Too narrow for the ball: not touched, and said so by the strategy.
                None => Taken::By(Vec::new()),
            };
            Ok(Some((ProbeFeature::Top { z, outline }, taken)))
        }
    }
}

/// What stands in `solids`, a stock changed in Design, of `feature`, a side or the top of the stock as
/// it was typed, where the ball of `reach` comes to it; `None` for nothing. A wall loses the
/// heights it is cut away at, and a top is the faces left at its height.
fn metal_of(solids: &[StockSolid], frame: &Frame, feature: &ProbeFeature, reach: &Reach) -> Option<ProbeFeature> {
    /// How near (mm) a face is to the stock's top to be the top.
    const SAME: f64 = 1e-4;
    match feature {
        ProbeFeature::Side { bottom, top, .. } | ProbeFeature::Cylinder { bottom, top, .. } => {
            let ends = (*bottom, *top);
            let stands = |q| solids.iter().flat_map(|s| upright(&s.body.body, frame, q, ends)).collect::<Vec<_>>();
            let spots = touches(feature, reach);
            let spans = spots.iter().flat_map(|t| t.inside(INSIDE)).fold(vec![ends], |spans, q| both(&spans, &stands(q)));
            tallest(&spans).filter(fits).map(|span| between(feature.clone(), span))
        }
        ProbeFeature::Top { z, .. } => {
            let at_top = |b: &Body, face: usize| {
                matches!(solidcraft_kernel::face_surface(b, face), Some(FaceSurface::Plane { point, .. }) if (frame.point_in(p(point))[2] - z).abs() <= SAME)
            };
            let faces = solids.iter().flat_map(|s| (0..s.body.body.face_count()).filter(|f| at_top(&s.body.body, *f)).map(move |f| (s, f)));
            // One seen from its edge or from under is no top.
            let tops = faces.filter_map(|(s, f)| match probe_target(frame, &s.body, f, "this pick") {
                Ok(ProbeFeature::Top { z: at, outline }) if (at - z).abs() <= SAME => Some(outline),
                _ => None,
            });
            let outline: Vec<Region2> = tops.flatten().collect();
            (!outline.is_empty()).then_some(ProbeFeature::Top { z: *z, outline })
        }
    }
}

/// The heights between `ends` at which `body` stands over the spot `(x, y)` of `frame`.
fn upright(body: &Body, frame: &Frame, (x, y): (f64, f64), ends: (f64, f64)) -> Vec<(f64, f64)> {
    /// How far (mm) past a face the next one is looked for.
    const ON: f64 = 1e-6;
    /// More faces over one spot than any stock has.
    const MOST: usize = 256;
    let Ok(b) = body.exact_bounds() else { return Vec::new() };
    let low = corners(p(b.min), p(b.max)).map(|q| frame.point_in(q)[2]).fold(ends.0, f64::min);
    let at = |z: f64| v(frame.point_out([x, y, z]));
    let up = at(1.0) - at(0.0);
    // From under all of it, so every second face is the top of what the one before it began.
    let mut faces: Vec<f64> = Vec::new();
    let mut from = low - 1.0;
    while faces.len() < MOST {
        let Some((far, ..)) = nearest(body, at(from), up) else { break };
        faces.push(from + far);
        from += far + ON;
    }
    faces.as_chunks::<2>().0.iter().map(|s| (s[0].max(ends.0), s[1].min(ends.1))).filter(|(lo, hi)| hi > lo).collect()
}

/// What the toolpaths before a probing took off a wall it touches.
#[derive(Clone, Debug, PartialEq)]
enum Taken {
    /// At each of [`touches`] (a top's one place), mm; 0 for nothing.
    By(Vec<f64>),
    /// Nothing that shows, but the wall is so long that less than this, mm, would not.
    LessThan(f64),
    /// It could not be worked out, but it is no more than this, mm: where the simulated stock stands, and its skin.
    Unread(f64),
}

/// Looks close up at the sides of a bar a probing touches (Verify Vera, 2026-12-25: .010 squared
/// off one side is less than the simulated stock's skin, so that side was taken for the bar's own
/// and the zero went off by it with nothing said).
struct Skims<'a> {
    s: &'a Session,
    st: &'a ModelState,
    setup: &'a Setup,
    oi: usize,
    work_plane: Option<(Point, Point, Point)>,
    frame: &'a Frame,
    stop: Stop<'a>,
}

/// One place of a wall, close up.
struct CloseUp {
    /// The heights nothing was taken off at.
    whole: Vec<(f64, f64)>,
    /// How deep each look into the wall is, mm, and the heights it is still there at everywhere.
    looks: Vec<(f64, Vec<(f64, f64)>)>,
    /// The grid it was looked at in, mm.
    cell: f64,
}

impl CloseUp {
    /// How much was taken off somewhere between `span`'s heights, mm.
    fn off(&self, span: (f64, f64)) -> f64 {
        /// How near (mm) the heights' ends count as reached.
        const SAME: f64 = 1e-3;
        let there = |spans: &[(f64, f64)]| spans.iter().any(|x| x.0 <= span.0 + SAME && x.1 >= span.1 - SAME);
        let gone = self.looks.iter().take_while(|(_, spans)| !there(spans)).last();
        gone.map_or(0.0, |(deep, _)| deep + self.cell / 2.0)
    }
}

impl Skims<'_> {
    /// The grid (mm; .002 in) a wall is looked at in: half of it is the least that shows.
    const CELL: f64 = 0.0508;
    /// How far (mm) to each side of a spot of a round wall is looked at.
    const BESIDE: f64 = 0.25;
    /// The most columns in one look: a very long wall is looked at in a wider grid.
    const COLUMNS: f64 = 500_000.0;
    /// How many cells the block looked at goes on past what is looked at.
    const PAST: f64 = 2.0;

    /// Each of `places` on a wall from `ends.0` to `ends.1`, `deep` into it: what is taken off
    /// deeper shows in the whole stock.
    ///
    /// # Errors
    /// The simulation's refusal, in words; [`STOPPED`].
    fn close_up(&self, places: &[Touch], ends: (f64, f64), deep: f64) -> Result<Vec<CloseUp>, String> {
        places.iter().map(|t| self.look(t, ends, deep)).collect()
    }

    fn look(&self, touch: &Touch, ends: (f64, f64), deep: f64) -> Result<CloseUp, String> {
        let (nx, ny) = touch.inward;
        let beside = |q: (f64, f64), by: f64| (q.0 - ny * by, q.1 + nx * by);
        let spots: Vec<(f64, f64)> = match touch.spots[..] {
            [one] => vec![beside(one, -Self::BESIDE), one, beside(one, Self::BESIDE)],
            _ => touch.spots.clone(),
        };
        let (Some(first), Some(last)) = (spots.first(), spots.last()) else { return Err("nowhere to look".into()) };
        let long = (last.0 - first.0).det_hypot(last.1 - first.1);
        let rows = (deep / Self::CELL).ceil().max(1.0) + 1.0;
        let block = |cell: f64| -> Vec<Point> {
            let deep = rows * cell;
            // Past the first and last spot and the wall's ends, or those are the block's own ends,
            // which the grid can fall short of. Nothing but the cutter is looked for there.
            let past = Self::PAST * cell;
            let along = past / long.max(cell);
            let along = ((last.0 - first.0) * along, (last.1 - first.1) * along);
            let sides = [(first.0 - along.0, first.1 - along.1), (last.0 + along.0, last.1 + along.1)];
            let sides = sides.into_iter().flat_map(|q| [q, (q.0 + nx * deep, q.1 + ny * deep)]);
            sides.flat_map(|q| [ends.0 - past, ends.1 + past].map(|z| self.frame.point_out([q.0, q.1, z]))).collect()
        };
        let (ends_of, cell) = block_before_operation(self.s, self.st, self.setup, self.oi, &block, (Self::CELL, Self::COLUMNS), self.stop)?;
        let deep = rows * cell;
        let stock = ends_of.after_setup(&self.setup.id).ok_or("the simulation did not reach this setup")?;
        let near = StockLeft::new(stock, self.setup, self.work_plane)?;
        // Turned from the bar's own axes, the row of cells next to the wall is partly outside it.
        let from = if near.is_square() { 0.5 } else { 1.5 };
        let looks: Vec<(f64, Vec<(f64, f64)>)> = (0..rows as usize)
            .map(|k| (k as f64 + from) * cell)
            .take_while(|d| *d < deep)
            .map(|d| {
                let there = |q: &(f64, f64)| surely(&near.upright(q.0 + nx * d, q.1 + ny * d), 0.0, ends);
                (d, spots.iter().fold(vec![ends], |spans, q| both(&spans, &there(q))))
            })
            .collect();
        let whole = looks.first().map(|(_, spans)| spans.clone()).unwrap_or_default();
        Ok(CloseUp { whole, looks, cell })
    }

    /// How much was taken off a top at `z` where the ball comes down on it at `place`, mm, up to
    /// `deep` under it.
    ///
    /// # Errors
    /// As [`Skims::close_up`].
    fn top(&self, place: Vec2, z: f64, deep: f64) -> Result<f64, String> {
        let rows = (deep / Self::CELL).ceil().max(1.0) + 1.0;
        let block = |cell: f64| -> Vec<Point> {
            let (wide, past) = (Self::BESIDE + Self::PAST * cell, Self::PAST * cell);
            let sides = [(-wide, -wide), (wide, -wide), (-wide, wide), (wide, wide)];
            sides.iter().flat_map(|q| [z - rows * cell, z + past].map(|z| self.frame.point_out([place.x + q.0, place.y + q.1, z]))).collect()
        };
        let (ends_of, cell) = block_before_operation(self.s, self.st, self.setup, self.oi, &block, (Self::CELL, Self::COLUMNS), self.stop)?;
        let stock = ends_of.after_setup(&self.setup.id).ok_or("the simulation did not reach this setup")?;
        let near = StockLeft::new(stock, self.setup, self.work_plane)?;
        let by = Self::BESIDE;
        let spots = [(0.0, 0.0), (by, 0.0), (0.0, by), (-by, 0.0), (0.0, -by)].map(|q| near.upright(place.x + q.0, place.y + q.1));
        let there = |at: f64| spots.iter().all(|spans| spans.iter().any(|x| x.0 <= at && at <= x.1));
        let gone = (0..rows as usize).map(|k| (k as f64 + 0.5) * cell).take_while(|d| !there(z - d)).last();
        Ok(gone.map_or(0.0, |d| d + cell / 2.0))
    }
}

/// What to say of the sides of the bar in `taken`: one the toolpaths before cut a little is not
/// where the bar's own side was.
fn skimmed(probe: ProbeKind, taken: &[(String, ProbeFeature, Taken)]) -> Vec<FindingKind> {
    let known = |t: &Taken| if let Taken::By(by) = t { by.clone() } else { Vec::new() };
    let walls: Vec<(ProbeFeature, Vec<f64>)> = taken.iter().map(|(_, f, t)| (f.clone(), known(t))).collect();
    let off = off_by(probe, &walls);
    let say = |((name, _, taken), off): (&(String, ProbeFeature, Taken), f64)| match taken {
        Taken::Unread(most) => {
            let text = format!(
                "Couldn't check whether the toolpaths before this one cut a little off the {name}. If they did, the zero is off by that much, up to {{}}"
            );
            Some(FindingKind::ProbeWarning { why: text, lengths: vec![*most] })
        }
        Taken::LessThan(least) => {
            let text = format!("The {name} is too long to check for a cut of less than {{}} by the toolpaths before this one");
            Some(FindingKind::note(text, &[*least]))
        }
        Taken::By(_) => {
            let text =
                format!("The toolpaths before this one cut about {{}} off the {name}, so the zero is off by up to that much. Pick the part there");
            (off > 0.0).then(|| FindingKind::ProbeWarning { why: text, lengths: vec![off] })
        }
    };
    taken.iter().zip(off).filter_map(say).collect()
}

/// How far what was taken off the walls of `targets` (each with what [`left_of`] says of it) can
/// put a probing off, mm, by target: two walls across from each other that lost the same still
/// have their middle where it was.
fn off_by(probe: ProbeKind, targets: &[(ProbeFeature, Vec<f64>)]) -> Vec<f64> {
    /// The least difference (mm) that shows.
    const SAME: f64 = Skims::CELL * 1.01;
    let between_two = matches!(probe, ProbeKind::WebX | ProbeKind::WebY | ProbeKind::RectBoss);
    targets
        .iter()
        .map(|(feature, taken)| match (feature, taken[..].as_ref()) {
            (ProbeFeature::Top { .. }, [mine]) => *mine,
            (ProbeFeature::Cylinder { .. }, [a, b, c, d]) => {
                let most = (a - c).abs().max((b - d).abs());
                if most > SAME { most } else { 0.0 }
            }
            (ProbeFeature::Side { axis, outward, .. }, [mine]) => {
                let across = targets.iter().find_map(|(f, taken)| match (f, taken[..].as_ref()) {
                    (ProbeFeature::Side { axis: a, outward: o, .. }, [theirs]) if a == axis && o * outward < 0.0 => Some(*theirs),
                    _ => None,
                });
                match across {
                    Some(theirs) if between_two && (mine - theirs).abs() <= SAME => 0.0,
                    _ => *mine,
                }
            }
            _ => 0.0,
        })
        .collect()
}

/// The heights of `spans` that surely stand, of a wall from `ends.0` to `ends.1`: a span that ends
/// short of the wall's own end was cut there, and is shown up to `skin` longer than it is.
fn surely(spans: &[(f64, f64)], skin: f64, ends: (f64, f64)) -> Vec<(f64, f64)> {
    /// How near (mm) a height counts as the wall's own end.
    const SAME: f64 = 1e-4;
    let low = |z: f64| if z <= ends.0 + SAME { ends.0 } else { z + skin };
    let high = |z: f64| if z >= ends.1 - SAME { ends.1 } else { z - skin };
    spans.iter().map(|&(a, b)| (low(a), high(b))).filter(|(a, b)| b > a).collect()
}

/// The heights in both `a` and `b`.
fn both(a: &[(f64, f64)], b: &[(f64, f64)]) -> Vec<(f64, f64)> {
    a.iter().flat_map(|p| b.iter().map(|q| (p.0.max(q.0), p.1.min(q.1)))).filter(|(lo, hi)| hi > lo).collect()
}

/// Whether a ball can be put against a wall between these heights.
fn fits(span: &(f64, f64)) -> bool {
    span.1 - span.0 >= 2.0 * probe::EDGE_ROOM
}

/// The highest of `spans` a ball can be put against, else the tallest.
fn tallest(spans: &[(f64, f64)]) -> Option<(f64, f64)> {
    let tall = |s: &(f64, f64)| s.1 - s.0;
    let highest = spans.iter().filter(|s| fits(s)).max_by(|a, b| a.1.total_cmp(&b.1));
    highest.or_else(|| spans.iter().max_by(|a, b| tall(a).total_cmp(&tall(b)))).copied()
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
    stop: Option<&'a AtomicBool>,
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
///   [`ObstacleKind::Picked`], the body it is on as [`ObstacleKind::Touched`]. Each library fixture read, and each fixture body of the design, is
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
    (oi, work_plane): (usize, Option<(Point, Point, Point)>),
    frame: &Frame,
    settings: &Probe,
    tool: &Tool,
    g: &mut Geometry,
    used: &mut Vec<String>,
    stop: Stop<'_>,
) -> Result<Vec<Finding>, String> {
    // The design's fixture bodies are always among the obstacles, or nothing was made.
    let own = setup.fixture_bodies.iter().filter(|n| st.body(n).is_some() && setup.workholding.iter().all(|u| u.use_id() != n.as_str()));
    g.probe_checked.extend(own.cloned());
    if settings.picks.is_empty() && setup.workholding.is_empty() {
        return Ok(Vec::new());
    }
    let files = super::manufacture_fixture_files::stamps_now(s);
    let folder = super::manufacture_fixture_files::folder_of(s, files.as_deref());
    let setup = &*super::manufacture_stock_joint::follow(s, setup);
    let began = web_time::Instant::now();
    let standing = Standing::new(st, setup, &Bar::of(&s.doc.manufacture, setup), folder, fixture_stock_box(s, setup), &|| stopped(stop));
    stage_times::print("probe: the stock and the fixtures' models read", began.elapsed().as_secs_f64());
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    if soft_jaws::wanted(&setup.workholding) {
        used.extend(soft_jaws::held(setup, st).bodies.into_iter().map(|(name, _)| name));
    }
    let mut left: Vec<String> = Vec::new();
    let mut picked: Vec<(String, String)> = Vec::new();
    let mut said = Vec::new();
    // Read again whenever an operation before this one changes (`reads_earlier`).
    let on_left = matches!(setup.stock, Stock::FromSetup { .. }) && settings.picks.iter().any(|p| matches!(p, ZeroPick::Stock { .. }));
    let before = on_left.then(|| stock_before_operation(s, st, setup, oi, stop));
    if stopped(stop) {
        return Err(STOPPED.into());
    }
    let before = before.transpose();
    let remains = match &before {
        Ok(None) => Ok(None),
        Ok(Some((ends, _))) => ends
            .after_setup(&setup.id)
            .ok_or_else(|| "the simulation did not reach this setup".to_string())
            .and_then(|stock| StockLeft::new(stock, setup, work_plane))
            .map(Some),
        Err(why) => Err(why.clone()),
    };
    if let Ok(Some((_, skipped))) = &before
        && !skipped.is_empty()
    {
        let names = skipped.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>().join(", ");
        said.push(FindingKind::note(
            format!("Not counted in what is left of the stock, as it has no toolpath: {names}. The probe may meet less stock there"),
            &[],
        ));
    }
    let ball = tool.diameter / 2.0;
    let skims = Skims { s, st, setup, oi, work_plane, frame, stop };
    let mut taken_off: Vec<(String, ProbeFeature, Taken)> = Vec::new();
    let read = |pick| standing.find(pick).and_then(|f| Ok((probe_target(frame, &f.body, f.face, "this pick")?, f)));
    let found: Vec<Result<(ProbeFeature, Found), String>> = settings.picks.iter().map(read).collect();
    let reach = Reach::new(settings, ball, &found.iter().flatten().map(|(feature, _)| feature.clone()).collect::<Vec<_>>());
    for (pick, read) in settings.picks.iter().zip(found) {
        let read = read.and_then(|(feature, f)| match (&remains, pick) {
            (Ok(Some(left)), ZeroPick::Stock { .. }) => match left_of(left, &feature, &reach, &skims)? {
                Some((feature, taken)) => {
                    taken_off.push((f.name.clone(), feature.clone(), taken));
                    Ok((feature, f))
                }
                None => Err(format!("the toolpaths before this one left nothing of the {} to probe: pick the part there", f.name)),
            },
            (Err(why), ZeroPick::Stock { .. }) => Err(format!("what is left of the {} could not be read ({why})", f.name)),
            _ if f.side => {
                let solids = standing.stock.as_deref().unwrap_or_default();
                match metal_of(solids, frame, &feature, &reach) {
                    Some(feature) => Ok((feature, f)),
                    None => Err(format!("the {} was cut away in Design where the probe comes to it: pick a place where there is stock", f.name)),
                }
            }
            _ => Ok((feature, f)),
        });
        match read {
            Ok((feature, f)) => {
                if standing.turned_away(&f, &feature, frame) && !said.iter().any(|k| matches!(k, FindingKind::ProbeTurnedJaw { jaw } if *jaw == f.name)) {
                    said.push(FindingKind::ProbeTurnedJaw { jaw: f.name.clone() });
                }
                picked.extend(f.fixture.map(|id| (id, f.body.name.clone())));
                if !g.probe_targets.iter().any(|t| same_bore(&t.feature, &feature)) {
                    g.probe_targets.push(ProbeTarget { name: f.name, feature });
                }
            }
            Err(why) if why == STOPPED => return Err(why),
            Err(why) => left.push(why.replace("`this pick`", "this pick")),
        }
    }
    said.extend(skimmed(settings.probe, &taken_off));
    if g.probe_targets.is_empty() && !settings.picks.is_empty() {
        return Err(left.first().cloned().unwrap_or_else(|| "nothing is picked to probe".into()));
    }
    let bands = probe::tool_bands(tool).map_err(|e| e.to_string())?;
    let whole_stock = settings.from_stock && settings.picks.is_empty();
    let touched = if whole_stock {
        // A stock that is no box or cylinder is probed as the box round it, by the strategy too.
        let round_it = stock_as_box(s, setup).map(|b| b.stock);
        let stock = round_it.as_ref().unwrap_or(&setup.stock);
        probe::onto_stock(settings.probe, &g.probe_targets, &[], stock).map(|(t, _)| t).unwrap_or_default()
    } else {
        g.probe_targets.clone()
    };
    let tip = probe::tip_box(&Solidcore, settings, &touched, &bands);
    // Asked again with what stands round it, the plan is the same one: a cycle is only ever left
    // out for that. Without this, a wall too short for the probe had the whole vise read at every
    // height before it was said (127.6 s, 2026-12-24), and so had a whole stock that is a body or
    // an earlier setup's (186 s, 2026-12-25).
    let idle = tip.is_none();
    let mut around = Around {
        frame,
        reach: tip.map(|(low, high)| probe_window(low, high, &bands)),
        floor: tip.map_or(f64::NEG_INFINITY, |(low, _)| low[2]),
        idle,
        stop: stop.flag(),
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
                Err(why) => match stock_as_box(s, setup).map(|b| b.stock) {
                    Some(Stock::Box { min, max, .. }) => {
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
            around.add(b, if picked.iter().any(|(id, _)| *id == b.name) { ObstacleKind::Touched } else { ObstacleKind::Fixture })?;
            used.push(b.name.clone());
        }
    }
    if let Ok(solids) = &standing.fixtures {
        let kind = |id: &str, body: &str| {
            let on = |own: bool| picked.iter().any(|(f, b)| f == id && (!own || b == body));
            if on(true) {
                ObstacleKind::Touched
            } else if on(false) {
                ObstacleKind::Picked
            } else {
                ObstacleKind::Fixture
            }
        };
        let began = web_time::Instant::now();
        said.extend(standing.keep_clear_of(solids, &mut around, &kind, stop)?);
        stage_times::print("probe: the fixtures sliced where it goes", began.elapsed().as_secs_f64());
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
