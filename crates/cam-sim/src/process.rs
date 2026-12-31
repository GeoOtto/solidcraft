//! In-process stock: the stock as it stands before and after every operation of every setup,
//! carried from one setup into the next (a flip, a 3+2 setup) through the design's frame.
//!
//! Each setup starts from its own [`Stock`]: a box or cylinder in its WCS, a body of the design
//! (any [`Obstacle`], sampled into dexels), or [`Stock::FromSetup`], what an earlier setup left.
//! A stock keeps the frame it was made in; a later setup's toolpaths are moved into that frame
//! (toolpath frame → WCS → design → stock), so a flipped part is cut from below and a 3+2
//! toolpath along its tilted axis, without resampling the stock.
//!
//! [`StockView`] reads a stock in any frame (a setup's WCS or a work plane): what a toolpath
//! strategy needs to skip air and machine only what is left. Its sections are a superset of the
//! model's material, so a strategy that trusts them never misses stock the model holds.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::{Move, MoveKind, Setup, Stock, Tool, Toolpath, Wcs};
use solidcraft_math::prelude::*;
use solidcraft_math::{Loop2, Region2, Rigid3, Seg2, Vec2, Vec3, Vec3Geom};

use crate::SimError;
use crate::cutter::{Cutter, SpindleRing, ToolPart};
use crate::head::{Head, SpindleLow, SpindleShape};
use crate::motion::{Span, spans_through};
use crate::obstacle::Obstacle;
use crate::sim::{Asked, Erosion, PartCheckOptions, SimEvent, SimOptions, SimReport, simulate_asked};
use crate::stock::{DexelStock, First, MAX_COLUMNS, StockMesh};

/// A setup's WCS as a motion from WCS coordinates to the design's.
///
/// # Errors
/// [`SimError::Option`] when its X and Z are not unit vectors square to each other.
pub fn wcs_frame(wcs: &Wcs) -> Result<Rigid3, SimError> {
    let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    let (o, x, z) = (v(wcs.origin), v(wcs.x_axis), v(wcs.z_axis));
    Rigid3::frame(o, x, z.cross(x))
        .ok_or_else(|| SimError::Option { name: "wcs", why: format!("its X {x:?} and Z {z:?} are not unit vectors square to each other") })
}

/// A toolpath's own frame (its work plane, else its setup's WCS) as a motion to the design's.
///
/// # Errors
/// As [`wcs_frame`], or a work plane whose axes are not square.
pub fn toolpath_frame(wcs: &Wcs, toolpath: &Toolpath) -> Result<Rigid3, SimError> {
    plane_frame(wcs, toolpath.work_plane)
}

/// The frame of a work plane given in `wcs` (origin, X, Z; `None`: the WCS itself) as a motion to
/// the design's: what [`toolpath_frame`] reads from a toolpath, for an operation before it has one.
///
/// # Errors
/// As [`toolpath_frame`].
pub fn plane_frame(wcs: &Wcs, work_plane: Option<([f64; 3], [f64; 3], [f64; 3])>) -> Result<Rigid3, SimError> {
    let to_design = wcs_frame(wcs)?;
    let Some((o, x, z)) = work_plane else { return Ok(to_design) };
    let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    let (o, x, z) = (v(o), v(x), v(z));
    let plane = Rigid3::frame(o, x, z.cross(x))
        .ok_or_else(|| SimError::Option { name: "work_plane", why: format!("its X {x:?} and Z {z:?} are not unit vectors square to each other") })?;
    Ok(plane.then(&to_design))
}

/// A stock and the frame it was made in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InProcessStock {
    /// The material, in the stock's own frame.
    pub dexels: DexelStock,
    /// The stock's frame as a motion to the design's.
    pub frame: Rigid3,
}

impl InProcessStock {
    /// Its material and frame, exactly, as one number: two stocks that differ in any column give
    /// different numbers (but for a 64-bit hash's chance).
    #[must_use]
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::hash::DefaultHasher::new();
        self.dexels.fingerprint().hash(&mut h);
        format!("{:?}", self.frame).hash(&mut h);
        h.finish()
    }

    /// A display mesh in the design's coordinates.
    #[must_use]
    pub fn mesh(&self) -> StockMesh {
        self.dexels.mesh().moved(&self.frame)
    }

    /// The material's volume, mm³.
    #[must_use]
    pub fn volume(&self) -> f64 {
        self.dexels.volume()
    }

    /// A box in the design's coordinates that holds the material: [`DexelStock::bounds`]'s
    /// corners moved into the design; `None` when nothing is left.
    #[must_use]
    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let (lo, hi) = self.dexels.bounds()?;
        let mut min = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
        let mut max = Vec3::new(f64::NEG_INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for k in 0..8 {
            let c = Vec3::new(if k & 1 == 0 { lo.x } else { hi.x }, if k & 2 == 0 { lo.y } else { hi.y }, if k & 4 == 0 { lo.z } else { hi.z });
            let q = self.frame.point(c);
            min = Vec3::new(min.x.min(q.x), min.y.min(q.y), min.z.min(q.z));
            max = Vec3::new(max.x.max(q.x), max.y.max(q.y), max.z.max(q.z));
        }
        Some((min, max))
    }

    /// The material as a closed mesh in the design's coordinates ([`DexelStock::solid_mesh`]).
    ///
    /// # Errors
    /// As [`DexelStock::solid_mesh`].
    pub fn solid_mesh(&self, max_triangles: usize) -> Result<crate::ClosedMesh, SimError> {
        Ok(self.dexels.solid_mesh(max_triangles)?.moved(&self.frame))
    }

    /// The material as a picture in the design's coordinates ([`DexelStock::picture`]).
    ///
    /// # Errors
    /// As [`DexelStock::solid_mesh`].
    pub fn picture(&self, max_triangles: usize) -> Result<crate::StockPicture, SimError> {
        Ok(self.dexels.picture(max_triangles)?.moved(&self.frame))
    }

    /// How a solid (in the design's coordinates) made of this stock compares with it
    /// ([`DexelStock::against`]).
    ///
    /// # Errors
    /// As [`DexelStock::against`].
    pub fn against(&self, solid: &(dyn Obstacle + Sync), cancel: &dyn Fn() -> bool) -> Result<Option<crate::Against>, SimError> {
        self.dexels.against(solid, &self.frame, cancel)
    }

    /// This stock without the skins that only shrinking the flutes left in it
    /// ([`DexelStock::without_what_is_far_from`]): it was grown by `grow` ([`ProcessOptions::grow`]),
    /// and `held` is the same stock as a [`StockModel::Conservative`] copy, which holds all of the
    /// real material and has floors and flute tops where they are for an end mill standing along Z.
    /// Stays as it is when the two were made in different frames.
    #[must_use]
    pub fn without_skins(mut self, held: &InProcessStock, grow: f64) -> InProcessStock {
        if self.frame == held.frame {
            // A column of either stands for its whole square: half a square's diagonal for each,
            // of which the growth has one.
            self.dexels = self.dexels.without_what_is_far_from(&held.dexels, grow + held.dexels.cell());
        }
        self
    }

    /// The closed mesh to make a solid body of: the material joined wherever it only touched itself
    /// ([`DexelStock::joined_where_it_touches`]), in the design's coordinates.
    ///
    /// # Errors
    /// As [`DexelStock::solid_mesh`].
    pub fn body_mesh(&self, max_triangles: usize) -> Result<crate::ClosedMesh, SimError> {
        Ok(self.dexels.joined_where_it_touches().solid_mesh(max_triangles)?.moved(&self.frame))
    }

    /// The stock read in another frame, given as a motion from it to the design's (a
    /// [`toolpath_frame`] or a [`wcs_frame`]).
    #[must_use]
    pub fn view(&self, frame: &Rigid3) -> StockView<'_> {
        StockView { stock: &self.dexels, to_stock: frame.then(&self.frame.inverse()) }
    }
}

/// One operation's toolpath and tool, in the order the operations run.
#[derive(Clone, Copy, Debug)]
pub struct OperationRun<'a> {
    pub toolpath: &'a Toolpath,
    pub tool: &'a Tool,
}

/// One setup and its operations' toolpaths, in the order the setups run.
#[derive(Clone, Debug)]
pub struct SetupRun<'a> {
    pub setup: &'a Setup,
    pub operations: Vec<OperationRun<'a>>,
}

/// How [`run`] models the stock.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProcessOptions {
    /// The dexel grid, mm; `None` picks one giving about [`AUTO_COLUMNS`] columns for each new
    /// stock (never finer than 0.1 mm).
    pub cell: Option<f64>,
    /// How each operation is simulated.
    pub sim: SimOptions,
    /// Which copy of the stock is built.
    #[serde(default)]
    pub model: StockModel,
    /// Grows the copy by this much all round, mm (0 by default): start stocks are made this
    /// much bigger, saw cuts are made this much further out, and every cut is made with the
    /// flutes shrunk by it on top of the model's own erosion. For a copy that must hold all the
    /// real material with room to spare, such as a stock turned into a solid body
    /// ([`snapshot_growth`]).
    #[serde(default)]
    pub grow: f64,
    /// The spindle of each setup's machine (setup id): checked over the tool, against the stock as
    /// it is cut, in the setups named here.
    #[serde(default)]
    pub spindles: BTreeMap<String, SpindleShape>,
}

/// The growth ([`ProcessOptions::grow`]) for a stock that becomes a solid body fitted within
/// `fit` mm of its mesh: half a cell's diagonal across (how far a point can be from its column's
/// centre line), plus `fit`, plus a hundredth of a cell (how far a body stock's interval ends can
/// be from the body's surface, [`DexelStock::from_solid`]), plus a micron. Then the dexel solid
/// holds the real stock grown by `fit`, and a fit within `fit` of it still holds the real stock.
#[must_use]
pub fn snapshot_growth(cell: f64, fit: f64) -> f64 {
    std::f64::consts::SQRT_2 * cell / 2.0 + fit + cell / 100.0 + 1e-3
}

/// Which copy of the stock [`run`] builds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockModel {
    /// A column loses what the tool covers at its centre line: the closest picture of the stock,
    /// for display and the simulation's findings. A wall or fin thinner than a cell can be lost
    /// between two column centres.
    #[default]
    Centre,
    /// A column loses only what the tool covers across its whole cell: each cut is made with the
    /// flutes shrunk by half the cell's diagonal ([`conservative_erosion`]): across only for a
    /// flat or bull end mill or a face mill standing straight along Z (so floors stay exact), all round for
    /// every other cutter or tool axis. So no material the tool left is ever taken out, and a
    /// [`StockView`] of it holds all of the real material (its sections grown by half a cell,
    /// square, in a view straight down the stock's Z; by a cell and a half across and a cell
    /// along in a tilted view): this is the copy for decisions such as turning a feed into a
    /// rapid or staying down. It shows more stock than is there (see [`conservative_skin`]),
    /// and its findings are measured against that larger stock, so they can list contacts the
    /// centre copy does not.
    Conservative,
}

/// How far [`StockModel::Conservative`] shrinks the flutes: the half diagonal of a column's
/// square, cell/√2. A column's intervals are exact along Z, so covering its cell needs the tool
/// to cover only the square across: shrunk by a disk of that radius square to Z (flat and bull
/// end mills standing along Z, so floors stay exact), else by a ball of it (which holds the disk).
#[must_use]
pub fn conservative_erosion(cell: f64) -> f64 {
    std::f64::consts::FRAC_1_SQRT_2 * cell
}

/// How far a [`StockModel::Conservative`] stock's material can reach past the real material, mm
/// (with no `grow`; a grown run adds its growth to both). For a rest strategy that wants to know
/// how thick a leftover can be and still be only this skin.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConservativeSkin {
    /// Across the stock's Z, from a cut wall.
    pub across: f64,
    /// Along the stock's Z, over a cut floor. Under a flat or bull end mill or a face mill that stood along the
    /// stock's +Z for its whole toolpath the floors are exact and this part is 0 (the cut is made
    /// with the flutes shrunk across only); every other cut can leave this much.
    pub along: f64,
}

/// The [`ConservativeSkin`] of a Conservative stock of `cell`, read in a view straight down the
/// stock's Z (`straight_down`, turned about Z at most) or a tilted one. Straight down: a column
/// kept only when the shrunk tool missed its centre is within [`conservative_erosion`] of the
/// cut, and its cell reaches that much again at a corner, so √2·cell across; along Z the shrink
/// all round, cell/√2. A tilted view grows each cell by a cell more across and a cell along, so
/// cell/√2 + 1.5·√2·cell across and cell/√2 + cell along. A sampled cut (a tilted tool, an arc)
/// can add the small gap between two poses half a cell apart.
#[must_use]
pub fn conservative_skin(cell: f64, straight_down: bool) -> ConservativeSkin {
    let d = conservative_erosion(cell);
    if straight_down {
        ConservativeSkin { across: std::f64::consts::SQRT_2 * cell, along: d }
    } else {
        ConservativeSkin { across: d + 1.5 * std::f64::consts::SQRT_2 * cell, along: d + cell }
    }
}

/// The columns an automatic grid aims for.
pub const AUTO_COLUMNS: f64 = 250_000.0;

/// What one operation left.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OperationStock {
    /// The operation's id (its toolpath's `operation`).
    pub operation: String,
    /// The stock after it (as cut so far when the simulation failed).
    pub after: InProcessStock,
    /// The simulation's findings, or why it could not run.
    pub report: Result<SimReport, String>,
}

/// One setup's stock: where it started and what each operation left.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetupStock {
    pub setup: String,
    pub start: InProcessStock,
    pub operations: Vec<OperationStock>,
}

impl SetupStock {
    /// The stock at the end of the setup.
    #[must_use]
    pub fn end(&self) -> &InProcessStock {
        self.operations.last().map_or(&self.start, |o| &o.after)
    }
}

/// A setup [`run`] could not simulate, and why in plain words.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetupNotRun {
    pub setup: String,
    pub why: String,
}

/// The in-process stock of a whole job.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProcessStock {
    pub setups: Vec<SetupStock>,
    /// False when the run was cancelled: the setups and operations listed are those finished.
    pub complete: bool,
    /// Setups whose stock could not be made, in the order they run: none of their operations was
    /// simulated, so each must be shown as a problem, never as clear. The run went on past them
    /// (a later setup whose stock comes from one of them is listed here too).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_run: Vec<SetupNotRun>,
}

impl ProcessStock {
    fn setup(&self, setup: &str) -> Option<&SetupStock> {
        self.setups.iter().find(|s| s.setup == setup)
    }

    /// The stock before an operation runs (what the operation before it left, or its setup's
    /// start).
    #[must_use]
    pub fn before(&self, setup: &str, operation: &str) -> Option<&InProcessStock> {
        let s = self.setup(setup)?;
        let k = s.operations.iter().position(|o| o.operation == operation)?;
        Some(match k.checked_sub(1).and_then(|p| s.operations.get(p)) {
            Some(prev) => &prev.after,
            None => &s.start,
        })
    }

    /// The stock after an operation.
    #[must_use]
    pub fn after(&self, setup: &str, operation: &str) -> Option<&InProcessStock> {
        self.operation(setup, operation).map(|o| &o.after)
    }

    /// An operation's record (its stock after and its simulation report).
    #[must_use]
    pub fn operation(&self, setup: &str, operation: &str) -> Option<&OperationStock> {
        self.setup(setup)?.operations.iter().find(|o| o.operation == operation)
    }

    /// The stock at a setup's start.
    #[must_use]
    pub fn start(&self, setup: &str) -> Option<&InProcessStock> {
        self.setup(setup).map(|s| &s.start)
    }

    /// The stock at a setup's end.
    #[must_use]
    pub fn after_setup(&self, setup: &str) -> Option<&InProcessStock> {
        self.setup(setup).map(SetupStock::end)
    }
}

/// One operation of a [`ProcessEnds`]: its simulation's report (no stock).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OperationEnd {
    pub operation: String,
    /// The simulation's findings, or why it could not run.
    pub report: Result<SimReport, String>,
}

/// One setup of a [`ProcessEnds`]: its stock at the end (as far as the run went) and its
/// operations' reports, in order.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetupEnd {
    pub setup: String,
    pub end: InProcessStock,
    /// The box its first stock was in (least and greatest corner), in `end`'s frame.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<(Vec3, Vec3)>,
    pub operations: Vec<OperationEnd>,
}

/// A job's in-process stock kept light: each setup's stock at its end, and every operation's
/// report ([`run_ends`], [`run_from`]).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ProcessEnds {
    pub setups: Vec<SetupEnd>,
    /// False when the run was cancelled: the setups and operations listed are those finished,
    /// and the last setup's `end` is its stock after the last operation listed.
    pub complete: bool,
    /// The run was stopped inside a toolpath: the last setup's `end` is then the stock it began
    /// with, whatever operations are listed, and [`run_from`] can't go on from it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped_inside: bool,
    /// As [`ProcessStock::not_run`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub not_run: Vec<SetupNotRun>,
}

impl ProcessEnds {
    /// The stock at a setup's end.
    #[must_use]
    pub fn after_setup(&self, setup: &str) -> Option<&InProcessStock> {
        self.setups.iter().find(|s| s.setup == setup).map(|s| &s.end)
    }

    /// An operation's report.
    #[must_use]
    pub fn operation(&self, setup: &str, operation: &str) -> Option<&OperationEnd> {
        self.setups.iter().find(|s| s.setup == setup)?.operations.iter().find(|o| o.operation == operation)
    }
}

/// Whether `a` and `b` cut the same and are checked the same: a run of one leaves the stock and
/// gives the report the other's would, so either's may stand for both.
///
/// Only what no run reads may differ: feeds, the spindle speed, the coolant and the notes. The
/// profile posted for the control's own compensation is not cut, but a run lists it as left out
/// where it doesn't fit the moves. Each field is named, so a new one does not compile until it is
/// decided here; one a run might read is compared.
#[must_use]
pub fn same_cut(a: &Toolpath, b: &Toolpath) -> bool {
    let Toolpath { operation, tool, spindle_rpm: _, coolant: _, work_plane, moves, findings: _, control_profile } = a;
    let same_profile = match (control_profile, &b.control_profile) {
        (Some(a), Some(b)) => same_moves(a, b),
        (a, b) => a.is_none() && b.is_none(),
    };
    *operation == b.operation && *tool == b.tool && *work_plane == b.work_plane && same_moves(moves, &b.moves) && same_profile
}

/// [`same_cut`] of two lists of moves: as many, each the same but for its feed (a report points
/// at a move by its place, so the marks between the moves count too).
fn same_moves(a: &[Move], b: &[Move]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            let Move { kind, to, axis, feed: _, role } = a;
            *to == b.to && *axis == b.axis && *role == b.role && same_kind(kind, &b.kind)
        })
}

fn same_kind(a: &MoveKind, b: &MoveKind) -> bool {
    match (a, b) {
        (
            MoveKind::TextEngrave { content, height, angle, depth, retract, plunge_feed: _, sharp_corners, strokes },
            MoveKind::TextEngrave {
                content: content_b,
                height: height_b,
                angle: angle_b,
                depth: depth_b,
                retract: retract_b,
                plunge_feed: _,
                sharp_corners: sharp_corners_b,
                strokes: strokes_b,
            },
        ) => {
            content == content_b
                && height == height_b
                && angle == angle_b
                && depth == depth_b
                && retract == retract_b
                && sharp_corners == sharp_corners_b
                && same_moves(strokes, strokes_b)
        }
        // Every other kind whole, whatever a run reads of it.
        _ => a == b,
    }
}

/// The grid for a new stock covering `w × h` mm.
fn auto_cell(options: &ProcessOptions, w: f64, h: f64) -> Result<f64, SimError> {
    match options.cell {
        Some(c) => crate::positive("cell", c),
        None => Ok((w.abs() * h.abs() / AUTO_COLUMNS).sqrt().max(0.1)),
    }
}

/// A setup's starting stock, or `None` when `cancel` answered while a body was being read.
pub(crate) fn start_stock<'a>(
    setup: &Setup,
    earlier_end: &dyn Fn(&str) -> Option<&'a InProcessStock>,
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    options: &ProcessOptions,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<InProcessStock>, SimError> {
    start_stock_in(setup, earlier_end, bodies, options, None, cancel)
}

/// A piece of a stock across its X and Y, in its own frame: the lowest corner and the highest.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Window {
    lo: [f64; 2],
    hi: [f64; 2],
}

impl Window {
    fn area(&self) -> f64 {
        (self.hi[0] - self.lo[0]).max(0.0) * (self.hi[1] - self.lo[1]).max(0.0)
    }

    /// The smallest window over both.
    fn with(&self, o: &Window) -> Window {
        Window { lo: [self.lo[0].min(o.lo[0]), self.lo[1].min(o.lo[1])], hi: [self.hi[0].max(o.hi[0]), self.hi[1].max(o.hi[1])] }
    }

    /// What is in both, or `None` for nothing.
    fn within(&self, o: &Window) -> Option<Window> {
        let w = Window { lo: [self.lo[0].max(o.lo[0]), self.lo[1].max(o.lo[1])], hi: [self.hi[0].min(o.hi[0]), self.hi[1].min(o.hi[1])] };
        (w.lo[0] < w.hi[0] && w.lo[1] < w.hi[1]).then_some(w)
    }
}

/// `min..max` cut down across X and Y to a window: empty where the window misses it, which
/// [`DexelStock`] refuses.
fn cut_down(min: &mut [f64; 3], max: &mut [f64; 3], window: Option<&Window>) {
    let Some(w) = window else { return };
    for ((lo, hi), (a, b)) in min.iter_mut().zip(max.iter_mut()).zip(w.lo.iter().zip(&w.hi)) {
        *lo = lo.max(*a);
        *hi = hi.min(*b);
    }
}

/// [`start_stock`], of a [`Window`] of the stock alone (a stock from another setup is whole).
fn start_stock_in<'a>(
    setup: &Setup,
    earlier_end: &dyn Fn(&str) -> Option<&'a InProcessStock>,
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    options: &ProcessOptions,
    window: Option<&Window>,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<InProcessStock>, SimError> {
    let named = |why: String| SimError::Stock(format!("setup {}: {why}", setup.id));
    // A grid too fine for the stock stays "too much work", so a caller can try a larger cell.
    let named_err = |e: SimError| match e {
        SimError::TooMuchWork(why) => SimError::TooMuchWork(format!("setup {}: {why}", setup.id)),
        e => named(e.to_string()),
    };
    let frame = wcs_frame(&setup.wcs)?;
    let g = crate::finite("grow", options.grow)?.max(0.0);
    // A Conservative stock's columns hold all the material of their cells: a round stock or a
    // body is sampled at the column centres, so it is padded by the cell's half diagonal (and a
    // body by its sampling step too). A box and the saw cuts are whole cells already.
    let conservative = options.model == StockModel::Conservative;
    match &setup.stock {
        // A dovetail tenon is left as material (the conservative side, `cam_model::Tenon`).
        Stock::Box { min, max, .. } => {
            let cell = auto_cell(options, max[0] - min[0], max[1] - min[1])?;
            let (mut min, mut max) = (min.map(|v| v - g), max.map(|v| v + g));
            cut_down(&mut min, &mut max, window);
            Ok(Some(InProcessStock { dexels: DexelStock::boxed(min, max, cell).map_err(named_err)?, frame }))
        }
        Stock::Cylinder { center, radius, z_min, z_max } => {
            let cell = auto_cell(options, 2.0 * radius, 2.0 * radius)?;
            let pad = if conservative { conservative_erosion(cell) } else { 0.0 };
            let dexels =
                DexelStock::round_in(*center, radius + g, 0.0, z_min - g, z_max + g, cell, pad, window.map(|w| (w.lo, w.hi))).map_err(named_err)?;
            Ok(Some(InProcessStock { dexels, frame }))
        }
        Stock::Tube { center, outer_radius, inner_radius, z_min, z_max } => {
            let cell = auto_cell(options, 2.0 * outer_radius, 2.0 * outer_radius)?;
            let pad = if conservative { conservative_erosion(cell) } else { 0.0 };
            let inner = if inner_radius - g > 0.0 { inner_radius - g } else { 0.0 };
            let dexels = DexelStock::round_in(*center, outer_radius + g, inner, z_min - g, z_max + g, cell, pad, window.map(|w| (w.lo, w.hi)))
                .map_err(named_err)?;
            Ok(Some(InProcessStock { dexels, frame }))
        }
        stock @ Stock::Body { .. } => {
            let name = stock.solid_name().unwrap_or_default();
            let solid = bodies
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, s)| *s)
                .ok_or_else(|| named(format!("no solid was given for body {}", stock.bodies().join(", "))))?;
            // The body's box in the WCS: its design box's corners brought in, plus a margin.
            let (min, max) = box_in(&frame, solid);
            let cell = auto_cell(options, max.x - min.x, max.y - min.y)?;
            let m = Vec3::new(cell + g, cell + g, cell + g);
            let (min, max) = (min - m, max + m);
            let pad = padding(stock, options.model, cell);
            let (min, max) = (min - Vec3::new(pad, pad, pad), max + Vec3::new(pad, pad, pad));
            let grown = Grown(solid, g + pad);
            let (mut min, mut max) = ([min.x, min.y, min.z], [max.x, max.y, max.z]);
            cut_down(&mut min, &mut max, window);
            let dexels = DexelStock::from_solid(&grown, &frame, min, max, cell, cancel).map_err(named_err)?;
            Ok(dexels.map(|dexels| InProcessStock { dexels, frame }))
        }
        Stock::FromSetup { setup: earlier, cuts, .. } => {
            let mut stock =
                earlier_end(earlier).cloned().ok_or_else(|| named(format!("its stock comes from setup {earlier}, which does not run before it")))?;
            // Saw cuts by hand between the setups, given in design coordinates, made in the
            // earlier stock's own frame.
            let back = stock.frame.inverse();
            for c in cuts {
                let p = back.point(Vec3::new(c.point[0], c.point[1], c.point[2]));
                let n = back.vector(Vec3::new(c.normal[0], c.normal[1], c.normal[2]));
                // A grown copy saws `g` further into the offcut.
                let p = match n.normalized() {
                    Some(u) if g > 0.0 => p + u * g,
                    _ => p,
                };
                stock.dexels.saw_cut(p, n).map_err(named_err)?;
            }
            Ok(Some(stock))
        }
    }
}

/// The setup whose own stock `setup`'s comes from, itself for one with its own, and every saw cut
/// on the way; `None` where a setup between is not among `setups`.
fn first_setup<'a>(setups: &[SetupRun<'a>], setup: &'a Setup) -> Option<(&'a Setup, Vec<&'a solidcraft_cam_model::SawCut>)> {
    let mut at = setup;
    let mut sawn = Vec::new();
    // No more steps than there are setups: a chain that comes round on itself has no first one.
    for _ in 0..setups.len() {
        let Stock::FromSetup { setup: earlier, cuts, .. } = &at.stock else { break };
        sawn.extend(cuts);
        at = setups.iter().map(|s| s.setup).find(|s| s.id == *earlier)?;
    }
    Some((at, sawn))
}

/// [`first_certain`] was asked to stop.
struct Stopped;

/// What was certainly material of the stock that `setup`'s own comes from, through every setup
/// between, before any toolpath cut it, on the grid of `current`: a box above its dovetail tenon,
/// round stock and bodies without their padding, and past every saw cut on the way nothing a
/// blade's width and two cells from it. `None` for a setup with its own stock, for a stock made
/// bigger ([`ProcessOptions::grow`]) and where it can't be made.
fn first_certain(
    setups: &[SetupRun<'_>],
    setup: &Setup,
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    options: &ProcessOptions,
    current: &InProcessStock,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<DexelStock>, Stopped> {
    let Some((at, sawn)) = first_setup(setups, setup) else { return Ok(None) };
    if std::ptr::eq(at, setup) || options.grow > 0.0 {
        return Ok(None);
    }
    let cell = current.dexels.cell();
    let Some(from) = certain_stock(at) else { return Ok(None) };
    let made = match &from.stock {
        stock @ Stock::Body { .. } => {
            let name = stock.solid_name().unwrap_or_default();
            let Some((_, solid)) = bodies.iter().find(|(n, _)| *n == name) else { return Ok(None) };
            current.dexels.regrown(*solid, &current.frame, cancel)
        }
        _ => {
            let centre = ProcessOptions { cell: Some(cell), model: StockModel::Centre, ..options.clone() };
            start_stock(&from, &|_| None, bodies, &centre, cancel).map(|s| s.map(|s| s.dexels))
        }
    };
    let mut stock = match made {
        Ok(Some(stock)) if stock.same_grid(&current.dexels) => stock,
        Ok(None) => return Err(Stopped),
        _ => return Ok(None),
    };
    let back = current.frame.inverse();
    for c in sawn {
        let n = back.vector(Vec3::new(c.normal[0], c.normal[1], c.normal[2]));
        let Some(u) = n.normalized() else { return Ok(None) };
        let p = back.point(Vec3::new(c.point[0], c.point[1], c.point[2])) - u * (SAW_KERF + 2.0 * cell);
        if stock.saw_cut(p, u).is_err() {
            return Ok(None);
        }
    }
    Ok(Some(stock))
}

/// How much a body taken as the stock is padded all round over the body itself, mm: a Conservative
/// stock's columns hold all the material of their cells, and a body is sampled at their centres.
/// None for the other stocks, whose tops are exact, nor said of one from another setup: some of
/// its tops are cut.
fn padding(stock: &Stock, model: StockModel, cell: f64) -> f64 {
    match (stock, model) {
        (Stock::Body { .. }, StockModel::Conservative) => conservative_erosion(cell) + cell / 100.0,
        _ => 0.0,
    }
}

/// A solid's box in a stock's frame: its design box's corners brought in.
pub(crate) fn box_in(frame: &Rigid3, solid: &(dyn Obstacle + Sync)) -> (Vec3, Vec3) {
    let (lo, hi) = solid.bounds();
    let back = frame.inverse();
    let mut min = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
    let mut max = -min;
    for k in 0..8 {
        let c = Vec3::new(if k & 1 == 0 { lo.x } else { hi.x }, if k & 2 == 0 { lo.y } else { hi.y }, if k & 4 == 0 { lo.z } else { hi.z });
        let p = back.point(c);
        min = min.min(p);
        max = max.max(p);
    }
    (min, max)
}

/// A solid grown by `.1` all round: its signed distance less the growth, which is exact in sign
/// for the grown solid and changes no faster than the solid's own.
struct Grown<'a>(&'a (dyn Obstacle + Sync), f64);

impl Obstacle for Grown<'_> {
    fn signed_distance(&self, p: Vec3) -> Result<f64, crate::ObstacleError> {
        Ok(self.0.signed_distance(p)? - self.1)
    }

    fn signed_distance_over(&self, p: Vec3, want: f64) -> Result<f64, crate::ObstacleError> {
        Ok(self.0.signed_distance_over(p, want + self.1)? - self.1)
    }

    fn signed_distances(&self, points: &[Vec3]) -> Result<Vec<f64>, crate::ObstacleError> {
        Ok(self.0.signed_distances(points)?.into_iter().map(|d| d - self.1).collect())
    }

    fn distance_bounds(&self, points: &[Vec3]) -> Result<Vec<f64>, crate::ObstacleError> {
        // At least `b` from the surface, so the signed distance is ≤ −b or ≥ b: less the growth,
        // at least b − growth either way.
        Ok(self.0.distance_bounds(points)?.into_iter().map(|b| (b - self.1).max(0.0)).collect())
    }

    fn clear_along(&self, points: &[Vec3], dir: Vec3, level: f64, margin: f64) -> Result<Vec<f64>, crate::ObstacleError> {
        if level == 0.0 {
            // The grown surface is where the solid's own is the growth away.
            self.0.clear_along(points, dir, self.1, margin)
        } else {
            Ok(self.distance_bounds(points)?.into_iter().map(|b| (b - level - margin).max(0.0)).collect())
        }
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        let (lo, hi) = self.0.bounds();
        let g = Vec3::new(self.1, self.1, self.1);
        (lo - g, hi + g)
    }

    fn closed_facets(&self) -> Option<Vec<crate::ClosedFacets<'_>>> {
        Some(self.0.closed_facets()?.into_iter().map(|b| b.grown(self.1)).collect())
    }

    fn min_over_disc(&self, center: Vec3, normal: Vec3, radius: f64) -> Option<Result<f64, crate::ObstacleError>> {
        self.0.min_over_disc(center, normal, radius).map(|r| r.map(|d| d - self.1))
    }

    fn box_bounds(&self, min: Vec3, max: Vec3) -> Option<Result<(f64, f64), crate::ObstacleError>> {
        self.0.box_bounds(min, max).map(|r| r.map(|(a, b)| (a - self.1, b - self.1)))
    }

    fn misses_cylinder(&self, base: Vec3, axis: Vec3, h0: f64, h1: f64, radius: f64) -> Option<Result<bool, crate::ObstacleError>> {
        // The grown solid is within the growth of the solid: the cylinder grown by it all round
        // (wider and longer) missing the solid misses the grown one. A shrunk solid is missed
        // wherever the solid is.
        let g = self.1.max(0.0);
        self.0.misses_cylinder(base, axis, h0 - g, h1 + g, radius + g)
    }
}

/// The hits in one setup that are certain, whatever the grid: a [`StockModel::Conservative`] run
/// can only say "may touch" of an overlap no deeper than the skin it keeps, and a cutter a whole
/// skin into a corner of the raw stock reads the same as one brushing its own cut. Here the setup
/// is run on its [`StockModel::Centre`] stock, whose columns hold only material that is really
/// there on their centre lines, and the moves in `asked` (each operation's move indices) are
/// checked with the tool drawn in by `inside` mm all round. A hit is therefore a point of real
/// material at least that far inside the real tool, as long as the stock and the cuts are drawn
/// within `inside` of true: the caller adds how far a body stock's solid stands outside the body.
/// Its depth is how much material the tool meets along the stock's Z on the deepest column.
///
/// Only what can be certain is answered, by operation in program order; the rest is left as the
/// Conservative run has it. A setup that starts from an earlier setup's stock is given the setups
/// it comes from in `earlier` ([`Earlier`]): they are taken out of the first one's own stock, in
/// its own frame, so nothing is read off a grid twice. Nothing is answered without them, nor below
/// the top of a dovetail tenon, and the run ends at the first operation that turns the tool while
/// it cuts (that cut is sampled, which can leave material the tool really took; one that only
/// stands tilted is cut exactly) or that cannot be simulated, and at the first move that could not
/// be followed. `None` when `cancel` answered.
///
/// # Errors
/// [`SimError`] for a stock that cannot be made at `cell`, or an `inside` that is not a length.
pub fn sure_hits(
    earlier: &mut Earlier<'_>,
    setup: &SetupRun<'_>,
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    cell: f64,
    inside: f64,
    asked: &BTreeMap<String, BTreeSet<usize>>,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<SureHits>, SimError> {
    let Some(from) = first_stock(earlier.runs, setup) else { return Ok(Some(Vec::new())) };
    Ok(sure_hits_in(earlier, setup, &from, bodies, cell, inside, asked, None, cancel)?.map(|seen| seen.hits))
}

/// What one look at a setup saw ([`sure_hits_in`]).
#[derive(Default)]
struct Seen {
    hits: SureHits,
    /// The operations looked at to the end, every move of theirs followed and every hit listed.
    through: BTreeSet<String>,
}

/// What [`sure_hits_at_rapids`] saw.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CloserLook {
    pub hits: SureHits,
    /// The operations whose `asked` moves were all looked at, each in a window that ran to the end
    /// of the operation on all the material there may be: a move of theirs with no hit has none
    /// of its flutes or shank that reaches `cell` further in than `inside`. None where the stock comes
    /// from another setup or stands on a dovetail tenon, as there what may be gone counts as gone.
    pub through: BTreeSet<String>,
    /// The widest cells it looked with, mm.
    pub cell: f64,
}

/// Each operation's hits that are certain, by operation in program order.
pub type SureHits = Vec<(String, Vec<SimEvent>)>;

/// The cell [`sure_hits_closer`] looks with where it can, mm: its diagonal is .010 in (Verify
/// Vera, 2026-12-24).
const CLOSER_CELL: f64 = 0.254 * std::f64::consts::FRAC_1_SQRT_2;
/// The most columns [`sure_hits_closer`] looks at in one window, and in all of them.
const CLOSER_WINDOW: f64 = 1_000_000.0;
const CLOSER_COLUMNS: f64 = 2_000_000.0;
/// However many columns that takes (up to a grid's own cap), its cells are no wider than this,
/// mm (.020 in): a tool .030 in into a wall always reaches a row of them.
const CLOSER_WIDEST: f64 = 0.5;
/// The most windows it looks at, each a run of the setup's operations.
const CLOSER_WINDOWS: usize = 8;

/// [`sure_hits`] again with smaller cells, over only the pieces of the stock where the `asked`
/// moves pass: on a 30 in plate the stock's cells are .039 in, and a cutter .030 into a straight
/// side can stand between two rows of them. Each window's cells are [`CLOSER_CELL`], or as near
/// it as [`CLOSER_COLUMNS`] allow but at most [`CLOSER_WIDEST`], and a window that could have no smaller cells than `cell` is
/// left as it is. What is certain is certain on any grid, so its hits stand beside [`sure_hits`]'s.
/// A window that cannot be looked at is passed over: its moves stay as the run has them.
///
/// # Errors
/// [`SimError`] for an `inside` that is not a length or a setup that is no frame.
pub fn sure_hits_closer(
    earlier: &mut Earlier<'_>,
    setup: &SetupRun<'_>,
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    cell: f64,
    inside: f64,
    asked: &BTreeMap<String, BTreeSet<usize>>,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<SureHits>, SimError> {
    let look =
        closer_look(earlier, setup, bodies, cell, inside, asked, &Finer { cell: CLOSER_CELL, columns: CLOSER_COLUMNS, together: f64::INFINITY, part: |_| true }, cancel)?;
    Ok(look.map(|seen| seen.hits))
}

/// [`sure_hits_closer`] for a few rapids, `asked`, whose own small round of stock can be looked
/// at with cells of [`RAPID_CELL`], and whether it was looked at all the way through: as wide as the
/// flutes and the shank, so of a holder or spindle it says nothing. What two cuts
/// that meet beside a rapid leave between them comes to a point, which stands between two rows of
/// the closer look's cells while it is .008 in tall.
///
/// # Errors
/// As [`sure_hits_closer`].
pub fn sure_hits_at_rapids(
    earlier: &mut Earlier<'_>,
    setup: &SetupRun<'_>,
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    cell: f64,
    inside: f64,
    asked: &BTreeMap<String, BTreeSet<usize>>,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<CloserLook>, SimError> {
    // Only as wide as what is asked about: a big holder's round is too much for cells this small.
    let part = |p| matches!(p, ToolPart::Flutes | ToolPart::Shank);
    closer_look(earlier, setup, bodies, cell, inside, asked, &Finer { cell: RAPID_CELL, columns: RAPID_COLUMNS, together: RAPID_TOGETHER, part }, cancel)
}

/// The cell [`sure_hits_at_rapids`] looks with where it can, mm (.002 in), and the most columns in
/// all of its windows.
const RAPID_CELL: f64 = 0.0508;
const RAPID_COLUMNS: f64 = 4_000_000.0;
/// Two rapids beside each other are looked at in one window only while its cells are no wider than
/// this, mm: past .003 in what the look doesn't find counts for nothing.
const RAPID_TOGETHER: f64 = 0.06;

/// How a closer look is taken: its cells where they come to no more than `columns` in all, the
/// widest cells two windows may go together at, and the parts of the tool its windows are as wide as.
struct Finer {
    cell: f64,
    columns: f64,
    together: f64,
    part: fn(ToolPart) -> bool,
}

/// [`sure_hits_closer`] as `finer` says.
#[allow(clippy::too_many_arguments)]
fn closer_look(
    earlier: &mut Earlier<'_>,
    setup: &SetupRun<'_>,
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    cell: f64,
    inside: f64,
    asked: &BTreeMap<String, BTreeSet<usize>>,
    finer: &Finer,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<CloserLook>, SimError> {
    crate::finite("inside", inside)?;
    let mut found: BTreeMap<&str, Vec<SimEvent>> = BTreeMap::new();
    let Some(from) = first_stock(earlier.runs, setup) else { return Ok(Some(CloserLook::default())) };
    let (windows, all) = closer_windows(setup, &from, bodies, cell, asked, finer)?;
    let whole = all && earlier.runs.is_empty() && !matches!(&setup.setup.stock, Stock::Box { tenon: Some(_), .. });
    let mut through: BTreeSet<String> = asked.iter().filter(|(_, m)| whole && !m.is_empty()).map(|(op, _)| op.clone()).collect();
    let widest = windows.iter().map(|(_, c)| *c).fold(0.0, f64::max);
    for (window, closer) in windows {
        let seen = match sure_hits_in(earlier, setup, &from, bodies, closer, inside, asked, Some(&window), cancel) {
            Ok(Some(seen)) => seen,
            Ok(None) => return Ok(None),
            Err(_) => {
                through.clear();
                continue;
            }
        };
        through.retain(|op| seen.through.contains(op));
        for (op, events) in seen.hits {
            let Some(op) = setup.operations.iter().map(|o| o.toolpath.operation.as_str()).find(|o| *o == op) else { continue };
            let all = found.entry(op).or_default();
            for e in events {
                // One move seen in two windows is one hit, as deep as the deeper.
                match all.iter_mut().find(|a| a.move_index == e.move_index && a.kind == e.kind) {
                    Some(a) if a.depth >= e.depth => {}
                    Some(a) => *a = e,
                    None => all.push(e),
                }
            }
        }
    }
    let mut out = Vec::new();
    for o in &setup.operations {
        if let Some(mut events) = found.remove(o.toolpath.operation.as_str()) {
            events.sort_by_key(|e| e.move_index);
            out.push((o.toolpath.operation.clone(), events));
        }
    }
    Ok(Some(CloserLook { hits: out, through, cell: widest }))
}

/// The windows of the stock [`sure_hits_closer`] looks at, each with its cell, and whether every
/// place the `asked` moves pass over is in one of them.
fn closer_windows(
    setup: &SetupRun<'_>,
    from: &Setup,
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    cell: f64,
    asked: &BTreeMap<String, BTreeSet<usize>>,
    finer: &Finer,
) -> Result<(Vec<(Window, f64)>, bool), SimError> {
    let frame = wcs_frame(&from.wcs)?;
    let around = |c: &[f64; 3], r: f64| Window { lo: [c[0] - r, c[1] - r], hi: [c[0] + r, c[1] + r] };
    let whole = match &from.stock {
        Stock::Box { min, max, .. } => Window { lo: [min[0], min[1]], hi: [max[0], max[1]] },
        Stock::Cylinder { center, radius, .. } => around(center, *radius),
        Stock::Tube { center, outer_radius, .. } => around(center, *outer_radius),
        stock @ Stock::Body { .. } => {
            let name = stock.solid_name().unwrap_or_default();
            let Some((_, solid)) = bodies.iter().find(|(n, _)| *n == name) else { return Ok((Vec::new(), false)) };
            let (min, max) = box_in(&frame, *solid);
            Window { lo: [min.x, min.y], hi: [max.x, max.y] }
        }
        Stock::FromSetup { .. } => return Ok((Vec::new(), false)),
    };
    let mut all = true;
    let chord = SimOptions::default().chord_tol;
    let mut windows: Vec<Window> = Vec::new();
    for op in &setup.operations {
        let Ok(tp) = into_stock(op.toolpath, &setup.setup.wcs, &frame) else {
            all = false;
            break;
        };
        if turns_while_cutting(&tp) {
            all = false;
            break;
        }
        let Some(moves) = asked.get(&op.toolpath.operation).filter(|m| !m.is_empty()) else { continue };
        let Ok(cutter) = Cutter::from_tool(op.tool) else {
            all = false;
            break;
        };
        let (wide, long) = (cutter.max_radius(finer.part) + cell, cutter.length());
        let Ok((spans, _)) = spans_through(&tp, None, chord) else {
            all = false;
            break;
        };
        let mut last: Option<(usize, Window)> = None;
        for s in spans.iter().filter(|s| moves.contains(&s.move_index)) {
            // The tip's way and the tool's top's: a tool that turns can lean anywhere between.
            let r = if s.fixed_axis() { wide } else { wide + long };
            let ends = [s.from, s.to, s.from + s.axis_from * long, s.to + s.axis_to * long];
            let (lo, hi) = ends.iter().skip(1).fold((s.from, s.from), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
            let w = Window { lo: [lo.x - r, lo.y - r], hi: [hi.x + r, hi.y + r] };
            last = Some(match last {
                Some((m, l)) if m == s.move_index => (m, l.with(&w)),
                Some((_, l)) => {
                    add_window(&mut windows, l.within(&whole), finer.together);
                    (s.move_index, w)
                }
                None => (s.move_index, w),
            });
        }
        add_window(&mut windows, last.and_then(|(_, l)| l.within(&whole)), finer.together);
    }
    // The columns shared out: a small window has all it wants, the big ones what is left.
    windows.sort_by(|a, b| a.area().total_cmp(&b.area()));
    let mut left = finer.columns;
    let count = windows.len();
    let mut out = Vec::with_capacity(count);
    for (k, w) in windows.into_iter().enumerate() {
        let share = (left / (count - k) as f64).min(CLOSER_WINDOW);
        // A few rows short of the cap, for the part cells at a window's edges.
        let most = (w.area() / (0.98 * MAX_COLUMNS as f64)).sqrt();
        let closer = (w.area() / share).sqrt().clamp(finer.cell, CLOSER_WIDEST).max(most);
        if closer < 0.9 * cell {
            left = (left - w.area() / (closer * closer)).max(0.0);
            out.push((w, closer));
        } else {
            all = false;
        }
    }
    Ok((out, all))
}

/// `window` put among `windows`: into the one it adds the least to where the two together are no
/// bigger than apart and have cells no wider than `together`, and past [`CLOSER_WINDOWS`] the two
/// that go together best are made one.
fn add_window(windows: &mut Vec<Window>, window: Option<Window>, together: f64) {
    let Some(mut new) = window else { return };
    let added = |a: &Window, b: &Window| a.with(b).area() - a.area() - b.area();
    // One inside the other costs it nothing.
    let fine = |a: &Window, b: &Window| a.with(b).area() <= (together * together * CLOSER_WINDOW).max(1.001 * a.area().max(b.area()));
    // A window that grew may now go together with another.
    while let Some(k) = windows.iter().position(|w| added(w, &new) <= 0.0 && fine(w, &new)) {
        new = windows.swap_remove(k).with(&new);
    }
    windows.push(new);
    while windows.len() > CLOSER_WINDOWS {
        let mut best: Option<(f64, usize, usize)> = None;
        for (i, a) in windows.iter().enumerate() {
            for (j, b) in windows.iter().enumerate().skip(i + 1) {
                let cost = added(a, b);
                if best.is_none_or(|(c, _, _)| cost < c) {
                    best = Some((cost, i, j));
                }
            }
        }
        let Some((_, i, j)) = best else { break };
        let b = windows.swap_remove(j);
        if let Some(a) = windows.get_mut(i) {
            *a = a.with(&b);
        }
    }
}

/// `setup` with the part of its stock that is certainly material, or `None` when none is known:
/// its stock comes from another setup's.
fn certain_stock(setup: &Setup) -> Option<Setup> {
    let mut from = setup.clone();
    match &mut from.stock {
        Stock::FromSetup { .. } => return None,
        // [`start_stock`] keeps the wedges beside a dovetail tenon as material, and they are air:
        // only the block above the tenon is certain, so only that is looked at.
        Stock::Box { min, max, tenon } => {
            if let Some(t) = tenon.take() {
                min[2] += t.height;
                // Also for a height that is no number.
                if !(min[2] < max[2]) {
                    return None;
                }
            }
        }
        _ => {}
    }
    Some(from)
}

/// The stock the chain `earlier` then `setup` starts from ([`certain_stock`]); `None` too where
/// the setups are not each made from the one before.
fn first_stock(earlier: &[SetupRun<'_>], setup: &SetupRun<'_>) -> Option<Setup> {
    let after = earlier.iter().skip(1).chain([setup]);
    let linked = earlier.iter().zip(after).all(|(a, b)| matches!(&b.setup.stock, Stock::FromSetup { setup, .. } if *setup == a.setup.id));
    let first = earlier.first().unwrap_or(setup);
    if linked { certain_stock(first.setup) } else { None }
}

/// The most work the moves of the earlier setups may be ([`DexelStock::work_of`]) in one second
/// look, [`sure_hits`] and every window of [`sure_hits_closer`] together: at most about 10 s on 4
/// cores. A longer job's "may touch" lines stay as they are. Counted, never timed, so the answer
/// is the same on every computer.
const MOST_EARLIER_WORK: f64 = 1e9;

/// The setups a setup's stock comes from, for one second look at it ([`sure_hits`], then
/// [`sure_hits_closer`]): first to run first, with every operation of theirs that cuts. None for a
/// setup with its own stock.
#[derive(Debug)]
pub struct Earlier<'a> {
    runs: &'a [SetupRun<'a>],
    /// The work their moves may still be; below 0, nothing more is looked at.
    left: f64,
}

impl<'a> Earlier<'a> {
    /// For one look at the setup after the last of `runs`.
    #[must_use]
    pub fn new(runs: &'a [SetupRun<'a>]) -> Earlier<'a> {
        Earlier::within(runs, MOST_EARLIER_WORK)
    }

    /// With at most `work` ([`DexelStock::work_of`]) for their moves.
    pub(crate) fn within(runs: &'a [SetupRun<'a>], work: f64) -> Earlier<'a> {
        Earlier { runs, left: work }
    }

    /// What is left of the work.
    #[cfg(test)]
    pub(crate) fn left(&self) -> f64 {
        self.left
    }
}

/// How many of their moves are taken out between asking to stop.
const EARLIER_BATCH: usize = 4096;

/// The width of a saw blade, mm (1/8 in), taken off what is kept beside a saw cut: the side of its
/// line the blade ran on is not known.
const SAW_KERF: f64 = 3.175;

/// Takes out of `stock` (of a [`Window`] or whole) all that the setups `earlier` may have, and the
/// saw cuts on the way to `setup` (Verify Vera, 2026-12-24: every doubt counts as cut away): the
/// whole tool on every move, rapids too. `false` where that is not known (a toolpath that turns
/// the tool or can't be followed whole), is too much work ([`Earlier`]) or was stopped:
/// then nothing is certain.
fn take_earlier(earlier: &mut Earlier<'_>, setup: &SetupRun<'_>, stock: &mut InProcessStock, cancel: &dyn Fn() -> bool) -> bool {
    let after = earlier.runs.iter().skip(1).chain([setup]);
    for (run, next) in earlier.runs.iter().zip(after) {
        for op in &run.operations {
            if cancel() {
                return false;
            }
            let Ok(tp) = into_stock(op.toolpath, &run.setup.wcs, &stock.frame) else { return false };
            let Ok(cutter) = Cutter::from_tool(op.tool) else { return false };
            let Ok((spans, left_out)) = spans_through(&tp, None, SimOptions::default().chord_tol) else { return false };
            earlier.left -= stock.dexels.work_of(&cutter, &spans);
            if !left_out.is_empty() || !(earlier.left >= 0.0) {
                return false;
            }
            for some in spans.chunks(EARLIER_BATCH) {
                if cancel() || !stock.dexels.take_all(&cutter, some) {
                    return false;
                }
            }
        }
        let Stock::FromSetup { cuts, .. } = &next.setup.stock else { return false };
        let back = stock.frame.inverse();
        for c in cuts {
            let n = back.vector(Vec3::new(c.normal[0], c.normal[1], c.normal[2]));
            let Some(u) = n.normalized() else { return false };
            // The cells it leaves whole for the sides it only touches are taken too.
            let p = back.point(Vec3::new(c.point[0], c.point[1], c.point[2])) - u * (SAW_KERF + 2.0 * stock.dexels.cell());
            if stock.dexels.saw_cut(p, u).is_err() {
                return false;
            }
        }
    }
    true
}

/// The ways the `asked` moves go in the stock's `frame`, each with how wide the whole tool is;
/// `None` where one of them leans or can't be followed, and all the stock is to be kept.
fn asked_ways(setup: &SetupRun<'_>, frame: &Rigid3, asked: &BTreeMap<String, BTreeSet<usize>>) -> Option<Vec<(Span, f64)>> {
    let mut out = Vec::new();
    for op in &setup.operations {
        let Some(moves) = asked.get(&op.toolpath.operation).filter(|m| !m.is_empty()) else { continue };
        let tp = into_stock(op.toolpath, &setup.setup.wcs, frame).ok()?;
        let wide = Cutter::from_tool(op.tool).ok()?.max_radius(|_| true);
        let (spans, _) = spans_through(&tp, None, SimOptions::default().chord_tol).ok()?;
        for s in spans.into_iter().filter(|s| moves.contains(&s.move_index)) {
            if !(s.fixed_axis() && s.axis_from.x == 0.0 && s.axis_from.y == 0.0) {
                return None;
            }
            out.push((s, wide));
        }
    }
    Some(out)
}

/// [`sure_hits`] on the stock `from` ([`certain_stock`]), of a [`Window`] of it alone.
#[allow(clippy::too_many_arguments)]
fn sure_hits_in(
    earlier: &mut Earlier<'_>,
    setup: &SetupRun<'_>,
    from: &Setup,
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    cell: f64,
    inside: f64,
    asked: &BTreeMap<String, BTreeSet<usize>>,
    window: Option<&Window>,
    cancel: &dyn Fn() -> bool,
) -> Result<Option<Seen>, SimError> {
    let mut out = Seen::default();
    // The last operation asked about: the ones after it need not be run.
    let Some(last) = setup.operations.iter().rposition(|o| asked.get(&o.toolpath.operation).is_some_and(|m| !m.is_empty())) else {
        return Ok(Some(out));
    };
    let options = ProcessOptions { cell: Some(cell), ..ProcessOptions::default() };
    let Some(mut stock) = start_stock_in(from, &|_| None, bodies, &options, window, cancel)? else { return Ok(None) };
    if let Some(near) = asked_ways(setup, &stock.frame, asked) {
        stock.dexels.keep_near(&near);
    }
    if !take_earlier(earlier, setup, &mut stock, cancel) {
        return Ok(if cancel() { None } else { Some(out) });
    }
    let none = BTreeSet::new();
    for op in setup.operations.iter().take(last + 1) {
        if cancel() {
            return Ok(None);
        }
        let Ok(tp) = into_stock(op.toolpath, &setup.setup.wcs, &stock.frame) else { break };
        // At any one tilt the cuts are exact at each column.
        if turns_while_cutting(&tp) {
            break;
        }
        let moves = asked.get(&op.toolpath.operation).unwrap_or(&none);
        let run =
            simulate_asked(&tp, op.tool, &mut stock.dexels, &options.sim, Erosion::default(), None, Some(Asked { moves, inside }), None, cancel);
        if matches!(run, Err(SimError::Stopped)) {
            return Ok(None);
        }
        let Ok(report) = run else { break };
        // A move that could not be followed cut nothing here: what comes after it may meet
        // material that move takes away.
        let lost = report.left_out.iter().map(|l| l.move_index).min();
        let events: Vec<SimEvent> = report.events.into_iter().filter(|e| lost.is_none_or(|m| e.move_index < m)).collect();
        if !events.is_empty() {
            out.hits.push((op.toolpath.operation.clone(), events));
        }
        if lost.is_some() {
            break;
        }
        if !report.truncated {
            out.through.insert(op.toolpath.operation.clone());
        }
    }
    Ok(Some(out))
}

/// Whether the tool turns on any feed move of a toolpath brought into the stock's frame
/// ([`into_stock`]): such a move is cut pose by pose. One that cannot be followed counts.
fn turns_while_cutting(tp: &Toolpath) -> bool {
    spans_through(tp, None, SimOptions::default().chord_tol).map_or(true, |(spans, _)| spans.iter().any(|s| !s.rapid && !s.fixed_axis()))
}

/// A toolpath moved into a stock's frame: its moves are unchanged and its work plane becomes the
/// motion from its own frame to the stock's, so cycles and arcs keep their meaning.
pub(crate) fn into_stock(toolpath: &Toolpath, wcs: &Wcs, stock_frame: &Rigid3) -> Result<Toolpath, SimError> {
    let m = toolpath_frame(wcs, toolpath)?.then(&stock_frame.inverse());
    let a = |v: Vec3| [v.x, v.y, v.z];
    Ok(Toolpath { work_plane: Some((a(m.shift), a(m.x), a(m.z))), ..toolpath.clone() })
}

/// Whether the face of a spindle holding `tool` (the top of its holder, or of the tool without one)
/// comes below the highest of a stock within the box `first` ([`SetupEnd::first`]) of `frame`, along
/// the tool's axis, anywhere on `toolpath`: only then can a machine's spindle meet it. Which way a
/// square head is turned over a tilted tool isn't known ([`SpindleLow::square`]).
///
/// # Errors
/// A tool that is not simulated, or a toolpath whose frame or options cannot be followed.
pub fn spindle_comes_below(
    (frame, first): (&Rigid3, Option<(Vec3, Vec3)>),
    wcs: &Wcs,
    toolpath: &Toolpath,
    tool: &Tool,
    options: &SimOptions,
) -> Result<SpindleLow, SimError> {
    let shape = SpindleShape { rings: vec![SpindleRing { from: 0.0, to: 1.0, radius: 100.0 }], boxes: Vec::new() };
    let placed = into_stock(toolpath, wcs, frame)?;
    let head = Head::over(tool, &shape, toolpath, &placed)?;
    let (spans, _) = spans_through(&placed, options.start, options.chord_tol)?;
    let Some(stands) = first else { return Ok(SpindleLow { below: false, square: true }) };
    Ok(SpindleLow { below: spans.iter().any(|s| head.reaches(s, stands)), square: spans.iter().all(|s| head.sweeps(s).is_some()) })
}

/// Whether any of a spindle's `rings` over `tool` may come down to a solid within the box `stands`
/// (in the toolpath's own frame) on `toolpath`: whether, along the tool's axis, the lowest of them
/// comes below the box's farthest corner, or within [`NEARLY_DOWN`] of it. Never `false` where the
/// tool turns on a move.
///
/// # Errors
/// A tool that is not simulated, or a toolpath that cannot be followed.
pub fn spindle_comes_down_to(
    stands: (Vec3, Vec3),
    toolpath: &Toolpath,
    tool: &Tool,
    rings: &[SpindleRing],
    options: &PartCheckOptions,
) -> Result<bool, SimError> {
    let more = Vec3::new(NEARLY_DOWN, NEARLY_DOWN, NEARLY_DOWN);
    let head = Head::over(tool, &SpindleShape { rings: rings.to_vec(), boxes: Vec::new() }, toolpath, toolpath)?;
    let (spans, _) = spans_through(toolpath, options.start, options.chord_tol)?;
    Ok(spans.iter().any(|s| head.reaches(s, (stands.0 - more, stands.1 + more))))
}

/// More than a check lets a tool come to a solid before it says so, and than an arc is off its
/// chords, mm.
const NEARLY_DOWN: f64 = 1.0;

/// Simulates every setup in order and keeps the stock before and after each operation.
/// `bodies` gives a solid (in the design's coordinates) for each [`Stock::Body`], under its
/// [`Stock::solid_name`]: all of its bodies as one solid.
/// `cancel` is asked before each operation; once it answers true the run stops and says so.
///
/// Nothing stops the run before the end (George's rule, 2026-12-08: Simulate runs to the end and
/// marks every problem). An operation whose simulation fails keeps the stock as it was and its
/// error; a move that cannot be followed is listed in its report's `left_out`; a setup whose stock
/// cannot be made (or whose WCS is not a frame) is listed in [`ProcessStock::not_run`]. The run
/// goes on past each, so later operations and setups are still shown.
///
/// # Errors
/// [`SimError::TooMuchWork`] when a setup's stock would need more columns than the cap at this
/// cell: nothing can be made, and a coarser cell may do.
pub fn run(
    setups: &[SetupRun<'_>],
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    options: &ProcessOptions,
    cancel: &dyn Fn() -> bool,
) -> Result<ProcessStock, SimError> {
    let mut kept = Some(Vec::new());
    let ends = run_core(setups, bodies, options, cancel, ProcessEnds::default(), Resume::Fresh(0), &mut kept)?;
    let kept = kept.unwrap_or_default();
    let setups = ends
        .setups
        .into_iter()
        .zip(kept)
        .map(|(e, (start, afters))| SetupStock {
            setup: e.setup,
            start,
            operations: e
                .operations
                .into_iter()
                .zip(afters)
                .map(|(o, after)| OperationStock { operation: o.operation, after, report: o.report })
                .collect(),
        })
        .collect();
    Ok(ProcessStock { setups, complete: ends.complete, not_run: ends.not_run })
}

/// As [`run`], keeping only each setup's stock at its end (a later setup's stock may come from
/// it) and each operation's report: no copy of the stock after every operation, which on a long
/// job is most of the memory a [`ProcessStock`] takes.
///
/// # Errors
/// As [`run`].
pub fn run_ends(
    setups: &[SetupRun<'_>],
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    options: &ProcessOptions,
    cancel: &dyn Fn() -> bool,
) -> Result<ProcessEnds, SimError> {
    run_core(setups, bodies, options, cancel, ProcessEnds::default(), Resume::Fresh(0), &mut None)
}

/// As [`run_ends`], going on from `prior`, an earlier run of the start of the same job: what it
/// ran is kept and only the rest is simulated. The stock after an operation depends only on the
/// setups and operations up to it (each setup's grid comes from its own stock and the options,
/// never from a later toolpath), so the answer is the same as [`run_ends`] over the whole job,
/// column for column, PROVIDED the caller gives the same setups, bodies, tools, toolpaths and
/// options for the part `prior` ran: that is not checked here, only the ids and their order.
///
/// # Errors
/// [`SimError::Option`] when `prior` is not a start of `setups` (its setups and operations,
/// by id and in order, then at most one setup cut short), and as [`run`].
pub fn run_from(
    prior: &ProcessEnds,
    setups: &[SetupRun<'_>],
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    options: &ProcessOptions,
    cancel: &dyn Fn() -> bool,
) -> Result<ProcessEnds, SimError> {
    let resume = resume_point(prior, setups)?;
    let mut ends = prior.clone();
    ends.complete = false;
    run_core(setups, bodies, options, cancel, ends, resume, &mut None)
}

/// Where [`run_from`] goes on: a setup to start fresh, or the last setup of the prior run, with
/// how many of its operations ran.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Resume {
    Fresh(usize),
    Within(usize, usize),
}

fn resume_point(prior: &ProcessEnds, setups: &[SetupRun<'_>]) -> Result<Resume, SimError> {
    let not_prefix = |why: String| SimError::Option { name: "prior", why: format!("is not a start of this job: {why}") };
    if prior.stopped_inside {
        return Err(not_prefix("it was stopped inside a toolpath".into()));
    }
    let mut next = 0;
    let mut covered_not_run = 0;
    for (i, s) in setups.iter().enumerate() {
        let id = s.setup.id.as_str();
        if prior.not_run.iter().any(|n| n.setup == id) {
            covered_not_run += 1;
            continue;
        }
        let Some(e) = prior.setups.get(next) else {
            if covered_not_run != prior.not_run.len() {
                return Err(not_prefix("a setup it could not run is not among these".into()));
            }
            return Ok(Resume::Fresh(i));
        };
        if e.setup != id {
            return Err(not_prefix(format!("it ran setup {} where this job has {id}", e.setup)));
        }
        let ids: Vec<&str> = s.operations.iter().map(|o| o.toolpath.operation.as_str()).collect();
        if e.operations.len() > ids.len() || e.operations.iter().zip(&ids).any(|(o, id)| o.operation != *id) {
            return Err(not_prefix(format!("its toolpaths of setup {id} are not this job's first ones")));
        }
        next += 1;
        if e.operations.len() < ids.len() {
            if next != prior.setups.len() || covered_not_run != prior.not_run.len() {
                return Err(not_prefix(format!("setup {id} was cut short, yet it ran setups after it")));
            }
            return Ok(Resume::Within(i, e.operations.len()));
        }
    }
    if next != prior.setups.len() || covered_not_run != prior.not_run.len() {
        return Err(not_prefix("it ran setups this job does not have".into()));
    }
    Ok(Resume::Fresh(setups.len()))
}

/// The loop behind [`run`], [`run_ends`] and [`run_from`]: goes on from `ends` at `resume`.
/// With `kept`, each setup's start and the stock after every operation are kept there too.
#[allow(clippy::type_complexity)]
fn run_core(
    setups: &[SetupRun<'_>],
    bodies: &[(&str, &(dyn Obstacle + Sync))],
    options: &ProcessOptions,
    cancel: &dyn Fn() -> bool,
    mut ends: ProcessEnds,
    resume: Resume,
    kept: &mut Option<Vec<(InProcessStock, Vec<InProcessStock>)>>,
) -> Result<ProcessEnds, SimError> {
    let (first, within) = match resume {
        Resume::Fresh(i) => (i, None),
        Resume::Within(i, k) => (i, Some(k)),
    };
    for (i, s) in setups.iter().enumerate().skip(first) {
        if cancel() {
            ends.complete = false;
            return Ok(ends);
        }
        // Going on inside the prior run's last setup: from its end, after its first k operations.
        let (mut current, skip) = match within {
            Some(k) if i == first => match ends.setups.pop() {
                Some(e) => {
                    let current = e.end.clone();
                    ends.setups.push(e);
                    (current, k)
                }
                None => return Err(SimError::Option { name: "prior", why: "has no setup to go on from".into() }),
            },
            _ => {
                let earlier_end = |id: &str| ends.setups.iter().find(|e| e.setup == id).map(|e| &e.end);
                let start = match start_stock(s.setup, &earlier_end, bodies, options, cancel) {
                    Ok(Some(start)) => start,
                    Ok(None) => {
                        ends.complete = false;
                        return Ok(ends);
                    }
                    // A grid past the work cap: nothing can be made at this cell, and the caller
                    // may try a coarser one.
                    Err(e @ SimError::TooMuchWork(_)) => return Err(e),
                    Err(e) => {
                        let why = match &s.setup.stock {
                            Stock::FromSetup { setup: earlier, .. } if ends.not_run.iter().any(|n| &n.setup == earlier) => {
                                format!("its stock comes from setup {earlier}, which could not be simulated")
                            }
                            _ => e.to_string(),
                        };
                        ends.not_run.push(SetupNotRun { setup: s.setup.id.clone(), why });
                        continue;
                    }
                };
                if let Some(k) = kept.as_mut() {
                    k.push((start.clone(), Vec::new()));
                }
                ends.setups.push(SetupEnd { setup: s.setup.id.clone(), first: start.dexels.bounds(), end: start.clone(), operations: Vec::new() });
                (start, 0)
            }
        };
        // Going on from an earlier run's end, the setup's first stock is made again: without it
        // a wall this setup cut could not be told from stock no cut has reached, and every "may
        // touch" along it was red (Verify Vera, 2026-12-24). One that can't be made leaves them so.
        let again = if within.is_some() && i == first && options.model == StockModel::Conservative {
            if skip == 0 {
                Some(current.clone())
            } else {
                let earlier_end = |id: &str| ends.setups.iter().find(|e| e.setup == id).map(|e| &e.end);
                match start_stock(s.setup, &earlier_end, bodies, options, cancel) {
                    Ok(Some(start)) => Some(start),
                    Ok(None) => {
                        ends.complete = false;
                        return Ok(ends);
                    }
                    Err(_) => None,
                }
            }
        } else {
            None
        };
        // What was certainly there before any setup it comes from cut it: a wall one of them cut is
        // no stock that no cut has reached (Verify Vera, 2026-12-24).
        let certain = if options.model == StockModel::Conservative && s.operations.len() > skip {
            match first_certain(setups, s.setup, bodies, options, &current, cancel) {
                Ok(certain) => certain,
                Err(Stopped) => {
                    ends.complete = false;
                    return Ok(ends);
                }
            }
        } else {
            None
        };
        let shaped = first_setup(setups, s.setup).is_none_or(|(at, _)| matches!(at.stock, Stock::Body { .. }));
        for op in s.operations.iter().skip(skip) {
            if cancel() {
                if let Some(e) = ends.setups.last_mut() {
                    e.end = current;
                }
                ends.complete = false;
                return Ok(ends);
            }
            let mut stopped = false;
            let report = into_stock(op.toolpath, &s.setup.wcs, &current.frame)
                .and_then(|tp| {
                    let cell = match options.model {
                        StockModel::Centre => 0.0,
                        StockModel::Conservative => conservative_erosion(current.dexels.cell()),
                    };
                    let grow = options.grow.max(0.0);
                    // Across only while the tool stands along the stock's Z on every move: then
                    // a column's cell is square to the tool and its Z is exact.
                    let upright = tp.moves.iter().all(|m| (m.axis[0].abs() + m.axis[1].abs()) < 1e-9 && m.axis[2] > 0.0);
                    let erode = if grow > 0.0 || !upright { Erosion::round(cell + grow) } else { Erosion { across: cell, all_round: 0.0 } };
                    // The setup's first stock: `end` holds it until the setup is done, but for one
                    // gone on with.
                    let origin =
                        if within.is_some() && i == first { again.as_ref().map(|a| &a.dexels) } else { ends.setups.last().map(|e| &e.end.dexels) };
                    let padded = padding(&s.setup.stock, options.model, current.dexels.cell());
                    let origin = origin.map(|stock| First { stock, padded, certain: certain.as_ref(), shaped });
                    let spindle = options.spindles.get(&s.setup.id).map(|shape| Head::over(op.tool, shape, op.toolpath, &tp)).transpose()?;
                    simulate_asked(&tp, op.tool, &mut current.dexels, &options.sim, erode, origin, None, spindle.as_ref(), cancel)
                })
                .map_err(|e| {
                    stopped = matches!(e, SimError::Stopped);
                    e.to_string()
                });
            // Its stock is cut part way: the setup's end stays the one it had, and what the
            // toolpaths before this one met is still told.
            if stopped {
                ends.complete = false;
                ends.stopped_inside = true;
                return Ok(ends);
            }
            if let Some((_, afters)) = kept.as_mut().and_then(|k| k.last_mut()) {
                afters.push(current.clone());
            }
            if let Some(e) = ends.setups.last_mut() {
                e.operations.push(OperationEnd { operation: op.toolpath.operation.clone(), report });
            }
        }
        if let Some(e) = ends.setups.last_mut() {
            e.end = current;
        }
    }
    ends.complete = true;
    Ok(ends)
}

/// A stock read in another frame.
#[derive(Clone, Copy, Debug)]
pub struct StockView<'a> {
    stock: &'a DexelStock,
    /// From the view's frame to the stock's.
    to_stock: Rigid3,
}

/// The most cells one section may sample.
pub const MAX_SECTION_CELLS: usize = MAX_COLUMNS;

impl StockView<'_> {
    /// Whether `p` (in the view's frame) is material of the model.
    #[must_use]
    pub fn contains(&self, p: Vec3) -> bool {
        self.stock.contains(self.to_stock.point(p))
    }

    /// The model's material along `p + t·d` (in the view's frame): the `t` intervals, low to high.
    #[must_use]
    pub fn line(&self, p: Vec3, d: Vec3) -> Vec<(f64, f64)> {
        self.stock.line(self.to_stock.point(p), self.to_stock.vector(d))
    }

    /// How far each column's material is grown (across from its centre, along Z) for what this
    /// view reads. A Conservative column holds all the material of its square cell, exactly along
    /// Z, so in a view whose Z is the stock's (turned about Z at most) its cell is enough: half a
    /// cell across, as a square about the centre, and nothing along Z. A tilted view keeps a cell
    /// and a half across and a cell along Z.
    fn growth(&self) -> (f64, f64) {
        let cell = self.stock.cell();
        // Up or down the stock's Z (a flipped setup looks up it) the columns stand along the
        // view's Z all the same, exact along it.
        let zs = self.to_stock.vector(Vec3::Z);
        if (zs - Vec3::Z).len() < 1e-9 || (zs + Vec3::Z).len() < 1e-9 { (cell * 0.5 * (1.0 + 1e-9), 0.0) } else { (cell * 1.5, cell) }
    }

    /// Each material box of the model (a column's cell times one interval), grown by
    /// [`StockView::growth`]: what [`StockView::top`] and [`StockView::section_at`] cover.
    fn grown_boxes(&self) -> impl Iterator<Item = (Vec3, Vec3)> + '_ {
        let s = self.stock;
        let (nx, ny) = s.dims();
        let (g, gz) = self.growth();
        (0..ny).flat_map(move |j| (0..nx).map(move |i| (i, j))).flat_map(move |(i, j)| {
            let (x, y) = s.center(i, j);
            s.column(i, j).iter().map(move |&(a, b)| (Vec3::new(x - g, y - g, a - gz), Vec3::new(x + g, y + g, b + gz)))
        })
    }

    /// No material is higher than this along the view's Z (each column's material grown as its
    /// view needs, see [`StockModel::Conservative`], so stock the model's grid only just misses
    /// is under it too), or `None` when none is left.
    #[must_use]
    pub fn top(&self) -> Option<f64> {
        let up = self.to_stock.inverse();
        let mut top: Option<f64> = None;
        for (lo, hi) in self.grown_boxes() {
            // The highest corner of the box seen in the view.
            for k in 0..8 {
                let c = Vec3::new(if k & 1 == 0 { lo.x } else { hi.x }, if k & 2 == 0 { lo.y } else { hi.y }, if k & 4 == 0 { lo.z } else { hi.z });
                let z = up.point(c).z;
                top = Some(top.map_or(z, |t: f64| t.max(z)));
            }
        }
        top
    }

    /// No material is higher than this along the view's Z through `(x, y)` of the view (the
    /// material grown as for [`StockView::top`]), or `None` when none is over
    /// that point. Too high is the safe side: a retract over it clears the stock.
    ///
    /// # Errors
    /// None: a tilted view is read along its own Z, generously (see `top_near_tilted`).
    pub fn top_at(&self, x: f64, y: f64) -> Result<Option<f64>, SimError> {
        self.top_near(x, y, 0.0)
    }

    /// As [`StockView::top_at`], over every point within `r` of `(x, y)` (a tool's disc): no
    /// material within that distance is higher. A square of side `2r` is read, more than the
    /// disc, never less.
    ///
    /// # Errors
    /// [`SimError::Option`] for an `r` that is not a finite number zero or above.
    pub fn top_near(&self, x: f64, y: f64, r: f64) -> Result<Option<f64>, SimError> {
        if !(r.is_finite() && r >= 0.0) {
            return Err(SimError::Option { name: "radius", why: "it must be a finite number, zero or above".into() });
        }
        let zs = self.to_stock.vector(Vec3::Z);
        let up = if (zs - Vec3::Z).len() < 1e-9 {
            true
        } else if (zs + Vec3::Z).len() < 1e-9 {
            false
        } else {
            return self.top_near_tilted(x, y, r, zs);
        };
        let p = self.to_stock.point(Vec3::new(x, y, 0.0));
        let s = self.stock;
        let cell = s.cell();
        let (gs, gz) = self.growth();
        let g = gs + r;
        // A column's material fills its square grown by `gs`; the tool's disc reaches it when the
        // square is within `r` of the point (a disc, not the bounding square: the square's corners
        // reached 1.41 r and read a finished wall beside the tool).
        let reach = r * r * (1.0 + 1e-9) + 1e-18;
        let (nx, ny) = s.dims();
        let (c0, d0) = s.center(0, 0);
        let idx = |v: f64, o: f64, n: usize| -> (usize, usize) {
            let lo = ((v - g - o) / cell).ceil().max(0.0) as usize;
            let hi = (((v + g - o) / cell).floor().max(-1.0) + 1.0) as usize;
            (lo, hi.min(n))
        };
        let (i0, i1) = idx(p.x, c0, nx);
        let (j0, j1) = idx(p.y, d0, ny);
        let mut best: Option<f64> = None;
        for j in j0..j1 {
            for i in i0..i1 {
                let (cx, cy) = s.center(i, j);
                let dx = ((cx - p.x).abs() - gs).max(0.0);
                let dy = ((cy - p.y).abs() - gs).max(0.0);
                if dx * dx + dy * dy > reach {
                    continue;
                }
                let col = s.column(i, j);
                // Up the view is up the stock: the highest top; flipped: the lowest bottom.
                let v = if up { col.last().map(|iv| iv.1 + gz - p.z) } else { col.first().map(|iv| p.z - (iv.0 - gz)) };
                if let Some(v) = v {
                    best = Some(best.map_or(v, |b: f64| b.max(v)));
                }
            }
        }
        Ok(best)
    }

    /// [`StockView::top_near`] in a tilted view (`zs`, the view's Z in the stock, neither up nor
    /// down it): the highest point, along the view's Z, of the material (each column its square
    /// and its heights) within `r` of the line through `(x, y)` along the view's Z. Read
    /// generously: a column counts over the heights where its centre line is within `r` and its
    /// square's half diagonal of the line, and then at its square's highest corner. Rows and
    /// columns are first narrowed by distance across (`near / cos tilt`: a point within `near` of
    /// the line is never further across than that).
    fn top_near_tilted(&self, x: f64, y: f64, r: f64, zs: Vec3) -> Result<Option<f64>, SimError> {
        // Close to level the line runs across the columns, not along them.
        if zs.z.abs() < 1e-6 {
            return Ok(self.top_near_flat(x, y, r, zs));
        }
        let s = self.stock;
        let (nx, ny) = s.dims();
        if nx == 0 || ny == 0 {
            return Ok(None);
        }
        let cell = s.cell();
        // Each column read as its own square, exactly its heights: the line is checked against
        // the square itself, so no sampling growth is needed.
        let (gs, gz) = (0.5 * cell * (1.0 + 1e-9), 0.0);
        let p = self.to_stock.point(Vec3::new(x, y, 0.0));
        // Across the stock's XY per unit of the stock's Z along the line, and how far across a
        // column may be and still hold a point within `r` of it.
        let (dx, dy) = (zs.x / zs.z, zs.y / zs.z);
        // A point of a column's square is within this of its centre line.
        let near = r + gs * std::f64::consts::SQRT_2;
        let reach = near / zs.z.abs();
        let along = |z: f64| (p.x + (z - p.z) * dx, p.y + (z - p.z) * dy);
        // From the stock's top down to where the line has left the grid.
        let (c0, d0) = s.center(0, 0);
        let (c1, d1) = s.center(nx - 1, ny - 1);
        let z_hi = s.top() + gz;
        let mut z_lo = f64::NEG_INFINITY;
        for (d, o, lo, hi) in [(dx, p.x, c0, c1), (dy, p.y, d0, d1)] {
            if d != 0.0 {
                let edge = if d > 0.0 { lo - reach } else { hi + reach };
                z_lo = z_lo.max(p.z + (edge - o) / d);
            } else if o < lo - reach || o > hi + reach {
                return Ok(None);
            }
        }
        if !(z_lo <= z_hi) {
            return Ok(None);
        }
        // The heights where the line is within `reach` of `v` along one axis.
        let band = |d: f64, o: f64, v: f64| -> Option<(f64, f64)> {
            if d == 0.0 {
                return ((o - v).abs() <= reach).then_some((z_lo, z_hi));
            }
            let (a, b) = (p.z + (v - reach - o) / d, p.z + (v + reach - o) / d);
            let (a, b) = (a.min(b).max(z_lo), a.max(b).min(z_hi));
            (a <= b).then_some((a, b))
        };
        let index = |v: f64, o: f64, n: usize| ((v - o) / cell).clamp(0.0, (n - 1) as f64);
        let corner = gs * (zs.x.abs() + zs.y.abs());
        let mut best: Option<f64> = None;
        let (j0, j1) = {
            let (ya, yb) = (along(z_lo).1, along(z_hi).1);
            (index(ya.min(yb) - reach, d0, ny).floor() as usize, index(ya.max(yb) + reach, d0, ny).ceil() as usize)
        };
        for j in j0..=j1 {
            let cy = d0 + j as f64 * cell;
            let Some((za, zb)) = band(dy, p.y, cy) else { continue };
            let (xa, xb) = (along(za).0, along(zb).0);
            let (i0, i1) = (index(xa.min(xb) - reach, c0, nx).floor() as usize, index(xa.max(xb) + reach, c0, nx).ceil() as usize);
            for i in i0..=i1 {
                let (cx, cy) = s.center(i, j);
                // Where the column's centre line is within `near` of the line: with q(z) the
                // centre at height z less `p`, |q|² − (q·zs)² ≤ near², a quadratic in z.
                let (wx, wy, wz) = (cx - p.x, cy - p.y, -p.z);
                let wd = wx * zs.x + wy * zs.y + wz * zs.z;
                let (qa, qb, qc) = (1.0 - zs.z * zs.z, wz - wd * zs.z, wx * wx + wy * wy + wz * wz - wd * wd - near * near);
                let disc = qb * qb - qa * qc;
                if disc < 0.0 {
                    continue;
                }
                let root = disc.sqrt();
                let (za, zb) = ((-qb - root) / qa, (-qb + root) / qa);
                let flat = (cx - p.x) * zs.x + (cy - p.y) * zs.y + corner;
                for &(a, b) in s.column(i, j) {
                    let (lo, hi) = ((a - gz).max(za), (b + gz).min(zb));
                    if lo > hi {
                        continue;
                    }
                    let z = if zs.z > 0.0 { hi } else { lo };
                    let v = flat + (z - p.z) * zs.z;
                    best = Some(best.map_or(v, |t: f64| t.max(v)));
                }
            }
        }
        Ok(best)
    }

    /// [`StockView::top_near`] in a view turned a quarter over (`zs`, the view's Z, lies flat in the
    /// stock's XY: the side of a part cut on a trunnion at 90 degrees): the farthest point, along
    /// the view's Z, of the columns whose square and heights come within `r` of the line through
    /// `(x, y)` along that Z. The square's nearest edge is taken across the line and its farthest
    /// corner along it.
    fn top_near_flat(&self, x: f64, y: f64, r: f64, zs: Vec3) -> Option<f64> {
        let s = self.stock;
        let (nx, ny) = s.dims();
        if nx == 0 || ny == 0 {
            return None;
        }
        let cell = s.cell();
        let gs = 0.5 * cell * (1.0 + 1e-9);
        let p = self.to_stock.point(Vec3::new(x, y, 0.0));
        let ((c0, d0), (c1, d1)) = (s.center(0, 0), s.center(nx - 1, ny - 1));
        // How far a line this close to level strays up or down, and off its place across, over the
        // farthest any column lies from `p`.
        let far = (c0 - p.x).abs().max((c1 - p.x).abs()) + (d0 - p.y).abs().max((d1 - p.y).abs()) + r + cell;
        let reach = r + 2.0 * far * zs.z.abs() + 1e-9;
        // Across the line, in the stock's XY.
        let (ax, ay) = (-zs.y, zs.x);
        let corner = gs * (zs.x.abs() + zs.y.abs());
        // The columns of row `j` whose centres are within `wide` across the line.
        let wide = reach + corner;
        let mut best: Option<f64> = None;
        for j in 0..ny {
            let cy = s.center(0, j).1;
            let (i0, i1) = if ax.abs() > 1e-9 {
                let mid = p.x - (cy - p.y) * ay / ax;
                let half = wide / ax.abs() + cell;
                let index = |v: f64| ((v - c0) / cell).clamp(0.0, nx as f64) as usize;
                (index(mid - half), (index(mid + half) + 1).min(nx))
            } else {
                (0, nx)
            };
            for i in i0..i1 {
                let (cx, cy) = s.center(i, j);
                let across = (((cx - p.x) * ax + (cy - p.y) * ay).abs() - corner).max(0.0);
                if across > reach {
                    continue;
                }
                let half = (reach * reach - across * across).max(0.0).sqrt();
                if s.column(i, j).iter().any(|&(a, b)| a <= p.z + half && b >= p.z - half) {
                    let v = (cx - p.x) * zs.x + (cy - p.y) * zs.y + corner + zs.z.abs() * (s.top() - p.z).abs();
                    best = Some(best.map_or(v, |t: f64| t.max(v)));
                }
            }
        }
        best
    }

    /// The material at height `z` of the view, as regions in the view's XY: a superset of the
    /// model's material (every point of the model's material at that height is inside: each
    /// column's material grown as its view needs, see [`StockModel::Conservative`], then each
    /// sample square of `tol` touching it taken whole), as lines along the view's X and Y. Empty
    /// when no material is at that height. Read straight down the stock's Z, a section shows at most
    /// [`conservative_skin`] more than a Conservative stock's real material across, plus a sample
    /// square's reach (√2·`tol`, 2·`tol` in a view turned about Z), and nothing more along Z.
    ///
    /// # Errors
    /// [`SimError::Option`] for a `tol` or `z` that is not a finite number above zero, and
    /// [`SimError::TooMuchWork`] when the section would sample more than [`MAX_SECTION_CELLS`]
    /// squares: it is never made smaller than asked to fit.
    pub fn section_at(&self, z: f64, tol: f64) -> Result<Vec<Region2>, SimError> {
        self.section_between(z, z, tol)
    }

    /// The material at any height from `low` to `high` of the view, seen along the view's Z, as
    /// [`StockView::section_at`] gives one height: a superset of the model's material in that
    /// band (every point of it is inside, grown as there), as lines along the view's X and Y.
    /// For rest machining, which clears at one level what was left from there up to the level
    /// above (`cam-toolpath`'s `Remaining`).
    ///
    /// # Errors
    /// As [`StockView::section_at`], and [`SimError::Option`] when `low` is above `high`.
    pub fn section_between(&self, low: f64, high: f64, tol: f64) -> Result<Vec<Region2>, SimError> {
        self.section_between_with(low, high, tol, true)
    }

    /// [`StockView::section_between`], with the straight-down short cut of
    /// [`StockView::marked_squares`] taken (`quick`) or not: the two give the same regions.
    pub(crate) fn section_between_with(&self, low: f64, high: f64, tol: f64, quick: bool) -> Result<Vec<Region2>, SimError> {
        let tol = crate::positive("tol", tol)?;
        let low = crate::finite("low", low)?;
        let high = crate::finite("high", high)?;
        if low > high {
            return Err(SimError::Option { name: "low", why: format!("{low} is above high {high}") });
        }
        let up = self.to_stock.inverse();
        // The grown boxes that reach the band, and their extent in the view's XY.
        let mut lo = Vec2::new(f64::INFINITY, f64::INFINITY);
        let mut hi = Vec2::new(f64::NEG_INFINITY, f64::NEG_INFINITY);
        let mut any = false;
        if quick && self.straight() {
            // Straight down, a box's corners keep their XY whatever their height and its heights
            // are its own moved by the view's shift: each column is asked once, its intervals for
            // the band and its square for the extent (the same numbers as box by box).
            let s = self.stock;
            let (cnx, cny) = s.dims();
            let (g, gz) = self.growth();
            let flip = if self.to_stock.z == Vec3::Z { 1.0 } else { -1.0 };
            for j in 0..cny {
                for i in 0..cnx {
                    if !s.column(i, j).iter().any(|&(a, b)| {
                        // The interval's ends in the view: up the stock's Z, or down it in a
                        // flipped view, moved by the shift.
                        let (va, vb) = (flip * (a - gz) + up.shift.z, flip * (b + gz) + up.shift.z);
                        va.min(vb) <= high && low <= va.max(vb)
                    }) {
                        continue;
                    }
                    any = true;
                    let (x, y) = s.center(i, j);
                    for (cx, cy) in [(x - g, y - g), (x + g, y - g), (x - g, y + g), (x + g, y + g)] {
                        let c = up.point(Vec3::new(cx, cy, 0.0));
                        lo = Vec2::new(lo.x.min(c.x), lo.y.min(c.y));
                        hi = Vec2::new(hi.x.max(c.x), hi.y.max(c.y));
                    }
                }
            }
        } else {
            for (blo, bhi) in self.grown_boxes() {
                let (mut zl, mut zh) = (f64::INFINITY, f64::NEG_INFINITY);
                let mut corners = [Vec3::ZERO; 8];
                for (k, c) in corners.iter_mut().enumerate() {
                    *c = up.point(Vec3::new(
                        if k & 1 == 0 { blo.x } else { bhi.x },
                        if k & 2 == 0 { blo.y } else { bhi.y },
                        if k & 4 == 0 { blo.z } else { bhi.z },
                    ));
                    zl = zl.min(c.z);
                    zh = zh.max(c.z);
                }
                if zl <= high && low <= zh {
                    any = true;
                    for c in corners {
                        lo = Vec2::new(lo.x.min(c.x), lo.y.min(c.y));
                        hi = Vec2::new(hi.x.max(c.x), hi.y.max(c.y));
                    }
                }
            }
        }
        if !any {
            return Ok(Vec::new());
        }
        let (fx, fy) = (((hi.x - lo.x) / tol).ceil().max(1.0), ((hi.y - lo.y) / tol).ceil().max(1.0));
        if !(fx * fy <= MAX_SECTION_CELLS as f64) {
            return Err(SimError::TooMuchWork(format!(
                "a section of {fx} × {fy} squares of {tol} mm is more than {MAX_SECTION_CELLS}: use a larger tolerance"
            )));
        }
        let (nx, ny) = (fx as usize, fy as usize);
        let marked = self.marked_squares(low, high, tol, lo, nx, ny, quick);
        Ok(regions_of(&marked, nx, ny, lo, tol))
    }

    /// Whether the view stands square on the stock: straight down its Z or straight up it, with X
    /// and Y along the stock's, either way round. A turn worked out from a setup's own axes may be
    /// off by its last digits.
    #[must_use]
    pub fn square_on(&self) -> bool {
        let t = &self.to_stock;
        [t.x, t.y, t.z].iter().all(|a| [a.x, a.y, a.z].iter().filter(|c| c.abs() > 1e-12).count() == 1) && t.z.z.abs() > 0.5
    }

    /// As [`StockView::section_between`] with no sample squares: the squares of the stock's own
    /// columns that have material anywhere in the band, so a Conservative stock's section shows at
    /// most [`conservative_skin`] more than its real material across, and nothing on top. `None` in
    /// a view that isn't [`StockView::square_on`].
    ///
    /// # Errors
    /// [`SimError::Option`] for a height that isn't a finite number, or `low` above `high`.
    pub fn section_of_columns(&self, low: f64, high: f64) -> Result<Option<Vec<Region2>>, SimError> {
        let low = crate::finite("low", low)?;
        let high = crate::finite("high", high)?;
        if low > high {
            return Err(SimError::Option { name: "low", why: format!("{low} is above high {high}") });
        }
        let s = self.stock;
        let (cnx, cny) = s.dims();
        if !self.square_on() {
            return Ok(None);
        }
        if cnx == 0 || cny == 0 {
            return Ok(Some(Vec::new()));
        }
        let t = &self.to_stock;
        let (za, zb) = (t.point(Vec3::new(0.0, 0.0, low)).z, t.point(Vec3::new(0.0, 0.0, high)).z);
        let (band_lo, band_hi) = (za.min(zb), za.max(zb));
        let along = t.x.x.abs() > 0.5;
        // Which column stands at a place along a view axis, counted from the view's low side.
        let place = |k: usize, n: usize, up: bool| if up { k } else { n - 1 - k };
        let (nx, ny) = if along { (cnx, cny) } else { (cny, cnx) };
        let marked = solidcraft_cam_par::map(ny, |b| {
            (0..nx)
                .map(|a| {
                    let (i, j) = if along {
                        (place(a, cnx, t.x.x > 0.0), place(b, cny, t.y.y > 0.0))
                    } else {
                        (place(b, cnx, t.y.x > 0.0), place(a, cny, t.x.y > 0.0))
                    };
                    s.column(i, j).iter().any(|&(lo, hi)| lo <= band_hi && hi >= band_lo)
                })
                .collect::<Vec<bool>>()
        })
        .concat();
        // The grid's corners in the view.
        let up = self.to_stock.inverse();
        let half = 0.5 * s.cell();
        let ((x0, y0), (x1, y1)) = (s.center(0, 0), s.center(cnx - 1, cny - 1));
        let (p, q) = (up.point(Vec3::new(x0 - half, y0 - half, 0.0)), up.point(Vec3::new(x1 + half, y1 + half, 0.0)));
        Ok(Some(regions_of(&marked, nx, ny, Vec2::new(p.x.min(q.x), p.y.min(q.y)), s.cell())))
    }

    /// Whether the view looks straight down the stock's own Z, or straight up it (a flipped
    /// setup), exactly (turned about it at most): then a point's height in the stock is its
    /// height in the view moved by the shift (turned over when flipped), and its XY in one does
    /// not depend on its height in the other.
    fn straight(&self) -> bool {
        let t = &self.to_stock;
        (t.z == Vec3::Z || t.z == Vec3::new(0.0, 0.0, -1.0)) && t.x.z == 0.0 && t.y.z == 0.0
    }

    /// Which of the `nx × ny` sample squares of `tol` from `lo` (the view's XY) touch material
    /// grown by [`StockView::growth`] in the band `low..=high`, row after row. The rows are
    /// worked on every core, each on its own (the answer is the same on any number of cores).
    ///
    /// Seen straight down the stock's own Z ([`StockView::straight`], with `quick`), a square's
    /// box in the stock's frame has the same heights whatever the square, so which columns have
    /// material in the band is worked out once for all squares instead of interval by interval
    /// for each. With the view's X and Y along the stock's as well (either way round), the
    /// columns a square can touch are a run along each axis that depends on the square's place
    /// along that axis alone, so each run is worked out once and a square asks only whether any
    /// column of its two runs has material in the band (a table of running sums). The same
    /// numbers are compared the same way as square by square, so the same squares come out to
    /// the last one (a test holds the ways together).
    #[allow(clippy::too_many_arguments)]
    fn marked_squares(&self, low: f64, high: f64, tol: f64, lo: Vec2, nx: usize, ny: usize, quick: bool) -> Vec<bool> {
        let s = self.stock;
        let cell = s.cell();
        let (cnx, cny) = s.dims();
        let (g, gz) = self.growth();
        let (c0, d0) = s.center(0, 0);
        let t = &self.to_stock;
        let straight = quick && self.straight();
        // Straight down: every square's box runs between the same two heights of the stock.
        let (za, zb) = (t.point(Vec3::new(lo.x, lo.y, low)).z, t.point(Vec3::new(lo.x, lo.y, high)).z);
        let (band_lo, band_hi) = (za.min(zb), za.max(zb));
        let in_band: Vec<bool> = if straight {
            (0..cny)
                .flat_map(|j| (0..cnx).map(move |i| (i, j)))
                .map(|(i, j)| s.column(i, j).iter().any(|&(a, b)| a - gz <= band_hi && b + gz >= band_lo))
                .collect()
        } else {
            Vec::new()
        };
        let ri = |v: f64, o: f64, n: usize, up: bool| -> usize {
            let f = (v - o) / cell;
            let f = if up { f.floor() } else { f.ceil() };
            (f.max(0.0) as usize).min(n.saturating_sub(1))
        };
        // The view's X along the stock's X and its Y along the stock's Y, or the other way round.
        let along = straight && t.x.y == 0.0 && t.y.x == 0.0;
        let across = straight && t.x.x == 0.0 && t.y.y == 0.0;
        if (along || across) && cnx > 0 && cny > 0 {
            // For the squares at one place along a view axis: whether they are past the stock's
            // low side, and the run of columns (first, last) along the stock axis that view axis
            // runs along which they can touch.
            let runs = |n: usize, view_x: bool| -> Vec<(bool, Option<(usize, usize)>)> {
                // Which stock axis this view axis runs along.
                let stock_x = view_x == along;
                let (o, cn) = if stock_x { (c0, cnx) } else { (d0, cny) };
                (0..n)
                    .map(|k| {
                        let (mut qlo, mut qhi) = (f64::INFINITY, f64::NEG_INFINITY);
                        for d in [0.0, tol] {
                            let p = if view_x {
                                t.point(Vec3::new(lo.x + k as f64 * tol + d, lo.y, low))
                            } else {
                                t.point(Vec3::new(lo.x, lo.y + k as f64 * tol + d, low))
                            };
                            let q = if stock_x { p.x } else { p.y };
                            qlo = qlo.min(q);
                            qhi = qhi.max(q);
                        }
                        let past = qhi + g < o - 1e-9;
                        let (i0, i1) = (ri(qlo - g, o, cn, false), ri(qhi + g, o, cn, true));
                        let mut run: Option<(usize, usize)> = None;
                        for i in i0..=i1 {
                            let c = if stock_x { s.center(i, 0).0 } else { s.center(0, i).1 };
                            if c + g < qlo || c - g > qhi {
                                continue;
                            }
                            run = Some(run.map_or((i, i), |(first, _)| (first, i)));
                        }
                        (past, run)
                    })
                    .collect()
            };
            let (by_a, by_b) = (runs(nx, true), runs(ny, false));
            // Running sums of the columns with material in the band: sums[(j, i)] counts those
            // of columns below j and before i.
            let w = cnx + 1;
            let mut sums = vec![0u32; w * (cny + 1)];
            for j in 0..cny {
                let mut row = 0u32;
                for i in 0..cnx {
                    row += u32::from(in_band.get(j * cnx + i).copied().unwrap_or(false));
                    let above = sums.get(j * w + i + 1).copied().unwrap_or(0);
                    if let Some(v) = sums.get_mut((j + 1) * w + i + 1) {
                        *v = above + row;
                    }
                }
            }
            let count = |(i0, i1): (usize, usize), (j0, j1): (usize, usize)| -> u32 {
                let at = |j: usize, i: usize| sums.get(j * w + i).copied().unwrap_or(0);
                (at(j1 + 1, i1 + 1) + at(j0, i0)).wrapping_sub(at(j0, i1 + 1) + at(j1 + 1, i0))
            };
            let mut marked = vec![false; nx * ny];
            for (b, (past_b, run_b)) in by_b.iter().enumerate() {
                for (a, (past_a, run_a)) in by_a.iter().enumerate() {
                    if *past_a || *past_b {
                        continue;
                    }
                    let (Some(ra), Some(rb)) = (run_a, run_b) else { continue };
                    // The runs along the stock's X and Y.
                    let (ri_x, ri_y) = if along { (*ra, *rb) } else { (*rb, *ra) };
                    if count(ri_x, ri_y) > 0
                        && let Some(m) = marked.get_mut(b * nx + a)
                    {
                        *m = true;
                    }
                }
            }
            return marked;
        }
        // Whether the sample square at `(u0, v0)` touches material between these two heights.
        let touches = |[u0, v0]: [f64; 2], [low, high]: [f64; 2]| -> bool {
            // The square's box in the stock's frame.
            let mut qlo = Vec3::new(f64::INFINITY, f64::INFINITY, f64::INFINITY);
            let mut qhi = -qlo;
            for (du, dv) in [(0.0, 0.0), (tol, 0.0), (0.0, tol), (tol, tol)] {
                for z in [low, high] {
                    let p = t.point(Vec3::new(u0 + du, v0 + dv, z));
                    qlo = qlo.min(p);
                    qhi = qhi.max(p);
                    if straight {
                        // The other height moves the corner along the stock's Z only.
                        break;
                    }
                }
            }
            if straight {
                qlo.z = band_lo;
                qhi.z = band_hi;
            }
            // Columns whose grown box can overlap it: centres within the growth of it.
            if qhi.x + g < c0 - 1e-9 || qhi.y + g < d0 - 1e-9 {
                return false;
            }
            let (i0, i1) = (ri(qlo.x - g, c0, cnx, false), ri(qhi.x + g, c0, cnx, true));
            let (j0, j1) = (ri(qlo.y - g, d0, cny, false), ri(qhi.y + g, d0, cny, true));
            for j in j0..=j1 {
                for i in i0..=i1 {
                    let (x, y) = s.center(i, j);
                    if x + g < qlo.x || x - g > qhi.x || y + g < qlo.y || y - g > qhi.y {
                        continue;
                    }
                    if straight {
                        if in_band.get(j * cnx + i).copied().unwrap_or(false) {
                            return true;
                        }
                    } else if s.column(i, j).iter().any(|&(za, zb)| za - gz <= qhi.z && zb + gz >= qlo.z) {
                        return true;
                    }
                }
            }
            false
        };
        // In a tilted view a square's box leans over in the stock's frame, so its box there is
        // wider the taller the band: a wall an earlier tool cut 3 mm deep showed half a millimetre
        // too thick from 10 degrees over. So a band that touches is halved until each part leans
        // by half a square at most, and one of them has to touch.
        let lean = if straight { 0.0 } else { t.vector(Vec3::Z).x.det_hypot(t.vector(Vec3::Z).y) };
        let row = |b: usize| -> Vec<bool> {
            let mut parts = Vec::new();
            (0..nx)
                .map(|a| {
                    let corner = [lo.x + a as f64 * tol, lo.y + b as f64 * tol];
                    parts.clear();
                    parts.push([low, high]);
                    while let Some([l, h]) = parts.pop() {
                        if !touches(corner, [l, h]) {
                            continue;
                        }
                        let mid = 0.5 * (l + h);
                        if lean * (h - l) <= 0.5 * tol || mid <= l || mid >= h {
                            return true;
                        }
                        parts.push([l, mid]);
                        parts.push([mid, h]);
                    }
                    false
                })
                .collect()
        };
        solidcraft_cam_par::map(ny, row).concat()
    }
}

/// The regions a grid of marked squares covers: the boundary between marked and unmarked
/// squares traced into loops (marked on the left, so outer loops run counter-clockwise and holes
/// clockwise), squares touching only at a corner kept apart.
fn regions_of(marked: &[bool], nx: usize, ny: usize, origin: Vec2, size: f64) -> Vec<Region2> {
    let at = |a: i64, b: i64| {
        a >= 0 && b >= 0 && (a as usize) < nx && (b as usize) < ny && marked.get(b as usize * nx + a as usize).copied().unwrap_or(false)
    };
    // Directed boundary edges between grid vertices, keyed by their start.
    let mut out: std::collections::HashMap<(i64, i64), Vec<(i64, i64)>> = std::collections::HashMap::new();
    let mut count = 0usize;
    for b in 0..ny as i64 {
        for a in 0..nx as i64 {
            if !at(a, b) {
                continue;
            }
            let mut edge = |from: (i64, i64), to: (i64, i64)| {
                out.entry(from).or_default().push(to);
                count += 1;
            };
            if !at(a, b - 1) {
                edge((a, b), (a + 1, b));
            }
            if !at(a + 1, b) {
                edge((a + 1, b), (a + 1, b + 1));
            }
            if !at(a, b + 1) {
                edge((a + 1, b + 1), (a, b + 1));
            }
            if !at(a - 1, b) {
                edge((a, b + 1), (a, b));
            }
        }
    }
    // Trace loops, turning left where two edges leave one vertex.
    let mut loops: Vec<Vec<(i64, i64)>> = Vec::new();
    let mut starts: Vec<(i64, i64)> = out.keys().copied().collect();
    starts.sort_unstable();
    for s in starts {
        while let Some(first) = out.get_mut(&s).and_then(Vec::pop) {
            let mut pts = vec![s];
            let mut prev = s;
            let mut cur = first;
            let mut guard = 0usize;
            while cur != s && guard <= count {
                guard += 1;
                pts.push(cur);
                let dir = (cur.0 - prev.0, cur.1 - prev.1);
                let Some(nexts) = out.get_mut(&cur) else { break };
                // Left of (dx, dy) is (−dy, dx); then straight; then right.
                let pick = [(-dir.1, dir.0), dir, (dir.1, -dir.0)]
                    .iter()
                    .find_map(|d| nexts.iter().position(|n| (n.0 - cur.0, n.1 - cur.1) == *d))
                    .unwrap_or(0);
                if pick >= nexts.len() {
                    break;
                }
                let next = nexts.swap_remove(pick);
                prev = cur;
                cur = next;
            }
            loops.push(pts);
        }
    }
    // Drop the corners where a loop runs straight on.
    let simplify = |pts: &[(i64, i64)]| -> Vec<(i64, i64)> {
        let n = pts.len();
        (0..n)
            .filter_map(|k| {
                let p = *pts.get((k + n - 1) % n)?;
                let c = *pts.get(k)?;
                let q = *pts.get((k + 1) % n)?;
                let cross = (c.0 - p.0) * (q.1 - c.1) - (c.1 - p.1) * (q.0 - c.0);
                (cross != 0).then_some(c)
            })
            .collect()
    };
    let point = |v: (i64, i64)| Vec2::new(origin.x + v.0 as f64 * size, origin.y + v.1 as f64 * size);
    let area = |pts: &[(i64, i64)]| -> f64 {
        let n = pts.len();
        (0..n).filter_map(|k| Some((*pts.get(k)?, *pts.get((k + 1) % n)?))).map(|(a, b)| (a.0 * b.1 - b.0 * a.1) as f64).sum::<f64>() / 2.0
    };
    let to_loop = |pts: &[(i64, i64)]| Loop2 {
        segs: (0..pts.len()).filter_map(|k| Some(Seg2::Line { a: point(*pts.get(k)?), b: point(*pts.get((k + 1) % pts.len())?) })).collect(),
    };
    // Whether a point is inside a loop (crossings of a ray along +X).
    let inside = |pts: &[(i64, i64)], x: f64, y: f64| -> bool {
        let n = pts.len();
        let mut c = false;
        for k in 0..n {
            let (Some(a), Some(b)) = (pts.get(k), pts.get((k + 1) % n)) else { continue };
            let (ax, ay, bx, by) = (a.0 as f64, a.1 as f64, b.0 as f64, b.1 as f64);
            if (ay > y) != (by > y) && x < ax + (y - ay) / (by - ay) * (bx - ax) {
                c = !c;
            }
        }
        c
    };
    let loops: Vec<Vec<(i64, i64)>> = loops.iter().map(|l| simplify(l)).filter(|l| l.len() >= 4).collect();
    let mut outers: Vec<(Vec<(i64, i64)>, f64, Vec<Loop2>)> = Vec::new();
    let mut holes: Vec<Vec<(i64, i64)>> = Vec::new();
    for l in loops {
        let a = area(&l);
        if a > 0.0 {
            outers.push((l, a, Vec::new()));
        } else {
            holes.push(l);
        }
    }
    for h in holes {
        // A square centre just left of the hole's first edge is marked, and in the hole's outer.
        let (Some(a), Some(b)) = (h.first(), h.get(1)) else { continue };
        let d = ((b.0 - a.0).signum(), (b.1 - a.1).signum());
        let (x, y) = (a.0 as f64 + d.0 as f64 * 0.5 - d.1 as f64 * 0.5, a.1 as f64 + d.1 as f64 * 0.5 + d.0 as f64 * 0.5);
        let best = outers.iter_mut().filter(|(o, _, _)| inside(o, x, y)).min_by(|p, q| p.1.total_cmp(&q.1));
        if let Some((_, _, hs)) = best {
            hs.push(to_loop(&h));
        }
    }
    outers.into_iter().map(|(o, _, holes)| Region2 { outer: to_loop(&o), holes }).collect()
}
