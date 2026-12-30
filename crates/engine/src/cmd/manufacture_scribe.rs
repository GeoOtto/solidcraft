//! The Scribe operation's toolpath: the imported curves the operation names, followed on the
//! setup's part with `solidcraft-cam-scribe`.
//!
//! Everything read here is exact: the curves as their file defines them
//! (`Document::curve_by_ref`), the part's faces from the B-rep (`Part3d::read`). The drawn
//! polylines of the curves are never read.

use solidcraft_cam_scribe::ScribeCurve;
use solidcraft_cam_surface::{Part3d, Stop};
use solidcraft_doc::manufacture::Manufacture;
use solidcraft_doc::manufacture::model::{Finding, FindingKind, Operation, OperationKind, Setup, Stock, Strategy, Tool, Toolpath};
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

/// The top in `frame` of a stock that is a plain shape given in `wcs`: the highest corner of the
/// box round it.
fn shape_top(min: [f64; 3], max: [f64; 3], wcs: &Frame, frame: &Frame) -> Result<f64, String> {
    let mut top = f64::NEG_INFINITY;
    for i in 0..8 {
        let corner = [if i & 1 == 0 { min[0] } else { max[0] }, if i & 2 == 0 { min[1] } else { max[1] }, if i & 4 == 0 { min[2] } else { max[2] }];
        top = top.max(frame.point_in(wcs.point_out(corner))[2]);
    }
    if top.is_finite() { Ok(top) } else { Err("the setup's stock has a size that is not a number".into()) }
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

/// The top in `frame` of `setup`'s stock. What an earlier setup left is no more than that
/// setup's own stock, so the chain of earlier setups is followed back to a stock that is a shape
/// or a body, and that stock's whole extent is taken: always at least what is left. Each stock
/// is placed by the WCS of the setup that gives it. The second value names the body read, when
/// the stock is one.
fn stock_top(
    program: &Manufacture,
    st: &ModelState,
    setup: &Setup,
    frame: &Frame,
    surface: &solidcraft_cam_surface::Frame,
) -> Result<(f64, Vec<String>), String> {
    let mut of = setup;
    // A chain can be no longer than the setups there are: more is a ring.
    for _ in 0..=program.setups.len() {
        let (min, max) = match &of.stock {
            Stock::Box { min, max, .. } => (*min, *max),
            Stock::Cylinder { center, radius, z_min, z_max } | Stock::Tube { center, outer_radius: radius, z_min, z_max, .. } => {
                ([center[0] - radius, center[1] - radius, *z_min], [center[0] + radius, center[1] + radius, *z_max])
            }
            stock @ Stock::Body { .. } => {
                let bodies = stock.bodies();
                let top = bodies_top(st, &bodies, surface, "stock body")?;
                return top.map(|z| (z, bodies)).ok_or_else(|| "the setup's stock bodies have no faces".to_string());
            }
            Stock::FromSetup { setup: earlier, .. } => {
                of = program
                    .setups
                    .iter()
                    .find(|s| s.id == *earlier)
                    .ok_or_else(|| format!("setup {:?} takes its stock from setup {earlier:?}, which is not in the program", of.id))?;
                continue;
            }
        };
        return shape_top(min, max, &Frame::of_wcs(&of.wcs)?, frame).map(|z| (z, Vec::new()));
    }
    Err(format!("setup {:?} takes its stock from itself through other setups", setup.id))
}

/// The height in `frame` (an operation's of `setup`) with nothing of the setup's stock, part
/// bodies or fixture bodies above it, for strategies whose clearance and retract heights are
/// measured from there, and the design bodies read for it besides the part (so a toolpath is
/// made again when one changes). `part_top` is the part's highest point in `frame`.
///
/// Fixtures from the fixture library (`Setup.workholding`) are not counted yet.
pub(crate) fn ceiling(program: &Manufacture, st: &ModelState, setup: &Setup, frame: &Frame, part_top: f64) -> Result<(f64, Vec<String>), String> {
    let surface = surface_frame(frame)?;
    let mut read = setup.fixture_bodies.clone();
    let (stock, body) = stock_top(program, st, setup, frame, &surface)?;
    read.extend(body);
    let mut ceiling = part_top.max(stock);
    if let Some(z) = bodies_top(st, &setup.fixture_bodies, &surface, "fixture body")? {
        ceiling = ceiling.max(z);
    }
    Ok((ceiling, read))
}

/// What a scribe toolpath depends on besides the operation, its tool, its setup and the bodies
/// read: the imports its curves come from (which text each was read from, and where its
/// component is placed) and every setup's stock and WCS (the ceiling follows the stock back
/// through earlier setups). `None` for an operation that is no scribe.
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
    // The stock may be what earlier setups left: their stocks and where they sit count too.
    for setup in &s.doc.manufacture.setups {
        setup.id.hash(&mut h);
        serde_json::to_string(&(&setup.stock, &setup.wcs)).ok()?.hash(&mut h);
    }
    Some(h.finish())
}

/// [`curve_key`] as a number that is the same from one run of the app to the next, by what the
/// imports hold; `None` for an operation that is no scribe, `Some(None)` for what can't be read.
pub(super) fn curve_print(s: &Session, op: &Operation) -> Option<Option<String>> {
    curves_of(op)?;
    let mut text = String::new();
    for id in s.doc.curve_owners() {
        let Some(FeatureKind::Import { step, records, body_index, .. }) = s.doc.feature(id).map(|f| &f.kind) else { continue };
        let held = super::manufacture_shape_print::text_print(step.as_bytes());
        let at = s.doc.feature(id).map(|f| s.doc.component_transform(f.component));
        text.push_str(&format!("{id} {held} {} {body_index:?} {at:?};", records.is_some()));
    }
    for setup in &s.doc.manufacture.setups {
        let Ok(its) = serde_json::to_string(&(&setup.id, &setup.stock, &setup.wcs)) else { return Some(None) };
        text.push_str(&its);
    }
    Some(Some(super::manufacture_shape_print::written_print(&text)))
}

/// The scribe toolpath of `op` in `frame` (its own: the WCS, or its work plane) with the design
/// bodies read for it besides the part, or `None` when `op` is no fixed-axis scribe. It never
/// refuses (George, 2026-12-08: "I want things to go through by default"): a line that is gone is
/// left out and named in a finding, and when nothing at all can be scribed the toolpath has no
/// moves and one finding that says why, in the person's words.
/// `stop` ends it early: what comes back then is not a toolpath, and the caller, whose stop it is,
/// keeps none of it.
pub(crate) fn toolpath(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    frame: &Frame,
    stop: Stop<'_>,
) -> Option<(Toolpath, Vec<String>)> {
    let references = curves_of(op)?;
    let mut left_out = Vec::new();
    let made = made(s, st, setup, op, tool, frame, references, &mut left_out, stop);
    let (mut toolpath, read) = match made {
        Ok(made) => made,
        Err(why) => (nothing_scribed(op, &why), Vec::new()),
    };
    toolpath.findings.extend(left_out);
    Some((toolpath, read))
}

/// A toolpath of `op` with no moves and one red finding saying why (`why`, a plain sentence), at
/// the frame's origin: there is no line to place it on.
pub(crate) fn nothing_scribed(op: &Operation, why: &str) -> Toolpath {
    Toolpath {
        operation: op.id.clone(),
        tool: op.tool.clone(),
        spindle_rpm: op.spindle_rpm,
        coolant: op.coolant,
        work_plane: None,
        moves: Vec::new(),
        findings: vec![Finding { at: [0.0; 3], kind: FindingKind::ScribeLineLeftOut { line: String::new(), why: why.to_owned() } }],
        control_profile: None,
    }
}

#[expect(clippy::too_many_arguments, reason = "the toolpath's inputs, and where the lines left out are named")]
fn made(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    op: &Operation,
    tool: &Tool,
    frame: &Frame,
    references: &[String],
    left_out: &mut Vec<Finding>,
    stop: Stop<'_>,
) -> Result<(Toolpath, Vec<String>), String> {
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
        // A line that is gone or can't be read is left out, and the rest are still scribed.
        let c = match s.doc.curve_by_ref(reference, &owners) {
            Ok(Some(c)) => c,
            // At the frame's origin: a line that can't be read has no start to point at.
            Ok(None) => {
                let why = "it is no longer in the design: pick it again, or take it off the toolpath".to_owned();
                left_out.push(Finding { at: [0.0; 3], kind: FindingKind::ScribeLineLeftOut { line: reference.clone(), why } });
                continue;
            }
            Err(e) => {
                let why = format!("it could not be read: {e}");
                left_out.push(Finding { at: [0.0; 3], kind: FindingKind::ScribeLineLeftOut { line: reference.clone(), why } });
                continue;
            }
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
    if curves.is_empty() {
        return Err("none of its lines is in the design any more".into());
    }
    let surface = surface_frame(frame)?;
    let mut bodies = Vec::with_capacity(setup.part_bodies.len());
    for name in &setup.part_bodies {
        bodies.push(st.body(name).ok_or_else(|| format!("the setup's part body {name:?} is not in the design"))?.body.record());
    }
    let part = Part3d::read(&bodies, &surface).map_err(|e| format!("the part could not be read: {e}"))?;
    let part_top = part.bounds().map(|b| b.max[2]).ok_or("the part has no faces to scribe on")?;
    let (ceiling, read) = ceiling(&s.doc.manufacture, st, setup, frame, part_top)?;
    solidcraft_cam_scribe::generate(&Solidcore, &part, tool, op, &curves, ceiling, stop).map(|t| (t, read)).map_err(|e| e.to_string())
}
