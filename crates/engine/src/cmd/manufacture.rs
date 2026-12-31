//! Manufacture commands (`cam.*`): the machining program saved with the design. Setups (one
//! clamping each, with its work coordinate system and stock), the operations in them in order, and
//! the tools they cut with. Everything lives in the document, so the program is saved and undone
//! like any other design change. Toolpaths, simulation and posts read the program; they are
//! separate commands once their crates land (cam-plan/WORKSTREAMS.md).

use std::sync::Arc;

use serde_json::{Value, json};

use model::{Compensation, Coolant, DEFAULT_SIZE_TOLERANCE, Operation, OperationKind, ProbeUpdate, Setup, Stock, Tool, Wcs, WorkOffset};
use solidcraft_doc::manufacture::{self as mfg, Manufacture, model};

use super::CommandSpec;
use super::manufacture_true_shape as true_shape;
use crate::params::bad;
use crate::schema::manufacture::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const SETUP_CREATE: TypedContract<SetupCreateParams> = TypedContract::new();
const SETUP_UPDATE: TypedContract<SetupUpdateParams> = TypedContract::new();
const SETUP_DELETE: TypedContract<SetupRef> = TypedContract::new();
const SETUP_REFIT: TypedContract<SetupRef> = TypedContract::new();
const SETUP_AS_TYPED: TypedContract<SetupRef> = TypedContract::new();
const SETUP_FIXTURE: TypedContract<SetupFixtureRef> = TypedContract::new();
const OP_CREATE: TypedContract<OperationCreateParams> = TypedContract::new();
const OP_UPDATE: TypedContract<OperationUpdateParams> = TypedContract::new();
const OP_DELETE: TypedContract<OperationDeleteParams> = TypedContract::new();
const OP_DUPLICATE: TypedContract<OperationDuplicateParams> = TypedContract::new();
const OP_MOVE: TypedContract<OperationMoveParams> = TypedContract::new();
const TOOLS_ADD: TypedContract<ToolsAddParams> = TypedContract::new();
const TOOLS_IMPORT: TypedContract<ToolsImportParams> = TypedContract::new();
const TOOL_REMOVE: TypedContract<ToolRef> = TypedContract::new();
const PROGRAM: TypedContract<ProgramParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.setup.create", "New Setup", crate::checked!("cam.setup.create", setup_create))
        .icon("cam_setup")
        .contract(&SETUP_CREATE)
        .output(output_schema_for::<SetupId>)
        .params("name?; op_number?: the shop's OP number; machine?: a program or shop machine id (left out: the last setup's, else the program's first, else the shop's first; \"\" none); wcs?: {origin?, origin_at?: {at: stock|model, x, y, z: min|mid|max} | {at: point, geometry: <body>::<vertex or round edge>, near?: [x,y,z]} | {at: design} | {at: picks, picks: [CAM-model zero pick, at most 8: faces, edges, axes and corners on the part, stock or a fixture that pin one point; kept on the setup]}, x_axis?, z_axis?, offset?} (design origin and G54 by default; origin_at keeps the stock in place); part_bodies?: [name] (visible bodies by default); fixture_bodies?: [name]; stock?: CAM-model stock (box, cylinder, tube, body, from_setup); stock_around?: {shape?: box|cylinder|tube, side, top, bottom, inner_diameter?, round_to?} mm (a box around the part bodies by default); stock_fixed?: {shape?, size?: [x,y,z], diameter?, length?, inner_diameter?, top} mm, centred on the part bodies; workholding?: [CAM-model fixture use, each with offset?: its work offset; the setup runs in the holding one's] → setup: id, offset_changed?: text (said when the work offset followed the fixture holding the stock)"),
    CommandSpec::new("cam.setup.update", "Edit Setup", crate::checked!("cam.setup.update", setup_update))
        .icon("cam_setup")
        .contract(&SETUP_UPDATE)
        .output(output_schema_for::<SetupUpdated>)
        .params("setup: id; name?; op_number? (0 clears); machine? (\"\" clears); wcs?; part_bodies?; fixture_bodies?; stock?; stock_around?; stock_fixed? (one of the three); workholding? ([] clears; the work offset follows a change of the fixture holding the stock) → setup: id, offset_changed?: text; followed?: [{setup, by mm, why?}] (later setups whose zero was taken from this one's and moved with it); feeds_folder? (a changed material or machine fills afresh its operations' filled speeds and feeds → feeds_filled?: [operation id]); feeds_folder_away? (it can't be reached: don't look in it); feeds_folder_as_read? (fill from it as last read, without looking again)"),
    CommandSpec::new("cam.setup.refit_stock", "Update Stock", crate::checked!("cam.setup.refit_stock", setup_refit_stock))
        .icon("cam_stock")
        .contract(&SETUP_REFIT)
        .output(output_schema_for::<SetupId>)
        .params("setup: id (its stock sized around the part bodies again, by the rule it was made with; refused for fixed sizes) → setup: id"),
    CommandSpec::new("cam.setup.stock_as_typed", "Use Typed Stock Size", crate::checked!("cam.setup.stock_as_typed", setup_stock_as_typed))
        .icon("cam_stock")
        .contract(&SETUP_AS_TYPED)
        .output(output_schema_for::<SetupId>)
        .params("setup: id (its stock, changed in Design, is the size typed in the setup again; refused where it isn't changed) → setup: id"),
    CommandSpec::new("cam.setup.fixture_in_design", "Change in Design", crate::checked!("cam.setup.fixture_in_design", setup_fixture_in_design))
        .icon("edit")
        .contract(&SETUP_FIXTURE)
        .output(output_schema_for::<SetupFixtureInDesign>)
        .params("setup: id; fixture: its use id (its component is shown and made active, brought in from the library first where it has none; the library's own fixture isn't touched) → setup: id, component: id"),
    CommandSpec::new("cam.setup.delete", "Delete Setup", crate::checked!("cam.setup.delete", setup_delete))
        .icon("delete")
        .contract(&SETUP_DELETE)
        .output(output_schema_for::<SetupDeleted>)
        .params("setup: id (with its operations; refused while another setup's stock comes from it) → deleted: id, now_from?: id of the same op on another machine, which the setups that went on from this one go on from now"),
    CommandSpec::new("cam.operation.create", "New Toolpath", crate::checked!("cam.operation.create", operation_create))
        .icon("new")
        .contract(&OP_CREATE)
        .output(output_schema_for::<OperationId>)
        .params("setup: id; tool: tool id; kind: CAM-model operation kind; name?; preset?: index; spindle_rpm?; cutting_feed?; plunge_feed?; coolant?; compensation?: computer|wear|inverse_wear|control; before?: operation id; feeds_folder?: the folder holding shop-feeds.json (fills the speeds and feeds left out); feeds_folder_away? (it can't be reached: don't look in it); feeds_folder_as_read? (fill from it as last read, without looking again); fill?: [spindle_rpm|cutting_feed|plunge_feed|stepover|stepdown] (values here nobody typed); leave_on?: [{operation, walls?: mm, floors?: mm}] (stock earlier contours and pockets of the setup now leave for this one); model?: {set: {bodies: [body], in_place?} | null} (what it machines besides, or in place of, the setup's part) → operation: id"),
    CommandSpec::new("cam.operation.update", "Edit Toolpath", crate::checked!("cam.operation.update", operation_update))
        .icon("edit")
        .contract(&OP_UPDATE)
        .output(output_schema_for::<OperationId>)
        .params("operation: id; name?; tool?; preset? (takes the preset's speeds and feeds); spindle_rpm?; cutting_feed?; plunge_feed?; coolant?; compensation?; kind?; suppressed?; also?: [operation id] (with suppressed alone: these too, one undo); clear_import_gaps?: [text] (rebuilt ops: gap lines dealt with); looked_at?: bool (a pasted one was opened and is right here: its red lines go); feeds_folder? (a changed tool or cut fills afresh what was filled); feeds_folder_away?; feeds_folder_as_read?; fill?: [field] (take from the shop's table again); leave_on?: [{operation, walls?: mm, floors?: mm}] (as cam.operation.create); model?: {set: {bodies: [body], in_place?} | null} (as cam.operation.create) → operation: id"),
    CommandSpec::new("cam.operation.delete", "Delete Toolpath", crate::checked!("cam.operation.delete", operation_delete))
        .icon("delete")
        .contract(&OP_DELETE)
        .output(output_schema_for::<Deleted>)
        .params("operation: id; also?: [operation id] (deleted with it, one undo) → deleted: id"),
    CommandSpec::new("cam.operation.duplicate", "Duplicate Toolpath", crate::checked!("cam.operation.duplicate", operation_duplicate))
        .icon("copy")
        .contract(&OP_DUPLICATE)
        .output(output_schema_for::<OperationId>)
        .params("operation: id (copied to right after it, everything on it the same) → operation: the copy's id"),
    CommandSpec::new("cam.operation.move", "Move Toolpath", crate::checked!("cam.operation.move", operation_move))
        .icon("move")
        .contract(&OP_MOVE)
        .output(output_schema_for::<OperationMoved>)
        .params("operation: id; setup?: id (its own by default); before?: operation id (the end by default) → operation: id, notes?: [text] (moved to a setup turned another way)"),
    CommandSpec::new("cam.tools.add", "Add Tools", crate::checked!("cam.tools.add", tools_add))
        .icon("cam_tool")
        .contract(&TOOLS_ADD)
        .output(output_schema_for::<ToolsAdded>)
        .params("tools: [CAM-model tool] (a tool with an id already in the program replaces it) → added, replaced"),
    CommandSpec::new("cam.tools.import", "Import Tools", crate::checked!("cam.tools.import", tools_import))
        .icon("import")
        .contract(&TOOLS_IMPORT)
        .output(output_schema_for::<ToolsAdded>)
        .params("path: a tool library file (solidcraft-tool-library; every tool must pass its check, or nothing is added) → added, replaced"),
    CommandSpec::new("cam.tool.remove", "Remove Tool", crate::checked!("cam.tool.remove", tool_remove))
        .icon("delete")
        .contract(&TOOL_REMOVE)
        .output(output_schema_for::<Deleted>)
        .params("tool: id (refused while an operation uses it) → deleted: id"),
    CommandSpec::new("cam.program", "Machining Program", crate::checked!("cam.program", program))
        .icon("cam_program")
        .contract(&PROGRAM)
        .output(output_schema_for::<Program>)
        .noundo()
        .read_only()
        .doc_only()
        .params("→ program: {model_version, tools, machines, setups} in the CAM model's form"),
];

pub(super) fn manufacture(s: &mut Session) -> &mut Manufacture {
    Arc::make_mut(&mut s.doc_mut().manufacture)
}

pub(super) fn new_id(s: &mut Session, prefix: &str) -> Result<String> {
    Ok(format!("{prefix}-{}", s.doc_mut().allocate_id()?))
}

pub(super) fn check_name(cmd: &str, name: &str) -> Result<String> {
    if mfg::name_is_valid(name) {
        Ok(name.trim().to_string())
    } else {
        Err(bad(cmd, format!("`name` must not be empty and must be at most {} characters", mfg::MAX_NAME_CHARS)))
    }
}

/// The names of the design's bodies as they stand now.
pub(super) fn body_names(s: &Session) -> Result<Vec<String>> {
    Ok(s.world_state()?.bodies.iter().map(|b| b.name.clone()).collect())
}

fn check_bodies(cmd: &str, field: &str, names: &[String], known: &[String]) -> Result<()> {
    if names.len() > 10_000 {
        return Err(bad(cmd, format!("`{field}` names too many bodies")));
    }
    match names.iter().find(|n| !known.contains(n)) {
        Some(missing) => Err(bad(cmd, format!("`{field}`: no body named {missing:?}"))),
        None => Ok(()),
    }
}

fn wcs_from(cmd: &str, p: Option<&WcsParams>, base: Wcs) -> Result<Wcs> {
    let mut w = base;
    if let Some(p) = p {
        if p.origin.is_some() && p.origin_at.is_some() {
            return Err(bad(cmd, "give one of `wcs.origin` and `wcs.origin_at`"));
        }
        w.origin = p.origin.unwrap_or(w.origin);
        w.x_axis = p.x_axis.unwrap_or(w.x_axis);
        w.z_axis = p.z_axis.unwrap_or(w.z_axis);
        if let Some(v) = &p.offset {
            w.offset = read_offset(cmd, v)?;
        }
    }
    mfg::check_wcs(&mut w).map_err(|e| bad(cmd, e))?;
    Ok(w)
}

/// A work offset: a number 54 to 59, or the CAM model's form.
fn read_offset(cmd: &str, v: &Value) -> Result<WorkOffset> {
    let offset = match v.as_u64() {
        Some(n) => WorkOffset::Standard { number: u8::try_from(n).unwrap_or(0) },
        None => serde_json::from_value(v.clone()).map_err(|e| bad(cmd, format!("`wcs.offset`: {e}")))?,
    };
    if offset.is_valid() { Ok(offset) } else { Err(bad(cmd, "`wcs.offset` must be G54 to G59, or G154 P1 to P99")) }
}

fn default_wcs() -> Wcs {
    Wcs { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0], offset: WorkOffset::G54 }
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// A design point in the WCS's coordinates.
pub(crate) fn to_wcs(w: &Wcs, p: [f64; 3]) -> [f64; 3] {
    let d = sub(p, w.origin);
    let y = cross(w.z_axis, w.x_axis);
    [dot(d, w.x_axis), dot(d, y), dot(d, w.z_axis)]
}

/// The part bodies' exact bounds in WCS coordinates: the corners of each body's exact box (not its
/// display mesh), so a stock never changes with the mesh quality.
pub(super) fn part_bounds(cmd: &str, s: &Session, wcs: &Wcs, bodies: &[String]) -> Result<([f64; 3], [f64; 3])> {
    if bodies.is_empty() {
        return Err(bad(cmd, "there are no part bodies to size the stock on: give `part_bodies` or `stock`"));
    }
    part_bounds_in(cmd, &*s.world_state()?, wcs, bodies)
}

/// [`part_bounds`] of the bodies as `st` has them.
pub(super) fn part_bounds_in(cmd: &str, st: &solidcraft_doc::ModelState, wcs: &Wcs, bodies: &[String]) -> Result<([f64; 3], [f64; 3])> {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for name in bodies {
        let body = st.body(name).ok_or_else(|| bad(cmd, format!("no body named {name:?}")))?;
        let (lo, hi) = body_box_in_wcs(&body.body, wcs).or_else(|e| {
            log::warn!("{cmd}: can't measure body {name:?}: {e}");
            picture::of(name, body, wcs).ok_or_else(|| {
                let why = "one of its faces is damaged. Take out the last change made to it, or run Repair Part on it";
                bad(cmd, format!("body {name:?} can't be measured: {why}"))
            })
        })?;
        for i in 0..3 {
            min[i] = min[i].min(lo[i]);
            max[i] = max[i].max(hi[i]);
        }
    }
    Ok((min, max))
}

/// The box of a body the kernel can't measure, off its picture: for drawing a setup before it is
/// saved, never for making one. One damaged face in the stock then doesn't take the vise off the
/// screen (George, 2026-12-24).
pub(super) mod picture {
    use std::cell::RefCell;

    use super::{Wcs, to_wcs};

    thread_local! {
        /// The bodies measured off their pictures while a setup is drawn; `None` outside that.
        static TAKEN: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    }

    /// Runs `draw` with damaged bodies measured off their pictures, and names those bodies.
    pub fn allowed<R>(draw: impl FnOnce() -> R) -> (R, Vec<String>) {
        /// Puts back what was before, also when `draw` unwinds.
        struct Back(Option<Vec<String>>);
        impl Drop for Back {
            fn drop(&mut self) {
                TAKEN.with(|t| t.replace(self.0.take()));
            }
        }
        let _back = Back(TAKEN.with(|t| t.replace(Some(Vec::new()))));
        let out = draw();
        let taken = TAKEN.with(|t| t.borrow().clone()).unwrap_or_default();
        (out, taken)
    }

    /// Whether a setup is being drawn here ([`allowed`]), not made.
    pub fn drawing() -> bool {
        TAKEN.with(|t| t.borrow().is_some())
    }

    /// The box in the WCS around the picture of body `name`, while [`allowed`].
    pub(super) fn of(name: &str, body: &solidcraft_doc::ModelBody, wcs: &Wcs) -> Option<([f64; 3], [f64; 3])> {
        let mesh = TAKEN.with(|t| t.borrow().is_some()).then(|| body.mesh())?;
        box_of(name, &mesh, wcs)
    }

    /// The box in the WCS around `mesh`, the picture of body `name`, while [`allowed`].
    pub(super) fn box_of(name: &str, mesh: &solidcraft_geom::Mesh, wcs: &Wcs) -> Option<([f64; 3], [f64; 3])> {
        let on = TAKEN.with(|t| t.borrow().is_some());
        if !on || mesh.positions.is_empty() {
            return None;
        }
        let mut out = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for p in &mesh.positions {
            let q = to_wcs(wcs, [p.x, p.y, p.z]);
            out.0 = std::array::from_fn(|i| out.0[i].min(q[i]));
            out.1 = std::array::from_fn(|i| out.1[i].max(q[i]));
        }
        if !out.0.iter().chain(&out.1).all(|v| v.is_finite()) {
            return None;
        }
        TAKEN.with(|t| {
            if let Some(taken) = t.borrow_mut().as_mut()
                && !taken.iter().any(|n| n == name)
            {
                taken.push(name.to_string());
            }
        });
        Some(out)
    }
}

/// A body's box in the WCS axes: the body's own least and greatest reach along each WCS axis,
/// measured on its exact faces, so a part turned in the setup gets its real box and not the turned
/// corners of its design-axis box (Verify Vera, plan "Zero set axis by axis"). A body the kernel
/// can not measure along a direction (a mesh body) falls back to those turned corners, which hold it.
pub(crate) fn body_box_in_wcs(body: &solidcraft_kernel::Body, wcs: &Wcs) -> std::result::Result<([f64; 3], [f64; 3]), String> {
    let y = cross(wcs.z_axis, wcs.x_axis);
    let at = solidcraft_math::Vec3::new(wcs.origin[0], wcs.origin[1], wcs.origin[2]);
    let mut lo = [0.0; 3];
    let mut hi = [0.0; 3];
    let mut exact = true;
    for (i, a) in [wcs.x_axis, y, wcs.z_axis].into_iter().enumerate() {
        match solidcraft_kernel::levels_along_direction(body, at, solidcraft_math::Vec3::new(a[0], a[1], a[2])) {
            Ok([l, h]) if l.is_finite() && h.is_finite() && l <= h => (lo[i], hi[i]) = (l, h),
            _ => exact = false,
        }
    }
    if exact {
        return Ok((lo, hi));
    }
    let b = body.exact_bounds().map_err(|e| e.to_string())?;
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    for corner in 0..8 {
        let p = [
            if corner & 1 == 0 { b.min.x } else { b.max.x },
            if corner & 2 == 0 { b.min.y } else { b.max.y },
            if corner & 4 == 0 { b.min.z } else { b.max.z },
        ];
        let q = to_wcs(wcs, p);
        for i in 0..3 {
            min[i] = min[i].min(q[i]);
            max[i] = max[i].max(q[i]);
        }
    }
    Ok((min, max))
}

/// A WCS point in design coordinates.
pub(crate) fn from_wcs(w: &Wcs, p: [f64; 3]) -> [f64; 3] {
    let y = cross(w.z_axis, w.x_axis);
    std::array::from_fn(|i| w.origin[i] + p[0] * w.x_axis[i] + p[1] * y[i] + p[2] * w.z_axis[i])
}

/// The box around eight corners carried from one WCS into another.
pub(super) fn box_in(from: &Wcs, to: &Wcs, (min, max): ([f64; 3], [f64; 3])) -> ([f64; 3], [f64; 3]) {
    let mut out = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for corner in 0..8 {
        let p = std::array::from_fn(|i| if corner & (1 << i) == 0 { min[i] } else { max[i] });
        let q = to_wcs(to, from_wcs(from, p));
        out.0 = std::array::from_fn(|i| out.0[i].min(q[i]));
        out.1 = std::array::from_fn(|i| out.1[i].max(q[i]));
    }
    out
}

/// A stock's box in `wcs` coordinates. A stock from an earlier setup is that setup's stock box,
/// carried through its own WCS; `depth` stops a loop of setups.
pub(crate) fn stock_box(cmd: &str, s: &Session, wcs: &Wcs, stock: &Stock, depth: usize) -> Result<([f64; 3], [f64; 3])> {
    let round = |c: &[f64; 3], r: f64, z_min: f64, z_max: f64| ([c[0] - r, c[1] - r, z_min], [c[0] + r, c[1] + r, z_max]);
    match stock {
        Stock::Box { min, max, .. } => Ok((*min, *max)),
        Stock::Cylinder { center, radius, z_min, z_max } => Ok(round(center, *radius, *z_min, *z_max)),
        Stock::Tube { center, outer_radius, z_min, z_max, .. } => Ok(round(center, *outer_radius, *z_min, *z_max)),
        stock @ Stock::Body { .. } => part_bounds(cmd, s, wcs, &stock.bodies()),
        // Saw cuts only take stock away, so the earlier setup's box still holds what is left.
        Stock::FromSetup { setup, .. } => {
            if depth >= mfg::MAX_SETUPS {
                return Err(bad(cmd, "the setups' stocks come from each other in a loop"));
            }
            let earlier = s.doc.manufacture.setup(setup).ok_or_else(|| bad(cmd, format!("`stock.setup`: no setup {setup:?}")))?;
            let b = stock_box(cmd, s, &earlier.wcs, &earlier.stock, depth + 1)?;
            Ok(box_in(&earlier.wcs, wcs, b))
        }
    }
}

/// The box the fixtures of `setup` are placed round when its stock has none of its own (a body, or
/// what an earlier setup left): [`stock_box`], less what that setup cut off the part's sides when
/// the vise closes on the part ([`solidcraft_cam_fixture::holding::on_the_part`]).
pub(crate) fn held_box(cmd: &str, s: &Session, setup: &Setup) -> Result<([f64; 3], [f64; 3])> {
    let all = stock_box(cmd, s, &setup.wcs, &setup.stock, 0)?;
    if !matches!(setup.stock, Stock::FromSetup { .. }) {
        return Ok(all);
    }
    let part = part_bounds(cmd, s, &setup.wcs, &setup.part_bodies);
    Ok(part.map_or(all, |part| solidcraft_cam_fixture::holding::on_the_part(&setup.workholding, all, &part)))
}

/// A setup's stock given as a body or as an earlier setup's in-process stock, as the box around
/// it in the setup's WCS: what the toolpath strategies read heights and face areas from.
pub(crate) struct StockAsBox {
    /// A [`Stock::Box`], or a round one that was changed in Design and has all its metal inside.
    pub stock: Stock,
    /// What was assumed, in words, for the toolpath's findings.
    pub note: String,
    /// The bottom of that box, however far `stock`'s was raised.
    pub low: f64,
    /// Why its bottom is not that box's, for a toolpath that takes its depth from it.
    pub raised: Option<String>,
    /// The stock could not be measured and the box around the part stands in: its top is the
    /// part's, so a first pass from it starts in material (Verify Vera on #534: red, never a
    /// plain note), and stock heights stay unresolved.
    pub part_box: bool,
}

/// [`StockAsBox`] for `setup`, or `None` for a box, cylinder or tube, which the strategies read
/// as they are (or when neither the stock nor the part can be measured). The box holds all the
/// stock (saw cuts only take some away), so its top is never below the real stock. An earlier
/// setup's box can reach below what is really left (a flipped second side, its first side
/// faced), so its bottom is raised to the part's bottom where that is higher, and said so:
/// a cut to the stock bottom then never runs into the parallels or vise (Verify Vera on #534).
/// George's go-through rule: make the toolpath and warn.
pub(crate) fn stock_as_box(s: &Session, setup: &Setup) -> Option<StockAsBox> {
    const CMD: &str = "cam.operation.generate";
    let earlier = matches!(setup.stock, Stock::FromSetup { .. });
    if setup.stock_typed.is_some()
        && let Ok(held) = stock_box(CMD, s, &setup.wcs, &setup.stock, 0)
        && let Some(stock) = setup.shape_round_changed(held)
    {
        let round = if matches!(stock, Stock::Box { .. }) { "box" } else { "round" };
        let note = format!(
            "The stock was changed in Design: heights and the area to face are taken from the {round} it fits in, so the first pass may cut some air"
        );
        return Some(StockAsBox { stock, low: held.0[2], note, raised: None, part_box: false });
    }
    let what = match &setup.stock {
        stock @ Stock::Body { .. } => format!("the stock body {:?}", stock.bodies().join(", ")),
        Stock::FromSetup { .. } => "the in-process stock from the earlier setup".to_string(),
        _ => return None,
    };
    let boxed = |(min, max): ([f64; 3], [f64; 3])| Stock::Box { min, max, tenon: None };
    let part = part_bounds(CMD, s, &setup.wcs, &setup.part_bodies).ok();
    match stock_box(CMD, s, &setup.wcs, &setup.stock, 0) {
        Ok((mut min, max)) => {
            let note = format!("Heights and the area to face are taken from the box around {what}, so the first pass may cut some air");
            let mut raised = None;
            let low = min[2];
            if earlier && let Some((part_min, _)) = part
                && part_min[2] > min[2]
            {
                min[2] = part_min[2];
                raised = Some(format!("The stock bottom is taken as the part's bottom, which is higher than the bottom of {what}"));
            }
            Some(StockAsBox { stock: boxed((min, max)), low, note, raised, part_box: false })
        }
        Err(_) => part.map(|b| StockAsBox {
            stock: boxed(b),
            low: b.0[2],
            note: format!("{what} could not be measured, so the area to face is taken from the box around the part and the first pass starts at the part's top, which may already be in material"),
            raised: None,
            part_box: true,
        }),
    }
}

/// A picked vertex, the centre of a round edge, a straight edge's end nearer `near`, or a flat
/// face's height (X and Y kept), in WCS coordinates.
fn geometry_point(cmd: &str, s: &Session, wcs: &Wcs, geometry: &str, near: Option<[f64; 3]>) -> Result<[f64; 3]> {
    let field = "`wcs.origin_at.geometry`";
    let (body, name) = geometry.rsplit_once("::").ok_or_else(|| bad(cmd, format!("{field} must be \"<body>::<vertex or edge name>\"")))?;
    let st = s.world_state()?;
    let b = st.body(body).ok_or_else(|| bad(cmd, format!("{field}: no body named {body:?}")))?;
    // The round edge first: the point where a full circle closes carries the edge's own name.
    if let Some(center) = super::manufacture_zero::round_edge_center(b, name) {
        return Ok(to_wcs(wcs, center));
    }
    let point = if let Some(i) = solidcraft_doc::naming::vertex_names(b).iter().position(|n| n == name) {
        b.body.vertex_point(i).ok_or_else(|| bad(cmd, format!("{field}: vertex {name:?} has no point")))?
    } else if let Some(i) = solidcraft_doc::naming::edge_names(b).iter().position(|n| n == name) {
        match near {
            // A straight edge gives the corner it was clicked nearer.
            Some(near) => {
                let away = |p: &[f64; 3]| (0..3).map(|k| (p[k] - near[k]).powi(2)).sum::<f64>();
                let end = b
                    .body
                    .topology()
                    .edge_vertices(i)
                    .into_iter()
                    .flatten()
                    .filter_map(|v| b.body.vertex_point(v as usize))
                    .map(|p| [p.x, p.y, p.z])
                    .filter(|p| p.iter().all(|v| v.is_finite()))
                    .min_by(|p, q| away(p).total_cmp(&away(q)))
                    .ok_or_else(|| bad(cmd, format!("{field}: edge {name:?} has no ends")))?;
                return Ok(to_wcs(wcs, end));
            }
            None => return Err(bad(cmd, format!("{field}: edge {name:?} is not round: pick a corner or a round edge"))),
        }
    } else if let Some(i) = solidcraft_doc::naming::face_names(b).iter().position(|n| n == name) {
        // A flat face square to the tool axis puts zero on its height and leaves X and Y.
        match true_shape::direction_surface(&b.body, i).map_err(|e| bad(cmd, format!("{field}: face {name:?}: {e}")))? {
            Some(solidcraft_kernel::FaceSurface::Plane { normal, point })
                if dot([normal.vec().x, normal.vec().y, normal.vec().z], wcs.z_axis).abs() > 1.0 - 1e-9 =>
            {
                return Ok([0.0, 0.0, to_wcs(wcs, [point.x, point.y, point.z])[2]]);
            }
            _ => {
                return Err(bad(
                    cmd,
                    format!("{field}: face {name:?} is not a flat face square to the tool axis: pick one to put zero on its height"),
                ));
            }
        }
    } else {
        return Err(bad(cmd, format!("{field}: no vertex, edge or face {name:?} on body {body:?}")));
    };
    Ok(to_wcs(wcs, [point.x, point.y, point.z]))
}

/// Where `at` puts the origin, in the current WCS's coordinates.
fn origin_point(cmd: &str, s: &Session, wcs: &Wcs, stock: &Stock, part_bodies: &[String], at: &OriginAt) -> Result<[f64; 3]> {
    let pick = |(min, max): ([f64; 3], [f64; 3]), sides: [BoxSide; 3]| -> [f64; 3] {
        std::array::from_fn(|i| match sides[i] {
            BoxSide::Min => min[i],
            BoxSide::Mid => (min[i] + max[i]) / 2.0,
            BoxSide::Max => max[i],
        })
    };
    let p = match at {
        // What an earlier setup left is smaller than its stock box (OP1 faced the top), and
        // simulation does not hand that shape on yet: zero on its box would sit in air.
        OriginAt::Stock { .. } if matches!(stock, Stock::FromSetup { .. }) => {
            return Err(bad(cmd, "a stock from an earlier setup has no box to put zero on yet: put it on the part's box or a picked point"));
        }
        OriginAt::Stock { x, y, z } => pick(stock_box(cmd, s, wcs, stock, 0)?, [*x, *y, *z]),
        OriginAt::Model { x, y, z } => pick(part_bounds(cmd, s, wcs, part_bodies)?, [*x, *y, *z]),
        OriginAt::Point { geometry, near } => geometry_point(cmd, s, wcs, geometry, *near)?,
        OriginAt::Design => to_wcs(wcs, [0.0; 3]),
        // Picks need the setup's fixtures as well: `place_zero_picks` places them.
        OriginAt::Picks { .. } => [0.0; 3],
    };
    if p.iter().all(|v| v.is_finite() && v.abs() <= mfg::MAX_LENGTH) { Ok(p) } else { Err(bad(cmd, "`wcs.origin_at` gives no usable point")) }
}

/// `stock` (in `from`'s coordinates) in `to`'s, unmoved in the design. A box stays a box when the
/// axes turn by quarter turns (its tenon runs along whichever axis it now lies on); a cylinder or
/// tube only when its axis stays along Z.
fn stock_in(cmd: &str, from: &Wcs, to: &Wcs, stock: &Stock) -> Result<Stock> {
    let along = |v: [f64; 3], w: [f64; 3]| (dot(v, w).abs() - 1.0).abs() < 1e-9;
    let turned = |v: [f64; 3]| [to.x_axis, cross(to.z_axis, to.x_axis), to.z_axis].iter().any(|a| along(v, *a));
    let old_y = cross(from.z_axis, from.x_axis);
    match stock {
        Stock::Box { min, max, tenon } => {
            if ![from.x_axis, old_y, from.z_axis].iter().all(|a| turned(*a)) {
                return Err(bad(cmd, "the box stock can't turn to these axes: size the stock again"));
            }
            // A tenon is on the blank's bottom: it can turn about Z, never over or onto a side.
            if tenon.is_some() && dot(from.z_axis, to.z_axis) < 1.0 - 1e-9 {
                return Err(bad(cmd, "a dovetail blank can't be turned over or onto its side: its tenon must stay at the bottom"));
            }
            let (min, max) = box_in(from, to, (*min, *max));
            let tenon = (*tenon).map(|mut t| {
                let was = if t.along == model::StockAxis::X { from.x_axis } else { old_y };
                t.along = if along(was, to.x_axis) { model::StockAxis::X } else { model::StockAxis::Y };
                t
            });
            Ok(Stock::Box { min, max, tenon })
        }
        Stock::Cylinder { center, z_min, z_max, .. } | Stock::Tube { center, z_min, z_max, .. } => {
            if !along(from.z_axis, to.z_axis) {
                return Err(bad(cmd, "a round stock can't be turned on its side: size the stock again"));
            }
            let a = to_wcs(to, from_wcs(from, [center[0], center[1], *z_min]));
            let b = to_wcs(to, from_wcs(from, [center[0], center[1], *z_max]));
            let (lo, hi) = (a[2].min(b[2]), a[2].max(b[2]));
            let center = [a[0], a[1], 0.0];
            Ok(match stock {
                Stock::Tube { outer_radius, inner_radius, .. } => {
                    Stock::Tube { center, outer_radius: *outer_radius, inner_radius: *inner_radius, z_min: lo, z_max: hi }
                }
                Stock::Cylinder { radius, .. } => Stock::Cylinder { center, radius: *radius, z_min: lo, z_max: hi },
                other => other.clone(),
            })
        }
        Stock::Body { .. } | Stock::FromSetup { .. } => Ok(stock.clone()),
    }
}

/// Move the WCS origin to `p` (current WCS coordinates), keeping the stock where it is in the
/// design: its WCS coordinates move the other way.
fn move_origin(wcs: &mut Wcs, stock: &mut Stock, p: [f64; 3]) {
    wcs.origin = from_wcs(wcs, p);
    match stock {
        Stock::Box { min, max, .. } => {
            for i in 0..3 {
                min[i] -= p[i];
                max[i] -= p[i];
            }
        }
        Stock::Cylinder { center, z_min, z_max, .. } | Stock::Tube { center, z_min, z_max, .. } => {
            center[0] -= p[0];
            center[1] -= p[1];
            *z_min -= p[2];
            *z_max -= p[2];
        }
        Stock::Body { .. } | Stock::FromSetup { .. } => {}
    }
}

/// The stock of `setup` to read its outline and heights off: as it is, but one changed in Design as
/// the shape that holds it ([`Setup::shape_round_changed`]). What asks this makes the same moves
/// after a corner is cut off the stock as before.
pub(crate) fn outline_of_stock<'a>(s: &Session, setup: &'a Setup) -> std::borrow::Cow<'a, Stock> {
    let changed = setup.stock_typed.as_ref().and_then(|_| stock_as_box(s, setup));
    changed.map_or(std::borrow::Cow::Borrowed(&setup.stock), |b| std::borrow::Cow::Owned(b.stock))
}

/// [`move_origin`] for `setup`: a stock changed in Design stays there by itself, and what was typed
/// under it moves.
pub(super) fn move_zero(setup: &mut Setup, p: [f64; 3]) {
    let mut typed = setup.typed_stock().clone();
    move_origin(&mut setup.wcs, &mut typed, p);
    *setup.typed_stock_mut() = typed;
}

/// `wcs.origin_at`, when given, applied to a setup's WCS and stock.
fn place_origin(cmd: &str, s: &Session, p: Option<&WcsParams>, (wcs, stock, typed, parts): (&mut Wcs, &Stock, &mut Stock, &[String])) -> Result<()> {
    if let Some(at) = p.and_then(|w| w.origin_at.as_ref()) {
        let point = origin_point(cmd, s, wcs, stock, parts, at)?;
        move_origin(wcs, typed, point);
        mfg::check_wcs(wcs).map_err(|e| bad(cmd, e))?;
    }
    Ok(())
}

/// `wcs.origin_at: {at: picks}`, applied once the setup has its stock and workholding: zero goes
/// where the picks pin it and the setup keeps the picks. Any other way of setting or moving zero
/// in this call drops picks the setup had, so a stored zero and picks that disagree are never
/// saved together (Verify Vera, on the plan). `before` is the setup's WCS when the call began.
/// How a machinist names the setup a follower took its zero from: the first named setup that
/// moved in this step, as "OP 50" or by its name.
fn followed_words(setups: &[Setup], picks: &[model::ZeroPick], moved: &[String]) -> String {
    super::manufacture_zero::setups_named(picks)
        .into_iter()
        .find(|n| moved.iter().any(|m| m == n))
        .and_then(|n| setups.iter().find(|s| s.id == n))
        .map_or_else(|| "an earlier setup".to_string(), |s| s.op_number.map_or_else(|| s.name.clone(), |n| format!("OP {n}")))
}

/// Where `picks` put `setup`'s zero, in design coordinates, against the design and program as they
/// stand, or why they do not, in words.
pub(super) fn solve_picks(cmd: &str, s: &Session, setup: &Setup, picks: &[model::ZeroPick]) -> std::result::Result<[f64; 3], String> {
    // A vise joined to the part stands where that is from this setup's zero, not from the one it was
    // sent with.
    let setup = &*super::manufacture_stock_joint::follow(s, setup);
    let st = s.world_state().map_err(|e| e.to_string())?;
    let stock_box = match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => held_box(cmd, s, setup).ok(),
        _ => None,
    };
    // A setup only drawn is worked out on the window's thread.
    let models = if picture::drawing() { super::manufacture_zero::for_the_window(s) } else { super::manufacture_zero::Models::Files };
    let context = super::manufacture_zero::ZeroContext {
        wcs: &setup.wcs,
        stock: &setup.stock,
        typed: setup.stock_typed.as_ref(),
        stock_box,
        part_bodies: &setup.part_bodies,
        fixture_bodies: &setup.fixture_bodies,
        workholding: &setup.workholding,
        setups: &s.doc.manufacture.setups,
        this: &setup.id,
        design: &super::manufacture_zero::design_rules(s, Some((setup, models)), picks),
        placed: std::cell::OnceCell::new(),
    };
    super::manufacture_zero::solve(&st, &context, picks)
}

fn place_zero_picks(cmd: &str, s: &Session, p: Option<&WcsParams>, setup: &mut Setup, before: Option<&Wcs>) -> Result<()> {
    let Some(OriginAt::Picks { picks }) = p.and_then(|w| w.origin_at.as_ref()) else {
        let moved = before.is_some_and(|b| (b.origin, b.x_axis, b.z_axis) != (setup.wcs.origin, setup.wcs.x_axis, setup.wcs.z_axis));
        if moved || p.is_some_and(|w| w.origin.is_some() || w.origin_at.is_some()) {
            setup.zero_from = None;
            // A zero set for this job settles the one its template could not set.
            setup.findings.retain(|f| !matches!(f, model::SetupFinding::ZeroNotFromTemplate { .. }));
        }
        return Ok(());
    };
    if picks.len() > model::zero::MAX_ZERO_PICKS {
        return Err(bad(cmd, format!("`wcs.origin_at.picks` takes at most {} picks", model::zero::MAX_ZERO_PICKS)));
    }
    let picks: Vec<model::ZeroPick> = picks
        .iter()
        .map(|v| {
            serde_json::from_value::<model::ZeroPick>(v.clone())
                .map_err(|e| bad(cmd, format!("`wcs.origin_at.picks`: {e}")))
                .and_then(|p| p.check().map(|()| p).map_err(|e| bad(cmd, format!("`wcs.origin_at.picks`: {e}"))))
        })
        .collect::<Result<_>>()?;
    let point = solve_picks(cmd, s, setup, &picks).map_err(|e| bad(cmd, e))?;
    let point = to_wcs(&setup.wcs, point);
    if !point.iter().all(|v| v.is_finite() && v.abs() <= mfg::MAX_LENGTH) {
        return Err(bad(cmd, "`wcs.origin_at.picks` gives no usable point"));
    }
    let old = setup.wcs.clone();
    move_zero(setup, point);
    mfg::check_wcs(&mut setup.wcs).map_err(|e| bad(cmd, e))?;
    // Operations and table fixtures stay where they were on the part.
    setup.follow_moved_zero(&old).map_err(|e| bad(cmd, e))?;
    setup.zero_from = Some(picks);
    Ok(())
}

/// The stock `around` asks for, with the rule the setup keeps.
pub(super) fn stock_around(cmd: &str, s: &Session, wcs: &Wcs, bodies: &[String], around: StockAround) -> Result<(Stock, model::StockRule)> {
    let StockAround { shape, side, top, bottom, inner_diameter, round_to, extra, ref tenon } = around;
    let (tenon, blank) = read_tenon(cmd, "stock_around", shape, tenon.as_ref())?;
    let extra = extra.filter(|e| *e != [0.0; 2]);
    if extra.is_some() && shape != StockShape::Box {
        return Err(bad(cmd, "`stock_around.extra` is only for a box"));
    }
    let rule = match shape {
        StockShape::Box => model::StockRule::RelativeBox { side, top, bottom, round_to, extra },
        StockShape::Cylinder | StockShape::Tube => model::StockRule::RelativeCylinder { side, top, bottom, round_to },
    };
    mfg::check_stock_rule(&rule).map_err(|e| bad(cmd, e.replace("stock_rule.", "stock_around.")))?;
    let inner = match (shape, inner_diameter) {
        (StockShape::Tube, Some(d)) => Some(d / 2.0),
        (StockShape::Tube, None) => return Err(bad(cmd, "a tube stock needs `stock_around.inner_diameter`")),
        (_, Some(_)) => return Err(bad(cmd, "`stock_around.inner_diameter` is only for a tube")),
        (_, None) => None,
    };
    let mut stock =
        rule.stock_around(part_bounds(cmd, s, wcs, bodies)?, inner, tenon).map_err(|e| bad(cmd, format!("the part bodies make no stock: {e}")))?;
    tenon_width_from_stock(cmd, &mut stock, blank)?;
    mfg::check_stock(&stock).map_err(|e| bad(cmd, format!("the part bodies make no stock: {e}")))?;
    Ok((stock, rule))
}

/// The share of the stock across a tenon that a tenon with no width given takes (George,
/// 2026-12-09: "a dovetail should by default be 2/3 of the stock in that direction").
pub(crate) const TENON_DEFAULT_SHARE: f64 = 2.0 / 3.0;

/// A dovetail blank's tenon from `field.tenon`, only on a box, and whether its width was left out
/// (or null), so it is still to be set from the stock by [`tenon_width_from_stock`].
fn read_tenon(cmd: &str, field: &str, shape: StockShape, v: Option<&Value>) -> Result<(Option<model::Tenon>, bool)> {
    match v {
        None => Ok((None, false)),
        Some(_) if shape != StockShape::Box => Err(bad(cmd, format!("`{field}.tenon` is only for a box"))),
        Some(v) => {
            let blank = v.is_object() && v.get("width").is_none_or(Value::is_null);
            let mut v = v.clone();
            if blank {
                // A stand-in until the stock's size is known.
                v["width"] = json!(0.0);
            }
            let tenon = serde_json::from_value(v).map_err(|e| bad(cmd, format!("`{field}.tenon`: {e}")))?;
            Ok((Some(tenon), blank))
        }
    }
}

/// Gives a tenon whose width was left out [`TENON_DEFAULT_SHARE`] of the box across it, narrowed
/// where a tall tenon's far face would otherwise be wider than the stock (its flanks widen it by
/// `2·height·tan(angle)`). Refused with the reason when no width is left.
fn tenon_width_from_stock(cmd: &str, stock: &mut Stock, blank: bool) -> Result<()> {
    if let (true, Stock::Box { min, max, tenon: Some(t) }) = (blank, stock) {
        let across = match t.along {
            model::StockAxis::X => max[1] - min[1],
            model::StockAxis::Y => max[0] - min[0],
        };
        let width = (across * TENON_DEFAULT_SHARE).min(across - 2.0 * t.height * t.angle.tan());
        if !(width.is_finite() && width > 1e-9) {
            return Err(bad(
                cmd,
                "the dovetail tenon is too tall for this stock: its flanks leave no width across it. Make the tenon shorter or its angle smaller, or type a width",
            ));
        }
        t.width = width;
    }
    Ok(())
}

/// The stock `fixed` asks for, centred on the part bodies.
fn stock_fixed(cmd: &str, s: &Session, wcs: &Wcs, bodies: &[String], fixed: StockFixed) -> Result<Stock> {
    let StockFixed { shape, size, diameter, length, inner_diameter, top, off_center, ref tenon } = fixed;
    let [off_x, off_y] = off_center.unwrap_or_default();
    if ![off_x, off_y].iter().all(|v| v.is_finite() && v.abs() <= mfg::MAX_LENGTH) {
        return Err(bad(cmd, "`stock_fixed.off_center` must be finite lengths"));
    }
    let (tenon, blank) = read_tenon(cmd, "stock_fixed", shape, tenon.as_ref())?;
    let wrong = |what: &str| {
        bad(
            cmd,
            format!(
                "`stock_fixed.{what}` is not for a {}",
                match shape {
                    StockShape::Box => "box",
                    StockShape::Cylinder => "cylinder",
                    StockShape::Tube => "tube",
                }
            ),
        )
    };
    if !(top.is_finite() && top.abs() <= mfg::MAX_LENGTH) {
        return Err(bad(cmd, "`stock_fixed.top` must be a finite length"));
    }
    let (min, max) = part_bounds(cmd, s, wcs, bodies)?;
    let (cx, cy, z_max) = ((min[0] + max[0]) / 2.0 + off_x, (min[1] + max[1]) / 2.0 + off_y, max[2] + top);
    let mut stock = match shape {
        StockShape::Box => {
            if diameter.is_some() || length.is_some() || inner_diameter.is_some() {
                return Err(wrong("diameter, length and inner_diameter"));
            }
            let [w, d, h] = size.ok_or_else(|| bad(cmd, "a fixed box stock needs `stock_fixed.size`"))?;
            Stock::Box { min: [cx - w / 2.0, cy - d / 2.0, z_max - h], max: [cx + w / 2.0, cy + d / 2.0, z_max], tenon }
        }
        StockShape::Cylinder | StockShape::Tube => {
            if size.is_some() {
                return Err(wrong("size"));
            }
            let (Some(diameter), Some(length)) = (diameter, length) else {
                return Err(bad(cmd, "a fixed round stock needs `stock_fixed.diameter` and `stock_fixed.length`"));
            };
            let center = [cx, cy, 0.0];
            let (radius, z_min) = (diameter / 2.0, z_max - length);
            match (shape, inner_diameter) {
                (StockShape::Tube, Some(d)) => Stock::Tube { center, outer_radius: radius, inner_radius: d / 2.0, z_min, z_max },
                (StockShape::Tube, None) => return Err(bad(cmd, "a tube stock needs `stock_fixed.inner_diameter`")),
                (_, Some(_)) => return Err(wrong("inner_diameter")),
                (_, None) => Stock::Cylinder { center, radius, z_min, z_max },
            }
        }
    };
    tenon_width_from_stock(cmd, &mut stock, blank)?;
    mfg::check_stock(&stock).map_err(|e| bad(cmd, e))?;
    Ok(stock)
}

/// The setup's stock and rule from whichever of `stock`, `stock_around` and `stock_fixed` was
/// given; `None` when none was.
fn stock_from(
    cmd: &str,
    s: &Session,
    (wcs, bodies, own): (&Wcs, &[String], Option<&str>),
    stock: Option<&Value>,
    around: Option<StockAround>,
    fixed: Option<StockFixed>,
) -> Result<Option<(Stock, Option<model::StockRule>)>> {
    match (stock, around, fixed) {
        (None, None, None) => Ok(None),
        (Some(v), None, None) => Ok(Some((read_stock(cmd, s, v, own)?, None))),
        (None, Some(a), None) => stock_around(cmd, s, wcs, bodies, a).map(|(st, rule)| Some((st, Some(rule)))),
        (None, None, Some(f)) => Ok(Some((stock_fixed(cmd, s, wcs, bodies, f)?, None))),
        _ => Err(bad(cmd, "give one of `stock`, `stock_around` and `stock_fixed`")),
    }
}

fn read_stock(cmd: &str, s: &Session, v: &Value, own_setup: Option<&str>) -> Result<Stock> {
    let mut stock: Stock = serde_json::from_value(v.clone()).map_err(|e| bad(cmd, format!("`stock`: {e}")))?;
    mfg::check_stock(&stock).map_err(|e| bad(cmd, e))?;
    // A body someone picks has no tenon anybody typed.
    if let Stock::Body { tenon, .. } = &mut stock {
        *tenon = None;
    }
    match &stock {
        Stock::Body { .. } => {
            let known = body_names(s)?;
            if let Some(gone) = stock.bodies().iter().find(|b| !known.contains(b)) {
                return Err(bad(cmd, format!("`stock`: no body named {gone:?}")));
            }
        }
        Stock::FromSetup { setup, .. } if Some(setup.as_str()) == own_setup => return Err(bad(cmd, "a setup's stock can't come from itself")),
        Stock::FromSetup { setup, .. } if s.doc.manufacture.setup(setup).is_none() => {
            return Err(bad(cmd, format!("`stock.setup`: no setup {setup:?}")));
        }
        _ => {}
    }
    Ok(stock)
}

/// Read a setup's workholding: each entry a CAM-model fixture use, the whole list checked around
/// `stock` (`check_workholding`).
fn read_workholding(cmd: &str, s: &Session, values: Vec<Value>, stock: &Stock) -> Result<Vec<model::FixtureUse>> {
    if values.len() > mfg::MAX_WORKHOLDING {
        return Err(bad(cmd, format!("`workholding` holds more than {} fixtures", mfg::MAX_WORKHOLDING)));
    }
    let mut out: Vec<model::FixtureUse> = Vec::with_capacity(values.len());
    for (i, v) in values.into_iter().enumerate() {
        out.push(serde_json::from_value(v).map_err(|e| bad(cmd, format!("`workholding[{i}]`: {e}")))?);
    }
    super::manufacture_soft_blank::settle(s, &mut out);
    super::manufacture_reversed_jaws::measure(s, &mut out);
    solidcraft_cam_fixture::joint::settle(&mut out);
    mfg::check_workholding(&out, stock).map_err(|e| bad(cmd, e))?;
    Ok(out)
}

/// A machine of the program, or of the shop's (added to the program when the command succeeds).
fn check_machine(cmd: &str, s: &Session, machine: &str) -> Result<()> {
    if super::manufacture_machines::known(s, machine) {
        Ok(())
    } else {
        Err(bad(cmd, format!("`machine`: no machine {machine:?} in the program or the shop's machines")))
    }
}

pub(super) fn setup_create(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.create";
    let r: SetupCreateParams = crate::schema::read(CMD, p)?;
    if s.doc.manufacture.setups.len() >= mfg::MAX_SETUPS {
        return Err(bad(CMD, "too many setups"));
    }
    let (mut setup, was) = made_setup(CMD, s, r)?;
    super::manufacture_soft_jaws::remember(&mut setup, s);
    if let Some(m) = setup.machine.clone() {
        super::manufacture_machines::ensure(CMD, s, &m)?;
    }
    let id = new_id(s, "setup")?;
    setup.id = id.clone();
    let called = super::manufacture_piece_names::of(&s.doc.manufacture);
    let said = offset_changed(&setup, was);
    manufacture(s).setups.push(setup);
    super::manufacture_fixture_piece::settle(CMD, s, &id, None)?;
    super::manufacture_stock_piece::settle(s, &id, None);
    super::manufacture_piece_names::follow(s, &called);
    let out = super::manufacture_fixture_piece::not_in_design(s, &id, None);
    let mut reply = setup_reply(id, said);
    if !out.is_empty() {
        reply["not_in_design"] = json!(out);
    }
    Ok(reply)
}

/// The reply of `cam.setup.create` and `cam.setup.update`: the setup's id, and what changed its
/// work offset when the call did.
fn setup_reply(id: String, offset_changed: Option<String>) -> Value {
    match offset_changed {
        Some(said) => json!({ "setup": id, "offset_changed": said }),
        None => json!({ "setup": id }),
    }
}

/// The words for a work offset changed from `was` to follow the fixture holding the stock
/// ([`Setup::follow_holding_offset`]): never changed without a word (Verify Vera).
fn offset_changed(setup: &Setup, was: Option<WorkOffset>) -> Option<String> {
    let was = was?;
    let code = |o: WorkOffset| solidcraft_cam_sheet::work_offset_code(o).unwrap_or_else(|| "an offset that does not exist".into());
    let holder = model::holding_use(&setup.workholding).map_or("", |u| u.use_id());
    Some(format!("work offset changed from {} to {}: {holder} holds the stock", code(was), code(setup.wcs.offset)))
}

/// The setup `cam.setup.create` would add, its id left empty, and the work offset the fixture
/// holding the stock replaced (to say so): read-only, so the setup form can draw it first.
fn made_setup(cmd: &str, s: &Session, r: SetupCreateParams) -> Result<(Setup, Option<WorkOffset>)> {
    let n = s.doc.manufacture.setups.len() + 1;
    let name = match (&r.name, r.op_number) {
        (Some(name), _) => check_name(cmd, name)?,
        (None, Some(op)) => format!("OP{op}"),
        (None, None) => format!("Setup {n}"),
    };
    // Unless told none (""), a new setup runs on the last setup's machine, else the program's first;
    // a program with no machine leaves it unset (the setup form asks for one).
    let machine = match r.machine.as_deref() {
        Some("") => None,
        Some(m) => Some(m.to_string()),
        None => super::manufacture_machines::default_for_new_setup(s),
    };
    if let Some(m) = &machine {
        check_machine(cmd, s, m)?;
    }
    let mut wcs = wcs_from(cmd, r.wcs.as_ref(), default_wcs())?;
    let known = body_names(s)?;
    let fixture_bodies = r.fixture_bodies.unwrap_or_default();
    check_bodies(cmd, "fixture_bodies", &fixture_bodies, &known)?;
    let part_bodies = match r.part_bodies {
        Some(b) => {
            check_bodies(cmd, "part_bodies", &b, &known)?;
            b
        }
        None => {
            // A vise with its eye on, as Change in Design leaves it, is no part.
            let fixtures = super::manufacture_fixture_piece::fixture_piece_bodies(s);
            known.iter().filter(|b| s.body_visible(b) && !fixture_bodies.contains(b) && !fixtures.contains(*b)).cloned().collect()
        }
    };
    let (mut stock, stock_rule) = match stock_from(cmd, s, (&wcs, &part_bodies, None), r.stock.as_ref(), r.stock_around, r.stock_fixed)? {
        Some(made) => made,
        None => stock_around(cmd, s, &wcs, &part_bodies, StockAround::default()).map(|(st, rule)| (st, Some(rule)))?,
    };
    let sized = stock.clone();
    place_origin(cmd, s, r.wcs.as_ref(), (&mut wcs, &sized, &mut stock, &part_bodies))?;
    let workholding = match r.workholding {
        Some(v) => read_workholding(cmd, s, v, &stock)?,
        None => Vec::new(),
    };
    let setup = Setup {
        id: String::new(),
        name,
        op_number: r.op_number,
        machine,
        wcs,
        // Made from the form's own zero: picks are not carried, so they can never disagree
        // with the origin stored here.
        zero_from: None,
        made_by: None,
        offset_place: offset_place(cmd, r.offset_place.as_ref())?.flatten(),
        run_on: Vec::new(),
        run_order: Default::default(),
        stock,
        stock_rule,
        fixture_bodies,
        workholding,
        fixture_links: Vec::new(),
        stock_piece: None,
        stock_typed: None,
        copy_of: None,
        findings: Vec::new(),
        part_bodies,
        operations: Vec::new(),
        material: r.material,
        material_text: r.material_text,
        fixture_avoid: fixture_avoid(cmd, r.fixture_avoid.as_ref())?.flatten(),
    };
    mfg::check_setup_material(&setup).map_err(|e| bad(cmd, e))?;
    let mut setup = setup;
    // A new setup runs in the work offset of the vise holding its stock, when it has one.
    let was = setup.follow_holding_offset();
    place_zero_picks(cmd, s, r.wcs.as_ref(), &mut setup, None)?;
    run_in(cmd, &mut setup, r.run_on.as_deref(), r.run_order)?;
    super::manufacture_on_machine::settle(s, &mut setup, None);
    mfg::refresh_run_findings(&mut setup);
    Ok((setup, was))
}

/// The setup the form's `cam.setup.create` (no `setup` id in `p`) or `cam.setup.update` call
/// would leave, without changing anything: what the view draws while the form is open.
pub(crate) fn setup_preview(s: &Session, p: &Value) -> Result<Setup> {
    if p.get("setup").is_some() {
        const CMD: &str = "cam.setup.update";
        let r: SetupUpdateParams = crate::schema::read(CMD, p)?;
        Ok(updated_setup(CMD, s, r)?.1)
    } else {
        const CMD: &str = "cam.setup.create";
        Ok(made_setup(CMD, s, crate::schema::read(CMD, p)?)?.0)
    }
}

pub(super) fn setup_index(cmd: &str, s: &Session, id: &str) -> Result<usize> {
    s.doc.manufacture.setups.iter().position(|x| x.id == id).ok_or_else(|| bad(cmd, format!("no setup {id:?}")))
}

fn setup_update(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.update";
    let r: SetupUpdateParams = crate::schema::read(CMD, p)?;
    let holds = r.workholding.is_some();
    let feeds_folder = r.feeds_folder.clone();
    let look = super::manufacture_feeds::Look::of(r.feeds_folder_away, r.feeds_folder_as_read);
    let (i, mut setup, was) = updated_setup(CMD, s, r)?;
    if holds {
        super::manufacture_soft_jaws::remember(&mut setup, s);
    }
    let called = super::manufacture_piece_names::of(&s.doc.manufacture);
    let said = offset_changed(&setup, was);
    // Saving a setup whose zero followed another's takes that note off (Verify Vera on #630).
    setup.findings.retain(|f| {
        use model::SetupFinding::{ChangedStockGone, StockCaughtUp, ZeroFollowed, ZeroWentWithStock};
        !matches!(f, ZeroFollowed { .. } | StockCaughtUp { .. } | ZeroWentWithStock { .. } | ChangedStockGone)
    });
    if setup == s.doc.manufacture.setups[i] {
        // A plate or soft jaws an earlier save couldn't make are made now, and one a person moved
        // goes back where the setup has it.
        let before = s.doc.clone();
        super::manufacture_fixture_piece::settle(CMD, s, &setup.id, Some(&setup.workholding))?;
        super::manufacture_stock_piece::settle(s, &setup.id, Some(&setup));
        if setup == s.doc.manufacture.setups[i] && before.occurrences == s.doc.occurrences {
            return Err(bad(CMD, "nothing to change: give at least one field that differs"));
        }
        super::manufacture_piece_names::follow(s, &called);
        let saved = SetupUpdated {
            setup: setup.id,
            offset_changed: said,
            followed: Vec::new(),
            feeds_filled: Default::default(),
            feeds_kept: Default::default(),
            not_in_design: Vec::new(),
        };
        return serde_json::to_value(saved).map_err(|e| bad(CMD, e.to_string()));
    }
    if let Some(m) = &setup.machine {
        super::manufacture_machines::ensure(CMD, s, m)?;
    }
    let old = &s.doc.manufacture.setups[i];
    // The common material the same words name, picked by itself as the form opened, is no new one.
    let same = old.material.is_none()
        && setup.material_text == old.material_text
        && setup.material_text.as_deref().and_then(|t| solidcraft_cam_library::common::common().matching(t)).map(|m| m.id.as_str())
            == setup.material.as_deref();
    let new_material = !same && (&setup.material, &setup.material_text) != (&old.material, &old.material_text);
    let reads = new_material || setup.machine != old.machine;
    let (feeds_filled, feeds_kept) = match feeds_folder.filter(|_| reads) {
        Some(folder) => super::manufacture_feeds::after_material(&mut setup, &folder, look, new_material, &s.doc.manufacture),
        None => Default::default(),
    };
    let id = setup.id.clone();
    let moved = setup.wcs.origin != s.doc.manufacture.setups[i].wcs.origin;
    let before = std::mem::replace(&mut manufacture(s).setups[i], setup);
    manufacture(s).setup_renamed(&id, &before.name);
    // The same op on another machine keeps the same op number.
    if let Some((op, number)) = s.doc.manufacture.setup(&id).map(|x| (x.op_id().to_string(), x.op_number)).filter(|(_, n)| *n != before.op_number) {
        for x in manufacture(s).setups.iter_mut().filter(|x| x.op_id() == op && x.op_number == before.op_number) {
            x.op_number = number;
        }
    }
    let followed = if moved { follow_zero(CMD, s, i)? } else { Vec::new() };
    super::manufacture_next_part::tenons_follow(s, i);
    super::manufacture_fixture_piece::settle(CMD, s, &id, Some(&before.workholding))?;
    super::manufacture_stock_piece::settle(s, &id, Some(&before));
    let not_in_design = super::manufacture_fixture_piece::not_in_design(s, &id, Some(&before.workholding));
    for f in followed.iter().filter(|f| f.why.is_none()) {
        let has = s.doc.manufacture.setup(&f.setup).map(|x| x.workholding.clone()).unwrap_or_default();
        super::manufacture_fixture_piece::settle(CMD, s, &f.setup, Some(&has))?;
        // Its zero moved, and the stock with it.
        let now = s.doc.manufacture.setup(&f.setup).cloned();
        super::manufacture_stock_piece::settle(s, &f.setup, now.as_ref());
    }
    super::manufacture_piece_names::follow(s, &called);
    serde_json::to_value(SetupUpdated { setup: id, offset_changed: said, followed, feeds_filled, feeds_kept, not_in_design })
        .map_err(|e| bad(CMD, e.to_string()))
}

/// The later setups whose zero was taken from setup `from`'s (or from one that followed it), solved
/// again and moved there in this same step, each with its operations and table fixtures staying
/// where they were on the part (George, 2026-12-21: "i would like it to follow"). A setup whose
/// picks no longer give a point stays where it was, named with why, and reports as moved.
pub(super) fn follow_zero(cmd: &str, s: &mut Session, from: usize) -> Result<Vec<FollowedZero>> {
    let mut moved: Vec<String> = s.doc.manufacture.setups.get(from).map(|f| f.id.clone()).into_iter().collect();
    let mut out = Vec::new();
    for j in from + 1..s.doc.manufacture.setups.len() {
        let Some(setup) = s.doc.manufacture.setups.get(j) else { break };
        let Some(picks) = setup.zero_from.clone() else { continue };
        if !super::manufacture_zero::setups_named(&picks).iter().any(|n| moved.iter().any(|m| m == n)) {
            continue;
        }
        let mut next = setup.clone();
        match solve_picks(cmd, s, &next, &picks) {
            Ok(point) => {
                let at = to_wcs(&next.wcs, point);
                let by = (0..3).map(|k| at[k] * at[k]).sum::<f64>().sqrt();
                if by <= model::zero::ZERO_MOVED_TOL {
                    continue;
                }
                let old = next.wcs.clone();
                move_zero(&mut next, at);
                // What can not be carried is a finding on the follower, never a refusal of the
                // edit that moved the first zero (Verify Vera on #630).
                if let Err(why) = mfg::check_wcs(&mut next.wcs).and_then(|()| next.follow_moved_zero(&old)) {
                    out.push(FollowedZero { setup: next.id.clone(), by: 0.0, why: Some(why) });
                    continue;
                }
                let from = followed_words(&s.doc.manufacture.setups, &picks, &moved);
                next.findings.retain(|f| !matches!(f, model::SetupFinding::ZeroFollowed { .. }));
                next.findings.push(model::SetupFinding::ZeroFollowed { from, by });
                moved.push(next.id.clone());
                out.push(FollowedZero { setup: next.id.clone(), by, why: None });
                manufacture(s).setups[j] = next;
            }
            Err(why) => out.push(FollowedZero { setup: next.id.clone(), by: 0.0, why: Some(why) }),
        }
    }
    Ok(out)
}

/// The setup `cam.setup.update` would leave, and where it is: read-only, so the setup form can
/// draw it before it is saved.
fn updated_setup(cmd: &str, s: &Session, r: SetupUpdateParams) -> Result<(usize, Setup, Option<WorkOffset>)> {
    let i = setup_index(cmd, s, &r.setup)?;
    let mut setup = s.doc.manufacture.setups[i].clone();
    let before = setup.clone();
    if let Some(name) = &r.name {
        setup.name = check_name(cmd, name)?;
    }
    if let Some(op) = r.op_number {
        setup.op_number = (op != 0).then_some(op);
    }
    if let Some(m) = &r.machine {
        if m.is_empty() {
            setup.machine = None;
        } else {
            check_machine(cmd, s, m)?;
            // One program of an op for each machine: a second would post over the first.
            let theirs = |x: &&Setup| x.id != setup.id && x.machine.as_ref() == Some(m);
            if setup.machine.as_ref() != Some(m) && model::copies::versions(&s.doc.manufacture.setups, &before).any(|x| theirs(&x)) {
                return Err(bad(cmd, format!("{:?} is on that machine already", setup.name)));
            }
            setup.machine = Some(m.clone());
        }
    }
    if let Some(m) = r.material {
        setup.material = (!m.is_empty()).then_some(m);
    }
    if let Some(t) = r.material_text {
        setup.material_text = (!t.is_empty()).then_some(t);
    }
    mfg::check_setup_material(&setup).map_err(|e| bad(cmd, e))?;
    let old_wcs = setup.wcs.clone();
    setup.wcs = wcs_from(cmd, r.wcs.as_ref(), setup.wcs)?;
    if (old_wcs.x_axis, old_wcs.z_axis, old_wcs.origin) != (setup.wcs.x_axis, setup.wcs.z_axis, setup.wcs.origin)
        && r.stock.is_none()
        && r.stock_around.is_none()
        && r.stock_fixed.is_none()
    {
        // The part turned in the machine: the stock stays where it is in the design.
        let turned = stock_in(cmd, &old_wcs, &setup.wcs, setup.typed_stock())?;
        setup.change_stock(model::StockChange::Turned(turned));
    }
    let known = body_names(s)?;
    if let Some(b) = r.part_bodies {
        check_bodies(cmd, "part_bodies", &b, &known)?;
        setup.part_bodies = b;
    }
    if let Some(b) = r.fixture_bodies {
        check_bodies(cmd, "fixture_bodies", &b, &known)?;
        setup.fixture_bodies = b;
    }
    if let Some((stock, rule)) =
        stock_from(cmd, s, (&setup.wcs, &setup.part_bodies, Some(&setup.id)), r.stock.as_ref(), r.stock_around, r.stock_fixed)?
    {
        // The changed stock given back as it is leaves the size typed under it, and its rule.
        let as_it_is = setup.stock_typed.is_some() && !stock.is_typed() && stock.bodies() == setup.stock.bodies();
        setup.change_stock(model::StockChange::Given(stock));
        if !as_it_is {
            setup.stock_rule = rule;
        }
    }
    let (stands, mut typed) = (setup.stock.clone(), setup.typed_stock().clone());
    place_origin(cmd, s, r.wcs.as_ref(), (&mut setup.wcs, &stands, &mut typed, &setup.part_bodies))?;
    *setup.typed_stock_mut() = typed;
    super::manufacture_next_part::keep_tenon(&s.doc.manufacture.setups, &mut setup, &before);
    // The operations stay where they were on the part: their heights follow a moved zero, and a
    // turn is refused while there are any.
    setup.follow_moved_zero(&before.wcs).map_err(|e| bad(cmd, e))?;
    let mut was = None;
    match r.workholding {
        Some(v) => {
            setup.workholding = read_workholding(cmd, s, v, &setup.stock)?;
            // What its soft jaws were set to stays until the setup is saved.
            super::manufacture_soft_jaws::keep_set_to(&mut setup.workholding, &before.workholding);
            // Another vise holding the stock, or the holding vise given another offset: the
            // setup runs in that offset. Left alone otherwise, so a typed offset stays (and is
            // said, not red, when it differs).
            let holder = |w: &[model::FixtureUse]| model::holding_use(w).map(|u| (u.use_id().to_string(), u.offset));
            if holder(&setup.workholding) != holder(&before.workholding) {
                was = setup.follow_holding_offset();
            }
        }
        // A new stock is checked against the workholding the setup has.
        None => mfg::check_workholding(&setup.workholding, &setup.stock).map_err(|e| bad(cmd, e))?,
    }
    place_zero_picks(cmd, s, r.wcs.as_ref(), &mut setup, Some(&before.wcs))?;
    run_in(cmd, &mut setup, r.run_on.as_deref(), r.run_order)?;
    // A typed place is for the zero this call leaves, so it goes in after any zero move.
    match offset_place(cmd, r.offset_place.as_ref())? {
        Some(place) => {
            setup.offset_place = place;
            super::manufacture_on_machine::settle(s, &mut setup, None);
        }
        None => super::manufacture_on_machine::settle(s, &mut setup, Some(&before)),
    }
    if let Some(avoid) = fixture_avoid(cmd, r.fixture_avoid.as_ref())? {
        setup.fixture_avoid = avoid;
    }
    setup.clear_settled_findings();
    // The vises it also runs in, checked against the workholding as it now is (Verify Vera, #616):
    // one turned or set up another way is left out of the runs and named, never refused.
    mfg::refresh_run_findings(&mut setup);
    Ok((i, setup, was))
}

/// The other vises `setup` cuts the same part in, and their order; left out, each stays. They are
/// set up as the vise holding the stock now is. One the setup does not have is refused; one that
/// can't hold the part so is left out of the runs and named (`refresh_run_findings`).
fn run_in(cmd: &str, setup: &mut Setup, on: Option<&[String]>, order: Option<model::RunOrder>) -> Result<()> {
    if let Some(ids) = on {
        let mut runs: Vec<model::RunOn> = Vec::new();
        for id in ids {
            if !setup.workholding.iter().any(|u| u.use_id() == id) {
                return Err(bad(cmd, format!("`run_on`: the setup has no vise {id:?}")));
            }
            if runs.iter().any(|r| &r.use_id == id) {
                continue;
            }
            let kept = setup.run_on.iter().find(|r| &r.use_id == id).and_then(|r| r.offset_place.clone());
            runs.push(model::RunOn { use_id: id.clone(), offset_place: kept });
        }
        // The one holding the stock always runs.
        let holder = model::holding_use(&setup.workholding).map(|u| u.use_id().to_string());
        runs.retain(|r| Some(&r.use_id) != holder.as_ref());
        setup.run_on = runs;
    }
    if let Some(order) = order {
        setup.run_order = order;
    }
    setup.hold_alike();
    Ok(())
}

/// The work offset place `p` asks for: `None` when left out, `Some(None)` to clear it, else a
/// typed place within its limits.
/// Typed fixture avoid distances: `None` when not given, `Some(None)` when cleared.
fn fixture_avoid(cmd: &str, p: Option<&FixtureAvoidParams>) -> Result<Option<Option<model::FixtureAvoid>>> {
    let Some(p) = p else { return Ok(None) };
    let avoid = p.set.map(|d| model::FixtureAvoid { radial: d.radial, axial: d.axial });
    mfg::check_fixture_avoid("fixture_avoid.set", avoid.as_ref()).map_err(|e| bad(cmd, e))?;
    Ok(Some(avoid))
}

fn own_model(p: OwnModelParams) -> Option<model::OwnModel> {
    p.set.map(|m| model::OwnModel { bodies: m.bodies, in_place: m.in_place })
}

/// The bodies `op` names as its own model, in setup `si`: solid ones of the design, no fixture and no
/// stock of the setup.
fn check_model(cmd: &str, s: &Session, si: usize, op: &model::Operation) -> Result<()> {
    let Some(own) = &op.model else { return Ok(()) };
    let st = s.world_state()?;
    super::manufacture_own_model::check(&st, &s.doc.manufacture.setups[si], op).map_err(|e| bad(cmd, e))?;
    let held = super::manufacture_fixture_piece::fixture_piece_bodies(s);
    let fixture = own.bodies.iter().find(|n| held.contains(*n));
    fixture.map_or(Ok(()), |n| Err(bad(cmd, format!("`model.bodies`: {n} is a fixture or the stock of a setup"))))
}

fn offset_place(cmd: &str, p: Option<&OffsetPlaceParams>) -> Result<Option<Option<model::OffsetPlace>>> {
    let Some(p) = p else { return Ok(None) };
    let place = match (p.at, &p.fixture, p.mount) {
        // `at` is worked out by `settle`, once the setup stands as this call leaves it.
        (None, Some(use_id), Some(mount)) => model::OffsetPlace { at: mount, from: model::OffsetFrom::Fixture { use_id: use_id.clone(), mount } },
        (Some(at), None, None) => model::OffsetPlace { at, from: model::OffsetFrom::Typed },
        (None, None, None) => return Ok(Some(None)),
        _ => return Err(bad(cmd, "`offset_place` takes either `at`, or `fixture` and `mount`")),
    };
    mfg::check_offset_place(Some(&place)).map_err(|e| bad(cmd, format!("`offset_place.at`: {e}")))?;
    Ok(Some(Some(place)))
}

fn setup_refit_stock(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.refit_stock";
    let r: SetupRef = crate::schema::read(CMD, p)?;
    let i = setup_index(CMD, s, &r.setup)?;
    let setup = &s.doc.manufacture.setups[i];
    let st = s.world_state()?;
    let Some(fitted) = super::manufacture_stock_follow::refitted(CMD, s, &st, None, setup)? else {
        return Err(bad(CMD, "the stock already fits the part"));
    };
    let id = fitted.id.clone();
    let mut fitted = vec![(i, fitted)];
    let later = super::manufacture_stock_follow::later_setups(&st, &s.doc.manufacture.setups, &fitted);
    fitted.extend(later);
    let m = manufacture(s);
    for (i, setup) in fitted {
        m.setups[i] = setup;
    }
    Ok(json!({ "setup": id }))
}

fn setup_stock_as_typed(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.stock_as_typed";
    let r: SetupRef = crate::schema::read(CMD, p)?;
    let i = setup_index(CMD, s, &r.setup)?;
    let id = s.doc.manufacture.setups[i].id.clone();
    if !super::manufacture_stock_piece::as_typed(s, i)? {
        return Err(bad(CMD, "the stock isn't changed in Design"));
    }
    Ok(json!({ "setup": id }))
}

fn setup_fixture_in_design(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.fixture_in_design";
    let r: SetupFixtureRef = crate::schema::read(CMD, p)?;
    let i = setup_index(CMD, s, &r.setup)?;
    let setup = s.doc.manufacture.setups[i].id.clone();
    let called = super::manufacture_piece_names::of(&s.doc.manufacture);
    let component = super::manufacture_fixture_piece::open_in_design(CMD, s, &setup, &r.fixture)?;
    super::manufacture_piece_names::follow(s, &called);
    serde_json::to_value(SetupFixtureInDesign { setup, component }).map_err(|e| bad(CMD, e.to_string()))
}

fn setup_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.setup.delete";
    let r: SetupRef = crate::schema::read(CMD, p)?;
    let i = setup_index(CMD, s, &r.setup)?;
    // The same op on another machine takes its place for the setups after it.
    let instead = super::manufacture_machine_copy::go_on_from_another(s, &r.setup);
    if let Some(user) = s.doc.manufacture.setups.iter().find(|x| matches!(&x.stock, Stock::FromSetup { setup, .. } if *setup == r.setup)) {
        return Err(bad(CMD, format!("setup {:?} takes its stock from this one: change its stock first", user.name)));
    }
    let m = manufacture(s);
    let gone = m.setups.remove(i);
    m.nc_programs.retain(|p| p.setup != gone.id);
    // A setup whose stock it made keeps its own box and tenon; only the link goes.
    for x in m.setups.iter_mut().filter(|x| x.made_by.as_deref() == Some(gone.id.as_str())) {
        x.made_by = None;
    }
    super::manufacture_fixture_piece::take_out(s, &gone.workholding);
    if let Some(piece) = &gone.stock_piece
        && !super::manufacture_stock_piece::hand_over(s, &gone, piece)
    {
        super::manufacture_stock_piece::take_out(s, piece);
    }
    let mut out = json!({ "deleted": gone.id });
    if let (Some(to), Some(o)) = (instead, out.as_object_mut()) {
        o.insert("now_from".into(), to.into());
    }
    Ok(out)
}

fn read_kind(cmd: &str, v: &Value) -> Result<OperationKind> {
    serde_json::from_value(command_kind(v)).map_err(|e| bad(cmd, format!("`kind`: {e}")))
}

/// An operation kind given in a command, with what a command means by a field it leaves out
/// where that differs from an old file's: a 2D chamfer's `past_model` is true (Verify Vera on
/// #661), so a scripted or MCP chamfer on a modelled edge cuts its Width past the model as the
/// form's does. Only a file saved before 2026-12-22 reads it false.
fn command_kind(v: &Value) -> Value {
    let mut v = v.clone();
    let strategy = match v.get("strategy") {
        Some(Value::Object(_)) => v.get_mut("strategy"),
        _ => Some(&mut v),
    };
    if let Some(Value::Object(o)) = strategy
        && o.get("strategy").and_then(Value::as_str) == Some("chamfer2d")
    {
        o.entry("past_model").or_insert(Value::Bool(true));
    }
    v
}

/// The kind a new operation is given in a command, with what the form starts a new one with where
/// the command leaves it out: a 3D Adaptive cuts only the stock left (`rest`: George's rule of
/// 2026-12-06, for 3D only; a scripted one roughed stock that was already gone, 2026-12-23), and a
/// Parallel, a Steep and Shallow or a 3D Adaptive passes over holes not drilled yet. A saved file, and a command
/// that changes an operation, read them off (Verify Vera, 2026-12-23).
fn new_kind(v: &Value) -> Value {
    let mut v = v.clone();
    let strategy = match v.get("strategy") {
        Some(Value::Object(_)) => v.get_mut("strategy"),
        _ => Some(&mut v),
    };
    if let Some(Value::Object(o)) = strategy {
        let on: &[&str] = match o.get("strategy").and_then(Value::as_str) {
            Some("adaptive3d") => &["rest", "cover_undrilled"],
            Some("parallel3d" | "steep_shallow3d") => &["cover_undrilled"],
            _ => return v,
        };
        for field in on {
            o.entry(*field).or_insert(Value::Bool(true));
        }
    }
    v
}

fn read_compensation(cmd: &str, v: &Value) -> Result<Compensation> {
    serde_json::from_value(v.clone()).map_err(|_| bad(cmd, "`compensation` must be computer, wear, inverse_wear or control"))
}

fn read_coolant(cmd: &str, v: &Value) -> Result<Coolant> {
    serde_json::from_value(v.clone()).map_err(|_| bad(cmd, "`coolant` must be off, flood, mist, through_tool, air or air_through_tool"))
}

/// A short name for what an operation does, for default operation names.
pub(crate) fn strategy_name(kind: &OperationKind) -> &'static str {
    use model::{MultiAxisStrategy as M, Strategy as S};
    let s = match kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => s,
        OperationKind::MultiAxis(M::Swarf { .. }) => return "Swarf",
        OperationKind::MultiAxis(M::MultiAxisContour { .. }) => return "Multi-Axis Contour",
        OperationKind::MultiAxis(M::Flow { .. }) => return "Flow",
        OperationKind::MultiAxis(M::Locked(_)) => return "Imported",
    };
    match s {
        S::Face { .. } => "Face",
        S::Contour2d { .. } => "2D Contour",
        S::Pocket2d { .. } => "2D Pocket",
        S::Adaptive2d { .. } => "2D Adaptive",
        S::Slot { .. } => "Slot",
        S::Chamfer2d { .. } => "2D Chamfer",
        S::Drill { .. } => "Drill",
        S::ThreadMill { .. } => "Thread Mill",
        S::Bore { .. } => "Bore",
        S::Trace { .. } => "Trace",
        S::Adaptive3d { .. } => "Adaptive Clearing",
        S::Parallel3d { .. } => "Parallel",
        S::Flow3d { .. } => "Flow",
        S::Blend3d { .. } => "Blend",
        S::Scallop3d { .. } => "Scallop",
        S::Pencil3d { .. } => "Pencil",
        S::Contour3d { .. } => "Contour",
        S::SteepShallow3d { .. } => "Steep and Shallow",
        S::Engrave(_) => "Engrave",
        S::Probe(p) if p.update == ProbeUpdate::WorkOffset => "Probe",
        S::Probe(_) => "Probe Geometry",
        S::Scribe { .. } => "Scribe",
        S::DovetailFlanks { .. } => "Dovetail Flanks",
        S::Locked(_) => "Imported",
        S::ManualNc(_) => "Manual NC",
    }
}

/// Speeds and feeds from a tool's preset; zero when the tool has none, for the caller to fill in.
fn preset_values(cmd: &str, tool: &Tool, preset: Option<usize>, setup: Option<&Setup>) -> Result<(Option<usize>, f64, f64, f64, Coolant)> {
    match preset {
        Some(i) => {
            let p = tool.presets.get(i).ok_or_else(|| bad(cmd, format!("tool {:?} has no preset {i}", tool.id)))?;
            Ok((Some(i), p.spindle_rpm, p.cutting_feed, p.plunge_feed, p.coolant))
        }
        None => match super::manufacture_feeds::starting_preset(tool, setup).and_then(|i| Some((i, tool.presets.get(i)?))) {
            Some((i, p)) => Ok((Some(i), p.spindle_rpm, p.cutting_feed, p.plunge_feed, p.coolant)),
            None => Ok((None, 0.0, 0.0, 0.0, tool.coolant)),
        },
    }
}

fn operation_create(s: &mut Session, p: &Value) -> Result<Value> {
    create_operation("cam.operation.create", s, p)
}

/// The one-click operation types: each is `cam.operation.create` with its strategy filled in, so
/// the ribbon has a button (and a keyboard shortcut) per type. `(command, strategy tag, label)`.
pub const OPERATION_TYPES: &[(&str, &str, &str)] = &[
    ("cam.operation.face", "face", "Face"),
    ("cam.operation.contour", "contour2d", "2D Contour"),
    ("cam.operation.pocket", "pocket2d", "2D Pocket"),
    ("cam.operation.adaptive", "adaptive2d", "2D Adaptive"),
    ("cam.operation.slot", "slot", "Slot"),
    ("cam.operation.chamfer", "chamfer2d", "2D Chamfer"),
    ("cam.operation.drill", "drill", "Drill"),
    ("cam.operation.thread_mill", "thread_mill", "Thread Mill"),
    ("cam.operation.bore", "bore", "Bore"),
    ("cam.operation.trace", "trace", "Trace"),
    ("cam.operation.probe", "probe", "Probe"),
    ("cam.operation.probe_geometry", "probe", "Probe Geometry"),
    ("cam.operation.engrave", "engrave", "Engrave"),
    ("cam.operation.adaptive3d", "adaptive3d", "3D Adaptive"),
    ("cam.operation.parallel", "parallel3d", "Parallel"),
    ("cam.operation.steep_shallow", "steep_shallow3d", "Steep and Shallow"),
    ("cam.operation.flow", "flow3d", "Flow"),
    ("cam.operation.blend", "blend3d", "Blend"),
    // A stop, dwell, note, typed lines or tool break check: no tool (plan "Manual NC finish").
    ("cam.operation.manual_nc", "manual_nc", "Manual NC"),
];

/// `cam.operation.<type>`: `kind` names this type's strategy (its `strategy` tag may be left
/// out, and `kind` defaults to 3-axis); another strategy is refused.
fn typed_operation(cmd: &'static str, s: &mut Session, p: &Value) -> Result<Value> {
    let tag = OPERATION_TYPES.iter().find(|(id, _, _)| *id == cmd).map(|(_, tag, _)| *tag).ok_or_else(|| bad(cmd, "unknown operation type"))?;
    let mut p = p.clone();
    let Some(kind) = p.get_mut("kind").and_then(Value::as_object_mut) else {
        return Err(bad(cmd, "`kind`: the operation's settings, for example {\"passes\": {...}}"));
    };
    let axes = kind.entry("kind").or_insert_with(|| json!("three_axis")).clone();
    let strategy = match axes.as_str() {
        Some("three_axis") => kind,
        Some("positional") => {
            kind.get_mut("strategy").and_then(Value::as_object_mut).ok_or_else(|| bad(cmd, "`kind.strategy`: the 3+2 operation's settings"))?
        }
        _ => return Err(bad(cmd, "`kind` must be three_axis or positional for this toolpath type")),
    };
    match strategy.get("strategy") {
        None => {
            strategy.insert("strategy".into(), json!(tag));
        }
        Some(t) if t == tag => {}
        Some(t) => return Err(bad(cmd, format!("`kind` is a {t} operation: use cam.operation.create or this type's own command"))),
    }
    // Probe Geometry measures a size: with nothing said it only checks it.
    if cmd == "cam.operation.probe_geometry" {
        strategy.entry("update").or_insert_with(|| json!({"set": "check_size", "tolerance": DEFAULT_SIZE_TOLERANCE}));
    }
    create_operation(cmd, s, &p)
}

macro_rules! typed_operations {
    ($( $id:literal, $label:literal, $icon:literal, $handler:ident; )*) => {
        $(fn $handler(s: &mut Session, p: &Value) -> Result<Value> {
            typed_operation($id, s, p)
        })*
        /// One command per [`OPERATION_TYPES`] row.
        pub static TYPED_OPERATIONS: &[CommandSpec] = &[$(
            CommandSpec::new($id, $label, crate::checked!($id, $handler))
                .icon($icon)
                .contract(&OP_CREATE)
                .output(output_schema_for::<OperationId>)
                .params("as cam.operation.create with kind's strategy filled in: setup: id; tool: tool id; kind: this type's settings (3-axis unless kind says positional); name?; preset?; spindle_rpm?; cutting_feed?; plunge_feed?; coolant?; compensation?; before? → operation: id"),
        )*];
    };
}
typed_operations! {
    "cam.operation.face", "Face", "cam_face", operation_face;
    "cam.operation.contour", "2D Contour", "cam_contour", operation_contour;
    "cam.operation.pocket", "2D Pocket", "cam_pocket", operation_pocket;
    "cam.operation.slot", "Slot", "cam_slot", operation_slot;
    "cam.operation.chamfer", "2D Chamfer", "cam_chamfer", operation_chamfer;
    "cam.operation.drill", "Drill", "cam_drill", operation_drill;
    "cam.operation.engrave", "Engrave", "cam_engrave", operation_engrave;
    "cam.operation.adaptive", "2D Adaptive", "cam_adaptive", operation_adaptive;
    "cam.operation.thread_mill", "Thread Mill", "cam_thread_mill", operation_thread_mill;
    "cam.operation.bore", "Bore", "cam_bore", operation_bore;
    "cam.operation.trace", "Trace", "cam_trace", operation_trace;
    "cam.operation.probe", "Probe", "cam_probe", operation_probe;
    "cam.operation.probe_geometry", "Probe Geometry", "cam_probe_geometry", operation_probe_geometry;
    "cam.operation.adaptive3d", "3D Adaptive", "cam_adaptive_3d", operation_adaptive3d;
    "cam.operation.parallel", "Parallel", "cam_parallel", operation_parallel;
    "cam.operation.steep_shallow", "Steep and Shallow", "cam_steep_shallow", operation_steep_shallow;
    "cam.operation.flow", "Flow", "cam_flow", operation_flow;
    "cam.operation.blend", "Blend", "cam_blend", operation_blend;
    "cam.operation.manual_nc", "Manual NC", "cam_manual_nc", operation_manual_nc;
}

fn create_operation(cmd: &'static str, s: &mut Session, p: &Value) -> Result<Value> {
    let r: OperationCreateParams = crate::schema::read(cmd, p)?;
    let si = setup_index(cmd, s, &r.setup)?;
    if s.doc.manufacture.setups[si].operations.len() >= mfg::MAX_OPERATIONS {
        return Err(bad(cmd, "too many toolpaths in this setup"));
    }
    let kind = read_kind(cmd, &new_kind(&r.kind))?;
    // A Manual NC entry has no tool, speeds, feeds or coolant (plan "Manual NC"); `check_operation`
    // refuses any given to it by name.
    let manual = matches!(
        &kind,
        OperationKind::ThreeAxis(model::Strategy::ManualNc(_)) | OperationKind::Positional { strategy: model::Strategy::ManualNc(_), .. }
    );
    let tool = if manual && r.tool.trim().is_empty() {
        None
    } else {
        Some(s.doc.manufacture.tool(&r.tool).ok_or_else(|| bad(cmd, format!("no tool {:?} in the program: add it with cam.tools.add", r.tool)))?)
    };
    let (preset, rpm, feed, plunge, coolant) = match tool {
        Some(tool) => preset_values(cmd, tool, r.preset, s.doc.manufacture.setup(&r.setup))?,
        None => (None, 0.0, 0.0, 0.0, Coolant::Off),
    };
    let n = s.doc.manufacture.setups.iter().map(|x| x.operations.len()).sum::<usize>() + 1;
    let name = match &r.name {
        Some(name) => check_name(cmd, name)?,
        None => format!("{} {n}", strategy_name(&kind)),
    };
    let at = match &r.before {
        Some(b) => s.doc.manufacture.setups[si]
            .operations
            .iter()
            .position(|o| o.id == *b)
            .ok_or_else(|| bad(cmd, format!("`before`: no operation {b:?} in this setup")))?,
        None => s.doc.manufacture.setups[si].operations.len(),
    };
    // A speed or feed typed in makes the operation's own values the ones that count: a strategy
    // reads the preset's instead whenever the operation names one.
    let own = r.spindle_rpm.is_some() || r.cutting_feed.is_some() || r.plunge_feed.is_some() || r.coolant.is_some();
    let mut op = Operation {
        id: String::new(),
        name,
        tool: r.tool,
        preset: if own { None } else { preset },
        spindle_rpm: r.spindle_rpm.unwrap_or(rpm),
        cutting_feed: r.cutting_feed.unwrap_or(feed),
        plunge_feed: r.plunge_feed.unwrap_or(plunge),
        coolant: match &r.coolant {
            Some(v) => read_coolant(cmd, v)?,
            None => coolant,
        },
        compensation: r.compensation.as_ref().map(|v| read_compensation(cmd, v)).transpose()?.unwrap_or_default(),
        kind,
        suppressed: false,
        edits: Vec::new(),
        feeds_source: Default::default(),
        feeds_filled: Vec::new(),
        imported: None,
        copy_of: None,
        fixture_avoid: fixture_avoid(cmd, r.fixture_avoid.as_ref())?.flatten(),
        fixtures_ignored: r.fixtures_ignored,
        model: r.model.and_then(own_model),
        speed_up_light_cuts: r.speed_up_light_cuts.unwrap_or(true),
        pasted: None,
        both_ways: r.both_ways.unwrap_or(false),
        free_feed: r.free_feed.filter(|f| *f != 0.0),
        note: r.note.as_deref().map_or_else(String::new, |n| n.trim().to_string()),
        formulas: given_formulas(&s.doc, r.formulas),
        auto: r.auto,
        same_size: r.same_size.map(given_same_size),
    };
    if let (Some(folder), Some(_)) = (&r.feeds_folder, tool) {
        let typed = [r.spindle_rpm.is_some(), r.cutting_feed.is_some(), r.plunge_feed.is_some()];
        let mut fields = super::manufacture_feeds::untyped_of_new(typed, r.preset.is_some(), &r.fill);
        let look = super::manufacture_feeds::Look::of(r.feeds_folder_away, r.feeds_folder_as_read);
        let shop = super::manufacture_feeds::Shop::to_fill(folder, look, &mut fields, typed, true);
        super::manufacture_feeds::fill(&mut op, &fields, r.coolant.is_some(), &shop, &s.doc.manufacture, &s.doc.manufacture.setups[si]);
    }
    mfg::check_operation(&mut op).map_err(|e| bad(cmd, e))?;
    check_model(cmd, s, si, &op)?;
    if let Some(tool) = tool {
        mfg::check_operation_tool(&op, tool).map_err(|e| bad(cmd, e))?;
    }
    let leaving = left_for(cmd, s, si, at, &r.leave_on)?;
    op.id = new_id(s, "op")?;
    let id = op.id.clone();
    let m = manufacture(s);
    let into = m.setups[si].id.clone();
    m.keep_posted_toolpaths(&into);
    let setup = &mut m.setups[si];
    leaving.into_iter().for_each(|(i, o)| setup.operations[i] = o);
    setup.operations.insert(at, op);
    Ok(json!({ "operation": id }))
}

fn find_operation(cmd: &str, s: &Session, id: &str) -> Result<(usize, usize)> {
    s.doc.manufacture.find_operation(id).ok_or_else(|| bad(cmd, format!("no operation {id:?}")))
}

/// The operations before place `at` of setup `si` as `asked` has them leave stock, each with its
/// place: all of them checked before any is changed. A hand-edited one is refused: its moves are
/// not made from its values alone.
fn left_for(cmd: &'static str, s: &Session, si: usize, at: usize, asked: &[LeaveOn]) -> Result<Vec<(usize, Operation)>> {
    let mut out: Vec<(usize, Operation)> = Vec::new();
    for a in asked {
        let no = |why: &str| bad(cmd, format!("`leave_on`: operation {:?} {why}", a.operation));
        let found = s.doc.manufacture.setups[si].operations.iter().take(at).enumerate().find(|(_, o)| o.id == a.operation);
        let (i, mut op) = found.map(|(i, o)| (i, o.clone())).ok_or_else(|| no("is not before this one in its setup"))?;
        if out.iter().any(|(k, _)| *k == i) {
            return Err(no("is named twice"));
        }
        if !op.edits.is_empty() {
            return Err(no("was edited by hand"));
        }
        let (passes, pocket) = match &mut op.kind {
            OperationKind::ThreeAxis(model::Strategy::Contour2d { passes, .. })
            | OperationKind::Positional { strategy: model::Strategy::Contour2d { passes, .. }, .. } => (passes, false),
            OperationKind::ThreeAxis(model::Strategy::Pocket2d { passes, .. })
            | OperationKind::Positional { strategy: model::Strategy::Pocket2d { passes, .. }, .. } => (passes, true),
            _ => return Err(no("is neither a 2D contour nor a 2D pocket")),
        };
        if a.floors.is_some() && !pocket {
            return Err(no("cuts no floor"));
        }
        if a.walls.into_iter().chain(a.floors).any(|v| !v.is_finite() || v < 0.0) {
            return Err(no("can only leave 0 or more"));
        }
        passes.radial_stock_to_leave = a.walls.unwrap_or(passes.radial_stock_to_leave);
        passes.axial_stock_to_leave = a.floors.unwrap_or(passes.axial_stock_to_leave);
        mfg::check_operation(&mut op).map_err(|e| no(&e.to_string()))?;
        out.push((i, op));
    }
    Ok(out)
}

/// The sizes a command gave, as a toolpath keeps them; the check of the toolpath drops an empty list.
fn given_same_size(given: crate::schema::manufacture::SameSizeParam) -> model::SameSize {
    model::SameSize { sizes: given.sizes, left_out: given.left_out }
}

/// The math a command gave, as a toolpath keeps it.
fn given_formulas(doc: &solidcraft_doc::Document, given: Vec<crate::schema::manufacture::FieldFormulaParam>) -> Vec<model::FieldFormula> {
    let unit = solidcraft_doc::expr::length_unit_or_mm(&doc.units);
    let one = |f: crate::schema::manufacture::FieldFormulaParam| model::FieldFormula {
        field: f.field,
        text: f.text,
        unit: f.unit.filter(|u| solidcraft_doc::expr::unit_info(u).is_some()).unwrap_or_else(|| unit.to_string()),
    };
    super::manufacture_formulas::kept(doc, given.into_iter().map(one).collect())
}

fn operation_update(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.operation.update";
    let r: OperationUpdateParams = crate::schema::read(CMD, p)?;
    if !r.also.is_empty() {
        return suppress_several(s, p, &r);
    }
    let (si, oi) = find_operation(CMD, s, &r.operation)?;
    let mut op = s.doc.manufacture.setups[si].operations[oi].clone();
    let before = op.clone();
    if let Some(name) = &r.name {
        op.name = check_name(CMD, name)?;
    }
    if let Some(t) = &r.tool {
        let new = s.doc.manufacture.tool(t).ok_or_else(|| bad(CMD, format!("no tool {t:?} in the program")))?;
        if let Some(old) = s.doc.manufacture.tool(&op.tool) {
            op.kind.tool_diameter_changed(old.diameter, new.diameter);
        }
        op.tool = t.clone();
    }
    if let Some(v) = &r.kind {
        op.kind = read_kind(CMD, v)?;
    }
    // A new tool or preset brings its speeds and feeds; values given beside it win. With the
    // shop's table to ask, only a preset named here does: the table fills the rest below.
    let table_fills =
        r.feeds_folder.is_some() && s.doc.manufacture.tool(&op.tool).is_some_and(|t| super::manufacture_feeds::filled_cut(&op.kind, t).is_some());
    if (r.tool.is_some() && !table_fills) || r.preset.is_some() {
        let tool = s.doc.manufacture.tool(&op.tool).ok_or_else(|| bad(CMD, format!("no tool {:?} in the program", op.tool)))?;
        let (preset, rpm, feed, plunge, coolant) = preset_values(CMD, tool, r.preset, s.doc.manufacture.setups.get(si))?;
        if preset.is_some() {
            op.preset = preset;
            op.spindle_rpm = rpm;
            op.cutting_feed = feed;
            op.plunge_feed = plunge;
            op.coolant = coolant;
        }
    }
    if r.spindle_rpm.is_some() || r.cutting_feed.is_some() || r.plunge_feed.is_some() || r.coolant.is_some() {
        op.preset = None;
    }
    if let Some(v) = r.spindle_rpm {
        op.spindle_rpm = v;
    }
    if let Some(v) = r.cutting_feed {
        op.cutting_feed = v;
    }
    if let Some(v) = r.plunge_feed {
        op.plunge_feed = v;
    }
    if let Some(v) = &r.coolant {
        op.coolant = read_coolant(CMD, v)?;
    }
    if let Some(v) = &r.compensation {
        op.compensation = read_compensation(CMD, v)?;
    }
    if let Some(v) = r.suppressed {
        op.suppressed = v;
    }
    if let Some(avoid) = fixture_avoid(CMD, r.fixture_avoid.as_ref())? {
        op.fixture_avoid = avoid;
    }
    if let Some(v) = r.fixtures_ignored {
        op.fixtures_ignored = v;
    }
    let new_model = r.model.is_some();
    if let Some(v) = r.model {
        op.model = own_model(v);
    }
    if let Some(v) = r.speed_up_light_cuts {
        op.speed_up_light_cuts = v;
    }
    if let Some(v) = r.free_feed {
        op.free_feed = Some(v).filter(|f| *f != 0.0);
    }
    if let Some(v) = r.both_ways {
        op.both_ways = v;
    }
    if let Some(v) = &r.note {
        op.note = v.trim().to_string();
    }
    if let Some(v) = r.formulas {
        op.formulas = given_formulas(&s.doc, v);
    }
    if let Some(v) = r.same_size {
        op.same_size = Some(given_same_size(v));
    }
    if r.looked_at {
        op.pasted = None;
    }
    if !r.clear_import_gaps.is_empty() {
        let imported =
            op.imported.as_mut().ok_or_else(|| bad(CMD, "this toolpath was not rebuilt from an imported job, so it has no import gaps"))?;
        for gap in &r.clear_import_gaps {
            let at = imported.gaps.iter().position(|g| g == gap).ok_or_else(|| bad(CMD, format!("the toolpath has no import gap {gap:?}")))?;
            imported.gaps.remove(at);
        }
    }
    super::manufacture_feeds::after_edit(
        &before,
        &mut op,
        &super::manufacture_feeds::EditGave {
            preset: r.preset.is_some(),
            coolant: r.coolant.is_some(),
            kind: r.kind.is_some(),
            speeds: [r.spindle_rpm, r.cutting_feed, r.plunge_feed],
            folder: r.feeds_folder.as_deref(),
            look: super::manufacture_feeds::Look::of(r.feeds_folder_away, r.feeds_folder_as_read),
            fill: &r.fill,
        },
        &s.doc.manufacture,
        &s.doc.manufacture.setups[si],
    );
    match r.auto {
        Some(auto) => op.auto = auto,
        None => op.given_over(&before),
    }
    mfg::check_operation(&mut op).map_err(|e| bad(CMD, e))?;
    if new_model {
        check_model(CMD, s, si, &op)?;
    }
    // A Manual NC entry has no tool to check; `check_operation` refuses one given to it.
    if !mfg::is_manual_nc(&op) {
        let tool = s.doc.manufacture.tool(&op.tool).ok_or_else(|| bad(CMD, format!("no tool {:?} in the program", op.tool)))?;
        mfg::check_operation_tool(&op, tool).map_err(|e| bad(CMD, e))?;
    }
    let id = op.id.clone();
    // Saving an operation again is the programmer's look at it after the setup turned or moved: its
    // own form gives its cut every time, and a call that names only the operation is that look. A
    // tool, a feed or the coolant given alone, as to several at once, is not.
    let looked = r.kind.is_some() || p.as_object().is_some_and(|given| given.len() == 1);
    let flagged = s.doc.manufacture.setups[si]
        .findings
        .iter()
        .any(|f| matches!(f, model::SetupFinding::OperationsNotFollowed { operations, .. } if operations.contains(&id)));
    let leaving = left_for(CMD, s, si, oi, &r.leave_on)?;
    if op == before && !(flagged && looked) && leaving.is_empty() {
        return Err(bad(CMD, "nothing to change: give at least one field that differs"));
    }
    let setup = &mut manufacture(s).setups[si];
    leaving.into_iter().for_each(|(i, o)| setup.operations[i] = o);
    setup.operations[oi] = op;
    super::manufacture_import_compare::takes_over(setup, oi);
    if looked {
        setup.operation_checked(&id);
    }
    Ok(json!({ "operation": id }))
}

/// `also` of a command that acts on several operations at once, no more than a setup can hold.
pub(super) fn check_also(cmd: &str, also: &[String]) -> Result<()> {
    if also.len() >= mfg::MAX_OPERATIONS {
        return Err(bad(cmd, "`also`: too many toolpaths"));
    }
    Ok(())
}

/// `cam.operation.update` with `also`: every one named suppressed, or not, in one step. Nothing
/// else can be given: one operation's tool or cut is not another's.
fn suppress_several(s: &mut Session, p: &Value, r: &OperationUpdateParams) -> Result<Value> {
    const CMD: &str = "cam.operation.update";
    let only = p.as_object().is_some_and(|o| o.keys().all(|k| matches!(k.as_str(), "operation" | "also" | "suppressed")));
    let (Some(suppressed), true) = (r.suppressed, only) else {
        return Err(bad(CMD, "`also` goes with `suppressed` alone"));
    };
    check_also(CMD, &r.also)?;
    let at = std::iter::once(&r.operation).chain(&r.also).map(|id| find_operation(CMD, s, id)).collect::<Result<Vec<_>>>()?;
    if at.iter().all(|&(si, oi)| s.doc.manufacture.setups[si].operations[oi].suppressed == suppressed) {
        return Err(bad(CMD, "nothing to change: give at least one field that differs"));
    }
    let m = manufacture(s);
    for &(si, oi) in &at {
        m.setups[si].operations[oi].suppressed = suppressed;
    }
    for (si, oi) in at {
        super::manufacture_import_compare::takes_over(&mut m.setups[si], oi);
    }
    Ok(json!({ "operation": r.operation }))
}

fn operation_delete(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.operation.delete";
    let r: OperationDeleteParams = crate::schema::read(CMD, p)?;
    check_also(CMD, &r.also)?;
    // Every one is found before any goes, so a wrong id deletes nothing.
    let mut going: Vec<&String> = std::iter::once(&r.operation).chain(&r.also).collect();
    for id in &going {
        find_operation(CMD, s, id)?;
    }
    going.sort();
    going.dedup();
    for id in going {
        let (si, oi) = find_operation(CMD, s, id)?;
        let setup = &mut manufacture(s).setups[si];
        let gone = setup.operations.remove(oi);
        setup.operation_checked(&gone.id);
    }
    Ok(json!({ "deleted": r.operation }))
}

fn operation_duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.operation.duplicate";
    let r: OperationDuplicateParams = crate::schema::read(CMD, p)?;
    let (si, oi) = find_operation(CMD, s, &r.operation)?;
    let setup = &s.doc.manufacture.setups[si];
    if setup.operations.len() >= mfg::MAX_OPERATIONS {
        return Err(bad(CMD, "too many toolpaths in this setup"));
    }
    let mut copy = setup.operations[oi].clone();
    copy.name = copy_name(&copy.name, |name| setup.operations.iter().any(|o| o.name == name));
    copy.id = new_id(s, "op")?;
    // A toolpath more, not this one for another machine.
    copy.copy_of = None;
    correct_no_tool_twice(&mut copy.kind);
    let id = copy.id.clone();
    let m = manufacture(s);
    let into = m.setups[si].id.clone();
    m.keep_posted_toolpaths(&into);
    m.setups[si].operations.insert(oi + 1, copy);
    Ok(json!({ "operation": id }))
}

/// A copied probe that corrects a tool only checks the size: measuring the same cut again would move
/// the tool's offset a second time by the same error (Verify Vera, 2026-12-25).
pub(super) fn correct_no_tool_twice(kind: &mut OperationKind) {
    let (OperationKind::ThreeAxis(strategy) | OperationKind::Positional { strategy, .. }) = kind else { return };
    if let model::Strategy::Probe(probe) = strategy
        && matches!(probe.update, ProbeUpdate::ToolOffset { .. })
    {
        probe.update = ProbeUpdate::CheckSize { tolerance: DEFAULT_SIZE_TOLERANCE };
    }
}

/// A copy's name: the first one's with the next number no other has, as a form numbers its own
/// (`EM .5 Face`, then `EM .5 Face 1`). A name too long to take one keeps as it is.
pub(super) fn copy_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = match name.rsplit_once(' ') {
        Some((base, n)) if n.len() < 4 && n.parse::<u32>().is_ok() && taken(base) => base,
        _ => name,
    };
    (1..=mfg::MAX_OPERATIONS + 1)
        .map(|n| format!("{base} {n}"))
        .find(|name| !taken(name))
        .filter(|name| check_name("cam.operation.duplicate", name).is_ok())
        .unwrap_or_else(|| name.to_string())
}

fn operation_move(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.operation.move";
    let r: OperationMoveParams = crate::schema::read(CMD, p)?;
    let (si, _) = find_operation(CMD, s, &r.operation)?;
    let to = match &r.setup {
        Some(id) => setup_index(CMD, s, id)?,
        None => si,
    };
    check_also(CMD, &r.also)?;
    let mut moving: Vec<&str> = std::iter::once(r.operation.as_str()).chain(r.also.iter().map(String::as_str)).collect();
    for id in &moving {
        find_operation(CMD, s, id)?;
    }
    // In the program's order, each once.
    let order: Vec<&str> = s.doc.manufacture.setups.iter().flat_map(|x| x.operations.iter().map(|o| o.id.as_str())).collect();
    moving.sort_by_key(|id| order.iter().position(|o| o == id));
    moving.dedup();
    if let Some(b) = &r.before {
        if moving.contains(&b.as_str()) {
            return Err(bad(CMD, "a toolpath can't move before itself"));
        }
        if !s.doc.manufacture.setups[to].operations.iter().any(|o| o.id == *b) {
            return Err(bad(CMD, format!("`before`: no operation {b:?} in that setup")));
        }
    }
    let arriving = moving.iter().filter(|id| !s.doc.manufacture.setups[to].operations.iter().any(|o| o.id == **id)).count();
    if s.doc.manufacture.setups[to].operations.len() + arriving > mfg::MAX_OPERATIONS {
        return Err(bad(CMD, "too many toolpaths in that setup"));
    }
    // Each operation moved to another setup keeps cutting the same place on the part: its stored
    // heights and points follow the other setup's zero (Bench Ben). In one turned another way there is
    // no same place: it is what pasting it there would be, red where it has to be looked at.
    let (mut taken, mut notes) = (Vec::with_capacity(moving.len()), Vec::new());
    for id in &moving {
        let (from, i) = find_operation(CMD, s, id)?;
        let mut op = s.doc.manufacture.setups[from].operations[i].clone();
        if from != to {
            let setups = &s.doc.manufacture.setups;
            let stored = matches!(op.kind, OperationKind::ThreeAxis(model::Strategy::Locked(_)) | OperationKind::MultiAxis(_));
            if stored || model::setup::same_axes(&setups[from].wcs, &setups[to].wcs) {
                model::setup::carry_operation(&mut op, &setups[from].wcs, &setups[to].wcs).map_err(|e| bad(CMD, e))?;
            } else {
                super::manufacture_paste::turned_into(s, &mut op, &setups[from], &setups[to], &mut notes);
            }
        }
        if from != to {
            super::manufacture_paste::moved_notes(&s.doc.manufacture, &op, from, to, &mut notes);
        }
        taken.push(op);
    }
    let moving: Vec<String> = moving.into_iter().map(str::to_owned).collect();
    let m = manufacture(s);
    if arriving > 0 {
        let into = m.setups[to].id.clone();
        m.keep_posted_toolpaths(&into);
    }
    for setup in m.setups.iter_mut() {
        setup.operations.retain(|o| !moving.contains(&o.id));
    }
    let ops = &mut m.setups[to].operations;
    let at = r.before.as_ref().and_then(|b| ops.iter().position(|o| o.id == *b)).unwrap_or(ops.len());
    for (k, mut op) in taken.into_iter().enumerate() {
        // Beside its own version for another machine it is a toolpath more, not the same one.
        let first = op.first_id().to_string();
        for same in ops.iter_mut().filter(|o| o.first_id() == first) {
            same.copy_of = None;
            op.copy_of = None;
        }
        ops.insert(at + k, op);
    }
    serde_json::to_value(OperationMoved { operation: r.operation, notes }).map_err(|e| bad(CMD, e.to_string()))
}

/// Largest tool library file read, bytes.
const MAX_LIBRARY_BYTES: u64 = 64 << 20;

fn tools_import(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.import";
    let r: ToolsImportParams = crate::schema::read(CMD, p)?;
    let bytes = crate::slicer_icon::read_capped(std::path::Path::new(&r.path), MAX_LIBRARY_BYTES)
        .ok_or_else(|| bad(CMD, format!("can't read {:?} (missing, unreadable or over {} MB)", r.path, MAX_LIBRARY_BYTES >> 20)))?;
    let imported = solidcraft_cam_library::read(&bytes).map_err(|e| bad(CMD, e.to_string()))?;
    // All or nothing: a tool the file holds but this build can't use is named, and nothing is added.
    let left_out: Vec<String> = imported.left_out().map(|p| p.to_string()).collect();
    if !left_out.is_empty() {
        return Err(bad(CMD, format!("{} tools in the file can't be used, so none were added: {}", left_out.len(), left_out.join("; "))));
    }
    let tools =
        imported.library.tools.iter().map(serde_json::to_value).collect::<std::result::Result<Vec<_>, _>>().map_err(|e| bad(CMD, e.to_string()))?;
    add_tools(CMD, s, tools)
}

fn tools_add(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tools.add";
    let r: ToolsAddParams = crate::schema::read(CMD, p)?;
    add_tools(CMD, s, r.tools)
}

/// Check every tool, then add them, replacing tools with the same id; nothing changes when one
/// is refused.
fn add_tools(cmd: &str, s: &mut Session, values: Vec<Value>) -> Result<Value> {
    if values.is_empty() {
        return Err(bad(cmd, "`tools` is empty"));
    }
    if values.len() > mfg::MAX_TOOLS {
        return Err(bad(cmd, "too many tools"));
    }
    let mut tools = Vec::with_capacity(values.len());
    for (i, v) in values.iter().enumerate() {
        let t: Tool = serde_json::from_value(v.clone()).map_err(|e| bad(cmd, format!("`tools[{i}]`: {e}")))?;
        mfg::check_tool(&t).map_err(|e| bad(cmd, e))?;
        if tools.iter().any(|x: &Tool| x.id == t.id) {
            return Err(bad(cmd, format!("tool id {:?} is given twice", t.id)));
        }
        tools.push(t);
    }
    let existing = &s.doc.manufacture.tools;
    let replaced = tools.iter().filter(|t| existing.iter().any(|x| x.id == t.id)).count();
    if existing.len() + tools.len() - replaced > mfg::MAX_TOOLS {
        return Err(bad(cmd, "too many tools in the program"));
    }
    let added = tools.len() - replaced;
    let m = manufacture(s);
    for t in tools {
        if let Some(t) = replace_tool(m, t) {
            m.tools.push(t);
        }
    }
    Ok(json!({ "added": added, "replaced": replaced }))
}

/// Puts `t` in place of the job's tool with its id, and what its operations hold as lengths
/// worked out from the tool's diameter follows it. Handed back when the job has no such tool.
pub(super) fn replace_tool(m: &mut Manufacture, t: Tool) -> Option<Tool> {
    let Some(slot) = m.tools.iter_mut().find(|x| x.id == t.id) else { return Some(t) };
    let (id, new) = (t.id.clone(), t.diameter);
    let old = std::mem::replace(slot, t).diameter;
    for op in m.setups.iter_mut().flat_map(|su| &mut su.operations).filter(|o| o.tool == id) {
        op.kind.tool_diameter_changed(old, new);
    }
    None
}

fn tool_remove(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.tool.remove";
    let r: ToolRef = crate::schema::read(CMD, p)?;
    let i = s.doc.manufacture.tools.iter().position(|t| t.id == r.tool).ok_or_else(|| bad(CMD, format!("no tool {:?}", r.tool)))?;
    let users = s.doc.manufacture.operations_using_tool(&r.tool);
    if !users.is_empty() {
        return Err(bad(CMD, format!("toolpaths still use this tool: {}", users.join(", "))));
    }
    let gone = manufacture(s).tools.remove(i);
    Ok(json!({ "deleted": gone.id }))
}

fn program(s: &mut Session, _p: &Value) -> Result<Value> {
    let program = serde_json::to_value(&*s.doc.manufacture).map_err(|e| bad("cam.program", e.to_string()))?;
    Ok(json!({ "program": program }))
}

#[cfg(test)]
#[path = "manufacture_tests.rs"]
mod tests;
