//! Tool engagement, measured exactly: how much of a round tool's edge is in material.
//!
//! For a tool of radius `r` centred at `p`, the engagement is the total angle of the arcs of the
//! tool's circle that lie inside the uncut material. The circle is cut where it crosses the
//! material's lines and arcs (exact circle-line and circle-circle maths), and each piece between
//! two crossings is placed by its middle point with the kernel's exact
//! [`Regions::region_place`]. Given a direction of travel, only the front half of the circle
//! counts (the half a cutting edge meets material on); this is the engagement angle of machining
//! texts, `acos(1 - ae / r)` for a straight side cut of radial width `ae`.
//!
//! The result is exact for whatever material it is given. The half-circle rule is the
//! engagement of a cut that has removed everything behind the tool's perpendicular, which is
//! true for a straight cut; at a turn of a path, pass the material as it is at that moment (the
//! material before the path minus the sweep so far along it), as the adaptive strategy does.
//!
//! This is the measure the adaptive clearing strategy holds steady
//! (`cam-plan/Plan - 2D adaptive clearing (2026-12-05).md`, step 1).

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use cad_values::{Region2, Seg2, Vec2};
use solidcraft_kernel_api::regions::{RegionPlace, Regions};
use solidcraft_math::prelude::*;

use crate::ToolpathError;
use crate::geom2::{arc_meets_seg, check_regions};

/// The engagement angle (radians, 0 to 2 pi; 0 to pi with a direction) of a tool of `radius` at
/// `centre` against `material`. With `direction`, only the half of the circle ahead of the
/// travel counts.
pub fn engagement<K: Regions>(kernel: &K, material: &[Region2], centre: Vec2, radius: f64, direction: Option<Vec2>) -> Result<f64, ToolpathError> {
    if !(radius.is_finite() && radius > 0.0) {
        return Err(ToolpathError::Parameter { name: "tool radius", value: radius });
    }
    if !(centre.x.is_finite() && centre.y.is_finite()) {
        return Err(ToolpathError::Parameter { name: "tool centre", value: f64::NAN });
    }
    check_regions(material)?;
    let front = match direction {
        Some(d) => match d.normalized() {
            Some(u) => Some(u.angle()),
            None => return Err(ToolpathError::Parameter { name: "direction of travel", value: 0.0 }),
        },
        None => None,
    };
    let circle = Seg2::Arc { center: centre, radius, start: 0.0, sweep: TAU };
    // Every angle where the circle crosses the material's boundary, and the ends of the front
    // half: the circle is uniform in between.
    let mut cuts: Vec<f64> = Vec::new();
    for region in material {
        for lp in region.loops() {
            for s in &lp.segs {
                for q in arc_meets_seg(&circle, s) {
                    cuts.push((q - centre).angle().rem_euclid(TAU));
                }
            }
        }
    }
    if let Some(a) = front {
        cuts.push((a - FRAC_PI_2).rem_euclid(TAU));
        cuts.push((a + FRAC_PI_2).rem_euclid(TAU));
    }
    cuts.push(0.0);
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-12);
    let mut total = 0.0;
    for (i, &a0) in cuts.iter().enumerate() {
        let a1 = cuts.get(i + 1).copied().unwrap_or(cuts[0] + TAU);
        let span = a1 - a0;
        if span <= 1e-12 {
            continue;
        }
        let mid = a0 + span / 2.0;
        if let Some(a) = front
            && angle_gap(mid, a) > FRAC_PI_2
        {
            continue;
        }
        let q = centre + Vec2::from_angle(mid) * radius;
        let mut inside = false;
        for region in material {
            inside |= kernel.region_place(region, q).map_err(ToolpathError::kernel)? == RegionPlace::Inside;
        }
        if inside {
            total += span;
        }
    }
    Ok(total)
}

/// The engagement angle of a straight side cut of radial width `ae` with a tool of radius `r`:
/// `acos(1 - ae / r)`, pi for a full slot and above.
pub fn side_cut_angle(ae: f64, r: f64) -> f64 {
    if ae >= 2.0 * r {
        return PI;
    }
    (1.0 - ae / r).clamp(-1.0, 1.0).acos()
}

/// The angle between two directions, 0 to pi.
fn angle_gap(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(TAU);
    d.min(TAU - d)
}
