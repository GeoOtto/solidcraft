//! The Scribe operation's toolpath: the imported curves the operation names, followed on the
//! setup's part with `solidcraft-cam-scribe`.
//!
//! Everything read here is exact: the curves as their file defines them
//! (`Document::curve_by_ref`), the part's faces from the B-rep (`Part3d::read`). The drawn
//! polylines of the curves are never read.

use solidcraft_cam_scribe::ScribeCurve;
use solidcraft_cam_surface::{Part3d, Stop};
use solidcraft_doc::manufacture::model::{Operation, OperationKind, Setup, Stock, Strategy, Tool, Toolpath};
use solidcraft_doc::{FeatureKind, ModelState};
use solidcraft_kernel::Solidcore;

use super::manufacture_toolpath::Frame;
use crate::Session;

/// The scribe strategy of `op`, when it is one with a fixed tool axis.
fn curves_of(op: &Operation) -> Option<&[String]> {
    match &op.kind {
        OperationKind::ThreeAxis(Strategy::Scribe { curves, .. }) | OperationKind::Positional { strategy: Strategy::Scribe { curves, .. }, .. } => {
            Some(curves)
        }
        _ => None,
    }
}

/// The frame as `solidcraft-cam-surface` takes it.
fn surface_frame(frame: &Frame) -> Result<solidcraft_cam_surface::Frame, String> {
    solidcraft_cam_surface::Frame::new(frame.origin, frame.x, frame.z).map_err(|e| e.to_string())
}

/// `placement` (column-major, into the design) carried on into `frame`.
fn placed_in(frame: &Frame, placement: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    let mut out = [[0.0; 4]; 4];
    for (to, from) in out.iter_mut().zip(placement).take(3) {
        let d = frame.dir_in([from[0], from[1], from[2]]);
        *to = [d[0], d[1], d[2], 0.0];
    }
    let p = frame.point_in([placement[3][0], placement[3][1], placement[3][2]]);
    out[3] = [p[0], p[1], p[2], 1.0];
    out
}

/// The top of the setup's stock in `frame` (the operation's), when the stock is a plain shape:
/// the highest corner of the box round it. `wcs` is the frame the stock is given in.
fn stock_top(stock: &Stock, wcs: &Frame, frame: &Frame) -> Option<f64> {
    let (min, max) = match stock {
        Stock::Box { min, max, .. } => (*min, *max),
        Stock::Cylinder { center, radius, z_min, z_max } | Stock::Tube { center, outer_radius: radius, z_min, z_max, .. } => {
            ([center[0] - radius, center[1] - radius, *z_min], [center[0] + radius, center[1] + radius, *z_max])
        }
        Stock::Body { .. } | Stock::FromSetup { .. } => return None,
    };
    let mut top: Option<f64> = None;
    for i in 0..8 {
        let corner = [if i & 1 == 0 { min[0] } else { max[0] }, if i & 2 == 0 { min[1] } else { max[1] }, if i & 4 == 0 { min[2] } else { max[2] }];
        let z = frame.point_in(wcs.point_out(corner))[2];
        if !z.is_finite() {
            return None;
        }
        top = Some(top.map_or(z, |t| t.max(z)));
    }
    top
}

/// The highest point in `frame` of the bodies named, each read exactly; a body that is gone or
/// cannot be read is refused by name.
fn bodies_top(st: &ModelState, names: &[String], frame: &solidcraft_cam_surface::Frame, what: &str) -> Result<Option<f64>, String> {
    let mut top: Option<f64> = None;
    for name in names {
        let body = st.body(name).ok_or_else(|| format!("the setup's {what} {name:?} is not in the design"))?;
        let read = Part3d::read(&[body.body.record()], frame).map_err(|e| format!("the setup's {what} {name:?} could not be read: {e}"))?;
        if let Some(b) = read.bounds() {
            top = Some(top.map_or(b.max[2], |t| t.max(b.max[2])));
        }
    }
    Ok(top)
}

/// What a scribe toolpath depends on besides the operation, its tool, its setup and the part
/// bodies: the imports its curves come from (which text each was read from, and where its
/// component is placed). `None` for an operation that is no scribe.
pub(crate) fn curve_key(s: &Session, op: &Operation) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    curves_of(op)?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for id in s.doc.curve_owners() {
        let Some(f) = s.doc.feature(id) else { continue };
        let FeatureKind::Import { step, records, body_index, .. } = &f.kind else { continue };
        (id, step.as_ptr() as usize, step.len(), records.is_some(), body_index).hash(&mut h);
        for v in s.doc.component_transform(f.component).iter().flatten() {
            v.to_bits().hash(&mut h);
        }
    }
    Some(h.finish())
}

/// The scribe toolpath of `op` in `frame` (its own: the WCS, or its work plane), or `None` when
/// `op` is no fixed-axis scribe. An error says why none could be made, in the person's words.
pub(crate) fn toolpath(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    wcs: &Frame,
    frame: &Frame,
) -> Option<Result<Toolpath, String>> {
    let references = curves_of(op)?;
    Some(made(s, st, setup, op, tool, wcs, frame, references))
}

fn made(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    wcs: &Frame,
    frame: &Frame,
    references: &[String],
) -> Result<Toolpath, String> {
    if references.is_empty() {
        return Err("pick the lines to scribe".into());
    }
    if setup.part_bodies.is_empty() {
        return Err("the setup has no part to scribe on".into());
    }
    let owners = s.doc.curve_owners();
    // Chains are numbered within one import: here each import's chains get numbers of their own.
    let mut chains: Vec<(u64, u64)> = Vec::new();
    let mut curves = Vec::with_capacity(references.len());
    for reference in references {
        let found = s.doc.curve_by_ref(reference, &owners).map_err(|e| format!("line {reference:?}: {e}"))?;
        let Some(c) = found else {
            return Err(format!("line {reference:?} is no longer in the design: pick it again, or take it off the operation"));
        };
        let of = (c.feature, c.curve.chain);
        let chain = match chains.iter().position(|k| *k == of) {
            Some(i) => i,
            None => {
                chains.push(of);
                chains.len() - 1
            }
        };
        curves.push(ScribeCurve {
            reference: reference.clone(),
            chain: chain as u64,
            interval: c.curve.interval,
            forward: c.curve.forward,
            placement: placed_in(frame, &c.curve.transform),
            start: frame.point_in(c.curve.ends[0]),
            curve: c.curve.curve,
        });
    }
    let surface = surface_frame(frame)?;
    let mut bodies = Vec::with_capacity(setup.part_bodies.len());
    for name in &setup.part_bodies {
        bodies.push(st.body(name).ok_or_else(|| format!("the setup's part body {name:?} is not in the design"))?.body.record());
    }
    let part = Part3d::read(&bodies, &surface).map_err(|e| format!("the part could not be read: {e}"))?;
    // Nothing of the stock, the part or the fixture bodies is above the ceiling. A stock that is
    // a body is read like one; what an earlier setup left is no higher than that setup's stock,
    // which is not known here, so the part and fixtures alone bound it.
    let mut ceiling = part.bounds().map(|b| b.max[2]).ok_or("the part has no faces to scribe on")?;
    if let Some(z) = stock_top(&setup.stock, wcs, frame) {
        ceiling = ceiling.max(z);
    }
    if let Stock::Body { body } = &setup.stock
        && let Some(z) = bodies_top(st, std::slice::from_ref(body), &surface, "stock body")?
    {
        ceiling = ceiling.max(z);
    }
    if let Some(z) = bodies_top(st, &setup.fixture_bodies, &surface, "fixture body")? {
        ceiling = ceiling.max(z);
    }
    solidcraft_cam_scribe::generate(&Solidcore, &part, tool, op, &curves, ceiling, Stop::NEVER).map_err(|e| e.to_string())
}
