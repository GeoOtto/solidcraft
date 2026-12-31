//! Section Analysis' plane picked on what the setup draws beside the design (George, 2026-12-31: "I
//! need to be able to select the fixture or the stock for as part of the offset for the section"):
//! a flat face of a vise, jaw, riser, plate or parallel, or of the stock as it is drawn, whole or as
//! cut so far. None of these is a body of the design as they are drawn, so the view's selection
//! never has them.
//!
//! What is under the pointer is taken as a person sees it. A solid fixture or stock hides what is
//! behind it, and is what is clicked; one that is see-through lets the click by to a body of the
//! design or a solid one behind it, and is taken itself where there is none.

use serde_json::json;
use solidcraft_engine::cmd::manufacture_stock_view::ShownStock;
use solidcraft_engine::geom::{Mesh, MeshGeom as _, Vec3Geom as _};
use solidcraft_kernel::api::Vec3;

use crate::SolveApp;
use crate::dialogs::Kind;
use crate::viewport::Proj;

/// How far the normals of a face's corners may be apart and it still be flat: a model's face has one
/// normal, the stock's are worked out off its grid.
const FLAT_FACE: f64 = 1e-6;
const FLAT_STOCK: f64 = 1e-3;

/// How many times a click goes on past what a section takes away, on one mesh.
const PAST: usize = 64;

/// What a click meets of one thing the setup draws.
#[derive(Clone, Copy, Debug)]
struct Met {
    /// How far along the click's ray.
    away: f64,
    at: Vec3,
    /// Which way its face looks; `None`: it isn't flat, or is the cut face of a section.
    flat: Option<Vec3>,
    see_through: bool,
}

/// Whether the open dialog is Section Analysis waiting for its plane.
fn waits(app: &SolveApp) -> bool {
    app.manufacture.as_ref().is_some_and(|w| w.is_on(&app.session.document_id))
        && app.dialog.as_ref().is_some_and(|d| matches!(d.kind, Kind::Section { .. }) && d.active == 0 && d.wants_picks())
}

/// Takes `clicked`, a click that reached the view itself, for the section's plane. What it selected
/// of the design is in the dialog by now, and stays there unless a fixture or the stock is in front.
pub(crate) fn view(app: &mut SolveApp, ctx: &egui::Context, proj: &Proj, clicked: Option<egui::Pos2>) {
    let Some(p) = clicked.filter(|p| waits(app) && !crate::shell::covered(app, *p)) else { return };
    let Some(met) = under(app, ctx, proj, p) else { return };
    let Some(normal) = met.flat else {
        app.set_status(tr!("ui.cam.section.not_flat"), true);
        return;
    };
    let Some(d) = app.dialog.as_mut() else { return };
    if let Some(input) = d.inputs.first_mut() {
        input.items.clear();
    }
    d.extra.insert("plane".into(), json!({"origin": [met.at.x, met.at.y, met.at.z], "normal": [normal.x, normal.y, normal.z]}));
    ctx.request_repaint();
}

/// What is clicked at `p` of the fixtures and the stock; `None` where that is a body of the design,
/// or nothing.
fn under(app: &SolveApp, ctx: &egui::Context, proj: &Proj, p: egui::Pos2) -> Option<Met> {
    let (o, d) = proj.ray(p);
    let cuts = crate::viewport::section_planes(app);
    let kept = |at: Vec3| crate::view_pick::section_keeps(&cuts, at);
    let mut met = crate::manufacture_fixture_view::met(app, &mut |mesh, see_through| {
        meets(mesh, o, d, FLAT_FACE, &kept).map(|(away, at, flat)| Met { away, at, flat, see_through })
    });
    if let Some(stock) = crate::manufacture_stock_view::still(app, ctx).or_else(|| crate::manufacture_playback_view::stock(app, ctx)) {
        let see_through = !crate::manufacture_stock_view::drawn_solid(app);
        met.extend(meets(&mesh_of(&stock), o, d, FLAT_STOCK, &kept).map(|(away, at, flat)| Met { away, at, flat, see_through }));
    }
    let nearest = |see_through: bool| met.iter().filter(|m| m.see_through == see_through).min_by(|a, b| a.away.total_cmp(&b.away)).copied();
    let bodies = crate::view_pick::in_the_way(app);
    if let Some(solid) = nearest(false) {
        return crate::view_pick::in_sight(&bodies, proj, solid.at, &cuts).then_some(solid);
    }
    nearest(true).filter(|_| crate::view_pick::clear_toward(&bodies, o, d, &cuts))
}

/// The first of `mesh` the ray meets that the section keeps: how far, where, and its normal if it
/// is flat there.
fn meets(mesh: &Mesh, o: Vec3, d: Vec3, apart: f64, kept: &dyn Fn(Vec3) -> bool) -> Option<(f64, Vec3, Option<Vec3>)> {
    let mut from = 0.0;
    for _ in 0..PAST {
        let (t, i) = mesh.raycast(o + d * from, d)?;
        from += t;
        let at = o + d * from;
        if kept(at) {
            // Seen from the inside, the click was on the section's own cut face.
            let normal = flat_normal(mesh, i, apart).filter(|n| n.dot(d) < 0.0);
            return Some((from, at, normal));
        }
        from += 1e-3;
    }
    None
}

/// The normal of triangle `i` if its corners have the same one, within `apart`.
fn flat_normal(mesh: &Mesh, i: usize, apart: f64) -> Option<Vec3> {
    let [a, b, c] = mesh.triangles.get(i)?.map(|k| mesh.normals.get(k as usize).copied());
    let (a, b, c) = (a?, b?, c?);
    (a.dist(b) < apart && a.dist(c) < apart && b.dist(c) < apart).then(|| a.normalized())?
}

/// The stock as it is drawn, for one click.
fn mesh_of(stock: &ShownStock) -> Mesh {
    let mut mesh = Mesh::default();
    for (tri, normals) in stock.triangles.iter().zip(stock.normals.iter()) {
        let Some(first) = u32::try_from(mesh.positions.len()).ok().filter(|n| *n < u32::MAX - 3) else { break };
        for (k, n) in tri.iter().zip(normals) {
            mesh.positions.push(stock.positions.get(*k as usize).copied().unwrap_or_default().into());
            mesh.normals.push(Vec3::new(f64::from(n[0]), f64::from(n[1]), f64::from(n[2])));
        }
        mesh.push_triangle([first, first + 1, first + 2], 0);
    }
    mesh
}

#[cfg(test)]
#[path = "manufacture_section_pick_tests.rs"]
mod tests;
