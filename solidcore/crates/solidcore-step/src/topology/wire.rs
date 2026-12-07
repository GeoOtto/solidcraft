//! Curves a file gives on their own, outside any solid: the elements of a `GEOMETRIC_CURVE_SET`
//! (or a `GEOMETRIC_SET`), and a bounded curve listed as a representation item. Such curves are
//! scribe lines, layout and marking geometry: they bound no face and belong to no shell.
//!
//! Each becomes a [`Wire`]: its curve as the record holds an edge's (the same exact kinds, by
//! the same mapping as an `EDGE_CURVE`'s: [`map_edge`]) with the interval it covers. A
//! `TRIMMED_CURVE` covers what its trims bound; a B-spline or a polyline its whole range; a
//! circle or an ellipse with no trim its whole turn. A `COMPOSITE_CURVE` gives one wire per
//! segment, all of one chain. A line, a hyperbola or a parabola with no trim has no extent and
//! is refused, as is whatever [`map_edge`] refuses; a refusal names the curve and never stops the
//! others.

use crate::vec::Vec3Geom as _;

use solidcore_record::brep::Curve as BCurve;

use super::{MAX_NESTING, R, entity, map_edge, refs, replicate, rid, tolerance, unsupported, v3};
use crate::geom::{Curve, P3, Trim};
use crate::kernel::CurveEval;
use crate::p21::{Entity, Exchange, Param};
use crate::read::Reader;
use crate::units;

/// Most curves read from one item (a set, or a composite curve's segments).
pub const MAX_WIRES: usize = 100_000;

/// A curve on its own: a bounded piece of a record curve.
#[derive(Clone, Debug, PartialEq)]
pub struct Wire {
    /// The STEP curve it was read from (a composite curve's segment: the segment's own curve).
    pub item: u64,
    /// The chain it belongs to: the `COMPOSITE_CURVE` it is a segment of, else `item`.
    pub chain: u64,
    /// The curve's name in the file, else its composite curve's (empty: neither has one).
    pub name: String,
    /// The curve, in millimetres.
    pub curve: BCurve,
    /// The part of `curve` the wire covers, min < max.
    pub interval: [f64; 2],
    /// The file runs the wire from the interval's min to its max (false: from max to min).
    pub forward: bool,
    /// Where the wire starts and ends, as the file runs it (one point: a closed wire).
    pub ends: [P3; 2],
}

/// A curve that could not be read, and why.
#[derive(Clone, Debug, PartialEq)]
pub struct WireFailure {
    pub item: u64,
    pub message: String,
}

/// Whether a representation item of this name is a set whose curves are read as wires.
pub fn is_curve_set(name: &str) -> bool {
    matches!(name, "GEOMETRIC_CURVE_SET" | "GEOMETRIC_SET")
}

fn spline_name(name: &str) -> bool {
    matches!(
        name,
        "B_SPLINE_CURVE_WITH_KNOTS" | "B_SPLINE_CURVE" | "BEZIER_CURVE" | "UNIFORM_CURVE" | "QUASI_UNIFORM_CURVE" | "RATIONAL_B_SPLINE_CURVE"
    )
}

/// Whether `e` is a curve with an extent of its own: one a representation may list as an item
/// and mean as a wire (an unbounded line or conic listed so is construction geometry).
pub fn is_bounded_curve(e: &Entity) -> bool {
    if e.is_complex() {
        return e.has("B_SPLINE_CURVE") || e.has("COMPOSITE_CURVE") || e.has("TRIMMED_CURVE");
    }
    let name = e.name();
    matches!(name, "TRIMMED_CURVE" | "COMPOSITE_CURVE" | "POLYLINE") || spline_name(name)
}

/// Whether `e` is a curve at all, as a curve set may hold one.
fn is_curve(e: &Entity) -> bool {
    is_bounded_curve(e) || matches!(e.name(), "LINE" | "CIRCLE" | "ELLIPSE" | "HYPERBOLA" | "PARABOLA" | "OFFSET_CURVE_3D" | "CURVE_REPLICA")
}

/// The wires of `item`: a curve set's curves (its points and surfaces are not wires and are
/// passed over), or the one curve `item` is. Those read, in file order, and those refused.
pub fn read_wires(ex: &Exchange, item: u64, context: units::Context) -> (Vec<Wire>, Vec<WireFailure>) {
    let mut reader = Reader::new(ex, context.units);
    let tol = tolerance(&context);
    let (mut wires, mut failures) = (Vec::new(), Vec::new());
    let curves: Vec<u64> = match ex.get(item) {
        Some(e) if is_curve_set(e.name()) => match refs(e.params().get(1), "curve set elements") {
            Ok(elements) => elements.into_iter().filter(|id| ex.get(*id).is_some_and(is_curve)).collect(),
            Err(message) => {
                failures.push(WireFailure { item, message });
                Vec::new()
            }
        },
        Some(_) => vec![item],
        None => {
            failures.push(WireFailure { item, message: format!("missing entity #{item}") });
            Vec::new()
        }
    };
    for id in curves {
        if wires.len() >= MAX_WIRES {
            failures.push(WireFailure { item, message: format!("more than {MAX_WIRES} curves: the rest are left out") });
            break;
        }
        let before = wires.len();
        if let Err(message) = read_into(ex, &mut reader, id, id, "", tol, 0, &mut wires) {
            // A composite curve is read whole or not at all: half a chain is not the chain.
            wires.truncate(before);
            failures.push(WireFailure { item: id, message: format!("curve #{id}: {message}") });
        }
    }
    (wires, failures)
}

fn name_of(e: &Entity) -> &str {
    let params = if e.is_complex() { e.record("REPRESENTATION_ITEM").unwrap_or(&[]) } else { e.params() };
    params.first().and_then(Param::as_str).unwrap_or("").trim()
}

#[allow(clippy::too_many_arguments)]
fn read_into(ex: &Exchange, reader: &mut Reader<'_>, id: u64, chain: u64, chain_name: &str, tol: f64, depth: usize, out: &mut Vec<Wire>) -> R<()> {
    if depth > MAX_NESTING {
        return Err("curves nested too deeply".into());
    }
    let e = entity(ex, id)?;
    let own = name_of(e);
    let name = if own.is_empty() { chain_name } else { own };
    let composite =
        if e.is_complex() { e.record("COMPOSITE_CURVE") } else { (e.name() == "COMPOSITE_CURVE").then(|| e.params().get(1..).unwrap_or(&[])) };
    if let Some(p) = composite {
        // The record's own parameters: its segments first (a simple instance's name is skipped above).
        let segments = refs(p.first(), "composite curve segments")?;
        if segments.is_empty() {
            return Err("a composite curve of no segments".into());
        }
        for s in segments {
            if out.len() >= MAX_WIRES {
                return Err(format!("more than {MAX_WIRES} curves"));
            }
            let seg = entity(ex, s)?;
            if seg.name() != "COMPOSITE_CURVE_SEGMENT" {
                return Err(unsupported(format!("composite curve segment {}", seg.name())));
            }
            let same = super::flag(seg.params().get(1), "segment same_sense")?;
            let from = out.len();
            read_into(ex, reader, rid(seg.params().get(2), "segment parent curve")?, chain, name, tol, depth + 1, out)?;
            if !same {
                // The segment runs its parent curve backwards: its pieces in reverse, each turned.
                if let Some(pieces) = out.get_mut(from..) {
                    pieces.reverse();
                    for w in pieces {
                        w.forward = !w.forward;
                        w.ends.swap(0, 1);
                    }
                }
            }
        }
        return Ok(());
    }
    let curve = reader.curve(id)?;
    out.push(wire(id, chain, name, &curve, tol)?);
    Ok(())
}

/// A curve's end at a trim: its point when the file gives one, else the basis at its parameter.
fn trim_point(basis: &Curve, trims: &[Trim]) -> R<P3> {
    let point = trims.iter().find_map(|t| match t {
        Trim::Point(p) => Some(*p),
        Trim::Parameter(_) => None,
    });
    let parameter = trims.iter().find_map(|t| match t {
        Trim::Parameter(t) => Some(*t),
        Trim::Point(_) => None,
    });
    point
        .or_else(|| basis.point(parameter?))
        .filter(|p| p.iter().all(|x| x.is_finite()))
        .ok_or_else(|| "a trim with no point on its curve".to_string())
}

/// The curve below its wrappers (a surface curve's 3D curve, a replica moved), and the trims
/// of the outermost `TRIMMED_CURVE` on the way, with its sense.
fn unwrapped(curve: &Curve) -> R<(Curve, Option<(P3, P3, bool)>)> {
    let mut c = curve.clone();
    let mut ends = None;
    for _ in 0..=MAX_NESTING {
        c = match &c {
            Curve::SurfaceCurve { curve_3d, .. } => (**curve_3d).clone(),
            Curve::Replica { parent, transform } => replicate(parent, transform, 0)?,
            Curve::Trimmed { basis, trim_1, trim_2, sense, .. } => {
                if ends.is_some() {
                    return Err(unsupported("a trimmed curve of a trimmed curve"));
                }
                ends = Some((trim_point(basis, trim_1)?, trim_point(basis, trim_2)?, *sense));
                (**basis).clone()
            }
            _ => return Ok((c, ends)),
        };
    }
    Err("curves nested too deeply".into())
}

fn wire(item: u64, chain: u64, name: &str, curve: &Curve, tol: f64) -> R<Wire> {
    let (basis, trims) = unwrapped(curve)?;
    let (ps, pe, sense) = match trims {
        Some(t) => t,
        None => {
            let whole = match &basis {
                Curve::BSpline(b) => b.domain().and_then(|(a, z)| Some((b.point(a)?, b.point(z)?))),
                Curve::Polyline(points) => points.first().copied().zip(points.last().copied()),
                Curve::Circle { .. } | Curve::Ellipse { .. } => basis.point(0.0).map(|p| (p, p)),
                Curve::Line { .. } => return Err("a line with no trim has no ends".into()),
                Curve::Hyperbola { .. } | Curve::Parabola { .. } => return Err("an open conic with no trim has no ends".into()),
                _ => None,
            };
            let (a, z) = whole.ok_or_else(|| "a curve with no ends".to_string())?;
            (a, z, true)
        }
    };
    // Ends at one point close the curve: the whole turn of a conic, the whole of a closed spline.
    let closed = v3(ps).dist(v3(pe)) <= tol;
    let (ps, pe) = if closed { (ps, ps) } else { (ps, pe) };
    let mapped = map_edge(&basis, ps, pe, sense, closed, closed, tol)?;
    let [lo, hi] = mapped.interval;
    if !(lo.is_finite() && hi.is_finite() && lo < hi) {
        return Err("a curve of no length".into());
    }
    // The record as it will be read: it must evaluate at both ends.
    let eval = CurveEval::new(&mapped.curve)?;
    let at = |t: f64| -> R<P3> {
        let p = eval.point(t).ok_or_else(|| format!("no point at {t}"))?;
        Ok([p.x, p.y, p.z])
    };
    let (a, z) = (at(lo)?, at(hi)?);
    let ends = if mapped.with_step { [a, z] } else { [z, a] };
    Ok(Wire { item, chain, name: name.to_string(), curve: mapped.curve, interval: mapped.interval, forward: mapped.with_step, ends })
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
