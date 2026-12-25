//! A body's faces read for 3D milling, in the toolpath's frame: each face's surface as rational
//! Bézier patches (its NURBS form, or a plane's own affine map), with its trim in (u, v).
//!
//! Read from the body's record (`kernel-api::record`), which every kernel exports: plain data,
//! no kernel calls, so the reading is the same whichever kernel made the body.

use solidcraft_kernel_api::record::brep::{Brep, Curve2, Face, Loop, Shell, Surface};

use crate::bezier::{self, H, Patch};
use crate::trim::TrimPiece;
use crate::{Box3, SurfaceError};
use solidcraft_math::prelude::*;

/// The toolpath's frame in the body's coordinates: its origin and unit X, Y and Z axes (a setup's
/// WCS, or a 3+2 work plane). A point's frame coordinates are its offsets from the origin along the
/// axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub origin: [f64; 3],
    pub x: [f64; 3],
    pub y: [f64; 3],
    pub z: [f64; 3],
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

impl Frame {
    /// The body's own coordinates.
    pub const IDENTITY: Frame = Frame { origin: [0.0; 3], x: [1.0, 0.0, 0.0], y: [0.0, 1.0, 0.0], z: [0.0, 0.0, 1.0] };

    /// The frame with `origin`, X axis `x` and Z axis `z` (made unit; `y = z × x`). Refused when the
    /// axes are not finite, zero or not square to each other.
    pub fn new(origin: [f64; 3], x: [f64; 3], z: [f64; 3]) -> Result<Frame, SurfaceError> {
        let unit = |v: [f64; 3], name| {
            let n = dot(v, v).sqrt();
            if n.is_finite() && n > 0.0 { Ok([v[0] / n, v[1] / n, v[2] / n]) } else { Err(SurfaceError::Parameter { name, value: n }) }
        };
        let x = unit(x, "frame X axis")?;
        let z = unit(z, "frame Z axis")?;
        if !origin.iter().all(|v| v.is_finite()) {
            return Err(SurfaceError::Parameter { name: "frame origin", value: f64::NAN });
        }
        if dot(x, z).abs() > 1e-9 {
            return Err(SurfaceError::Parameter { name: "frame axes (not square)", value: dot(x, z) });
        }
        let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
        Ok(Frame { origin, x, y, z })
    }

    /// A homogeneous body point in frame coordinates (the weight kept).
    pub fn map(&self, h: H) -> H {
        let p = [h[0] - self.origin[0] * h[3], h[1] - self.origin[1] * h[3], h[2] - self.origin[2] * h[3]];
        [dot(p, self.x), dot(p, self.y), dot(p, self.z), h[3]]
    }
}

/// How far apart (mm) a face's control points may stand in height for it to count as flat.
const FLAT_HEIGHT_TOL: f64 = 1e-6;

/// One Bézier patch of a face, the rectangle of the face's (u, v) it covers.
#[derive(Clone, Debug, PartialEq)]
pub struct FacePatch {
    pub face: usize,
    /// The face's surface group (0: the part as `faces` and `passes` say; see [`crate::Stack`]).
    pub group: usize,
    pub patch: Patch,
    /// `[u_min, v_min, u_max, v_max]`.
    pub rect: [f64; 4],
    pub bounds: Box3,
}

/// A face the reader could not turn into patches, kept as a box it lies in: the tool is kept out
/// of the whole box (never cut as if the face were not there), and the strategy names the place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Unread {
    pub face: usize,
    pub group: usize,
    pub bounds: Box3,
}

/// A body read for 3D milling, in one frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part3d {
    pub patches: Vec<FacePatch>,
    /// Per face (by index in the record), its trim pieces; `None`: no usable trim, the whole patch
    /// counts (which only keeps the tool further out).
    pub trims: Vec<Option<Vec<TrimPiece>>>,
    pub unread: Vec<Unread>,
    /// The level faces a closed body turns downward (its floor, the underside of a step): no tool
    /// coming from above cuts them. A face whose side is not known is not listed.
    pub undersides: std::collections::BTreeSet<usize>,
}

impl Part3d {
    /// The heights of the flat faces of the part facing up, each with the group its face is in:
    /// faces whose every point stands at one height, not turned downward
    /// ([`Part3d::undersides`]), so a level just above each clears it (3D Adaptive's flats;
    /// George, 2026-12-10: "I also want it to detect where flats are"). Faces picked to machine
    /// and those of a surface group count like the rest: a picked pocket's floor left out here had
    /// its last level dropped (Bill's run, 2026-12-23). Lowest first, each once a group.
    pub fn flat_heights(&self) -> Vec<(usize, f64)> {
        let mut out: Vec<(usize, f64)> = Vec::new();
        for p in self.patches.iter().filter(|p| !self.undersides.contains(&p.face)) {
            let zs: Vec<f64> = p.patch.pts.iter().flatten().filter(|h| h[3].abs() > 1e-12).map(|h| h[2] / h[3]).collect();
            let (lo, hi) = zs.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &z| (a.min(z), b.max(z)));
            if zs.is_empty() || !(lo.is_finite() && hi.is_finite()) || hi - lo > FLAT_HEIGHT_TOL {
                continue;
            }
            let z = 0.5 * (lo + hi);
            if !out.iter().any(|(g, o)| *g == p.group && (o - z).abs() <= FLAT_HEIGHT_TOL) {
                out.push((p.group, z));
            }
        }
        out.sort_by(|a, b| a.1.total_cmp(&b.1));
        out
    }

    /// About how steep the steepest place of the faces is, as an angle from level (radians; an
    /// upright wall is a quarter turn), looked at on a grid over each patch, trimmed off or not:
    /// for telling why a steep finish found nothing to cut, never for deciding a move. `None`
    /// with no face to look at, or one that could not be read.
    pub fn steepest(&self) -> Option<f64> {
        const AT: [f64; 5] = [0.1, 0.3, 0.5, 0.7, 0.9];
        const STEP: f64 = 0.05;
        if !self.unread.is_empty() {
            return None;
        }
        let mut most: Option<f64> = None;
        for p in &self.patches {
            for (s, t) in AT.into_iter().flat_map(|s| AT.into_iter().map(move |t| (s, t))) {
                let along = |ds: f64, dt: f64| -> Option<[f64; 3]> {
                    let (a, b) = (p.patch.point(s - ds, t - dt)?, p.patch.point(s + ds, t + dt)?);
                    Some([b[0] - a[0], b[1] - a[1], b[2] - a[2]])
                };
                let (Some(u), Some(v)) = (along(STEP, 0.0), along(0.0, STEP)) else { continue };
                let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
                let across = (n[0] * n[0] + n[1] * n[1]).sqrt();
                if across.max(n[2].abs()) <= 1e-12 {
                    continue;
                }
                let angle = across.det_atan2(n[2].abs());
                most = Some(most.map_or(angle, |m| m.max(angle)));
            }
        }
        most
    }

    /// Every face of `bodies` in `frame`. A face whose surface is not a plane or a B-spline and
    /// carries no NURBS form becomes an [`Unread`] box when one can be bounded; a face that can't
    /// even be bounded refuses the read, naming it.
    pub fn read(bodies: &[&Brep], frame: &Frame) -> Result<Part3d, SurfaceError> {
        let tagged: Vec<(&Brep, &[usize])> = bodies.iter().map(|b| (*b, &[][..])).collect();
        Part3d::read_grouped(&tagged, frame)
    }

    /// As [`Part3d::read`], each body with the surface group of each of its faces, in the
    /// record's face order (a face past the end of the list is in group 0). Helper bodies (faces
    /// the tool rides on, not part of the part) are read the same way, in their own group.
    pub fn read_grouped(bodies: &[(&Brep, &[usize])], frame: &Frame) -> Result<Part3d, SurfaceError> {
        let mut part = Part3d::default();
        for (body, groups) in bodies {
            let base = part.trims.len();
            let sides = sides_of(body);
            for (i, face) in body.faces.iter().enumerate() {
                let id = base + i;
                let group = groups.get(i).copied().unwrap_or(0);
                part.trims.push(trim_of(face));
                match patches_of(face, frame) {
                    Some(ps) => {
                        if let (Some(&Some(out)), Some((patch, _))) = (sides.get(i), ps.first())
                            && natural_side(patch).is_some_and(|up| up != out)
                        {
                            part.undersides.insert(id);
                        }
                        for (patch, rect) in ps {
                            match patch.bounds() {
                                Some(bounds) => part.patches.push(FacePatch { face: id, group, patch, rect, bounds }),
                                None => return Err(SurfaceError::Face { face: id }),
                            }
                        }
                    }
                    None => match analytic_bounds(face, frame) {
                        Some(bounds) => part.unread.push(Unread { face: id, group, bounds }),
                        None => return Err(SurfaceError::Face { face: id }),
                    },
                }
            }
        }
        Ok(part)
    }

    /// One face alone, as face 0; `None` when it has no exact form to read. For asking about a picked face without
    /// reading the rest of its body.
    pub fn read_face(face: &Face, frame: &Frame) -> Option<Part3d> {
        let mut part = Part3d { trims: vec![trim_of(face)], ..Default::default() };
        for (patch, rect) in patches_of(face, frame)? {
            let bounds = patch.bounds()?;
            part.patches.push(FacePatch { face: 0, group: 0, patch, rect, bounds });
        }
        Some(part)
    }

    /// The faces a 3D operation reads when its tool's centre stays within `min..max` (XY, in the
    /// frame): every face whose box comes within the stack's reach (its widest piece, in any
    /// group) of that rectangle, at any height, since every piece is open upward. Cheap: it reads
    /// only the boxes [`Part3d::read`] made. For keying a kept toolpath on what it read.
    pub fn faces_near(&self, stack: &crate::Stack, min: [f64; 2], max: [f64; 2]) -> Vec<usize> {
        let r = stack.reach();
        let near = |b: &Box3| b.max[0] >= min[0] - r && b.min[0] <= max[0] + r && b.max[1] >= min[1] - r && b.min[1] <= max[1] + r;
        let mut out: Vec<usize> = self
            .patches
            .iter()
            .filter(|p| near(&p.bounds))
            .map(|p| p.face)
            .chain(self.unread.iter().filter(|u| near(&u.bounds)).map(|u| u.face))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The box round everything read.
    pub fn bounds(&self) -> Option<Box3> {
        self.patches.iter().map(|p| p.bounds).chain(self.unread.iter().map(|u| u.bounds)).reduce(|a, b| a.union(&b))
    }
}

/// Per face of `body`: whether its natural normal (du x dv) points out of the material (`true`)
/// or into it; `None` for a face no closed shell round material uses, or one two shells use
/// opposite ways.
fn sides_of(body: &Brep) -> Vec<Option<bool>> {
    let mut out: Vec<Option<bool>> = vec![None; body.faces.len()];
    let mut twice = vec![false; body.faces.len()];
    // The shells that enclose a bounded region: its outer one closes it.
    for shell in body.regions.iter().skip(1).flat_map(|r| &r.shells) {
        let Some(Shell::Faces { faces, .. }) = body.shells.get(*shell as usize) else { continue };
        for f in faces {
            let i = f.face as usize;
            let Some(slot) = out.get_mut(i) else { continue };
            if slot.is_some_and(|s| s != f.forward)
                && let Some(t) = twice.get_mut(i)
            {
                *t = true;
            }
            *slot = Some(f.forward);
        }
    }
    for (slot, t) in out.iter_mut().zip(twice) {
        if t {
            *slot = None;
        }
    }
    out
}

/// Whether a level patch's natural normal points up; `None` for a patch that is not level, or
/// whose corner is too thin to tell.
fn natural_side(patch: &Patch) -> Option<bool> {
    let b = patch.bounds()?;
    if b.max[2] - b.min[2] > FLAT_HEIGHT_TOL {
        return None;
    }
    let (o, u, v) = (patch.point(0.0, 0.0)?, patch.point(1.0, 0.0)?, patch.point(0.0, 1.0)?);
    let (du, dv) = ([u[0] - o[0], u[1] - o[1]], [v[0] - o[0], v[1] - o[1]]);
    let cross = du[0] * dv[1] - du[1] * dv[0];
    let size = du[0].hypot(du[1]) * dv[0].hypot(dv[1]);
    (size > 0.0 && cross.abs() > 1e-6 * size).then_some(cross > 0.0)
}

/// The face's trim pieces, every loop's pieces run the loop's way.
fn trim_of(face: &Face) -> Option<Vec<TrimPiece>> {
    let mut out = Vec::new();
    for lp in &face.loops {
        let Loop::Edges { edges } = lp else { continue };
        for oe in edges {
            let (knots, pts): (&[f64], Vec<H>) = match &oe.pcurve {
                Curve2::Spline { knots, points } => (knots, points.iter().map(|p| [p[0], p[1], 1.0, 0.0]).collect()),
                Curve2::RationalSpline { knots, homogeneous } => (knots, homogeneous.iter().map(|h| [h[0], h[1], h[2], 0.0]).collect()),
            };
            let p = bezier::degree(knots, pts.len())?;
            let mut pieces: Vec<TrimPiece> = bezier::pieces(p, knots, &pts)?.into_iter().map(|(_, c)| TrimPiece::new(c)).collect::<Option<_>>()?;
            if !oe.forward {
                pieces.reverse();
                pieces = pieces.iter().map(TrimPiece::reversed).collect();
            }
            out.extend(pieces);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The face's surface as Bézier patches in `frame`, each with its (u, v) rectangle.
fn patches_of(face: &Face, frame: &Frame) -> Option<Vec<(Patch, [f64; 4])>> {
    let s = face.nurbs.as_ref().unwrap_or(&face.surface);
    let [[u0, u1], [v0, v1]] = face.domain;
    if !(u0.is_finite() && u1.is_finite() && v0.is_finite() && v1.is_finite() && u0 < u1 && v0 < v1) {
        return None;
    }
    let plane = |o: [f64; 3], du: [f64; 3], dv: [f64; 3]| {
        let at = |u: f64, v: f64| frame.map([o[0] + u * du[0] + v * dv[0], o[1] + u * du[1] + v * dv[1], o[2] + u * du[2] + v * dv[2], 1.0]);
        vec![(Patch { pts: vec![vec![at(u0, v0), at(u0, v1)], vec![at(u1, v0), at(u1, v1)]] }, [u0, v0, u1, v1])]
    };
    match s {
        Surface::Plane { origin, u_axis, v_axis } => Some(plane(*origin, *u_axis, *v_axis)),
        Surface::PlaneThrough { origin, u_point, v_point } => {
            let d = |p: [f64; 3]| [p[0] - origin[0], p[1] - origin[1], p[2] - origin[2]];
            Some(plane(*origin, d(*u_point), d(*v_point)))
        }
        Surface::Spline { u_knots, v_knots, points } => {
            let net: Vec<Vec<H>> = points.iter().map(|r| r.iter().map(|p| [p[0], p[1], p[2], 1.0]).collect()).collect();
            spline_patches(u_knots, v_knots, &net, frame)
        }
        Surface::RationalSpline { u_knots, v_knots, homogeneous } => spline_patches(u_knots, v_knots, homogeneous, frame),
        _ => None,
    }
}

/// A B-spline net (`net[i][j]`, i along u) cut into Bézier patches in `frame`.
fn spline_patches(uk: &[f64], vk: &[f64], net: &[Vec<H>], frame: &Frame) -> Option<Vec<(Patch, [f64; 4])>> {
    let nu = net.len();
    let nv = net.first()?.len();
    if net.iter().any(|r| r.len() != nv) {
        return None;
    }
    let pu = bezier::degree(uk, nu)?;
    let pv = bezier::degree(vk, nv)?;
    // Along v in every row, then along u in every column of each v piece.
    let rows: Vec<Vec<([f64; 2], Vec<H>)>> = net.iter().map(|r| bezier::pieces(pv, vk, r)).collect::<Option<_>>()?;
    let nvp = rows.first()?.len();
    if rows.iter().any(|r| r.len() != nvp) || nvp.saturating_mul(nu) > bezier::MAX_PIECES * 64 {
        return None;
    }
    let mut out = Vec::new();
    for jp in 0..nvp {
        let vspan = rows[0][jp].0;
        // The columns of this v piece: for each local v index, the points along u.
        let cols: Vec<Vec<([f64; 2], Vec<H>)>> =
            (0..=pv).map(|j| bezier::pieces(pu, uk, &rows.iter().map(|r| r[jp].1[j]).collect::<Vec<_>>())).collect::<Option<_>>()?;
        let nup = cols.first()?.len();
        if out.len() + nup > bezier::MAX_PIECES * 16 {
            return None;
        }
        for (ip, (uspan, _)) in cols[0].iter().enumerate() {
            let uspan = *uspan;
            let pts: Vec<Vec<H>> = (0..=pu).map(|i| (0..=pv).map(|j| frame.map(cols[j][ip].1[i])).collect()).collect();
            out.push((Patch { pts }, [uspan[0], vspan[0], uspan[1], vspan[1]]));
        }
    }
    (!out.is_empty()).then_some(out)
}

/// A box round an analytic face with no NURBS form, from its surface over the face's domain:
/// for safety only (the tool is kept out of all of it).
fn analytic_bounds(face: &Face, frame: &Frame) -> Option<Box3> {
    let [[_, _], [v0, v1]] = face.domain;
    let corners = |o: [f64; 3], x: [f64; 3], y: [f64; 3], z: [f64; 3], rxy: f64, z0: f64, z1: f64| {
        let mut pts = Vec::new();
        for zz in [z0, z1] {
            for sx in [-rxy, rxy] {
                for sy in [-rxy, rxy] {
                    pts.push(Some(frame.map([
                        o[0] + zz * z[0] + sx * x[0] + sy * y[0],
                        o[1] + zz * z[1] + sx * x[1] + sy * y[1],
                        o[2] + zz * z[2] + sx * x[2] + sy * y[2],
                        1.0,
                    ])));
                }
            }
        }
        Box3::of_points(pts.into_iter().map(|h| h.map(|h| [h[0], h[1], h[2]])))
    };
    let axes = |f: &solidcraft_kernel_api::record::brep::Frame| {
        let (x, y) = (f.x_axis, f.y_axis);
        let z = [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
        (f.origin, x, y, z)
    };
    match &face.surface {
        Surface::Cylinder { frame: f, radius } if v0.is_finite() && v1.is_finite() => {
            let (o, x, y, z) = axes(f);
            corners(o, x, y, z, *radius, v0, v1)
        }
        Surface::Cone { frame: f, radius_at_origin, half_angle } if v0.is_finite() && v1.is_finite() => {
            let (o, x, y, z) = axes(f);
            let r = (radius_at_origin + v0 * half_angle.tan()).abs().max((radius_at_origin + v1 * half_angle.tan()).abs());
            corners(o, x, y, z, r, v0, v1)
        }
        Surface::Sphere { frame: f, radius } => {
            let (o, x, y, z) = axes(f);
            corners(o, x, y, z, *radius, -radius, *radius)
        }
        Surface::Torus { frame: f, major_radius, minor_radius, .. } => {
            let (o, x, y, z) = axes(f);
            corners(o, x, y, z, major_radius + minor_radius, -minor_radius, *minor_radius)
        }
        Surface::BallPatch { center, radius } => corners(*center, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], *radius, -radius, *radius),
        _ => None,
    }
}
