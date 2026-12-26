//! A CAM setup's workholding meshed for drawing in the view: display only. Nothing here decides
//! geometry; the checks (fixture_solids, the part and sim checks) are in
//! `manufacture_fixture_solids` and read the exact bodies.

use std::path::Path;

use solidcraft_cam_fixture::StockBox;
use solidcraft_cam_sheet::{by_name, fixture_name};

use super::manufacture_fixture_solids::{Unchecked, solids_of};
use solidcraft_doc::manufacture::model::{Setup, SetupFinding, Wcs};

/// The most triangles [`shown_fixtures`] gives, so a detailed vise model can't stall the view.
pub const MAX_SHOWN_TRIANGLES: usize = 1_500_000;

/// A setup's workholding to draw, in design coordinates, each piece with its fixture's id: the
/// fixtures' bodies as display meshes (their triangles shaded, their own edges drawn) and the
/// parallels as boxes. Display only: nothing decides geometry from it.
#[derive(Clone, Debug, Default)]
pub struct ShownFixtures {
    pub meshes: Vec<(String, solidcraft_geom::Mesh)>,
    /// The colors each of `meshes` has in its model, in the same order.
    pub looks: Vec<Look>,
    /// Which of `meshes` are soft jaws cut to the part, by their place in it.
    pub cut_jaws: Vec<usize>,
    /// The parallels' boxes in the WCS, by their low and high corners: placed with `to_design`.
    pub boxes: Vec<(String, [f64; 3], [f64; 3])>,
    /// The WCS-to-design matrix (by columns) the boxes are placed with.
    pub to_design: [[f64; 4]; 4],
    /// Fixtures with nothing to draw (no library folder, a missing or changed model) by their own
    /// names, and why.
    pub unchecked: Vec<Unchecked>,
    /// What to know about soft jaws cut to the part, the fixtures by their own names.
    pub soft_jaws: Vec<SetupFinding>,
    /// Only part of the workholding is in `meshes`: the models had more than
    /// [`MAX_SHOWN_TRIANGLES`] triangles, a body would not mesh, or the work was cancelled. The
    /// view says so, so a part drawing never reads as all.
    pub cut_short: bool,
}

/// A fixture body's colors as its model file has them, sRGB: George wants the vises to look as they
/// do in the shop's models (2026-12-24).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Look {
    /// The whole body's; `None` where the file gives none.
    pub body: Option<[u8; 3]>,
    /// Faces with a color of their own, by the mesh's face numbers, in order.
    pub faces: Vec<(u32, [u8; 3])>,
}

impl Look {
    pub(super) fn of(body: &solidcraft_kernel::Body) -> Self {
        let rgb = |c: [f32; 3]| c.map(|x| (x.clamp(0.0, 1.0) * 255.0).round() as u8);
        let mut faces: Vec<(u32, [u8; 3])> =
            body.paint().into_iter().flat_map(|p| &p.faces).filter_map(|f| Some((u32::try_from(f.face).ok()?, rgb(f.color)))).collect();
        faces.sort_by_key(|(f, _)| *f);
        Self { body: body.color().map(rgb), faces }
    }

    /// `mesh` in these colors for a picture, a fixture's own gray where the file gives none.
    pub(super) fn pictured(self, mesh: solidcraft_geom::Mesh) -> solidcraft_viewport::SceneMesh {
        let rgb = |[r, g, b]: [u8; 3]| solidcraft_viewport::Rgb(r, g, b);
        let mut out = solidcraft_viewport::SceneMesh::solid(std::sync::Arc::new(mesh), self.body.map_or(crate::view::colors::CAM_FIXTURE, rgb));
        out.face_colors = self.faces.into_iter().map(|(face, color)| (face, rgb(color), None)).collect();
        out
    }

    /// The color of the mesh's face `face`; `None` where the file gives none.
    pub fn at(&self, face: u32) -> Option<[u8; 3]> {
        self.faces.binary_search_by_key(&face, |(f, _)| *f).ok().and_then(|k| self.faces.get(k)).map(|(_, c)| *c).or(self.body)
    }
}

/// The matrix (by columns) taking WCS coordinates back into the design's.
pub fn wcs_to_design(w: &Wcs) -> [[f64; 4]; 4] {
    let (x, z) = (w.x_axis, w.z_axis);
    let y = [z[1] * x[2] - z[2] * x[1], z[2] * x[0] - z[0] * x[2], z[0] * x[1] - z[1] * x[0]];
    [[x[0], x[1], x[2], 0.0], [y[0], y[1], y[2], 0.0], [z[0], z[1], z[2], 0.0], [w.origin[0], w.origin[1], w.origin[2], 1.0]]
}

/// The setup's workholding placed and read as in [`fixture_solids`], meshed for display and taken
/// back from the WCS into design coordinates. Slow the first time a model is read
/// (a STEP import): call it off the window thread.
///
/// # Errors
/// The placement's refusal, in words.
pub fn shown_fixtures(setup: &Setup, folder: Option<&Path>, stock_box: Option<StockBox>, cancel: &dyn Fn() -> bool) -> Result<ShownFixtures, String> {
    shown_with_part(setup, &super::manufacture_soft_jaws::Held::default(), folder, stock_box, cancel)
}

/// [`shown_fixtures`], soft jaws told to be cut to the part shown cut. `held` is what
/// they hold ([`super::manufacture_soft_jaws::held`]).
///
/// # Errors
/// The placement's refusal, in words.
pub fn shown_with_part(
    setup: &Setup,
    held: &super::manufacture_soft_jaws::Held,
    folder: Option<&Path>,
    stock_box: Option<StockBox>,
    cancel: &dyn Fn() -> bool,
) -> Result<ShownFixtures, String> {
    let mut solids = solids_of(setup, folder, stock_box, cancel, true)?;
    let cut = super::manufacture_soft_jaws::cut_to_part(&mut solids, setup, held, cancel);
    let to_design = wcs_to_design(&setup.wcs);
    let mut out = ShownFixtures {
        meshes: Vec::new(),
        looks: Vec::new(),
        cut_jaws: Vec::new(),
        boxes: Vec::new(),
        to_design,
        unchecked: solids.unchecked.iter().map(|u| Unchecked { fixture: fixture_name(&u.fixture, &setup.workholding), ..u.clone() }).collect(),
        soft_jaws: cut.findings.iter().map(|f| by_name(f, &setup.workholding)).collect(),
        cut_short: false,
    };
    let mut triangles = 0;
    for s in &solids.solids {
        if cancel() {
            out.cut_short = true;
            break;
        }
        // Fine enough to read as the vise, coarse enough for a big casting: a thousandth of it.
        let chord = (s.solid.size() * 1e-3).max(0.05);
        let Some(mesh) =
            s.solid.mesh(&solidcraft_kernel::MeshTolerance::chord(chord)).ok().and_then(|m| solidcraft_kernel::body::placed_mesh(&m, &to_design))
        else {
            out.cut_short = true;
            continue;
        };
        triangles += mesh.triangle_count();
        if triangles > MAX_SHOWN_TRIANGLES {
            out.cut_short = true;
            break;
        }
        if cut.done.contains(&s.fixture) && super::manufacture_soft_jaws::is_cut_jaw(setup, &solids, s) {
            out.cut_jaws.push(out.meshes.len());
        }
        out.meshes.push((s.fixture.clone(), mesh));
        out.looks.push(Look::of(&s.solid));
    }
    out.boxes = solids.parallels.iter().map(|p| (p.fixture.clone(), p.min, p.max)).collect();
    Ok(out)
}

/// A fixture's model on its own, for the fixture library editor: each body's display mesh in the
/// model's own coordinates, by the body's name (each triangle knows its face, so a picked face
/// can be drawn). Display only: picks go through `cam.fixtures.pick`, on the exact faces.
#[derive(Clone, Debug, Default)]
pub struct ModelMeshes {
    pub bodies: Vec<(String, solidcraft_geom::Mesh)>,
    /// Some bodies left out: over [`MAX_SHOWN_TRIANGLES`], one would not mesh, or cancelled.
    pub cut_short: bool,
}

/// [`ModelMeshes`] for the model at `path` in the library folder. Slow the first time a model is
/// read: call it off the window thread.
///
/// # Errors
/// The model can't be read, in words.
pub fn model_meshes(folder: &Path, path: &str, cancel: &dyn Fn() -> bool) -> Result<ModelMeshes, String> {
    let (imported, _) = super::manufacture_fixture_edit::model(folder, path)?;
    let mut out = ModelMeshes::default();
    let mut triangles = 0;
    for b in &imported.bodies {
        if cancel() {
            out.cut_short = true;
            break;
        }
        let chord = (b.body.size() * 1e-3).max(0.05);
        let Ok(mesh) = b.body.mesh(&solidcraft_kernel::MeshTolerance::chord(chord)) else {
            out.cut_short = true;
            continue;
        };
        triangles += mesh.triangle_count();
        if triangles > MAX_SHOWN_TRIANGLES {
            out.cut_short = true;
            break;
        }
        out.bodies.push((b.name.clone(), mesh));
    }
    Ok(out)
}
