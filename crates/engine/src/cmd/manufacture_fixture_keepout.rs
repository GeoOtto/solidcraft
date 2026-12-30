//! A setup's fixtures as toolpath generation reads them: what `cam-toolpath`'s keep-out asks of
//! the engine (plan "Fixture keep-out for 2.5D toolpaths", input 3, the first adapter).
//!
//! Every fixture body is taken as its exact bounding box in the operation's frame (the WCS, or
//! the work plane for 3+2), cut to the band of heights asked for. That is a superset of the
//! fixture's material and it is exact for jaws, parallels and plates, which are boxes. A jaw or any
//! other body with steps is a box or more per step ([`manufacture_fixture_steps`]). A body
//! that is not square to the frame (a jaw seen from the side in a tilted work plane, a round
//! or angled fixture) gets a box larger than itself: more is kept out than must be, never less.
//! The boxes come from exact geometry, never from a mesh. The part check reads soft jaws as they
//! are cut ([`fixture_keepout_as_cut`]); Generate keeps clear of the whole blank.
//!
//! Library fixtures are named by their use in the setup ([`FixtureUse::use_id`]), the design's
//! own fixture bodies by the body's name. A fixture that could not be read is in
//! [`FixtureKeepout::unchecked`] with its reason: unknown, never clear.
//!
//! First written by Felix (the fixtures thread, PR #326); carried into Generate with the
//! operation's avoid distances and ignored fixtures by Theo.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use cad_geom::det::DetMath;
use solidcraft_cam_fixture::StockBox;
use solidcraft_cam_toolpath::offset::{BOOLEAN_TOLERANCE, offset_regions};
use solidcraft_cam_toolpath::resolve::{frame_plane, section_regions};
use solidcraft_cam_toolpath::{Loop2, Region2, Seg2, Vec2};
use solidcraft_doc::manufacture::model::{
    Finding, FindingKind, FixtureAvoid, FixtureUse, ModelRef, Move, MoveKind, Operation, PartRole, STOCK_STANDS_IN, Setup, SetupFinding,
};
use solidcraft_kernel::{Body, Solidcore};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::{Vec3, Vec3Geom};

use super::manufacture_fixture_files::{Stamps, models_of};
use super::manufacture_fixture_solids::{design_to_wcs, library_says, sha256_hex, solids_to_keep_off, stock_inside};
use super::manufacture_fixture_steps::{self, Corners};
use super::manufacture_same_part::same_part;
use super::manufacture_soft_jaws::{Held, pockets};

/// Why a fixture kept clear of is still named on every toolpath: where it stands is a guess.
pub(crate) const PLACE_GUESSED: &str = "nothing on it holds the stock yet, so where it stands is a guess";

/// Why a fixture kept clear of is still named: the stock stands in its body `body`, so where one of
/// them stands is wrong.
fn stock_in(body: &str) -> String {
    format!("{}{body}, so where it is drawn is wrong: check its place in the setup and its numbers in the fixture library", STOCK_STANDS_IN)
}

/// One fixture body's box in the operation's frame.
#[derive(Clone, Debug, PartialEq)]
pub struct KeepoutBox {
    pub fixture: String,
    /// What a warning calls it: the fixture's own name and which piece of it, "Kurt DX6 parallels".
    pub piece: String,
    pub min: [f64; 3],
    pub max: [f64; 3],
}

impl KeepoutBox {
    /// Whether it comes within `reach` of `at`, seen from above.
    fn reached(&self, at: Vec2, reach: f64) -> bool {
        let (dx, dy) = ((self.min[0] - at.x).max(at.x - self.max[0]).max(0.0), (self.min[1] - at.y).max(at.y - self.max[1]).max(0.0));
        dx.det_hypot(dy) <= reach
    }
}

/// The setup's fixtures in one operation's frame.
#[derive(Clone, Debug, PartialEq)]
pub struct FixtureKeepout {
    pub boxes: Vec<KeepoutBox>,
    /// Fixtures not read, each with why.
    pub unchecked: Vec<(String, String)>,
    /// Fixtures kept clear of like any other, but maybe not where they are drawn, each with why.
    pub doubted: Vec<(String, String)>,
    /// Whether the setup models any fixture at all (library workholding or design fixture
    /// bodies). `false` is "nothing modelled", never "clear": the real vise is not drawn, so a
    /// strategy must not take the room beside the stock as free (Verify Vera).
    pub modelled: bool,
    /// How far the tool stays off every fixture: the operation's avoid distances, else its
    /// setup's, else .100" each way ([`FixtureAvoid::of`]).
    pub avoid: FixtureAvoid,
    /// The fixtures the operation ignores ([`FixtureKeepout::ignoring`]), for its links alone.
    pub ignored: Option<Box<FixtureKeepout>>,
    /// What is cut out of the soft jaws among `boxes` ([`fixture_keepout_as_cut`]).
    pub pockets: Vec<JawPocket>,
}

/// The pockets cut in one soft jaw, in the operation's frame. They go straight up out of the jaw.
#[derive(Clone, Debug)]
pub struct JawPocket {
    /// The jaw's box among [`FixtureKeepout::boxes`].
    pub jaw: KeepoutBox,
    pub bodies: Vec<Body>,
}

impl PartialEq for JawPocket {
    fn eq(&self, other: &Self) -> bool {
        self.jaw == other.jaw && self.bodies.len() == other.bodies.len() && self.bodies.iter().zip(&other.bodies).all(|(a, b)| same_part(a, b))
    }
}

/// How far under a height a pocket is read there, mm: at its floor's own height the jaw's metal is
/// still there.
const UNDER: f64 = 1e-3;

impl JawPocket {
    /// `rect`, the jaw's box seen from above, less the pockets at height `low`: they only get wider
    /// going up, so this is all the metal there is from `low` up. `None` when they can't be read.
    fn cut_from(&self, rect: &Region2, low: f64, tol: f64) -> Option<Vec<Region2>> {
        if !low.is_finite() {
            return None;
        }
        let plane = frame_plane([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], low - UNDER).ok()?;
        let mut left = vec![rect.clone()];
        for b in &self.bodies {
            let mut open = section_regions(&Solidcore, b, &plane).ok()?;
            if tol > 0.0 && !open.is_empty() {
                open = offset_regions(&Solidcore, &open, -tol).ok()?;
            }
            if !open.is_empty() {
                left = Solidcore.region_boolean(&left, &open, BoolOp::Cut, BOOLEAN_TOLERANCE).ok()?;
            }
        }
        Some(left)
    }
}

impl Default for FixtureKeepout {
    fn default() -> Self {
        Self {
            boxes: Vec::new(),
            unchecked: Vec::new(),
            doubted: Vec::new(),
            modelled: false,
            avoid: FixtureAvoid::DEFAULT,
            ignored: None,
            pockets: Vec::new(),
        }
    }
}

/// `a` then `b` (column-major, as [`super::manufacture_fixture_solids::frame_matrix`] makes).
pub(super) fn then(a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    std::array::from_fn(|col| std::array::from_fn(|row| (0..4).map(|k| b[k][row] * a[col][k]).sum()))
}

/// The matrix from the setup's WCS to `op`'s frame: [`SAME_FRAME`] for a three-axis operation,
/// [`wcs_to_work_plane`] for a positional (3+2) one, `None` for a simultaneous one.
pub fn wcs_to_operation(op: &Operation) -> Option<[[f64; 4]; 4]> {
    use solidcraft_doc::manufacture::model::OperationKind;
    match &op.kind {
        OperationKind::ThreeAxis(_) => Some(SAME_FRAME),
        OperationKind::Positional { origin, x_axis, z_axis, .. } => wcs_to_work_plane(*origin, *x_axis, *z_axis),
        OperationKind::MultiAxis(_) => None,
    }
}

/// The matrix from the WCS to a work plane given in it (origin, X and Z axes): the inverse of the
/// plane's frame, its axes made unit. `None` when they are no frame.
pub fn wcs_to_work_plane(o: [f64; 3], x: [f64; 3], z: [f64; 3]) -> Option<[[f64; 4]; 4]> {
    let unit = |v: [f64; 3]| {
        let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
        (n.is_finite() && n > 1e-9).then(|| [v[0] / n, v[1] / n, v[2] / n])
    };
    let (x, z) = (unit(x)?, unit(z)?);
    let y = unit([z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]])?;
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    if !o.iter().all(|c| c.is_finite()) {
        return None;
    }
    // Rows of the rotation are the plane's axes; the shift takes its origin to 0.
    Some([[x[0], y[0], z[0], 0.0], [x[1], y[1], z[1], 0.0], [x[2], y[2], z[2], 0.0], [-dot(x, o), -dot(y, o), -dot(z, o), 1.0]])
}

/// No change.
pub const SAME_FRAME: [[f64; 4]; 4] = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];

pub(crate) fn box_of(body: &Body, to_frame: &[[f64; 4]; 4]) -> Result<Corners, String> {
    moved_with_box(body, to_frame).map(|(_, b)| b)
}

fn moved_with_box(body: &Body, to_frame: &[[f64; 4]; 4]) -> Result<(Body, Corners), String> {
    let moved = solidcraft_kernel::transform_matrix(body, *to_frame).map_err(|e| e.to_string())?;
    let b = moved.exact_bounds().map_err(|e| e.to_string())?;
    Ok((moved, ([b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z])))
}

/// What a warning calls `body` of fixture `fixture` of `setup` (`None`: its parallels): the name the
/// library gives the fixture, never its id, and which jaw it is.
fn piece_of(setup: &Setup, fixture: &str, body: Option<&str>) -> String {
    let Some(u) = setup.workholding.iter().find(|u| u.use_id() == fixture) else { return fixture.to_string() };
    let def = &u.def;
    let name = if def.name.trim().is_empty() { fixture } else { def.name.trim() };
    let Some(body) = body else { return format!("{name} parallels") };
    jaw_of(u, body).map_or_else(|| name.to_string(), |jaw| format!("{name} {jaw}"))
}

/// Which jaw of `u` its body `body` is, when it is one.
fn jaw_of(u: &FixtureUse, body: &str) -> Option<&'static str> {
    let def = &u.def;
    let is = |bodies: &[String]| bodies.iter().any(|b| b == body);
    let role = def.parts.iter().find(|p| is(&p.bodies)).map(|p| p.role);
    if role == Some(PartRole::FixedJaw) || def.jaw_sets.iter().any(|j| is(&j.fixed_bodies)) {
        Some("fixed jaw")
    } else if role == Some(PartRole::MovingJaw) || def.jaw_sets.iter().any(|j| is(&j.moving_bodies)) {
        Some("moving jaw")
    } else if super::manufacture_soft_jaw_piece::changed(u) && super::manufacture_soft_jaw_piece::is_changed_jaw(body) {
        Some("soft jaws")
    } else {
        None
    }
}

/// The fixture library folder, with its files as read already where they are held: a job of many
/// toolpaths then reads them once.
#[derive(Clone, Copy, Default)]
pub struct Library<'a> {
    folder: Option<&'a Path>,
    files: Option<&'a Stamps>,
}

impl<'a> Library<'a> {
    pub(crate) fn read(folder: Option<&'a Path>, files: Option<&'a Stamps>) -> Self {
        Self { folder, files }
    }
}

impl<'a> From<Option<&'a Path>> for Library<'a> {
    fn from(folder: Option<&'a Path>) -> Self {
        Self { folder, files: None }
    }
}

/// The fixtures of `setup` for an operation whose frame is `wcs_to_frame` from the setup's WCS
/// ([`SAME_FRAME`] for a three-axis operation; for a work plane given in the WCS, the inverse of
/// its frame's matrix). `design` are the design's fixture bodies (`Setup.fixture_bodies`), by
/// name, in design coordinates. `library` is the fixture library folder and `stock_box` the
/// stock's box when it is a body or an earlier setup's result, as for
/// [`super::manufacture_fixture_solids::fixture_solids`]. A library fixture or a body that can't be read or measured is unchecked
/// with its reason; so is every fixture when the placement is refused.
pub fn fixture_keepout<'a>(
    setup: &Setup,
    design: &[(String, Body)],
    library: impl Into<Library<'a>>,
    stock_box: Option<StockBox>,
    wcs_to_frame: &[[f64; 4]; 4],
    cancel: &dyn Fn() -> bool,
) -> FixtureKeepout {
    keepout_of(setup, design, (library.into(), stock_box), wcs_to_frame, None, None, cancel)
}

/// [`fixture_keepout`] for making a toolpath: also says in [`FixtureKeepout::doubted`] where the
/// stock stands inside a fixture. `stock` are the design's bodies the stock is made of, in design
/// coordinates (none for a box, bar or earlier setup's stock).
pub(crate) fn fixture_keepout_doubting<'a>(
    setup: &Setup,
    design: &[(String, Body)],
    stock: &[(String, Body)],
    (library, stock_box): (impl Into<Library<'a>>, Option<StockBox>),
    wcs_to_frame: &[[f64; 4]; 4],
    cancel: &dyn Fn() -> bool,
) -> FixtureKeepout {
    keepout_of(setup, design, (library.into(), stock_box), wcs_to_frame, None, Some(stock), cancel)
}

/// [`fixture_keepout`] with the soft jaws as they are cut to `held` (what the setup's jaws hold),
/// for an operation that looks straight down on the vise. Seen at an angle, and where a pocket
/// can't be made, a soft jaw is the whole blank: more metal than there is, never less.
pub fn fixture_keepout_as_cut<'a>(
    setup: &Setup,
    design: &[(String, Body)],
    library: impl Into<Library<'a>>,
    stock_box: Option<StockBox>,
    wcs_to_frame: &[[f64; 4]; 4],
    held: Option<&Held>,
    cancel: &dyn Fn() -> bool,
) -> FixtureKeepout {
    keepout_of(setup, design, (library.into(), stock_box), wcs_to_frame, held, None, cancel)
}

fn keepout_of(
    setup: &Setup,
    design: &[(String, Body)],
    (Library { folder, files }, stock_box): (Library<'_>, Option<StockBox>),
    wcs_to_frame: &[[f64; 4]; 4],
    held: Option<&Held>,
    stock: Option<&[(String, Body)]>,
    cancel: &dyn Fn() -> bool,
) -> FixtureKeepout {
    let now = files.is_none().then(|| files_now(setup, folder)).flatten();
    let files = files.or(now.as_ref());
    let key = fixture_keepout_key_from(setup, folder.zip(files), stock_box, wcs_to_frame);
    let design: Vec<_> = design.iter().filter(|(name, _)| setup.fixture_bodies.contains(name)).cloned().collect();
    let asked = Asked { key, design, held: held.cloned(), stock: stock.map(<[_]>::to_vec) };
    if let Some(read) = kept(&asked) {
        return read;
    }
    let read = read_keepout(setup, &asked.design, (Library { folder, files }, stock_box), wcs_to_frame, held, stock, cancel);
    // One read part way, or with a fixture that couldn't be, is looked at again.
    if read.unchecked.is_empty() && !cancel() {
        keep(asked, &read);
    }
    read
}

/// How many readings are kept: a few setups' fixtures, each as Generate and the check read them.
const KEPT: usize = 32;
/// The fixtures read lately, newest last: every toolpath of a setup keeps out of the same ones, and
/// reading four vises takes seconds.
static READ: Mutex<Vec<(Asked, FixtureKeepout)>> = Mutex::new(Vec::new());

/// Everything a reading was made from.
struct Asked {
    /// [`fixture_keepout_key`]: the setup, the library and its files, and the frame.
    key: String,
    /// The design's own fixture bodies.
    design: Vec<(String, Body)>,
    held: Option<Held>,
    stock: Option<Vec<(String, Body)>>,
}

impl Asked {
    fn is(&self, other: &Self) -> bool {
        let bodies =
            |a: &[(String, Body)], b: &[(String, Body)]| a.len() == b.len() && a.iter().zip(b).all(|((n, a), (m, b))| n == m && same_part(a, b));
        self.key == other.key
            && bodies(&self.design, &other.design)
            && match (&self.held, &other.held) {
                (None, None) => true,
                (Some(a), Some(b)) => a.finished == b.finished && bodies(&a.bodies, &b.bodies),
                _ => false,
            }
            && match (&self.stock, &other.stock) {
                (None, None) => true,
                (Some(a), Some(b)) => bodies(a, b),
                _ => false,
            }
    }
}

/// The fixtures as they were read for the same setup before.
fn kept(asked: &Asked) -> Option<FixtureKeepout> {
    READ.lock().ok()?.iter().rev().find(|(was, _)| was.is(asked)).map(|(_, read)| read.clone())
}

fn keep(asked: Asked, read: &FixtureKeepout) {
    // A poisoned lock only means nothing is kept this time.
    if let Ok(mut all) = READ.lock() {
        all.retain(|(was, _)| !was.is(&asked));
        all.push((asked, read.clone()));
        let over = all.len().saturating_sub(KEPT);
        all.drain(..over);
    }
}

/// Lets go of every reading: a design was closed, whose bodies they hold, or the computer is nearly
/// out of memory. The next toolpath reads its fixtures again.
pub(crate) fn let_go() {
    if let Ok(mut all) = READ.lock() {
        all.clear();
    }
}

fn read_keepout(
    setup: &Setup,
    design: &[(String, Body)],
    (Library { folder, files }, stock_box): (Library<'_>, Option<StockBox>),
    wcs_to_frame: &[[f64; 4]; 4],
    held: Option<&Held>,
    stock: Option<&[(String, Body)]>,
    cancel: &dyn Fn() -> bool,
) -> FixtureKeepout {
    let began = web_time::Instant::now();
    let mut out = FixtureKeepout { modelled: !setup.workholding.is_empty() || !setup.fixture_bodies.is_empty(), ..FixtureKeepout::default() };
    // Looked at straight down. At an angle nothing of a body stands level, so it is one box.
    let upright = wcs_to_frame[2][0].abs() < 1e-9 && wcs_to_frame[2][1].abs() < 1e-9 && wcs_to_frame[2][2] > 0.0;
    let stepped = |moved: &Body, whole: Corners| {
        if upright { manufacture_fixture_steps::body_boxes(moved, whole) } else { vec![whole] }
    };
    match solids_to_keep_off(setup, (folder, files), stock_box, cancel) {
        Ok(solids) => {
            out.unchecked.extend(solids.unchecked.iter().map(|u| (u.fixture.clone(), u.reason.clone())));
            out.doubted.extend(solids.findings.iter().filter_map(|f| match f {
                SetupFinding::PlaceGuessed { fixture } => Some((fixture.clone(), PLACE_GUESSED.to_string())),
                _ => None,
            }));
            out.doubted.extend(solids.as_drawn.iter().map(|u| (u.fixture.clone(), u.reason.clone())));
            if let Some(bodies) = stock {
                let inside = stock_inside(setup, &solids, bodies, cancel);
                // Where a guess or old numbers put it says nothing more about the stock.
                let guessed: Vec<String> = out.doubted.iter().map(|(fixture, _)| fixture.clone()).collect();
                let sure = inside.iter().filter(|(fixture, _)| !guessed.contains(fixture));
                out.doubted.extend(sure.map(|(fixture, body)| (fixture.clone(), stock_in(body))));
            }
            let took = format!("fixtures read and placed: {} bodies", solids.solids.len());
            solidcraft_cam_surface::stage_times::print(&took, began.elapsed().as_secs_f64());
            let mut failed: Vec<String> = Vec::new();
            let pockets = held.filter(|_| upright).map(|h| pockets(&solids, setup, h, cancel)).unwrap_or_default();
            // A vise has dozens of bodies, each read by itself, so they are read on every core.
            // `cancel` answers on this thread alone: it is asked here all the while and handed on.
            let stopped = AtomicBool::new(cancel());
            let boxes_of = |i: usize| {
                let Some(s) = solids.solids.get(i) else { return Ok(Err(String::new())) };
                let jaw = setup.workholding.iter().any(|u| u.use_id() == s.fixture && jaw_of(u, &s.body).is_some());
                Ok::<_, std::convert::Infallible>(moved_with_box(&s.solid, wcs_to_frame).map(|(moved, whole)| {
                    if jaw { manufacture_fixture_steps::boxes(&moved, whole, &|| stopped.load(Ordering::Relaxed)) } else { stepped(&moved, whole) }
                }))
            };
            let Ok(read) = solidcraft_cam_par::try_map_polled(solids.solids.len(), boxes_of, &mut || {
                stopped.fetch_or(cancel(), Ordering::Relaxed);
            });
            for (s, read) in solids.solids.iter().zip(read) {
                if failed.contains(&s.fixture) {
                    continue;
                }
                match read {
                    Ok(boxes) => {
                        let piece = piece_of(setup, &s.fixture, Some(&s.body));
                        let cut = pockets.iter().find(|p| p.fixture == s.fixture && p.jaw == s.body);
                        let cut = cut.and_then(|p| {
                            p.bodies.iter().map(|b| solidcraft_kernel::transform_matrix(b, *wcs_to_frame)).collect::<Result<Vec<_>, _>>().ok()
                        });
                        for (min, max) in boxes {
                            let jaw = KeepoutBox { fixture: s.fixture.clone(), piece: piece.clone(), min, max };
                            out.pockets.extend(cut.clone().map(|bodies| JawPocket { jaw: jaw.clone(), bodies }));
                            out.boxes.push(jaw);
                        }
                    }
                    Err(e) => {
                        // A fixture is checked whole or not at all.
                        out.boxes.retain(|b| b.fixture != s.fixture);
                        out.unchecked.push((s.fixture.clone(), format!("its body {:?} can't be measured: {e}", s.body)));
                        failed.push(s.fixture.clone());
                    }
                }
            }
            for p in &solids.parallels {
                if failed.contains(&p.fixture) {
                    continue;
                }
                let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
                let boxed = solidcraft_kernel::box_solid(v(p.min), v(p.max)).map_err(|e| e.to_string()).and_then(|b| box_of(&b, wcs_to_frame));
                match boxed {
                    Ok((min, max)) => out.boxes.push(KeepoutBox { fixture: p.fixture.clone(), piece: piece_of(setup, &p.fixture, None), min, max }),
                    Err(e) => {
                        out.boxes.retain(|b| b.fixture != p.fixture);
                        out.unchecked.push((p.fixture.clone(), format!("its parallels can't be measured: {e}")));
                        failed.push(p.fixture.clone());
                    }
                }
            }
        }
        Err(why) => {
            for u in &setup.workholding {
                out.unchecked.push((u.use_id().to_string(), format!("the fixtures could not be placed: {why}")));
            }
        }
    }
    // What is not kept off has its own reason, and no place to doubt.
    let unread = &out.unchecked;
    out.doubted.retain(|(name, _)| !unread.iter().any(|(n, _)| n == name));
    let design_to_frame = then(&design_to_wcs(&setup.wcs), wcs_to_frame);
    for name in &setup.fixture_bodies {
        let found = design.iter().find(|(n, _)| n == name);
        let boxed = match found {
            None => Err("the design has no body of that name".to_string()),
            Some(_) if cancel() => Err("the check was cancelled".to_string()),
            Some((_, body)) => moved_with_box(body, &design_to_frame),
        };
        match boxed {
            Ok((moved, whole)) => {
                let boxes = stepped(&moved, whole);
                out.boxes.extend(boxes.into_iter().map(|(min, max)| KeepoutBox { fixture: name.clone(), piece: name.clone(), min, max }));
            }
            Err(e) => out.unchecked.push((name.clone(), e)),
        }
    }
    let took = format!("fixtures kept clear of: {} boxes", out.boxes.len());
    solidcraft_cam_surface::stage_times::print(&took, began.elapsed().as_secs_f64());
    out
}

impl FixtureKeepout {
    /// As `op` of `setup` keeps out of them: its avoid distances (its own, else its setup's,
    /// else .100"), and without the fixtures it ignores ([`Self::ignoring`]).
    pub fn for_operation(self, setup: &Setup, op: &Operation) -> (Self, Vec<Finding>) {
        self.ignoring(FixtureAvoid::of(setup.fixture_avoid, op.fixture_avoid), &op.fixtures_ignored)
    }

    /// Takes `avoid` and leaves out the fixtures named in `ignored` (`Operation::fixtures_ignored`,
    /// by use id or body name), boxes and unchecked alike. Each fixture left out is one
    /// [`FindingKind::Note`], so the toolpath never passes for clear of it: at the top of its
    /// first box, or at the frame's zero when it was not read. A name the setup lacks says nothing.
    pub fn ignoring(mut self, avoid: FixtureAvoid, ignored: &[String]) -> (Self, Vec<Finding>) {
        self.avoid = avoid;
        let mut notes = Vec::new();
        for name in ignored {
            let first = self.boxes.iter().find(|b| &b.fixture == name);
            let known = first.is_some() || self.unchecked.iter().any(|(n, _)| n == name);
            if !known {
                continue;
            }
            let at = first.map_or([0.0; 3], |b| [(b.min[0] + b.max[0]) / 2.0, (b.min[1] + b.max[1]) / 2.0, b.max[2]]);
            // A Note's braces stand for its lengths; a name keeps none.
            let shown: String = name
                .chars()
                .map(|c| match c {
                    '{' => '(',
                    '}' => ')',
                    c => c,
                })
                .collect();
            notes.push(Finding {
                at,
                kind: FindingKind::Note {
                    text: format!("Fixture {shown} is ignored by this toolpath: the tool is not kept clear of it."),
                    lengths: Vec::new(),
                },
            });
            let out = self.ignored.get_or_insert_with(|| Box::new(FixtureKeepout { modelled: true, avoid, ..FixtureKeepout::default() }));
            out.boxes.extend(self.boxes.extract_if(.., |b| &b.fixture == name));
            out.unchecked.extend(self.unchecked.extract_if(.., |(n, _)| n == name));
            out.doubted.extend(self.doubted.extract_if(.., |(n, _)| n == name));
        }
        (self, notes)
    }

    /// The fixture material anywhere in the heights `low..=high`, seen along the frame's Z: one
    /// rectangle per body, or step of one, that reaches into the band, widened by `tol`, with its
    /// fixture. A soft jaw read as it is cut is that rectangle less its pockets.
    pub fn section(&self, low: f64, high: f64, tol: f64) -> Vec<(String, Region2)> {
        let tol = if tol.is_finite() && tol > 0.0 { tol } else { 0.0 };
        self.boxes
            .iter()
            .filter(|b| b.min[2] <= high && b.max[2] >= low)
            .flat_map(|b| {
                let (x0, y0, x1, y1) = (b.min[0] - tol, b.min[1] - tol, b.max[0] + tol, b.max[1] + tol);
                let corners = [Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)];
                let segs = (0..4).map(|i| Seg2::Line { a: corners[i], b: corners[(i + 1) % 4] }).collect();
                let whole = Region2 { outer: Loop2 { segs }, holes: Vec::new() };
                let cut = self.pockets.iter().find(|p| p.jaw == *b).and_then(|p| p.cut_from(&whole, low, tol));
                cut.unwrap_or_else(|| vec![whole]).into_iter().map(|r| (b.fixture.clone(), r))
            })
            .collect()
    }

    /// Leaves out every fixture no part of which stands within `reach` (mm) of where `moves` go,
    /// seen along the frame's Z: a tool no wider than that can't come to it at any height. An idle
    /// vise beside the part was sectioned and grown at every level of every toolpath, for nothing
    /// (three of them took a setup's check from 2 to 52 s, 2026-12-26).
    pub(crate) fn near(&mut self, moves: &[Move], reach: f64) {
        let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        let mut add = |x: f64, y: f64, by: f64| {
            low = [low[0].min(x - by), low[1].min(y - by)];
            high = [high[0].max(x + by), high[1].max(y + by)];
        };
        for m in moves {
            add(m.to[0], m.to[1], reach);
            if let MoveKind::Arc { center, .. } = m.kind {
                let round = (0..3).map(|i| m.to[i] - center[i]).fold(0.0, f64::det_hypot);
                add(center[0], center[1], reach + round);
            }
        }
        // (What can't be told of a move or a box keeps the fixture.)
        let apart = |b: &KeepoutBox| (0..2).any(|i| b.max[i] < low[i] || b.min[i] > high[i]);
        let met: std::collections::BTreeSet<String> = self.boxes.iter().filter(|b| !apart(b)).map(|b| b.fixture.clone()).collect();
        self.boxes.retain(|b| met.contains(&b.fixture));
        self.pockets.retain(|p| met.contains(&p.jaw.fixture));
    }

    /// Whether every fixture, the ones left out too, was read and stands where the setup says for sure.
    pub(crate) fn places_known(&self) -> bool {
        self.unchecked.is_empty() && self.doubted.is_empty() && self.ignored.as_ref().is_none_or(|i| i.places_known())
    }

    /// The boxes of the fixture named `name`, left out or not.
    pub(crate) fn boxes_of(&self, name: &str) -> Vec<Corners> {
        let own = self.boxes.iter().filter(|b| b.fixture == name).map(|b| (b.min, b.max));
        own.chain(self.ignored.iter().flat_map(|i| i.boxes_of(name))).collect()
    }

    /// The highest fixture point, if any fixture was read.
    pub fn top(&self) -> Option<f64> {
        self.boxes.iter().map(|b| b.max[2]).reduce(f64::max)
    }

    /// The box all of them stand in, if any fixture was read.
    pub fn extent(&self) -> Option<(Vec3, Vec3)> {
        let of = |[x, y, z]: [f64; 3]| Vec3::new(x, y, z);
        self.boxes.iter().map(|b| (of(b.min), of(b.max))).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// Every checked fixture's name, once, in the setup's order.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for b in &self.boxes {
            if !names.contains(&b.fixture) {
                names.push(b.fixture.clone());
            }
        }
        names
    }
}

/// What a 2.5D strategy reads to keep out of the fixtures (`cam_toolpath::fixtures`). Never
/// refuses: a fixture that could not be read is in `unchecked`, and becomes a warning.
impl solidcraft_cam_toolpath::fixtures::Fixtures for FixtureKeepout {
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<(String, Region2)>, String> {
        Ok(FixtureKeepout::section(self, low, high, tol))
    }

    fn top(&self) -> Option<f64> {
        FixtureKeepout::top(self)
    }

    fn unchecked(&self) -> Vec<(String, String)> {
        self.unchecked.iter().chain(&self.doubted).cloned().collect()
    }

    fn names(&self) -> Vec<String> {
        FixtureKeepout::names(self)
    }

    fn avoid(&self) -> FixtureAvoid {
        self.avoid
    }

    fn top_near(&self, name: &str, at: Vec2, reach: f64) -> Option<f64> {
        let slack = solidcraft_cam_toolpath::fixtures::FIXTURE_SECTION_TOL * 2.0;
        self.boxes.iter().filter(|b| b.fixture == name && b.reached(at, reach + slack)).map(|b| b.max[2]).reduce(f64::max)
    }

    fn piece(&self, name: &str, at: Vec2, reach: f64, low: f64, high: f64) -> Option<String> {
        let slack = solidcraft_cam_toolpath::fixtures::FIXTURE_SECTION_TOL * 2.0;
        let near = |b: &&KeepoutBox| b.fixture == name && b.reached(at, reach + slack) && b.min[2] <= high + slack && b.max[2] >= low - slack;
        // The highest is the one met first on the way down.
        self.boxes.iter().filter(near).max_by(|a, b| a.max[2].total_cmp(&b.max[2])).map(|b| b.piece.clone())
    }

    fn ignored(&self) -> Option<&dyn solidcraft_cam_toolpath::fixtures::Fixtures> {
        self.ignored.as_deref().map(|f| f as _)
    }
}

/// A key for everything [`fixture_keepout`] reads apart from the design's bodies: the setup's
/// workholding, fixture body names and zero (WCS), the stock box the library fixtures are placed
/// on, the operation's frame, whether the library still has each fixture as the setup does, and the
/// content of each model file, a fitted jaw set's own included. A design body's change is the caller's (the toolpath
/// key covers the design). It changes whenever the answer could (and sometimes when it would
/// not): an edited or removed library entry, a model swapped on disk, a folder set or cleared. A
/// toolpath made under another key is out of date.
pub fn fixture_keepout_key(setup: &Setup, folder: Option<&Path>, stock_box: Option<StockBox>, wcs_to_frame: &[[f64; 4]; 4]) -> String {
    fixture_keepout_key_from(setup, folder.zip(files_now(setup, folder).as_ref()), stock_box, wcs_to_frame)
}

/// What the files of `setup`'s fixtures in `folder` hold, read now; none without a fixture.
fn files_now(setup: &Setup, folder: Option<&Path>) -> Option<Stamps> {
    let models = setup.workholding.iter().flat_map(models_of);
    folder.filter(|_| !setup.workholding.is_empty()).map(|f| Stamps::read(f, models))
}

/// The model files the fixtures of `setup` are read from: each one's own, and that of a jaw set that
/// is on (one can have a file of its own; Verify Vera, 2026-12-23). Which set is on is the
/// placement's to say; when it can't, every set the fixture has counts.
pub(crate) fn models_used(setup: &Setup, stock_box: Option<StockBox>) -> Vec<&ModelRef> {
    let own_file = |u: &FixtureUse| u.def.jaw_sets.iter().any(|j| j.model.is_some());
    let placed = setup.workholding.iter().any(own_file).then(|| solidcraft_cam_fixture::place_setup(setup, stock_box).ok()).flatten();
    let mut used = Vec::new();
    for u in &setup.workholding {
        used.push(&u.def.model);
        used.extend(u.def.jaw_sets.iter().filter_map(|j| j.model.as_ref()).filter(|m| {
            let on = |p: &solidcraft_cam_fixture::Placement| p.bodies.iter().any(|b| b.fixture == u.use_id() && b.model.as_ref() == Some(*m));
            placed.as_ref().is_none_or(on)
        }));
    }
    used
}

/// [`fixture_keepout_key`] with the folder's files as already read.
pub(crate) fn fixture_keepout_key_from(
    setup: &Setup,
    files: Option<(&Path, &Stamps)>,
    stock_box: Option<StockBox>,
    wcs_to_frame: &[[f64; 4]; 4],
) -> String {
    let mut text = super::manufacture_fixture_piece::uses_text(&setup.workholding);
    text.extend(serde_json::to_vec(&setup.fixture_bodies).unwrap_or_default());
    text.extend(serde_json::to_vec(&setup.wcs).unwrap_or_default());
    // A vise that holds a copy of the part stands closed on it, not as its own numbers say.
    for copy in super::manufacture_fixture_solids::copy_vises(setup) {
        text.extend(format!("copy {copy};").as_bytes());
    }
    // The fixtures are placed around the stock: a box stock that changes size or gains a tenon
    // moves them (Verify Vera, #340 condition 3).
    text.extend(serde_json::to_vec(&setup.stock).unwrap_or_default());
    // Debug prints every f64 exactly (shortest round-trip form).
    text.extend(format!("{stock_box:?}{wcs_to_frame:?}").as_bytes());
    if let Some((_, stamps)) = files.filter(|_| !setup.workholding.is_empty()) {
        // What the library says of these fixtures now, not the whole of it nor where it is: with the
        // folder out of reach, and at another PC, a toolpath made here is as current.
        for u in &setup.workholding {
            let says = stamps.fixtures.as_deref().and_then(|library| library_says(library, &setup.workholding, u));
            text.extend(format!("{says:?}").as_bytes());
        }
        for m in models_used(setup, stock_box) {
            text.extend(stamps.model(&m.path).as_bytes());
        }
    }
    sha256_hex(&text)
}

#[cfg(test)]
#[path = "manufacture_fixture_keepout_tests.rs"]
mod tests;
