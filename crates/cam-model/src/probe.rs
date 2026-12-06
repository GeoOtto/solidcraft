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

use serde::{Deserialize, Serialize};

use crate::Vec3;
use crate::toolpath::{Move, MoveKind};

/// The shop's overtravel on every probing operation (0.4 in, Fusion usage survey section 4), mm.
pub const DEFAULT_OVERTRAVEL: f64 = 10.16;
/// The shop's measuring feed on every probing operation (40 in/min), mm/min.
pub const DEFAULT_PROBE_FEED: f64 = 1016.0;
/// The radial clearance outside an external feature before the drop to the measuring height:
/// the manual's default R (p. 3-3, "5 mm (0.200 in)"), taken at its inch value because the shop
/// works in inches. mm.
pub const DEFAULT_PROBE_CLEARANCE: f64 = 5.08;

/// What a probing operation measures: the 12 types the shop uses (survey, in order of use) plus
/// the rectangular pocket that pairs with the rectangular boss. The size of a web, pocket, bore or
/// boss is read from the picked geometry, so it is on the [`ProbeCycle`], not here. The angle
/// types are kept so a form can show them, but no post emits them until the manual's P9843 page
/// is cited.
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
    #[serde(default)]
    pub from_stock: bool,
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
///
/// `axis` of a `Web` or `Pocket` is X or Y, never Z.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cycle", rename_all = "snake_case")]
pub enum ProbeCycle {
    Surface { axis: ProbeAxis, target: f64 },
    Web { axis: ProbeAxis, width: f64, z: f64 },
    Pocket { axis: ProbeAxis, width: f64 },
    Bore { diameter: f64 },
    Boss { diameter: f64, z: f64 },
}

/// Why a probe cycle was left out of its toolpath (`FindingKind::ProbeCycleLeftOut`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeLeftOut {
    /// No clear way down to the start point or the measuring height.
    NoClearApproach,
    /// The wall does not reach 1 mm below the stylus's contact height.
    WallTooShort,
    /// The expanded cycle meets something other than its target (a vise jaw, the part's far side).
    Collision,
    /// The feature is too narrow for the stylus and twice the overtravel.
    TooNarrow,
    /// A cycle no post emits yet (the angle cycles, until P9843 is cited).
    NotSupported,
}

fn finite_positive(name: &str, v: f64) -> Result<(), String> {
    if v.is_finite() && v > 0.0 { Ok(()) } else { Err(format!("probe {name} must be a positive number, not {v}")) }
}

fn lin(to: Vec3, feed: f64) -> Move {
    Move { kind: MoveKind::Linear, to, axis: [0.0, 0.0, 1.0], feed }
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
    ///
    /// Refuses (Err) a value that is not a positive number, a web or pocket on Z, a surface start
    /// already at or past the touch point, a web or boss whose `z` is not below the start,
    /// and a pocket or bore too narrow for the stylus.
    pub fn expanded(&self, start: Vec3, stylus_radius: f64, overtravel: f64, clearance: f64, feed: f64) -> Result<Vec<Move>, String> {
        Ok(self.expanded_touches(start, stylus_radius, overtravel, clearance, feed)?.into_iter().map(|(m, _)| m).collect())
    }

    /// [`ProbeCycle::expanded`], each move marked `true` when it is a touch: the stylus going
    /// toward the surface it measures, or coming straight back off it. On those the ball meeting
    /// material is what the move is for; on every other move (out, down, up, home) a checker
    /// treats any contact as a collision.
    ///
    /// # Errors
    /// What [`ProbeCycle::expanded`] refuses.
    pub fn expanded_touches(&self, start: Vec3, stylus_radius: f64, overtravel: f64, clearance: f64, feed: f64) -> Result<Vec<(Move, bool)>, String> {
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
                out.push((lin(with(start, i, target - dir * short + dir * q), feed), true));
                out.push((lin(start, feed), true));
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
fn external(out: &mut Vec<(Move, bool)>, start: Vec3, axes: &[usize], width: f64, z: f64, r: f64, q: f64, rc: f64, feed: f64) -> Result<(), String> {
    if !z.is_finite() || z >= start[2] {
        return Err(format!("probe measuring height {z} must be below the start height {}", start[2]));
    }
    let half = width / 2.0;
    for &i in axes {
        for dir in [-1.0, 1.0] {
            let c = start[i];
            let outside = with(start, i, c + dir * (half + rc + r));
            out.push((lin(outside, feed), false));
            let low = with(outside, 2, z);
            out.push((lin(low, feed), false));
            // Ball touching the wall at c + dir*half is centred at c + dir*(half + r); Q past it
            // is Q further in.
            out.push((lin(with(low, i, c + dir * (half + r - q)), feed), true));
            out.push((lin(low, feed), true));
            out.push((lin(outside, feed), false));
        }
    }
    out.push((lin(start, feed), false));
    Ok(())
}

fn internal(out: &mut Vec<(Move, bool)>, start: Vec3, axes: &[usize], width: f64, r: f64, q: f64, feed: f64) -> Result<(), String> {
    let half = width / 2.0;
    if half <= r {
        return Err(format!("a feature {width} mm across has no room for a stylus of radius {r} mm"));
    }
    for &i in axes {
        for dir in [-1.0, 1.0] {
            let c = start[i];
            // Ball touching the wall at c + dir*half is centred at c + dir*(half - r).
            out.push((lin(with(start, i, c + dir * (half - r + q)), feed), true));
            out.push((lin(start, feed), true));
        }
    }
    Ok(())
}
