//! Shop calculators for threads: the best wire and the measurement over three wires, the
//! percentage of thread a drill leaves and the drill for a percentage, and a thread mill's radial
//! depth. George (2026-12-06): "it's just math. It's always the same".
//!
//! Threads come from the app's thread service ([`Threads`], through `kernel-api`): sizes, classes,
//! limits of size and tap drills are the kernel's, so this crate keeps no thread table. What the
//! service does not compute lives here as plain formulas, each with where it comes from:
//!
//! - **Three wires** on a symmetric thread of half angle `a` (30° for 60° threads): the best wire
//!   touches the flanks at the pitch line, `w = p / (2 cos a)` (0.57735 p for 60°). Over three
//!   wires `M = E - (p / 2) cot a + w (1 + 1 / sin a)` (`E` the pitch diameter; for 60°
//!   `M = E - 0.86603 p + 3 w`). This is the simple formula, without a lead-angle correction.
//! - **Usable wires** for 60° threads: 0.505182 p to 1.010363 p, the range the published wire
//!   tables for unified and metric threads give.
//! - **Percent of thread** of a tapped hole, the shop's convention that tap drill charts use: full
//!   thread is a diametral depth of 1.299038 p (twice 3/4 of H, H = 0.866025 p), so
//!   `percent = (major - drill) / (1.299038 p) * 100`.
//! - **Thread mill depth**: the radial depth from the drilled hole to the major diameter,
//!   `(major - drill) / 2`.
//!
//! Lengths are in whatever unit the caller gives, the same for every argument.

use cad_geom::det::DetMath;
use std::fmt;

use solidcraft_kernel_api::record::threads::{DefaultDrill, SizeLimits, ThreadClass, ThreadRefusal, ThreadSide, ThreadUnit};
use solidcraft_kernel_api::threads::Threads;

/// The best wire over the half angle's cosine: 1 / (2 cos 30°).
pub const BEST_WIRE_60: f64 = 0.577_350_269_189_625_8;
/// The smallest and largest usable wire for a 60° thread, times the pitch.
pub const SMALLEST_WIRE_60: f64 = 0.505_182;
pub const LARGEST_WIRE_60: f64 = 1.010_363;
/// The diametral depth of full thread in the percent-of-thread convention, times the pitch.
pub const FULL_THREAD_DIAMETRAL: f64 = 1.299_038;

/// Why a value could not be given.
#[derive(Clone, Debug, PartialEq)]
pub enum CalcError {
    /// A number that is not finite or not above 0, by name.
    Value { name: &'static str, value: f64 },
    /// The thread service gave no thread, class or limits.
    Thread(ThreadRefusal),
    /// The thread has no class of this name.
    NoClass { class: String },
    /// The calculation needs a symmetric thread form (a V) and this thread has none.
    NotSymmetric,
}

impl fmt::Display for CalcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value { name, value } => write!(f, "the {name} {value} is not usable"),
            Self::Thread(r) => write!(f, "the thread service gave no answer: {r:?}"),
            Self::NoClass { class } => write!(f, "the thread has no class {class}"),
            Self::NotSymmetric => f.write_str("three-wire measurement needs a thread with equal flank angles"),
        }
    }
}

impl std::error::Error for CalcError {}

pub type Result<T> = std::result::Result<T, CalcError>;

fn positive(name: &'static str, v: f64) -> Result<f64> {
    if v.is_finite() && v > 0.0 { Ok(v) } else { Err(CalcError::Value { name, value: v }) }
}

fn half_angle(half: f64) -> Result<f64> {
    if half.is_finite() && half > 0.0 && half < std::f64::consts::FRAC_PI_2 {
        Ok(half)
    } else {
        Err(CalcError::Value { name: "flank half angle (radians)", value: half })
    }
}

/// The best wire for a pitch and flank half angle (radians): it touches the flanks at the pitch
/// line.
pub fn best_wire(pitch: f64, half: f64) -> Result<f64> {
    Ok(positive("pitch", pitch)? / (2.0 * half_angle(half)?.det_cos()))
}

/// The measurement over three wires of diameter `wire` on a pitch diameter.
pub fn over_wires(pitch_diameter: f64, pitch: f64, wire: f64, half: f64) -> Result<f64> {
    let (e, p, w, a) = (positive("pitch diameter", pitch_diameter)?, positive("pitch", pitch)?, positive("wire", wire)?, half_angle(half)?);
    Ok(e - p / 2.0 / a.det_tan() + w * (1.0 + 1.0 / a.det_sin()))
}

/// The pitch diameter a measurement over three wires shows (the inverse of [`over_wires`]).
pub fn pitch_diameter_from_wires(measured: f64, pitch: f64, wire: f64, half: f64) -> Result<f64> {
    let (m, p, w, a) = (positive("measurement", measured)?, positive("pitch", pitch)?, positive("wire", wire)?, half_angle(half)?);
    Ok(m + p / 2.0 / a.det_tan() - w * (1.0 + 1.0 / a.det_sin()))
}

/// The smallest and largest usable wire for a 60° thread of this pitch.
pub fn wire_range_60(pitch: f64) -> Result<(f64, f64)> {
    let p = positive("pitch", pitch)?;
    Ok((SMALLEST_WIRE_60 * p, LARGEST_WIRE_60 * p))
}

/// The percentage of full thread a drill leaves in a tapped hole of a 60° thread.
pub fn percent_thread(major: f64, pitch: f64, drill: f64) -> Result<f64> {
    let (d, p, h) = (positive("major diameter", major)?, positive("pitch", pitch)?, positive("drill", drill)?);
    Ok((d - h) / (FULL_THREAD_DIAMETRAL * p) * 100.0)
}

/// The drill that leaves `percent` of full thread in a tapped hole of a 60° thread.
pub fn drill_for_percent(major: f64, pitch: f64, percent: f64) -> Result<f64> {
    let (d, p, k) = (positive("major diameter", major)?, positive("pitch", pitch)?, positive("percent of thread", percent)?);
    if k > 100.0 {
        return Err(CalcError::Value { name: "percent of thread (above 100)", value: k });
    }
    Ok(d - k / 100.0 * FULL_THREAD_DIAMETRAL * p)
}

/// A thread mill's radial depth of cut from a drilled hole to the major diameter.
pub fn thread_mill_depth(major: f64, drill: f64) -> Result<f64> {
    let (d, h) = (positive("major diameter", major)?, positive("drill", drill)?);
    if h >= d {
        return Err(CalcError::Value { name: "drill (not below the major diameter)", value: h });
    }
    Ok((d - h) / 2.0)
}

/// Everything the thread calculator shows for one named thread and class.
#[derive(Clone, Debug, PartialEq)]
pub struct ThreadReport {
    /// The full designation (`1/4-20 UNC-2A`).
    pub designation: String,
    pub starts: u32,
    pub left_hand: bool,
    /// The unit of the standard: lengths below without `_mm` are in it.
    pub unit: ThreadUnit,
    pub pitch: f64,
    pub pitch_mm: f64,
    /// The included angle between the flanks (radians), where the thread has one.
    pub included_angle: Option<f64>,
    /// The class read, with its side, and its limits of size (in the standard's unit and in mm).
    pub class: Option<ThreadClass>,
    pub limits: Option<SizeLimits>,
    pub limits_mm: Option<SizeLimits>,
    /// Three wires, for a symmetric V thread: the best wire, the usable range (60° only) and the
    /// measurement over the best wires at the smallest and largest pitch diameter.
    pub wires: Option<Wires>,
    /// The tap drill the service gives for a tapped hole of the thread.
    pub tap_drill: Option<DefaultDrill>,
}

/// Three-wire figures in the standard's unit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wires {
    pub best: f64,
    pub range: Option<(f64, f64)>,
    /// Over the best wires at the smallest and the largest pitch diameter of the class.
    pub over_best: Option<(f64, f64)>,
}

/// The class named `name`: as written, else the only one that differs in case alone. ISO's case
/// is the side (`6g` a bolt, `6G` a nut), so `6g` never reads as `6G`.
fn find_class<'a>(classes: &'a [ThreadClass], name: &str) -> Option<&'a ThreadClass> {
    if let Some(c) = classes.iter().find(|c| c.name == name) {
        return Some(c);
    }
    let mut folded = classes.iter().filter(|c| c.name.eq_ignore_ascii_case(name));
    match (folded.next(), folded.next()) {
        (Some(c), None) => Some(c),
        _ => None,
    }
}

/// The calculator's figures for a thread by its designation (`1/4-20 UNC-2A`, `M8x1.25-6g`),
/// in the class `class` or, with none, the class the designation writes.
pub fn thread_report<K: Threads>(kernel: &K, designation: &str, class: Option<&str>) -> Result<ThreadReport> {
    let thread = kernel.find(designation).map_err(CalcError::Thread)?;
    let class_name = class.map(str::to_owned).or_else(|| thread.class.clone());
    let class = match &class_name {
        Some(name) => Some(find_class(&thread.classes, name).cloned().ok_or_else(|| CalcError::NoClass { class: name.clone() })?),
        None => None,
    };
    let (limits, limits_mm) = match &class {
        Some(c) => {
            let l = kernel.limits(designation, c).map_err(CalcError::Thread)?;
            (Some(l.limits), Some(l.limits_mm))
        }
        None => (None, None),
    };
    let pitch = thread.dimensions.pitch;
    // The thread service gives flank angles in degrees, each from the normal to the axis.
    let symmetric = thread.form.flanks.filter(|[a, b]| (a - b).abs() < 1e-9).map(|[a, _]| a.to_radians());
    let wires = match symmetric {
        Some(a) if a > 0.0 => {
            let best = best_wire(pitch, a)?;
            let is_60 = (a - 30f64.to_radians()).abs() < 1e-9;
            let range = if is_60 { Some(wire_range_60(pitch)?) } else { None };
            let over_best = match limits {
                Some(SizeLimits { pitch_min: Some(lo), pitch_max: Some(hi), .. }) => {
                    Some((over_wires(lo, pitch, best, a)?, over_wires(hi, pitch, best, a)?))
                }
                _ => None,
            };
            Some(Wires { best, range, over_best })
        }
        _ => None,
    };
    let tap_drill = match class.as_ref().map(|c| c.side) {
        Some(ThreadSide::External) => None,
        _ => kernel.default_drill(designation).ok(),
    };
    let spelled = kernel.spell(designation, class.as_ref().map(|c| c.name.as_str()), thread.left_hand).unwrap_or_else(|_| designation.to_owned());
    Ok(ThreadReport {
        designation: spelled,
        starts: thread.starts,
        left_hand: thread.left_hand,
        unit: thread.unit,
        pitch,
        pitch_mm: thread.dimensions_mm.pitch,
        included_angle: thread.form.included_angle.map(f64::to_radians),
        class,
        limits,
        limits_mm,
        wires,
        tap_drill,
    })
}
