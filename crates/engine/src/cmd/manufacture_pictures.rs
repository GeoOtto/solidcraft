//! The setup sheet's pictures, drawn when `cam.post` writes a setup's programs: a 3D view and a
//! top view of the setup (the part solid, the stock see-through around it, the fixtures the
//! design models, and the work zero's X/Y/Z triad drawn over everything), and a side view of
//! each tool (cutter, shank and holder). Every picture is a PNG over transparent pixels.
//!
//! George's picks (2026-12-06): a 3D and a top view per setup, a picture per tool, a
//! transparent background, see-through stock. Where the camera looks, the triad, the stock's
//! outline, a tool's outline and the file names come from `cam-sheet`'s `pictures` module; this
//! file only builds the scene and draws it. Plan: `cam-plan/Plan - Setup sheet pictures
//! (2026-12-06).md`, step 2.
//!
//! A picture never stops a post: one that can't be drawn is left off the sheet and said in
//! [`Pictures::warnings`].

use cad_geom::det::DetMath;
use std::collections::BTreeMap;
use std::sync::Arc;

use solidcraft_cam_sheet::pictures::{self as pic, Axes, TriadAxis, ViewKind, ViewSpec};
use solidcraft_doc::manufacture::model::{Setup, Stock, Tool};
use solidcraft_geom::{Mesh, Vec3Geom};
use solidcraft_math::Vec3;
use solidcraft_viewport::{Camera, Rgb, Scene, SceneLine, SceneMesh, UpAxis};

use crate::Session;
use crate::capture::Renderer;

/// A setup picture's width and height, in pixels: sharp at the sheet's printed size.
pub const SETUP_SIZE: [u32; 2] = [1200, 900];

/// A tool picture's width and height, in pixels: the tool stands upright.
pub const TOOL_SIZE: [u32; 2] = [300, 600];

/// How opaque the stock is drawn, so the part shows inside it (George: "stock should be
/// transparent").
pub const STOCK_OPACITY: f32 = 0.25;

/// Segments around a round stock or a tool.
const ROUND_STEPS: usize = 64;

/// A profile corner sharper than this, radians, gets a rim line on a round stock or tool.
const RIM_TURN: f64 = 0.35;

/// Line widths, in the picture's pixels.
const EDGE_WIDTH: f64 = 2.0;
const TRIAD_WIDTH: f64 = 5.0;

/// The arrowhead's length, as a part of its arrow.
const HEAD_PART: f64 = 0.2;

/// A model with more triangles than this is not drawn (it would hold up the post).
const MAX_TRIANGLES: usize = 4_000_000;

/// How close the camera built for a view must come to the view's own axes.
const CAMERA_TOL: f64 = 1e-6;

/// What [`make_pictures`] made: each picture's file name and bytes, and the names the sheet
/// gives each picture.
#[derive(Default)]
pub struct Pictures {
    /// File name and PNG bytes, in the order they are written.
    pub files: Vec<(String, Vec<u8>)>,
    /// The 3D view's file name.
    pub setup: Option<String>,
    /// The top view's file name.
    pub top: Option<String>,
    /// Per tool id, its picture's file name.
    pub tools: BTreeMap<String, String>,
    /// What could not be drawn, and why.
    pub warnings: Vec<String>,
}

impl Pictures {
    /// Forget the picture `name` (its file could not be written): the sheet does not name it.
    pub fn drop_file(&mut self, name: &str) {
        self.files.retain(|(n, _)| n != name);
        if self.setup.as_deref() == Some(name) {
            self.setup = None;
        }
        if self.top.as_deref() == Some(name) {
            self.top = None;
        }
        self.tools.retain(|_, n| n != name);
    }
}

/// The pictures of `setup` for a sheet whose files are named `<stem>...`: drawn, not written.
/// `cancel` is asked before each picture; stopped, the rest are left out.
/// Drawn by the renderer the host installed (the GPU, or the CPU rasterizer where a headless
/// host has no GPU); a process with none (a test build) draws no pictures and says so.
pub fn make_pictures(s: &Session, setup: &Setup, stem: &str, cancel: &dyn Fn() -> bool) -> Pictures {
    match crate::capture::installed() {
        Some(renderer) => make_with(s, setup, stem, cancel, Some(&*renderer)),
        None => Pictures { warnings: vec![NO_RENDERER.into()], ..Pictures::default() },
    }
}

/// What a post says when nothing in the process can draw.
pub const NO_RENDERER: &str = "No pictures on the setup sheet: nothing in this program can draw them";

/// [`make_pictures`] drawn by `renderer`, or by the CPU rasterizer with none.
pub(crate) fn make_with(s: &Session, setup: &Setup, stem: &str, cancel: &dyn Fn() -> bool, renderer: Option<&Renderer>) -> Pictures {
    let mut out = Pictures::default();
    let Some((setup_name, top_name)) = pic::picture_names(stem) else {
        out.warnings.push(format!("No pictures: {stem:?} does not make a plain file name"));
        return out;
    };
    match setup_scene(s, setup) {
        Err(e) => out.warnings.push(format!("No setup pictures: {e}")),
        Ok(mut built) => {
            for (kind, name) in [(ViewKind::Iso, setup_name), (ViewKind::Top, top_name)] {
                if cancel() {
                    out.warnings.push("The pictures were stopped".into());
                    return out;
                }
                let which = if kind == ViewKind::Iso { "3D" } else { "top" };
                match draw_setup(&mut built, kind, renderer) {
                    Ok(png) => {
                        if kind == ViewKind::Iso {
                            out.setup = Some(name.clone());
                        } else {
                            out.top = Some(name.clone());
                        }
                        out.files.push((name, png));
                    }
                    Err(e) => out.warnings.push(format!("No {which} picture of {}: {e}", setup.name)),
                }
            }
            out.warnings.extend(built.notes);
        }
    }
    for tool in setup_tools(s, setup) {
        if cancel() {
            out.warnings.push("The pictures were stopped".into());
            return out;
        }
        let Some(name) = pic::tool_picture_name(stem, tool.number) else { continue };
        if out.files.iter().any(|(n, _)| *n == name) {
            continue;
        }
        match draw_tool(tool, renderer) {
            Ok((png, note)) => {
                out.tools.insert(tool.id.clone(), name.clone());
                out.files.push((name, png));
                out.warnings.extend(note);
            }
            Err(e) => out.warnings.push(e),
        }
    }
    out
}

/// The tools the setup's operations that are not suppressed use, each once, in operation order.
fn setup_tools<'a>(s: &'a Session, setup: &Setup) -> Vec<&'a Tool> {
    let tools = &s.doc.manufacture.tools;
    let mut out: Vec<&Tool> = Vec::new();
    for op in setup.operations.iter().filter(|o| !o.suppressed) {
        if let Some(t) = tools.iter().find(|t| t.id == op.tool)
            && !out.iter().any(|x| x.id == t.id)
        {
            out.push(t);
        }
    }
    out
}

/// A setup's scene before a camera is chosen: what it shows, the points the views are fitted
/// to, and the work zero's frame.
struct SetupScene {
    scene: Scene,
    points: Vec<[f64; 3]>,
    axes: Axes,
    notes: Vec<String>,
}

fn setup_scene(s: &Session, setup: &Setup) -> Result<SetupScene, String> {
    let axes = Axes::of_wcs(&setup.wcs).ok_or("the work zero's axes are not square (a skewed or mirrored frame)")?;
    let world = s.world_state().map_err(|e| e.to_string())?;
    let mut scene = Scene::default();
    let mut notes = Vec::new();
    let mut triangles = 0usize;
    let mut body = |name: &str, color: Rgb, opacity: f32, scene: &mut Scene, notes: &mut Vec<String>| -> Result<(), String> {
        let Some(b) = world.body(name) else {
            notes.push(format!("{name} is not in the design, so the pictures leave it out"));
            return Ok(());
        };
        let mesh = b.mesh_uncached();
        triangles = triangles.saturating_add(mesh.triangles.len());
        if triangles > MAX_TRIANGLES {
            return Err("the model is too large to draw".into());
        }
        push_mesh(scene, mesh, color, opacity);
        Ok(())
    };
    for name in &setup.part_bodies {
        body(name, crate::view::colors::BODY, 1.0, &mut scene, &mut notes)?;
    }
    for name in &setup.fixture_bodies {
        body(name, crate::view::colors::CAM_FIXTURE, 1.0, &mut scene, &mut notes)?;
    }
    if !setup.workholding.is_empty() {
        notes.push("The vises and fixtures from the fixture library are not drawn in the pictures yet".into());
    }
    match &setup.stock {
        Stock::Box { .. } => {
            let solid = super::manufacture_fixture_solids::box_stock_solid(&setup.stock)?.ok_or("the stock box could not be made")?;
            let size = solid.size().max(1e-3);
            let mesh = solid.mesh(&solidcraft_kernel::MeshTolerance::chord(size * 1e-3)).map_err(|e| format!("the stock: {e}"))?;
            push_mesh(&mut scene, Arc::new(placed(&mesh, &axes)), crate::view::colors::CAM_STOCK, STOCK_OPACITY);
        }
        Stock::Cylinder { center, radius, z_min, z_max } => {
            let profile = [[0.0, *z_min], [*radius, *z_min], [*radius, *z_max], [0.0, *z_max]];
            round(&mut scene, &profile, &axes, *center, crate::view::colors::CAM_STOCK, STOCK_OPACITY)?;
        }
        Stock::Tube { center, outer_radius, inner_radius, z_min, z_max } => {
            let (ro, ri) = (*outer_radius, *inner_radius);
            let profile = [[ri, *z_min], [ro, *z_min], [ro, *z_max], [ri, *z_max], [ri, *z_min]];
            round(&mut scene, &profile, &axes, *center, crate::view::colors::CAM_STOCK, STOCK_OPACITY)?;
        }
        stock @ Stock::Body { .. } => {
            for name in stock.bodies() {
                body(&name, crate::view::colors::CAM_STOCK, STOCK_OPACITY, &mut scene, &mut notes)?;
            }
        }
        Stock::FromSetup { setup: from, .. } => {
            let name = s.doc.manufacture.setup(from).map_or(from, |x| &x.name);
            notes.push(format!("The stock {name} leaves is not drawn in the pictures yet"));
        }
    }
    let mut points: Vec<[f64; 3]> = scene.meshes.iter().flat_map(|m| m.mesh.positions.iter().map(|p| [p.x, p.y, p.z])).collect();
    if points.is_empty() {
        return Err("the setup has no part, stock or fixture to draw".into());
    }
    // The triad's length is measured on what is drawn; the view takes in its arrows.
    for (from, to, axis) in pic::triad(&axes, &points) {
        let color = match axis {
            TriadAxis::X => crate::view::colors::AXIS_X,
            TriadAxis::Y => crate::view::colors::AXIS_Y,
            TriadAxis::Z => crate::view::colors::AXIS_Z,
        };
        arrow(&mut scene, v(from), v(to), color);
        points.push(to);
    }
    points.push(axes.origin);
    Ok(SetupScene { scene, points, axes, notes })
}

/// One of the setup's two pictures, as PNG.
fn draw_setup(built: &mut SetupScene, kind: ViewKind, renderer: Option<&Renderer>) -> Result<Vec<u8>, String> {
    let [w, h] = SETUP_SIZE;
    let view = pic::setup_view(&built.axes, &built.points, kind, f64::from(w) / f64::from(h)).ok_or("the view could not be framed")?;
    draw(&mut built.scene, &view, [w, h], renderer)
}

/// A tool's side view: the tool upright, tip down, seen from the front. The second value is a
/// note when the holder could not be drawn.
fn draw_tool(tool: &Tool, renderer: Option<&Renderer>) -> Result<(Vec<u8>, Option<String>), String> {
    let outline = pic::tool_outline(tool)?;
    // Looking along +Y with Z up: the top view of a frame whose Z is -Y and Y is Z.
    let axes = Axes::checked([0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, -1.0, 0.0]).ok_or("the tool's frame")?;
    let upright = Axes::checked([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]).ok_or("the tool's frame")?;
    let mut scene = Scene::default();
    let t = format!("T{}", tool.number);
    round(&mut scene, &outline.cutter, &upright, [0.0; 3], crate::view::colors::CAM_TOOL, 1.0).map_err(|e| format!("No picture of {t}: {e}"))?;
    if let Some(holder) = &outline.holder {
        round(&mut scene, holder, &upright, [0.0; 3], crate::view::colors::CAM_HOLDER, 1.0).map_err(|e| format!("No picture of {t}: {e}"))?;
    }
    // The outline on either side: the tool's silhouette from the front.
    for profile in std::iter::once(&outline.cutter).chain(outline.holder.as_ref()) {
        for side in [1.0, -1.0] {
            let points = profile.iter().map(|[r, z]| Vec3::new(side * r, 0.0, *z)).collect();
            scene.lines.push(line(points, crate::view::colors::EDGE, EDGE_WIDTH, false));
        }
    }
    let points: Vec<[f64; 3]> = scene.meshes.iter().flat_map(|m| m.mesh.positions.iter().map(|p| [p.x, p.y, p.z])).collect();
    let [w, h] = TOOL_SIZE;
    let view = pic::setup_view(&axes, &points, ViewKind::Top, f64::from(w) / f64::from(h))
        .ok_or_else(|| format!("No picture of {t}: it could not be framed"))?;
    let png = draw(&mut scene, &view, [w, h], renderer).map_err(|e| format!("No picture of {t}: {e}"))?;
    Ok((png, outline.warning))
}

/// `scene` seen as `view` lays out, over transparent pixels, as PNG: by `renderer` (the one the
/// host installed), or by the CPU rasterizer in a process with none. A GPU picture that fails,
/// even by a panic inside wgpu, is an error, never a crash.
fn draw(scene: &mut Scene, view: &ViewSpec, [width, height]: [u32; 2], renderer: Option<&Renderer>) -> Result<Vec<u8>, String> {
    let camera = camera_for(view).ok_or("the camera could not be placed")?;
    scene.radius = radius(scene, view);
    let rgba = match renderer {
        Some(renderer) => {
            let picture = || crate::capture::rgba_transparent_with(Some(renderer), scene, &camera, width, height);
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(picture)).map_err(|_| "the renderer failed".to_string())??.rgba
        }
        None => solidcraft_viewport::render_transparent(scene, &camera, width as usize, height as usize).rgba,
    };
    if !rgba.iter().skip(3).step_by(4).any(|alpha| *alpha != 0) {
        return Err("nothing was drawn".into());
    }
    solidcraft_viewport::png(width as usize, height as usize, rgba).ok_or_else(|| "PNG encoding failed".into())
}

/// The orthographic camera that sees what `view` lays out: looking along `view.look`, with
/// `view.right` to the right and `view.up` up, `view.half_height` from the centre to the top.
pub(crate) fn camera_for(view: &ViewSpec) -> Option<Camera> {
    let back = v(view.look) * -1.0;
    let mut camera = Camera { fov: 0.0, up: UpAxis::Z, frame: None, roll: 0.0, ..Camera::default() };
    camera.pitch = back.z.clamp(-1.0, 1.0).det_asin();
    camera.yaw = if back.x.det_hypot(back.y) > 1e-12 { (-back.x).det_atan2(-back.y) } else { 0.0 };
    let (right0, up0, _) = camera.basis();
    let right = v(view.right);
    camera.roll = right.dot(up0).det_atan2(right.dot(right0));
    camera.target = v(view.centre);
    // An orthographic camera's half height is its distance times 0.4 (`Camera::half_height`).
    camera.distance = view.half_height / 0.4;
    let (r, u, b) = camera.basis();
    let near = |a: Vec3, b: Vec3| (a - b).len2().sqrt() <= CAMERA_TOL;
    (near(r, right) && near(u, v(view.up)) && near(b, back) && camera.is_valid()).then_some(camera)
}

/// How far from the view's centre anything drawn reaches, for the camera's clip planes.
fn radius(scene: &Scene, view: &ViewSpec) -> f64 {
    let centre = v(view.centre);
    let far = |p: &Vec3| (*p - centre).len2().sqrt();
    let meshes = scene.meshes.iter().flat_map(|m| m.mesh.positions.iter()).map(far);
    let lines = scene.lines.iter().flat_map(|l| l.points.iter()).map(far);
    meshes.chain(lines).filter(|d| d.is_finite()).fold(view.half_width.max(view.half_height), f64::max) * 1.1
}

fn v(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0], p[1], p[2])
}

fn push_mesh(scene: &mut Scene, mesh: Arc<Mesh>, color: Rgb, opacity: f32) {
    for (i, edge) in mesh.edges.iter().enumerate() {
        if mesh.shaded_edge_visible(i) {
            scene.lines.push(line(edge.clone(), crate::view::colors::EDGE, EDGE_WIDTH, false));
        }
    }
    scene.meshes.push(SceneMesh { opacity, ..SceneMesh::solid(mesh, color) });
}

fn line(points: Vec<Vec3>, color: Rgb, width: f64, on_top: bool) -> SceneLine {
    SceneLine { points, color, alpha: 1.0, width, on_top, motion_slot: 0 }
}

/// An arrow from `from` to `to` drawn over everything: the zero shows even inside the stock or
/// the part (Vera 3).
fn arrow(scene: &mut Scene, from: Vec3, to: Vec3, color: Rgb) {
    scene.lines.push(line(vec![from, to], color, TRIAD_WIDTH, true));
    let along = to - from;
    let Some(dir) = along.normalized() else { return };
    // Any direction square to the arrow, for the head's two barbs.
    let other = if dir.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
    let Some(side) = dir.cross(other).normalized() else { return };
    let head = along.len2().sqrt() * HEAD_PART;
    for s in [1.0, -1.0] {
        let barb = to - dir * head + side * (s * head * 0.4);
        scene.lines.push(line(vec![to, barb], color, TRIAD_WIDTH, true));
    }
}

/// A mesh's points, normals and edges moved from `axes`' frame into design coordinates.
fn placed(mesh: &Mesh, axes: &Axes) -> Mesh {
    let point = |p: &Vec3| v(axes.point([p.x, p.y, p.z]));
    let dir = |d: &Vec3| v(axes.dir([d.x, d.y, d.z]));
    let mut out = mesh.clone();
    out.positions = mesh.positions.iter().map(point).collect();
    out.normals = mesh.normals.iter().map(dir).collect();
    out.edges = mesh.edges.iter().map(|e| e.iter().map(point).collect()).collect();
    out
}

/// `profile` (radius against height, in `axes`' frame, about the Z line through `centre`)
/// turned a whole turn, drawn in `color`, with a rim line at each sharp corner.
fn round(scene: &mut Scene, profile: &[[f64; 2]], axes: &Axes, centre: [f64; 3], color: Rgb, opacity: f32) -> Result<(), String> {
    if profile.iter().any(|[r, z]| !(r.is_finite() && z.is_finite() && *r >= 0.0)) {
        return Err("a size is not usable".into());
    }
    let mesh = revolve(profile, centre);
    if mesh.triangles.is_empty() {
        return Err("nothing to draw".into());
    }
    let at = |r: f64, a: f64, z: f64| v(axes.point([centre[0] + r * a.det_cos(), centre[1] + r * a.det_sin(), z]));
    for (i, p) in profile.iter().enumerate() {
        let (Some(before), Some(after)) = (i.checked_sub(1).and_then(|k| profile.get(k)), profile.get(i + 1)) else { continue };
        let turn = (after[1] - p[1]).det_atan2(after[0] - p[0]) - (p[1] - before[1]).det_atan2(p[0] - before[0]);
        let turn = (turn + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
        if p[0] > 1e-9 && turn.abs() > RIM_TURN {
            let rim = (0..=ROUND_STEPS).map(|k| at(p[0], std::f64::consts::TAU * k as f64 / ROUND_STEPS as f64, p[1])).collect();
            scene.lines.push(line(rim, crate::view::colors::EDGE, EDGE_WIDTH, false));
        }
    }
    let mesh = placed(&mesh, axes);
    scene.meshes.push(SceneMesh { opacity, ..SceneMesh::solid(Arc::new(mesh), color) });
    Ok(())
}

/// `profile` (radius, height) turned about the Z line through `centre`: each segment a ring of
/// quads, shaded smooth around and flat along. Triangles counter-clockwise seen from outside when
/// the profile runs out along the bottom and up the side.
pub(crate) fn revolve(profile: &[[f64; 2]], centre: [f64; 3]) -> Mesh {
    let mut mesh = Mesh::default();
    let angle = |k: usize| std::f64::consts::TAU * k as f64 / ROUND_STEPS as f64;
    for pair in profile.windows(2) {
        let ([r0, z0], [r1, z1]) = (pair[0], pair[1]);
        let (dr, dz) = (r1 - r0, z1 - z0);
        let length = dr.det_hypot(dz);
        if !(length > 1e-12) {
            continue;
        }
        // Out of the material: the segment's direction turned a quarter turn clockwise.
        let (nr, nz) = (dz / length, -dr / length);
        for k in 0..ROUND_STEPS {
            let Ok(base) = u32::try_from(mesh.positions.len()) else { return mesh };
            for (r, z, a) in [(r0, z0, angle(k)), (r0, z0, angle(k + 1)), (r1, z1, angle(k + 1)), (r1, z1, angle(k))] {
                let (s, c) = a.det_sin_cos();
                mesh.positions.push(Vec3::new(centre[0] + r * c, centre[1] + r * s, z));
                mesh.normals.push(Vec3::new(nr * c, nr * s, nz));
            }
            mesh.push_triangle([base, base + 1, base + 2], 0);
            mesh.push_triangle([base, base + 2, base + 3], 0);
        }
    }
    mesh
}

#[cfg(test)]
#[path = "manufacture_pictures_tests.rs"]
mod tests;
