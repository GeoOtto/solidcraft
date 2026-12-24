//! Stock to a solid body (`cam.stock.to_body`): the material left after an operation or a setup
//! becomes an ordinary solid body in the design, which the design's own STEP export then writes
//! at its true size (George, 2026-12-06: Fusion only gives an STL, "at a weird size").
//!
//! How (cam-plan "Plan - Stock to a solid body"): the stock is simulated again at a fine cell
//! (cam-sim `process::run`), grown so the result is never smaller than the real stock
//! ([`snapshot_growth`]); its dexels become a closed mesh (`DexelStock::solid_mesh`); that mesh is
//! converted to a solid by the design's own `mesh.convert` (reconstruct) in a scratch design, and
//! only the converted B-rep comes into this design, as a base feature like an imported STEP body.
//! The mesh is never saved.
//!
//! The body is a snapshot: it does not follow later toolpath edits. Nothing in CAM decides
//! anything from it.

use cad_geom::det::DetMath;
use std::sync::Arc;

use serde_json::Value;
use solidcraft_cam_part::PartSolid;
use solidcraft_cam_sim::process::{self, OperationRun, ProcessOptions, SetupRun, snapshot_growth};
use solidcraft_cam_sim::{ClosedMesh, Obstacle};
use solidcraft_doc::manufacture::model::{Setup, Stock, Tool, Toolpath};
use solidcraft_doc::{Document, FeatureKind, MeshConvertMethod, MeshData};

use super::CommandSpec;
use super::remove_history::{Frozen, FrozenPayload, freeze};
use crate::params::bad;
use crate::schema::manufacture_stock::{StockToBody, StockToBodyParams};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const CMD: &str = "cam.stock.to_body";
const CONTRACT: TypedContract<StockToBodyParams> = TypedContract::new();

/// The cell the stock is simulated at when none is given, mm.
pub const DEFAULT_CELL: f64 = 0.05;
/// The finest cell allowed, mm.
pub const MIN_CELL: f64 = 0.01;
/// The most triangles the stock's mesh may have (Vera's cap on the plan: the fitting time grows
/// with the count).
pub const MAX_TRIANGLES: usize = 200_000;

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Stock to Solid Body", crate::checked!("cam.stock.to_body", to_body))
    .begins_edit()
    .icon("body")
    .contract(&CONTRACT)
    .output(output_schema_for::<StockToBody>)
    .params(
        "setup: id; operation?: id (the stock after it; else after the whole setup); cell?: mm (0.05, at least 0.01); name? → body, feature, cell, grown_by, fit, oversize (the most it stands outside the real stock, mm), triangles, faces, volume (mm³), stored (native | step). The material left as a solid body in design coordinates, never smaller than the real stock. A snapshot: it does not follow later edits. One undo step",
    )];

/// What a run up to the asked stock needs: each setup's toolpaths with their tools.
struct Planned {
    setups: Vec<(Setup, Vec<(Arc<Toolpath>, Tool)>)>,
    /// The stock asked for: after this operation of the last setup, else after the whole setup.
    operation: Option<String>,
    /// The bodies a body stock names, as solids.
    bodies: Vec<(String, PartSolid)>,
    /// "OP10 Pocket1" or "OP10".
    label: String,
}

/// The setups the target's stock comes from, earliest first: the target, the setup its stock is
/// taken from, and so on.
fn chain(setups: &[Setup], target: &str) -> Result<Vec<usize>> {
    let find = |id: &str| setups.iter().position(|s| s.id == id);
    let mut at = find(target).ok_or_else(|| bad(CMD, format!("no setup {target:?}")))?;
    let mut out = vec![at];
    while let Stock::FromSetup { setup, .. } = &setups[at].stock {
        at = find(setup).ok_or_else(|| bad(CMD, format!("setup {:?} takes its stock from {setup:?}, which is not in the program", setups[at].id)))?;
        if out.contains(&at) || out.len() > setups.len() {
            return Err(bad(CMD, format!("setup {target:?}'s stock comes round to itself through {:?}", setups[at].id)));
        }
        out.push(at);
    }
    out.reverse();
    Ok(out)
}

fn plan(s: &mut Session, setup: &str, operation: Option<&str>) -> Result<Planned> {
    let all = s.doc.manufacture.setups.clone();
    let order = chain(&all, setup)?;
    let mut setups = Vec::with_capacity(order.len());
    for &i in &order {
        let su = all[i].clone();
        let mut paths = super::manufacture_toolpath::setup_toolpaths(s, &su.id).map_err(|e| bad(CMD, format!("setup {:?}: {e}", su.id)))?;
        if su.id == setup
            && let Some(op) = operation
        {
            let at = paths.iter().position(|(id, _)| id == op).ok_or_else(|| {
                if su.operations.iter().any(|o| o.id == op) {
                    bad(CMD, format!("operation {op:?} is suppressed: it leaves no stock of its own"))
                } else {
                    bad(CMD, format!("setup {setup:?} has no operation {op:?}"))
                }
            })?;
            paths.truncate(at + 1);
        }
        let mut runs = Vec::with_capacity(paths.len());
        for (id, t) in paths {
            let tool_id = su.operations.iter().find(|o| o.id == id).map(|o| o.tool.clone()).unwrap_or_default();
            let tool = s
                .doc
                .manufacture
                .tool(&tool_id)
                .cloned()
                .ok_or_else(|| bad(CMD, format!("operation {id:?}: its tool {tool_id:?} is not in the program")))?;
            runs.push((t, tool));
        }
        setups.push((su, runs));
    }
    let st = s.world_state()?;
    let mut bodies = Vec::new();
    for (su, _) in &setups {
        if let Stock::Body { body } = &su.stock {
            let b = st.body(body).ok_or_else(|| bad(CMD, format!("setup {:?}: its stock body {body:?} is not in the design", su.id)))?;
            let solid = PartSolid::new(vec![b.body.clone()]).map_err(|e| bad(CMD, format!("setup {:?}: its stock body {body:?}: {e}", su.id)))?;
            // Grown stock is wherever the body is nearer than the growth, so its distance has to be
            // exact that far out, not its box's: that put thin slabs of material off the body.
            bodies.push((body.clone(), solid.with_exact_within(f64::MAX)));
        }
    }
    let target = setups.last().map(|(su, _)| su).ok_or_else(|| bad(CMD, format!("no setup {setup:?}")))?;
    let op_name = operation.and_then(|op| target.operations.iter().find(|o| o.id == op)).map(|o| o.name.clone());
    let head = target.op_number.map_or_else(|| target.name.clone(), |n| format!("OP{n}"));
    let label = match op_name {
        Some(n) => format!("{head} {n}"),
        None => head,
    };
    Ok(Planned { setups, operation: operation.map(str::to_owned), bodies, label })
}

/// The stock asked for, simulated at `cell` and grown by `grow`.
fn simulate(p: &Planned, cell: f64, grow: f64, with_operations: bool, cancel: &dyn Fn() -> bool) -> Result<process::InProcessStock> {
    let runs: Vec<SetupRun<'_>> = p
        .setups
        .iter()
        .map(|(su, ops)| SetupRun {
            setup: su,
            operations: if with_operations { ops.iter().map(|(t, tool)| OperationRun { toolpath: t, tool }).collect() } else { Vec::new() },
        })
        .collect();
    let bodies: Vec<(&str, &dyn Obstacle)> = p.bodies.iter().map(|(n, b)| (n.as_str(), b as &dyn Obstacle)).collect();
    let options = ProcessOptions { cell: Some(cell), grow, ..ProcessOptions::default() };
    let done = process::run(&runs, &bodies, &options, cancel).map_err(|e| bad(CMD, e.to_string()))?;
    if !done.complete {
        return Err(bad(CMD, "cancelled"));
    }
    let (su, _) = p.setups.last().ok_or_else(|| bad(CMD, "no setup"))?;
    if with_operations {
        for st in &done.setups {
            for op in &st.operations {
                if let Err(e) = &op.report {
                    return Err(bad(CMD, format!("operation {:?} could not be simulated: {e}", op.operation)));
                }
            }
        }
    }
    let stock = match (&p.operation, with_operations) {
        (Some(op), true) => done.after(&su.id, op),
        _ => done.after_setup(&su.id),
    };
    stock.cloned().ok_or_else(|| bad(CMD, format!("setup {:?} has no stock", su.id)))
}

fn diagonal(lo: [f64; 3], hi: [f64; 3]) -> f64 {
    (0..3).map(|k| (hi[k] - lo[k]).det_powi(2)).sum::<f64>().sqrt()
}

fn mesh_box(m: &ClosedMesh) -> ([f64; 3], [f64; 3]) {
    let mut lo = [f64::INFINITY; 3];
    let mut hi = [f64::NEG_INFINITY; 3];
    for p in &m.positions {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    (lo, hi)
}

/// How far `mesh.convert` (reconstruct, at a tolerance of `cell` or finer: [`fit_tolerances`])
/// may put a fitted face from the mesh it fits, for a mesh `diagonal` mm across: its doubt band,
/// the larger of twice the tolerance and a thousandth of the diagonal (feature-mesh-fit `deviation::doubt_rel`). A face
/// further off is left as the mesh's own facets.
fn fit_bound(cell: f64, diagonal: f64) -> f64 {
    (2.0 * cell).max(1e-3 * diagonal)
}

/// The most the body stands outside the real stock: its growth, the fit, how far a point can be
/// from its column's centre line, and what [`DexelStock::joined_where_it_touches`] adds (heights
/// rounded out a quarter of a cell, and a cell filled where the stock only touched itself).
///
/// [`DexelStock::joined_where_it_touches`]: solidcraft_cam_sim::DexelStock::joined_where_it_touches
fn oversize(cell: f64, grow: f64, fit: f64) -> f64 {
    grow + fit + std::f64::consts::SQRT_2 * cell / 2.0 + 1.25 * cell
}

/// The stock as the closed mesh to convert, the growth it was made with and the fit bound it
/// allows for. The growth depends on the mesh's size (through the fit bound), so it is sized
/// from the stock before any cut (which holds every later stock), then checked on the mesh.
fn stock_mesh(p: &Planned, cell: f64, cancel: &dyn Fn() -> bool) -> Result<(ClosedMesh, f64, f64)> {
    let start = simulate(p, cell, 0.0, false, cancel)?;
    let (lo, hi) = start.bounds().ok_or_else(|| bad(CMD, "the stock has no material"))?;
    let d0 = diagonal([lo.x, lo.y, lo.z], [hi.x, hi.y, hi.z]);
    // Growing by g moves each face of the box out by g, so the diagonal grows by at most 2·√3·g.
    // Joining rounds the heights out by at most a quarter of a cell more.
    let mut fit = fit_bound(cell, d0);
    for _ in 0..3 {
        fit = fit_bound(cell, d0 + 2.0 * 3f64.sqrt() * (snapshot_growth(cell, fit) + cell / 4.0));
    }
    let grow = snapshot_growth(cell, fit);
    let stock = simulate(p, cell, grow, true, cancel)?;
    // A sloping or rounded surface touches itself at corners of the grid, which no solid can.
    let mesh = stock.body_mesh(MAX_TRIANGLES).map_err(|e| bad(CMD, e.to_string()))?;
    let (lo, hi) = mesh_box(&mesh);
    let d = diagonal(lo, hi);
    if fit_bound(cell, d) > fit {
        return Err(bad(CMD, format!("the stock's mesh is {d:.3} mm across, more than the {d0:.3} mm its growth was sized for")));
    }
    Ok((mesh, grow, fit))
}

/// The tolerances the mesh is fitted to, tried in turn: a quarter of the cell, then a quarter of
/// the mesh's shortest edge when that is smaller. The dexel mesh is all flat facets with steps a
/// cell wide (or less, where the cut depths differ a little), and the solid is built through a
/// STEP round trip that merges edges shorter than the fit tolerance: fitted at the cell itself, a
/// pocket's stepped walls came back open ("an edge is used by one face only"). A finer fit puts
/// the faces nearer the mesh, so [`fit_bound`] at the cell still holds.
fn fit_tolerances(mesh: &ClosedMesh, cell: f64) -> Vec<f64> {
    let shortest = mesh
        .triangles
        .iter()
        .flat_map(|t| (0..3).map(move |k| (t[k], t[(k + 1) % 3])))
        .filter_map(|(a, b)| {
            let (p, q) = (mesh.positions.get(a as usize)?, mesh.positions.get(b as usize)?);
            Some(((p[0] - q[0]).det_powi(2) + (p[1] - q[1]).det_powi(2) + (p[2] - q[2]).det_powi(2)).sqrt())
        })
        .filter(|l| *l > 0.0)
        .fold(f64::INFINITY, f64::min);
    let first = cell / 4.0;
    let mut out = vec![first];
    if shortest.is_finite() && shortest / 4.0 < first {
        out.push((shortest / 4.0).max(MIN_FIT_TOLERANCE));
    }
    out
}

/// The finest fit asked of `mesh.convert`, mm.
const MIN_FIT_TOLERANCE: f64 = 1e-4;

/// The closed mesh as a solid, converted by `mesh.convert` (reconstruct) in a scratch design of
/// its own, frozen into the payload of a base feature. Each of [`fit_tolerances`] is tried until
/// one builds; the last one's refusal is the answer when none does.
fn convert(mesh: &ClosedMesh, cell: f64) -> Result<(Frozen, usize, f64)> {
    let mut last = None;
    for tolerance in fit_tolerances(mesh, cell) {
        match convert_at(mesh, tolerance) {
            Ok(done) => return Ok(done),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| bad(CMD, "the stock's mesh could not be made a solid")))
}

fn convert_at(mesh: &ClosedMesh, tolerance: f64) -> Result<(Frozen, usize, f64)> {
    const NAME: &str = "Stock";
    let mut doc = Document::default();
    let data = MeshData {
        name: NAME.into(),
        positions: mesh.positions.iter().flatten().copied().collect(),
        triangles: mesh.triangles.iter().flatten().copied().collect(),
        corner_normals: Default::default(),
        fan_diagonals: Default::default(),
        color: None,
    };
    doc.add_feature(FeatureKind::MeshImport { file: "stock".into(), meshes: vec![data] }, Some("Stock mesh"))?;
    let id = doc.add_feature(
        FeatureKind::MeshConvert {
            body: NAME.into(),
            tolerance: format!("{tolerance} mm").into(),
            method: MeshConvertMethod::Reconstruct,
            repair: mesh.self_touching,
        },
        Some("Stock solid"),
    )?;
    let scratch = Session::new(doc);
    if let Some(e) = scratch.model.result(id).and_then(|r| r.error.clone()) {
        return Err(bad(CMD, format!("the stock's mesh could not be made a solid: {e}")));
    }
    let state = scratch.model.state();
    let body = state.body(NAME).ok_or_else(|| bad(CMD, "the stock's mesh did not become a body"))?;
    if body.body.is_mesh() {
        return Err(bad(CMD, "the stock's mesh stayed a mesh"));
    }
    let faces = body.body.face_count();
    let volume = solidcraft_kernel::measure(&body.body)?.volume;
    Ok((freeze(&scratch, body)?, faces, volume))
}

fn to_body(s: &mut Session, p: &Value) -> Result<Value> {
    let r: StockToBodyParams = crate::schema::read(CMD, p)?;
    let cell = r.cell.unwrap_or(DEFAULT_CELL);
    if !cell.is_finite() || cell < MIN_CELL {
        return Err(bad(CMD, format!("`cell` must be at least {MIN_CELL} mm")));
    }
    if s.doc.marker.is_some_and(|m| m < s.doc.features.len()) {
        return Err(bad(CMD, "the history marker is rolled back: move it to the end first"));
    }
    let planned = plan(s, &r.setup, r.operation.as_deref())?;
    let (mesh, grow, fit) = stock_mesh(&planned, cell, &|| false)?;
    let triangles = mesh.triangles.len();
    let (frozen, faces, volume) = convert(&mesh, cell)?;
    let state = s.model.state();
    let wanted = r.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map_or_else(|| format!("Stock after {}", planned.label), str::to_owned);
    let mut doc = (*s.doc).clone();
    let taken = |n: &str| state.body(n).is_some() || doc.features.iter().any(|f| f.name == n);
    let name = if taken(&wanted) { solidcraft_doc::copy_name(&wanted, taken) } else { wanted };
    let (step, records, stored) = match &frozen.payload {
        FrozenPayload::Records(rec) => (Arc::from(""), Some(rec.clone()), "native"),
        FrozenPayload::Step(st) => (st.clone(), None, "step"),
    };
    let feature = doc.add_feature(
        FeatureKind::Import { file: name.clone(), step, components: Vec::new(), skip: Vec::new(), records, body_index: None },
        Some(&name),
    )?;
    if let Some(f) = doc.feature_mut(feature) {
        // The root component: the mesh was made in design coordinates.
        f.component = 0;
        f.body_names = vec![name.clone()];
    }
    s.set_doc(doc);
    s.selection.clear();
    s.refresh();
    if let Some(e) = s.model.result(feature).and_then(|r| r.error.clone()) {
        return Err(bad(CMD, format!("the stock's body could not be built: {e}")));
    }
    if s.model.state().body(&name).is_none() {
        return Err(bad(CMD, "the stock's body did not come in"));
    }
    let reply = StockToBody {
        body: name.clone(),
        feature,
        name,
        cell,
        grown_by: grow,
        fit,
        oversize: oversize(cell, grow, fit),
        triangles,
        faces,
        volume,
        stored: stored.into(),
    };
    serde_json::to_value(reply).map_err(|e| bad(CMD, e.to_string()))
}

#[cfg(test)]
#[path = "manufacture_stock_body_tests.rs"]
mod tests;
