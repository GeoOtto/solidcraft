//! Exact offsets of planar regions, for tool-centre regions.
//!
//! The region a disk of radius `r` sweeps along a boundary segment is a band: for a line, a
//! rectangle with half-disk caps; for an arc of radius `R`, an annular sector between `R - r` and
//! `R + r` (a circular sector when `r >= R`) with full-disk caps at its ends. Each band is a union
//! of regions bounded by lines and arcs, so:
//! - growing `R` by `r` (Minkowski sum with the disk) is `R` united with every band;
//! - shrinking it (erosion: where the disk's centre may go and the disk stay inside `R`) is `R`
//!   minus every band.
//!
//! Both are booleans of regions through the kernel's [`Regions::region_boolean`], which keeps
//! every boundary a piece of an input boundary, never refitted: the offset is exact, lines and
//! arcs in, lines and arcs out.

use cad_values::{Loop2, Region2, Seg2, Vec2};
use solidcraft_kernel_api::BoolOp;
use solidcraft_kernel_api::regions::Regions;
use solidcraft_math::prelude::*;

use crate::geom2::{TOL, check_regions};
use crate::{Stop, ToolpathError};

/// Gap (mm) the kernel closes between a loop's segment ends.
pub const BOOLEAN_TOLERANCE: f64 = 1e-6;

/// `regions` offset by `distance`: grown when positive, shrunk when negative, unchanged at 0.
/// Lines and arcs only ([`ToolpathError::FreeForm`] otherwise). A shrink can split a region
/// into several, or leave none.
pub fn offset_regions<K: Regions>(kernel: &K, regions: &[Region2], distance: f64) -> Result<Vec<Region2>, ToolpathError> {
    offset_regions_until(kernel, regions, distance, Stop::NEVER)
}

/// [`offset_regions`], stopping with [`ToolpathError::Cancelled`] once `stop` is set.
pub fn offset_regions_until<K: Regions>(kernel: &K, regions: &[Region2], distance: f64, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    if !distance.is_finite() {
        return Err(ToolpathError::Parameter { name: "offset distance", value: distance });
    }
    check_regions(regions)?;
    if distance.abs() <= TOL || regions.is_empty() {
        return Ok(regions.to_vec());
    }
    let band = boundary_band(kernel, regions, distance.abs(), stop)?;
    if band.is_empty() {
        return Ok(regions.to_vec());
    }
    let op = if distance > 0.0 { BoolOp::Union } else { BoolOp::Cut };
    kernel.region_boolean(regions, &band, op, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)
}

/// The union of the radius-`r` bands round every boundary segment of `regions`.
pub fn boundary_band<K: Regions>(kernel: &K, regions: &[Region2], r: f64, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    let mut pieces = Vec::new();
    for region in regions {
        for lp in region.loops() {
            for s in &lp.segs {
                pieces.extend(segment_band(s, r)?);
            }
        }
    }
    union_all(kernel, pieces, stop)
}

/// The union of `pieces`, merged pairwise so no boolean grows much larger than the others.
pub fn union_all<K: Regions>(kernel: &K, pieces: Vec<Region2>, stop: Stop) -> Result<Vec<Region2>, ToolpathError> {
    let mut sets: Vec<Vec<Region2>> = pieces.into_iter().map(|r| vec![r]).collect();
    while sets.len() > 1 {
        let mut next = Vec::with_capacity(sets.len().div_ceil(2));
        let mut it = sets.into_iter();
        while let Some(a) = it.next() {
            stop.check()?;
            match it.next() {
                Some(b) => next.push(kernel.region_boolean(&a, &b, BoolOp::Union, BOOLEAN_TOLERANCE).map_err(ToolpathError::kernel)?),
                None => next.push(a),
            }
        }
        sets = next;
    }
    Ok(sets.into_iter().next().unwrap_or_default())
}

/// The region a disk of radius `r` sweeps along `seg`, as regions whose union it is.
pub fn segment_band(seg: &Seg2, r: f64) -> Result<Vec<Region2>, ToolpathError> {
    if !(r.is_finite() && r > 0.0) {
        return Err(ToolpathError::Parameter { name: "band radius", value: r });
    }
    let region = |segs: Vec<Seg2>| Region2 { outer: Loop2 { segs }, holes: Vec::new() };
    match *seg {
        Seg2::Line { a, b } => {
            let Some(d) = (b - a).normalized() else {
                return Ok(vec![region(vec![circle(a, r)])]);
            };
            let n = d.perp();
            let ang = (-n).angle();
            Ok(vec![region(vec![
                Seg2::Line { a: a - n * r, b: b - n * r },
                Seg2::Arc { center: b, radius: r, start: ang, sweep: std::f64::consts::PI },
                Seg2::Line { a: b + n * r, b: a + n * r },
                Seg2::Arc { center: a, radius: r, start: ang + std::f64::consts::PI, sweep: std::f64::consts::PI },
            ])])
        }
        Seg2::Arc { center, radius, start, sweep } => {
            let (lo, w) = if sweep >= 0.0 { (start, sweep) } else { (start + sweep, -sweep) };
            let outer_r = radius + r;
            let at = |rad: f64, ang: f64| center + Vec2::from_angle(ang) * rad;
            if w >= std::f64::consts::TAU - 1e-12 {
                // A full circle: an annulus, or a disk when the band reaches the centre.
                let holes = if radius - r > TOL { vec![Loop2 { segs: vec![circle(center, radius - r)] }.reversed()] } else { Vec::new() };
                return Ok(vec![Region2 { outer: Loop2 { segs: vec![circle(center, outer_r)] }, holes }]);
            }
            let caps = [region(vec![circle(at(radius, lo), r)]), region(vec![circle(at(radius, lo + w), r)])];
            let body = if radius - r > TOL {
                let inner_r = radius - r;
                region(vec![
                    Seg2::Arc { center, radius: outer_r, start: lo, sweep: w },
                    Seg2::Line { a: at(outer_r, lo + w), b: at(inner_r, lo + w) },
                    Seg2::Arc { center, radius: inner_r, start: lo + w, sweep: -w },
                    Seg2::Line { a: at(inner_r, lo), b: at(outer_r, lo) },
                ])
            } else {
                // The band covers the centre: a circular sector out to `radius + r`.
                region(vec![
                    Seg2::Line { a: center, b: at(outer_r, lo) },
                    Seg2::Arc { center, radius: outer_r, start: lo, sweep: w },
                    Seg2::Line { a: at(outer_r, lo + w), b: center },
                ])
            };
            let [c0, c1] = caps;
            Ok(vec![body, c0, c1])
        }
        _ => Err(ToolpathError::FreeForm),
    }
}

fn circle(center: Vec2, radius: f64) -> Seg2 {
    Seg2::Arc { center, radius, start: 0.0, sweep: std::f64::consts::TAU }
}
