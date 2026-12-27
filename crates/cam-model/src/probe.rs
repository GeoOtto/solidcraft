//! Probing: a spindle probe measures the part and updates the setup's work offset, so the
//! operations after it cut from where the part really is. Plan: `cam-plan/Plan - Probing
//! (2026-12-06).md` (Verify Vera OK at 51354b1d).
//!
//! The cycles are the ones the Renishaw Inspection Plus macros measure (*Inspection Plus software
//! for Haas machining centres, programming manual*, Renishaw H-2000-6222, 2008, the copy Haas
//! publishes; "the manual" below, cited by chapter-page). A post turns a [`ProbeCycle`] into its
//! control's macro call; everything that checks a probe path (the strategy's clearance check,
//! simulation, the program reader) checks [`ProbeCycle::expanded`], the moves the stylus really
//! makes, never only the nominal touch.

use cad_geom::det::DetMath;
use serde::{Deserialize, Serialize};

use crate::Vec3;
use crate::toolpath::{Move, MoveKind};
use crate::zero::{ZeroGeometry, ZeroPick};
use crate::{OperationKind, Setup, Strategy};

/// The shop's overtravel on every probing operation (0.4 in, Fusion usage survey section 4), mm.
pub const DEFAULT_OVERTRAVEL: f64 = 10.16;
/// The shop's measuring feed on every probing operation (40 in/min), mm/min.
pub const DEFAULT_PROBE_FEED: f64 = 1016.0;
/// The radial clearance outside an external feature before the drop to the measuring height:
/// the manual's default R (p. 3-3, "5 mm (0.200 in)"), taken at its inch value because the shop
/// works in inches. mm.
pub const DEFAULT_PROBE_CLEARANCE: f64 = 5.08;
/// How far short of a touch's expected contact the part may be met without counting as the
/// probe tripping early on another surface, mm ([`ProbeCycle::expanded_touches`]). Above the
/// simulation's part-check tolerance and resolution (0.01 + 0.05), so a surface exactly where
/// it is expected never reads as early; small beside the shop's 10.16 mm overtravel and below
/// anything a programmer would mean as a different surface.
pub const TOUCH_TOL: f64 = 0.1;
/// How far a wall must run below the ball's widest point, and how far below the wall's top the
/// ball's top stays, mm, where the depth is worked out: the tip is then the ball's diameter and
/// this much below the top.
pub const WALL_MARGIN: f64 = 1.0;

/// What a probing operation measures: the 12 types the shop uses (survey, in order of use) plus
/// the rectangular pocket that pairs with the rectangular boss. The size of a web, pocket, bore or
/// boss is read from the picked geometry, so it is on the [`ProbeCycle`], not here. The angle
/// types make a [`ProbeCycle::Angle`], but no post emits it until the manual's P9843 page is
/// cited.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeKind {
    SurfaceZ,
    /// A rectangular boss: a web in X, then a web in Y (two cycles).
    RectBoss,
    WebX,
    WebY,
    AngleX,
    SurfaceX,
    SurfaceY,
    Bore,
    AngleY,
    Boss,
    PocketX,
    PocketY,
    /// A rectangular hole: a pocket in X, then a pocket in Y (two cycles).
    RectPocket,
    /// An outside corner of the part: the Y face, then the X face (manual p. 7-17, P9816). The
    /// shop's VF-2SS programs find a part's corner this way.
    CornerExternal,
    /// An inside corner (manual p. 7-13, P9815).
    CornerInternal,
}

impl ProbeKind {
    /// Whether the setup's stock alone says what is touched when the stock is measured
    /// ([`Probe::from_stock`]): its top, its width in X or Y, its four sides, or a round blank's
    /// outside. The other types need a pick that says which side of the stock is meant.
    #[must_use]
    pub fn found_on_stock(self) -> bool {
        use ProbeKind as K;
        matches!(self, K::SurfaceZ | K::WebX | K::WebY | K::RectBoss | K::Boss)
    }

    /// Whether the type measures a size (a diameter or a width), which can be checked against a
    /// tolerance.
    #[must_use]
    pub fn measures_size(self) -> bool {
        use ProbeKind as K;
        matches!(self, K::RectBoss | K::RectPocket) || self.corrects_tool()
    }

    /// Whether the type can correct a tool's offset: one size, in one cycle. A rectangle is two
    /// cycles, and each would add the same tool error to the offset.
    #[must_use]
    pub fn corrects_tool(self) -> bool {
        use ProbeKind as K;
        matches!(self, K::Bore | K::Boss | K::WebX | K::WebY | K::PocketX | K::PocketY)
    }
}

/// The shop's default angle tolerance, degrees: past it the control alarms instead of cutting a
/// part that badly turned (angle plan, until the shop gives its own number).
pub const DEFAULT_ANGLE_TOLERANCE: f64 = 0.5;

/// What the post does with a measured angle (angle plan, George 2026-12-08: "rotation or
/// turning c").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AngleUse {
    /// The program turns the operations after it in the same setup by the measured angle (G68
    /// on the Haas verticals).
    Rotate,
    /// The work offset's C is corrected by the measured angle, on a machine whose table turns
    /// about Z (the UMCs).
    TurnC,
    /// Measure and alarm past the tolerance only. What every file saved before this choice
    /// existed reads as.
    #[default]
    CheckOnly,
}

/// An angle probe's settings (`Probe::angle`): what the angle is used for and how far off it may
/// be before the control alarms. Read only on an [`ProbeKind::AngleX`] or [`ProbeKind::AngleY`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct AngleSettings {
    #[serde(default, rename = "use")]
    pub apply: AngleUse,
    /// Plus or minus, degrees. The control alarms past it in every mode (Verify Vera on #330).
    /// The manual's B on O9843 (p. 9-38): plus or minus this many degrees, past which the
    /// control flags the angle out of tolerance. Degrees, as the shop and the macro speak them
    /// (the model's other angles are radians).
    #[serde(default = "default_angle_tolerance")]
    pub tolerance_deg: f64,
}

fn default_angle_tolerance() -> f64 {
    DEFAULT_ANGLE_TOLERANCE
}

impl Default for AngleSettings {
    fn default() -> Self {
        AngleSettings { apply: AngleUse::CheckOnly, tolerance_deg: DEFAULT_ANGLE_TOLERANCE }
    }
}

impl AngleSettings {
    pub(crate) fn is_default(&self) -> bool {
        *self == AngleSettings::default()
    }

    /// The default for a new angle probe on a machine: turn C where the table turns about Z,
    /// rotate the program everywhere else (George's answer).
    pub fn for_machine(has_c_table: bool) -> Self {
        AngleSettings { apply: if has_c_table { AngleUse::TurnC } else { AngleUse::Rotate }, ..AngleSettings::default() }
    }

    /// Whether the tolerance is usable: a positive number below 45 degrees (two touches on a
    /// face can't tell a turn of 45 degrees or more from a different face).
    pub fn check(&self) -> Result<(), String> {
        if self.tolerance_deg.is_finite() && self.tolerance_deg > 0.0 && self.tolerance_deg < 45.0 {
            Ok(())
        } else {
            Err(format!("angle tolerance must be a number of degrees above 0 and below 45, not {}", self.tolerance_deg))
        }
    }
}

/// The built-in size tolerance of a size check, plus or minus, mm: 0.005 in, the shop's
/// title-block tolerance for three-place dimensions (George, 2026-12-20).
pub const DEFAULT_SIZE_TOLERANCE: f64 = 0.127;
/// The built-in limit on a tool correction, mm: 0.010 in on the whole size (George, 2026-12-22).
/// A bigger error is a chip, a wrong tool or a bad touch, not wear.
pub const DEFAULT_CORRECTION_LIMIT: f64 = 0.254;

/// A limit on a tool correction stays under this, mm (0.1 in, on the whole size): cutter comp comes
/// on over a straight no shorter than that, which must be longer than any correction it takes up
/// (Verify Vera, 2026-12-23).
pub const MAX_CORRECTION_LIMIT: f64 = 2.54;

/// How far past a null band the limit sits when a file gives a null band and no limit, mm: 0.001 in.
const LIMIT_PAST_NULL_BAND: f64 = 0.0254;

/// The limit of a tool correction whose file has none: the built-in one, or just past a null band
/// that reaches it, so a design saved before the limit existed still opens and generates.
fn missing_correction_limit(null_band: f64) -> f64 {
    DEFAULT_CORRECTION_LIMIT.max(null_band + LIMIT_PAST_NULL_BAND)
}

/// [`ProbeUpdate`] as files hold it: the limit may be missing.
#[derive(Deserialize)]
#[serde(tag = "set", rename_all = "snake_case")]
enum SavedProbeUpdate {
    WorkOffset,
    ToolOffset {
        tool: String,
        #[serde(default)]
        null_band: f64,
        limit: Option<f64>,
    },
    CheckSize {
        tolerance: f64,
    },
}

impl From<SavedProbeUpdate> for ProbeUpdate {
    fn from(saved: SavedProbeUpdate) -> Self {
        match saved {
            SavedProbeUpdate::WorkOffset => ProbeUpdate::WorkOffset,
            SavedProbeUpdate::ToolOffset { tool, null_band, limit } => {
                ProbeUpdate::ToolOffset { tool, null_band, limit: limit.unwrap_or_else(|| missing_correction_limit(null_band)) }
            }
            SavedProbeUpdate::CheckSize { tolerance } => ProbeUpdate::CheckSize { tolerance },
        }
    }
}

/// What a probing operation's measurement updates on the control.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "set", rename_all = "snake_case", from = "SavedProbeUpdate")]
pub enum ProbeUpdate {
    /// The setup's work offset (the manual's S, p. 3-3: "The work offset number which will be
    /// set"). The default, and what every file saved before this choice existed reads as.
    #[default]
    WorkOffset,
    /// A tool's offset (the manual's T, p. 3-3: "This is the tool offset number to be updated"):
    /// a bore or boss cut by `tool` is measured and that tool's diameter offset is corrected by
    /// the error, so its next cut comes out on size. No work offset is set. Only on a bore, a
    /// boss, a web or a pocket (P9814's and P9812's format lines, pp. 7-10, 7-6), one cycle to an
    /// operation ([`ProbeKind::corrects_tool`]).
    ToolOffset {
        /// The id of the tool in the job whose offset is updated (never the probe itself). The
        /// post writes that tool's diameter offset number as T.
        tool: String,
        /// The manual's V (p. 3-3): "the tolerance zone where no tool offset adjustment
        /// occurs", plus or minus, mm. 0 (the manual's default) updates on any error.
        null_band: f64,
        /// The manual's U (p. 3-3): past this error, plus or minus on the whole size (a diameter
        /// or a width), mm, the offset is not updated and the machine stops. Files saved before
        /// the limit existed read as [`DEFAULT_CORRECTION_LIMIT`], or just past a null band that
        /// reaches it.
        limit: f64,
    },
    /// Nothing: the size is measured and the machine stops when it is out by more than
    /// `tolerance` (the manual's H, p. 3-2: "The tolerance value of a feature dimension being
    /// measured"), plus or minus on the whole size, mm.
    CheckSize { tolerance: f64 },
}

impl ProbeUpdate {
    pub(crate) fn is_work_offset(&self) -> bool {
        matches!(self, ProbeUpdate::WorkOffset)
    }

    /// Whether `probe` can carry this update, and its values are usable: a tool offset only on
    /// one cycle that measures a size, naming a tool, with a null band not below 0 and a limit
    /// past it; a size check only on a type that measures a size, with a tolerance above 0.
    pub fn check(&self, probe: ProbeKind) -> Result<(), String> {
        match self {
            ProbeUpdate::WorkOffset => Ok(()),
            ProbeUpdate::ToolOffset { tool, null_band, limit } => {
                if !probe.corrects_tool() {
                    return Err(if probe.measures_size() {
                        "two sizes measured in one toolpath would correct the tool twice: probe the X or the Y width".into()
                    } else {
                        "a probe corrects a tool only from a size: a bore, a boss, a web or a pocket".into()
                    });
                }
                if tool.trim().is_empty() {
                    return Err("name the tool whose offset the probe updates".into());
                }
                if !(null_band.is_finite() && *null_band >= 0.0) {
                    return Err(format!("probe null band must be a number not below 0, not {null_band}"));
                }
                if !(limit.is_finite() && *limit > *null_band) {
                    return Err(format!("the most a probe may correct a tool by must be above its null band {null_band}, not {limit}"));
                }
                if *limit >= MAX_CORRECTION_LIMIT {
                    return Err("the most a probe may correct a tool by must be under 0.1 in (2.54 mm)".into());
                }
                Ok(())
            }
            ProbeUpdate::CheckSize { tolerance } => {
                if !probe.measures_size() {
                    return Err("a size is checked on a bore, a boss, a web, a pocket or a rectangle".into());
                }
                finite_positive("size tolerance", *tolerance)
            }
        }
    }
}

/// A probing operation's settings (`Strategy::Probe`). Lengths mm, feeds mm/min.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Probe {
    /// What is measured. Named `probe`, not `kind`: an operation's JSON already has a `kind`
    /// (three axis or positional) beside the strategy's fields.
    pub probe: ProbeKind,
    /// The picked faces or edges, spelled `<body>::<name>` like every other strategy's picks.
    pub target: Vec<String>,
    /// How far past the expected surface each touch may run before the control alarms (the
    /// manual's Q). Default [`DEFAULT_OVERTRAVEL`].
    #[serde(default = "default_overtravel")]
    pub overtravel: f64,
    /// The protected-move and measuring feed. Default [`DEFAULT_PROBE_FEED`].
    #[serde(default = "default_feed")]
    pub feed: f64,
    /// The manual's R: the clearance outside an external feature before the drop, and the
    /// distance a surface cycle starts off its face. Default [`DEFAULT_PROBE_CLEARANCE`].
    #[serde(default = "default_clearance")]
    pub clearance: f64,
    /// Measure the setup's stock box instead of the model (10 of 317 operations in the survey).
    /// Nothing needs picking for a type the stock answers alone ([`ProbeKind::found_on_stock`]).
    #[serde(default)]
    pub from_stock: bool,
    /// Faces picked on the setup's stock or its workholding, beside the part faces in `target`
    /// (George, 2026-12-23: "i need to be able to select the stock box or fixture with the
    /// probe"). Spelled as a setup's zero picks are, and only [`Probe::pick_name`]'s kinds: a
    /// stock pick is `+x -x +y -y +z` on a box, `+z` or the axis on a round blank, or a stock
    /// body's own face name; a fixture's names its use, body and face. With any stock pick the
    /// stock is what the probe meets, not the part inside it, and `from_stock`'s own picks are not
    /// made. Left out of the file when empty, so older files read and write unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub picks: Vec<ZeroPick>,
    /// The stock still on the picked faces, each measured square to itself, mm: what the
    /// semi-finish left. The cycle then expects the feature that much heavier (a bore smaller, a
    /// boss bigger by twice this), so the error it finds is the tool's, not the stock's. Not used
    /// with `from_stock`. Left out of the file when 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub stock_left: f64,
    /// What the measurement updates: the setup's work offset (default) or a tool's offset. Left
    /// out of the file when it is the work offset, so older files read and write unchanged.
    #[serde(default, skip_serializing_if = "ProbeUpdate::is_work_offset")]
    pub update: ProbeUpdate,
    /// What an angle probe's result is used for, and its tolerance: the operation's setting, the
    /// one the form edits. The toolpath copies it onto each [`ProbeCycle::Angle`] it plans (as
    /// `update` is copied onto each probe move), so the post reads it there; a cycle is only ever
    /// made from this. Left out of the file when it is the default (check only, 0.5 degrees), so
    /// older files read and write unchanged.
    #[serde(default, skip_serializing_if = "AngleSettings::is_default")]
    pub angle: AngleSettings,
    /// Print the result after each measuring cycle (the manual's W, p. 3-3, "Print data"). The
    /// shop's bore checks that correct a tool end `T4. V0. W2.` (Bill's read-only search of the
    /// shop's programs, 2026-12-20). Left out of the file when off, so older files read and
    /// write unchanged.
    #[serde(default, skip_serializing_if = "ProbePrint::is_off")]
    pub print: ProbePrint,
    /// How far the tip goes below the top of the walls measured (the lowest of their tops), mm.
    /// `None`: worked out from the ball, the wall and the fixtures under it. Not used on a Z
    /// surface. Left out of the file when `None`, so older files read and write unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<f64>,
}

/// The most faces a probing may pick on the stock and the workholding: a cycle takes four at most,
/// and one operation may make several cycles. Bounds hostile input.
pub const MAX_PROBE_PICKS: usize = 64;

impl Probe {
    /// The face or round wall a stock or workholding pick names, for the picks a probe can touch;
    /// `None` for a pick on the part (those are in [`Probe::target`]) and for edges, corners,
    /// datums and anything a newer version wrote.
    #[must_use]
    pub fn pick_name(pick: &ZeroPick) -> Option<&str> {
        let (ZeroPick::Stock { geometry } | ZeroPick::Fixture { geometry, .. } | ZeroPick::DesignFixture { geometry, .. }) = pick else {
            return None;
        };
        match geometry {
            ZeroGeometry::Face { name } | ZeroGeometry::Axis { name } => Some(name),
            _ => None,
        }
    }

    /// Whether the probe touches the stock: asked for as a whole ([`Probe::from_stock`]) or by a
    /// pick on it.
    #[must_use]
    pub fn on_stock(&self) -> bool {
        self.from_stock || self.picks.iter().any(|p| matches!(p, ZeroPick::Stock { .. }))
    }

    /// Whether every pick is on the workholding: a vise probed before the stock goes in.
    #[must_use]
    pub fn only_workholding(&self) -> bool {
        !self.from_stock && self.target.is_empty() && !self.picks.is_empty() && !self.on_stock()
    }
}

/// Whether a probing operation prints its results, and how it numbers them (the manual's W,
/// H-2000-6222 p. 3-3 and each cycle's page, e.g. p. 7-15).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbePrint {
    /// No W: nothing printed.
    #[default]
    Off,
    /// `W1.`: print, the feature number goes up by 1 ("Feature no. +1").
    NextFeature,
    /// `W2.`: print, the component number goes up by 1 and the feature number starts at 1
    /// ("Component no. +1 feature no. 1").
    NextComponent,
}

impl ProbePrint {
    pub(crate) fn is_off(&self) -> bool {
        *self == ProbePrint::Off
    }
}

pub(crate) fn is_zero(v: &f64) -> bool {
    *v == 0.0
}
fn default_overtravel() -> f64 {
    DEFAULT_OVERTRAVEL
}
fn default_feed() -> f64 {
    DEFAULT_PROBE_FEED
}
fn default_clearance() -> f64 {
    DEFAULT_PROBE_CLEARANCE
}

/// A linear axis of the toolpath's frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeAxis {
    X,
    Y,
    Z,
}

impl ProbeAxis {
    fn index(self) -> usize {
        match self {
            ProbeAxis::X => 0,
            ProbeAxis::Y => 1,
            ProbeAxis::Z => 2,
        }
    }
}

/// One measuring cycle. Points are the probe's tip, like every move's `to`: the lowest point of
/// the stylus ball, the point its length offset is set to; the ball's centre is the stylus radius
/// above it. The cycle starts where the `MoveKind::Probe` move's `to` puts the tip (the protected
/// move before it took it there):
/// - `Surface`: on the face's normal, off the face (manual p. 7-2: "adjacent to the surface");
///   `target` is the expected surface's coordinate on `axis`, and the cycle moves toward it.
/// - `Web` and `Boss`: on the feature's centre line, above the feature (manual pp. 7-5, 7-9);
///   `z` is the absolute measuring height (pp. 7-6, 7-10).
/// - `Pocket` and `Bore`: at the feature's centre, already at the measuring height.
/// - `Corner`: already at the measuring height (the manual's examples, pp. 7-16 and 7-20, go
///   down with a protected move first), off the corner on its diagonal: outside both faces for
///   an external corner, inside both for an internal one. `x` and `y` are the corner's nominal
///   position (the manual's X and Y inputs, pp. 7-14, 7-18). The second touch on each face (the
///   manual's I and J) is not used: two touches, the corner taken as square to the axes
///   (p. 7-13), which is how the shop calls it.
///
/// - `Angle`: off the face on its normal, level with the middle of the two touches, already at
///   the measuring height (manual p. 9-38, O9843: no Z move of its own, the stylus beside the
///   surface at the measuring height). `axis` is the direction the stylus moves to touch (the
///   manual's X or Y word: X for a face running near Y, Y for one running near X); `target` is
///   where the face is expected on `axis` midway between the two touches (the manual's X or Y);
///   `spacing` is the distance between the touches along the other axis (the manual's D);
///   `nominal_deg` is the face's direction in degrees from +X, counterclockwise seen from +Z (the
///   manual's A, whose default is 90 probing X and 0 probing Y); `angle` is what the result is
///   used for, copied from the operation's [`Probe::angle`].
///
/// `axis` of a `Web`, `Pocket` or `Angle` is X or Y, never Z.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cycle", rename_all = "snake_case")]
pub enum ProbeCycle {
    Surface { axis: ProbeAxis, target: f64 },
    Web { axis: ProbeAxis, width: f64, z: f64 },
    Pocket { axis: ProbeAxis, width: f64 },
    Bore { diameter: f64 },
    Boss { diameter: f64, z: f64 },
    Corner { internal: bool, x: f64, y: f64 },
    Angle { axis: ProbeAxis, target: f64, spacing: f64, nominal_deg: f64, angle: AngleSettings },
}

/// Why a probe cycle was left out of its toolpath (`FindingKind::ProbeCycleLeftOut`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeLeftOut {
    /// No clear way down to the start point or the measuring height.
    NoClearApproach,
    /// The wall does not reach 1 mm below the stylus's contact height.
    WallTooShort,
    /// A fixture stands too close under the bore's ball; a [`crate::FindingKind::Note`] beside it
    /// names the fixture.
    FixtureUnder,
    /// The expanded cycle meets something other than its target (a vise jaw, the part's far side).
    Collision,
    /// The feature is too narrow for the stylus.
    TooNarrow,
    /// A cycle no post emits yet. No toolpath makes it now (the angle cycles are planned, and the
    /// post leaves them out until P9843 is cited); kept so findings saved earlier still read.
    NotSupported,
}

fn finite_positive(name: &str, v: f64) -> Result<(), String> {
    if v.is_finite() && v > 0.0 { Ok(()) } else { Err(format!("probe {name} must be a positive number, not {v}")) }
}

fn lin(to: Vec3, feed: f64) -> Move {
    Move { role: crate::MoveRole::Auto, kind: MoveKind::Linear, to, axis: [0.0, 0.0, 1.0], feed }
}

fn with(p: Vec3, i: usize, v: f64) -> Vec3 {
    let mut q = p;
    q[i] = v;
    q
}

impl ProbeCycle {
    /// The tip's moves for the whole cycle, as `Linear` moves at `feed`, starting from
    /// `start` (the probe move's `to`) and ending back there. `stylus_radius` is half the probe
    /// tool's ball, `overtravel` the manual's Q and `clearance` its R. Every touch is taken to run
    /// its full overtravel past the expected surface, the farthest the stylus can go before the
    /// control alarms, so the moves bound every place the stylus can be.
    ///
    /// - Surface: one move along `axis` toward `target`, to the ball touching the surface plus Q
    ///   past it, and back. Across X or Y the ball touches with the tip one stylus radius short of
    ///   the surface; coming down onto a Z face the tip touches it; coming up under one, the tip is
    ///   a ball diameter below it.
    /// - Web (both sides) and boss (+X, -X, +Y, -Y): out at the start height to the feature's
    ///   half width + R + the stylus radius, down to `z`, in to the wall plus Q, back out, up
    ///   (R before the Z move, manual p. 3-3; Fig. 7.6). The manual does not list the order of
    ///   the sides; the moves cover both sides and both directions, so a checker that sweeps all
    ///   of them misses nothing whatever order the control uses.
    /// - Pocket (both sides) and bore (four directions): from the centre out to the wall plus Q,
    ///   and back. No Z move.
    /// - Corner: the Y face first, then the X face, then back to the start (manual pp. 7-13,
    ///   7-17). Internal: from the start straight at each face, to the face plus Q, and back.
    ///   External: along X past the corner by as far as the start is short of it (Fig. on
    ///   p. 7-17: "a and b are equal", "The start point establishes the distance to the first
    ///   measuring position"), in at the Y face plus Q, back out and back to the start; then
    ///   the same along Y for the X face ("c and d are equal"). No Z move. The manual does not
    ///   draw the way between the two faces; back through the start is the only way round the
    ///   outside of the corner that stays off the part, and it is what is checked.
    /// - Angle: along the face (the other linear axis) half the spacing one way, in toward the
    ///   face to the ball touching it plus Q past, back out, the same at half the spacing the other
    ///   way, and back to the start. The face's expected place at each touch follows `nominal_deg`;
    ///   on a face turned by t from square to `axis`, the ball's centre touches r / cos t from the
    ///   face along `axis`.
    ///   No Z move. Both touches are swept whichever comes first on the control.
    ///
    /// Refuses (Err) a value that is not a positive number, a web or pocket on Z, a surface start
    /// already at or past the touch point, a web or boss whose `z` is not below the start,
    /// a pocket or bore too narrow for the stylus, and a corner whose start is not more than
    /// the stylus radius off both faces, and an angle cycle on Z, with a spacing not above twice
    /// the stylus radius, a face more than 45 degrees off square to `axis`, a bad tolerance, a
    /// start not clear of the face by more than r / cos t at either touch, and a start on
    /// different sides of the face at the two touches.
    pub fn expanded(&self, start: Vec3, stylus_radius: f64, overtravel: f64, clearance: f64, feed: f64) -> Result<Vec<Move>, String> {
        finite_positive("stylus radius", stylus_radius)?;
        finite_positive("overtravel", overtravel)?;
        finite_positive("clearance", clearance)?;
        finite_positive("feed", feed)?;
        if !start.iter().all(|v| v.is_finite()) {
            return Err("probe start point must be finite".into());
        }
        let (r, q, rc) = (stylus_radius, overtravel, clearance);
        let mut out = Vec::new();
        match *self {
            ProbeCycle::Surface { axis, target } => {
                if !target.is_finite() {
                    return Err("probe surface target must be finite".into());
                }
                let i = axis.index();
                let gap = target - start[i];
                let dir = gap.signum();
                // Where the tip is when the ball touches, short of `target` along `dir`.
                let short = match axis {
                    ProbeAxis::Z if dir < 0.0 => 0.0,
                    ProbeAxis::Z => 2.0 * r,
                    _ => r,
                };
                if gap.abs() <= short {
                    return Err(format!("probe starts {:.4} mm from the surface, already at or past where the stylus touches it", gap.abs()));
                }
                out.push(lin(with(start, i, target - dir * short + dir * q), feed));
                out.push(lin(start, feed));
            }
            ProbeCycle::Web { axis, width, z } => {
                let i = external_axis(axis)?;
                finite_positive("web width", width)?;
                external(&mut out, start, &[i], width, z, r, q, rc, feed)?;
            }
            ProbeCycle::Boss { diameter, z } => {
                finite_positive("boss diameter", diameter)?;
                external(&mut out, start, &[0, 1], diameter, z, r, q, rc, feed)?;
            }
            ProbeCycle::Pocket { axis, width } => {
                let i = external_axis(axis)?;
                finite_positive("pocket width", width)?;
                internal(&mut out, start, &[i], width, r, q, feed)?;
            }
            ProbeCycle::Bore { diameter } => {
                finite_positive("bore diameter", diameter)?;
                internal(&mut out, start, &[0, 1], diameter, r, q, feed)?;
            }
            ProbeCycle::Corner { internal, x, y } => {
                if !(x.is_finite() && y.is_finite()) {
                    return Err("probe corner position must be finite".into());
                }
                let corner = [x, y];
                // How far the start is short of the corner on each axis, and which way the
                // corner lies.
                let gap = [corner[0] - start[0], corner[1] - start[1]];
                for (i, name) in [(0, "X"), (1, "Y")] {
                    if gap[i].abs() <= r {
                        return Err(format!(
                            "probe starts {:.4} mm from the corner in {name}, not clear of it by more than the stylus radius {r} mm",
                            gap[i].abs()
                        ));
                    }
                }
                // The Y face first (touched moving in Y), then the X face.
                for (touch, along) in [(1, 0), (0, 1)] {
                    let dir = gap[touch].signum();
                    // An external corner's face is reached past the corner; an internal one's
                    // is straight ahead of the start.
                    let from = if internal { start } else { with(start, along, corner[along] + gap[along]) };
                    if !internal {
                        out.push(lin(from, feed));
                    }
                    // Ball touching the face is centred one radius short of it; Q past that.
                    out.push(lin(with(from, touch, corner[touch] - dir * r + dir * q), feed));
                    out.push(lin(from, feed));
                    if !internal {
                        out.push(lin(start, feed));
                    }
                }
            }
            ProbeCycle::Angle { axis, target, spacing, nominal_deg, angle } => {
                let i = external_axis(axis)?;
                if !(target.is_finite() && nominal_deg.is_finite()) {
                    return Err("probe angle face position and nominal angle must be finite".into());
                }
                finite_positive("angle spacing", spacing)?;
                if spacing <= 2.0 * r {
                    return Err(format!("angle touches {spacing} mm apart are too close for a stylus of radius {r} mm"));
                }
                // How far the face is turned from square to `axis`: from +Y probing X (the
                // manual's default A 90), from +X probing Y (default A 0).
                let square = if i == 0 { 90.0 } else { 0.0 };
                let turn = nominal_deg - square;
                if turn.abs() >= 45.0 {
                    return Err(format!(
                        "an angle probe in {} measures a face within 45 degrees of {square} degrees from +X, not {nominal_deg} degrees",
                        if i == 0 { "X" } else { "Y" }
                    ));
                }
                angle.check()?;
                // Along the face: the other linear axis.
                let j = 1 - i;
                let t = turn.to_radians();
                // How far the face's expected place moves on `axis` per mm along the other axis.
                let slope = if i == 0 { -t.det_tan() } else { t.det_tan() };
                // The ball's centre touches this far from the face line, along `axis`.
                let reach = r / t.det_cos();
                let mut sides = Vec::with_capacity(2);
                for side in [-1.0, 1.0] {
                    let along = side * spacing / 2.0;
                    let face = target + slope * along;
                    let gap = face - start[i];
                    if gap.abs() <= reach {
                        return Err(format!(
                            "probe starts {:.4} mm from the face at a touch, not clear of it by more than the stylus's reach {reach:.4} mm",
                            gap.abs()
                        ));
                    }
                    sides.push(gap.signum());
                    let dir = gap.signum();
                    let from = with(start, j, start[j] + along);
                    out.push(lin(from, feed));
                    out.push(lin(with(from, i, face - dir * reach + dir * q), feed));
                    out.push(lin(from, feed));
                }
                if sides.first() != sides.last() {
                    return Err("probe start is on different sides of the face at the two touches".into());
                }
                out.push(lin(start, feed));
            }
        }
        Ok(out)
    }
}

fn external_axis(axis: ProbeAxis) -> Result<usize, String> {
    match axis {
        ProbeAxis::Z => Err("a web or pocket is measured in X or Y, not Z".into()),
        a => Ok(a.index()),
    }
}

#[allow(clippy::too_many_arguments)]
fn external(out: &mut Vec<Move>, start: Vec3, axes: &[usize], width: f64, z: f64, r: f64, q: f64, rc: f64, feed: f64) -> Result<(), String> {
    if !z.is_finite() || z >= start[2] {
        return Err(format!("probe measuring height {z} must be below the start height {}", start[2]));
    }
    let half = width / 2.0;
    for &i in axes {
        for dir in [-1.0, 1.0] {
            let c = start[i];
            let outside = with(start, i, c + dir * (half + rc + r));
            out.push(lin(outside, feed));
            let low = with(outside, 2, z);
            out.push(lin(low, feed));
            // Ball touching the wall at c + dir*half is centred at c + dir*(half + r); Q past it
            // is Q further in.
            out.push(lin(with(low, i, c + dir * (half + r - q)), feed));
            out.push(lin(low, feed));
            out.push(lin(outside, feed));
        }
    }
    out.push(lin(start, feed));
    Ok(())
}

fn internal(out: &mut Vec<Move>, start: Vec3, axes: &[usize], width: f64, r: f64, q: f64, feed: f64) -> Result<(), String> {
    let half = width / 2.0;
    if half <= r {
        return Err(format!("a feature {width} mm across has no room for a stylus of radius {r} mm"));
    }
    for &i in axes {
        for dir in [-1.0, 1.0] {
            let c = start[i];
            // Ball touching the wall at c + dir*half is centred at c + dir*(half - r).
            out.push(lin(with(start, i, c + dir * (half - r + q)), feed));
            out.push(lin(start, feed));
        }
    }
    Ok(())
}

/// When operation `op_id` of `setup` is an angle probe ([`ProbeKind::AngleX`] or
/// [`ProbeKind::AngleY`]) and is not the first operation the setup runs, the name of the operation
/// that runs before it; `None` otherwise. Suppressed operations don't run and don't count, nor
/// does a Manual NC comment, stop, optional stop or dwell (typed lines do).
///
/// The angle is measured, and the part's turn corrected, before any other probe sets the zero
/// and before anything cuts (Verify Vera on #330, plan "Angle probing"): whatever runs before it
/// measures or cuts the part as it sits, unturned. Generate shows it as
/// [`crate::FindingKind::AngleProbeNotFirst`].
#[must_use]
pub fn angle_probe_not_first(setup: &Setup, op_id: &str) -> Option<String> {
    // A note, a stop or a dwell typed as a Manual NC entry ("(LOAD PART)", M00) measures and
    // cuts nothing: it doesn't count as running first (Verify Vera on #494). Typed lines do.
    let quiet = |o: &&crate::Operation| match &o.kind {
        OperationKind::ThreeAxis(Strategy::ManualNc(m)) | OperationKind::Positional { strategy: Strategy::ManualNc(m), .. } => {
            !matches!(m.action, crate::manual::ManualAction::PassThrough { .. })
        }
        _ => false,
    };
    let mut running = setup.operations.iter().filter(|o| !o.suppressed && !quiet(o));
    let first = running.next()?;
    let op = setup.operations.iter().find(|o| o.id == op_id && !o.suppressed)?;
    let angle = match &op.kind {
        OperationKind::ThreeAxis(Strategy::Probe(p)) | OperationKind::Positional { strategy: Strategy::Probe(p), .. } => {
            matches!(p.probe, ProbeKind::AngleX | ProbeKind::AngleY)
        }
        _ => false,
    };
    (angle && first.id != op.id).then(|| first.name.clone())
}
