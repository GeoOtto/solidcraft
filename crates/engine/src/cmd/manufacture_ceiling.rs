//! How high a setup's part, stock and fixtures reach in a toolpath's frame: the one height that
//! rapids and links between passes stay above (Verify Vera, 2026-12-06: one helper for every
//! strategy that moves over the work).
//!
//! Everything is exact: a box, cylinder or tube stock from its shape, a body (part, body stock or
//! fixture body) from its exact faces, a mesh body (an imported vise, say) from its own points,
//! which are its shape. Stock left by an earlier setup counts as that
//! chain's first stock, which bounds whatever the setups between have left. Library fixtures (the
//! setup's workholding) are not counted yet: the part and fixture check before posting names any
//! move that touches them.
#![cfg_attr(not(test), expect(dead_code, reason = "the toolpath command dispatches 3D strategies, which call this, in its own PR"))]

use std::hash::{Hash, Hasher};

use solidcraft_cam_surface::{Frame as SurfaceFrame, Part3d};
use solidcraft_cam_toolpath::face;
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{Setup, Stock};

use super::manufacture_toolpath::Frame;

/// What [`setup_ceiling`] found.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Ceiling {
    /// The highest point along the frame's Z of the part bodies, the stock and the fixture
    /// bodies (never below it; at most a body's box corner above it); `None` when there is
    /// nothing to read.
    pub(crate) top: Option<f64>,
    /// The design bodies read besides the part bodies (fixture bodies, a body stock), for a
    /// toolpath kept until one of them changes shape.
    pub(crate) read: Vec<String>,
}

/// The highest point of `setup`'s part bodies, stock and fixture bodies along `frame`'s Z
/// (`frame` in design coordinates: the setup's WCS, or an operation's 3+2 work plane in it).
/// `setups` are the document's setups, for stock left by an earlier one.
///
/// # Errors
/// A body that is missing (or a mesh body with no points), a setup's stock naming a missing setup or coming back round
/// to itself, or a stock with sizes that are not numbers, in the person's words.
pub(crate) fn setup_ceiling(st: &ModelState, setups: &[Setup], setup: &Setup, frame: &Frame) -> Result<Ceiling, String> {
    let surface_frame = SurfaceFrame::new(frame.origin, frame.x, frame.z).map_err(|e| e.to_string())?;
    let mut top: Option<f64> = None;
    for name in setup.part_bodies.iter().chain(&setup.fixture_bodies) {
        top = top.into_iter().chain(body_top(st, frame, &surface_frame, name)?).reduce(f64::max);
    }
    let mut read: Vec<String> = setup.fixture_bodies.iter().filter(|b| !setup.part_bodies.contains(b)).cloned().collect();
    let (stock, bodies) = raw_stock_top(st, setups, setup, frame)?;
    for body in bodies {
        if !setup.part_bodies.contains(&body) && !read.contains(&body) {
            read.push(body);
        }
    }
    Ok(Ceiling { top: top.into_iter().chain(stock).reduce(f64::max), read })
}

/// The highest point of the part bodies, and those that can't be read, each with why.
pub(crate) fn part_top(st: &ModelState, setup: &Setup, frame: &Frame) -> (Option<f64>, Vec<(String, String)>) {
    let surface_frame = match SurfaceFrame::new(frame.origin, frame.x, frame.z) {
        Ok(f) => f,
        Err(e) => return (None, setup.part_bodies.iter().map(|b| (b.clone(), e.to_string())).collect()),
    };
    let mut unread = Vec::new();
    let mut top: Option<f64> = None;
    for name in &setup.part_bodies {
        match body_top(st, frame, &surface_frame, name) {
            Ok(z) => top = top.into_iter().chain(z).reduce(f64::max),
            Err(why) => unread.push((name.clone(), why)),
        }
    }
    (top, unread)
}

/// A body's highest point along `frame`'s Z: the lower of two bounds above it, its patches' boxes
/// in the frame (tight on curved faces) and its exact design box's corners (tight on a box's flat
/// faces, whose patches may run past their trims).
fn body_top(st: &ModelState, frame: &Frame, surface_frame: &SurfaceFrame, name: &str) -> Result<Option<f64>, String> {
    let b = st.body(name).ok_or_else(|| format!("the body {name:?} is not in the design"))?;
    if b.body.is_mesh() {
        return mesh_top(&b.body, frame).map(Some).ok_or_else(|| format!("the mesh body {name:?} has no points to measure"));
    }
    let read = Part3d::read(&[b.body.record()], surface_frame).map_err(|e| e.to_string())?;
    let boxed = b.body.exact_bounds().map_err(|e| format!("can't measure the body {name:?}: {e}"))?;
    let corners = (0..8)
        .map(|i| {
            let p = [
                if i & 1 == 0 { boxed.min.x } else { boxed.max.x },
                if i & 2 == 0 { boxed.min.y } else { boxed.max.y },
                if i & 4 == 0 { boxed.min.z } else { boxed.max.z },
            ];
            frame.point_in(p)[2]
        })
        .fold(f64::NEG_INFINITY, f64::max);
    Ok(read.bounds().map(|b| b.max[2].min(corners)))
}

/// The highest point of the raw stock `setup` is cut from, with the stock bodies read: an earlier
/// setup's leftover counts as the first stock of its chain, which bounds what is left.
///
/// # Errors
/// As [`setup_ceiling`]'s for the stock.
pub(crate) fn raw_stock_top(st: &ModelState, setups: &[Setup], setup: &Setup, frame: &Frame) -> Result<(Option<f64>, Vec<String>), String> {
    let mut owner = setup;
    let mut seen: Vec<&str> = vec![setup.id.as_str()];
    loop {
        match &owner.stock {
            Stock::FromSetup { setup: earlier, .. } => {
                if seen.contains(&earlier.as_str()) {
                    return Err(format!("the stock of setup {:?} comes back round to itself through setup {earlier:?}", setup.name));
                }
                owner = setups
                    .iter()
                    .find(|s| s.id == *earlier)
                    .ok_or_else(|| format!("the stock comes from setup {earlier:?}, which is not in the document"))?;
                seen.push(earlier.as_str());
            }
            stock @ Stock::Body { .. } => {
                let surface_frame = SurfaceFrame::new(frame.origin, frame.x, frame.z).map_err(|e| e.to_string())?;
                let mut top: Option<f64> = None;
                let bodies = stock.bodies();
                for body in &bodies {
                    top = top.into_iter().chain(body_top(st, frame, &surface_frame, body)?).reduce(f64::max);
                }
                return Ok((top, bodies.into_iter().collect()));
            }
            stock => return Ok((Some(shape_top(stock, &Frame::of_wcs(&owner.wcs)?, frame)?), Vec::new())),
        }
    }
}

/// Feeds `h` what [`setup_ceiling`] reads from the document besides bodies' shapes: the setup's
/// body names and, along its stock's chain of earlier setups, each one's stock and WCS. A
/// toolpath key that hashes this is made again when any of it changes.
pub(crate) fn hash_ceiling_inputs(setups: &[Setup], setup: &Setup, h: &mut impl Hasher) {
    setup.part_bodies.hash(h);
    setup.fixture_bodies.hash(h);
    let mut owner = setup;
    for _ in 0..=setups.len() {
        serde_json::to_string(&owner.stock).unwrap_or_default().hash(h);
        serde_json::to_string(&owner.wcs).unwrap_or_default().hash(h);
        let Stock::FromSetup { setup: earlier, .. } = &owner.stock else { break };
        match setups.iter().find(|s| s.id == *earlier) {
            Some(s) => owner = s,
            None => break,
        }
    }
}

/// The highest point along `frame`'s Z of a mesh body: its highest vertex, since its triangles
/// are its shape and a triangle's highest point is one of its corners. `None` for a body with no
/// triangles of its own.
fn mesh_top(body: &solidcraft_kernel::Body, frame: &Frame) -> Option<f64> {
    let (points, _) = body.triangle_mesh()?;
    points.iter().map(|p| frame.point_in([p.x, p.y, p.z])[2]).filter(|z| z.is_finite()).reduce(f64::max)
}

/// The highest point along `frame`'s Z of a box, cylinder or tube stock given in `wcs`: the
/// toolpath's frame seen as a work plane in that WCS, and `cam-toolpath`'s exact stock extent.
fn shape_top(stock: &Stock, wcs: &Frame, frame: &Frame) -> Result<f64, String> {
    let dir_in = |d: [f64; 3]| {
        let o = wcs.point_in(frame.origin);
        let p = wcs.point_in([frame.origin[0] + d[0], frame.origin[1] + d[1], frame.origin[2] + d[2]]);
        [p[0] - o[0], p[1] - o[1], p[2] - o[2]]
    };
    let plane: face::WorkPlane = (wcs.point_in(frame.origin), dir_in(frame.x), dir_in(frame.z));
    face::stock_top(stock, Some(&plane)).map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "manufacture_ceiling_tests.rs"]
mod tests;
