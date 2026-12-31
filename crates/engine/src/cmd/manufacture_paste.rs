//! Copy and paste of toolpaths, as text the clipboard can hold: `cam.operation.copy` writes it and
//! `cam.operation.paste` makes new toolpaths from it, in the same design or another open one, where
//! the picks are found by their shape ([`super::manufacture_paste_picks`]). What was made of a copied
//! toolpath (its moves, its hand edits, its check) never comes along, so a pasted one can't show old
//! lines or read as checked.
//!
//! What a paste can't answer for itself is kept with the toolpath ([`model::Pasted`]) and shown red
//! until the person has opened it and saved it.

use std::hash::{BuildHasher, Hasher};
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use solidcraft_doc::manufacture::{
    self as mfg,
    model::{
        self, Boundary3d, Finding, FindingKind, HeightFrom, HeightRef, ManualAction, Operation, OperationKind, Pasted, ProbeUpdate, Setup, Strategy, Tool,
        Toolpath, Wcs,
    },
};

use super::CommandSpec;
use super::manufacture_paste_picks::{Found, PickLook, Shapes, add_shapes, are_sound, holes_of_size, settle};
use super::manufacture::{copy_name, correct_no_tool_twice, from_wcs, manufacture, new_id, setup_index, to_wcs};
use crate::params::bad;
use crate::schema::manufacture::{OperationCopyParams, OperationPasteParams, OperationsCopied, OperationsPasted};
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const COPY: TypedContract<OperationCopyParams> = TypedContract::new();
const PASTE: TypedContract<OperationPasteParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.operation.copy", "Copy Toolpaths", crate::checked!("cam.operation.copy", copy))
        .icon("copy")
        .contract(&COPY)
        .output(output_schema_for::<OperationsCopied>)
        .params("operations: [operation id] → text: the toolpaths and their tools as text for cam.operation.paste, count")
        .read_only(),
    CommandSpec::new("cam.operation.paste", "Paste Toolpaths", crate::checked!("cam.operation.paste", paste))
        .icon("paste")
        .contract(&PASTE)
        .output(output_schema_for::<OperationsPasted>)
        .params("text: from cam.operation.copy, setup: id; after? or before?: operation id (the end by default); found?: {revision, picks} (another design's: where its picks are here, looked for otherwise) → operations: [id of each new toolpath, in their order], notes: [what to know about them]. One undo. Nothing is generated"),
];

/// The first words of the text, for whoever has to know it without reading it all.
const FORMAT: &str = "millmold-toolpaths";
/// The version of the text this build writes. Another is refused whole: part of it read is a toolpath
/// that isn't the one copied.
const VERSION: u32 = 1;

/// The longest text read, bytes: five hundred toolpaths with a thousand picks each fit well.
pub const MAX_TEXT: usize = 32 * 1024 * 1024;

/// How far apart two zeros or stock tops may be and still be the same place, mm (.0005 in).
const SAME_PLACE: f64 = 0.0127;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Copied {
    format: String,
    version: u32,
    /// Which open design it is of: only there do its names mean the same faces.
    design: String,
    /// What the picks are, for another design.
    picks: Shapes,
    setups: Vec<From>,
    tools: Vec<Tool>,
    toolpaths: Vec<One>,
}

/// What of a copied toolpath's setup says whether typed numbers mean the same in another.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct From {
    id: String,
    wcs: Wcs,
    stock_top: Option<f64>,
    /// What its feeds are for, in words that compare: the material's id, else its text.
    material: Option<String>,
}

impl From {
    fn of(s: &Session, setup: &Setup) -> Self {
        Self { id: setup.id.clone(), wcs: setup.wcs.clone(), stock_top: stock_top(s, &setup.id), material: material_of(setup) }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct One {
    /// Its place in `setups`.
    setup: usize,
    operation: Operation,
    /// It had hand edits, which stay with it.
    edited: bool,
}

/// Names this open design: another window, or the same file opened again, is another one.
fn design(s: &Session) -> String {
    static RUN: OnceLock<u64> = OnceLock::new();
    let run = RUN.get_or_init(|| {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u32(std::process::id());
        h.finish()
    });
    format!("{run:016x}-{}", s.uid)
}

/// Whether `text` looks like copied toolpaths, by its first characters: cheap enough to ask as a menu
/// opens.
#[must_use]
pub fn is_toolpaths(text: &str) -> bool {
    text.get(..64.min(text.len())).is_some_and(|t| t.trim_start().starts_with(&format!("{{\"format\":\"{FORMAT}\"")))
}

fn material_of(setup: &Setup) -> Option<String> {
    setup.material.clone().or_else(|| setup.material_text.clone())
}

fn stock_top(s: &Session, setup: &str) -> Option<f64> {
    tops(s, setup).0
}

/// The stock's top in `setup`, and how high it and the fixtures stand, mm from its zero.
fn tops(s: &Session, setup: &str) -> (Option<f64>, Option<f64>) {
    let Some(now) = super::manufacture_height_levels::height_levels(s, setup, None, None, &|| false) else { return (None, None) };
    (now.stock_top, now.stock_top.into_iter().chain(now.fixture_top).reduce(f64::max))
}

fn copy(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.operation.copy";
    let r: OperationCopyParams = crate::schema::read(CMD, p)?;
    if r.operations.is_empty() || r.operations.len() > mfg::MAX_OPERATIONS {
        return Err(bad(CMD, format!("`operations` must name 1 to {} toolpaths", mfg::MAX_OPERATIONS)));
    }
    let m = &s.doc.manufacture;
    if let Some(id) = r.operations.iter().find(|id| m.find_operation(id).is_none()) {
        return Err(bad(CMD, format!("no operation {id:?}")));
    }
    let mut out = Copied { format: FORMAT.into(), version: VERSION, design: design(s), picks: Shapes::new(), setups: Vec::new(), tools: Vec::new(), toolpaths: Vec::new() };
    let st = s.world_state()?;
    // In the program's order, however they were clicked.
    for setup in &m.setups {
        let own: Vec<&Operation> = setup.operations.iter().filter(|o| r.operations.contains(&o.id)).collect();
        if own.is_empty() {
            continue;
        }
        out.setups.push(From::of(s, setup));
        for op in own {
            for id in std::iter::once(&op.tool).chain(checked_tool(&op.kind)) {
                if let Some(tool) = m.tool(id).filter(|t| !out.tools.iter().any(|x| x.id == t.id)) {
                    out.tools.push(tool.clone());
                }
            }
            let mut bodies = setup.part_bodies.clone();
            bodies.extend(op.model.iter().flat_map(|m| m.bodies.iter().cloned()));
            add_shapes(&st, &bodies, op, &mut out.picks);
            let edited = !op.edits.is_empty();
            out.toolpaths.push(One { setup: out.setups.len() - 1, operation: Operation { edits: Vec::new(), ..op.clone() }, edited });
        }
    }
    let count = out.toolpaths.len();
    let text = serde_json::to_string(&out).map_err(|e| bad(CMD, e.to_string()))?;
    if text.len() > MAX_TEXT {
        return Err(bad(CMD, "these toolpaths are too much to copy at once: copy fewer"));
    }
    serde_json::to_value(OperationsCopied { text, count }).map_err(|e| bad(CMD, e.to_string()))
}

/// The copied toolpaths in `text`, or why it can't be read, in words for the person who pasted it.
/// The text is never put in a refusal: it holds the part's sizes.
fn read(text: &str) -> std::result::Result<Copied, String> {
    const NOT_OURS: &str = "the clipboard holds no toolpaths";
    if text.len() > MAX_TEXT {
        return Err("the copied toolpaths are too much to paste at once".into());
    }
    #[derive(Deserialize)]
    struct Head {
        format: String,
        version: u32,
    }
    let head: Head = serde_json::from_str(text).map_err(|_| NOT_OURS)?;
    if head.format != FORMAT {
        return Err(NOT_OURS.into());
    }
    if head.version != VERSION {
        return Err("these toolpaths were copied in another version of the program: open both designs in the same one".into());
    }
    let copied: Copied = serde_json::from_str(text).map_err(|_| "these toolpaths can't be read: copy them again")?;
    let whole = !copied.toolpaths.is_empty() && copied.toolpaths.iter().all(|o| o.setup < copied.setups.len()) && are_sound(&copied.picks);
    if !whole {
        return Err("these toolpaths can't be read: copy them again".into());
    }
    Ok(copied)
}

/// The tool a break check names, when it names one.
fn checked_tool(kind: &OperationKind) -> Option<&String> {
    match kind.strategy() {
        Some(Strategy::ManualNc(m)) => match &m.action {
            ManualAction::BreakCheck { tool, .. } => tool.as_ref(),
            _ => None,
        },
        _ => None,
    }
}

/// [`checked_tool`], to change.
fn checked_tool_mut(kind: &mut OperationKind) -> Option<&mut String> {
    let (OperationKind::ThreeAxis(strategy) | OperationKind::Positional { strategy, .. }) = kind else { return None };
    match strategy {
        Strategy::ManualNc(m) => match &mut m.action {
            ManualAction::BreakCheck { tool, .. } => tool.as_mut(),
            _ => None,
        },
        _ => None,
    }
}

/// `tool` with what doesn't change what it cuts or how it is held left out.
fn as_it_cuts(tool: &Tool) -> Tool {
    Tool { id: String::new(), number: 0, length_offset: 0, diameter_offset: 0, source: None, ..tool.clone() }
}

/// The job's tool a copied one is: the same one still in the job, else one that is equal in all but
/// its number.
fn same_tool<'a>(tools: &'a [Tool], tool: &Tool) -> Option<&'a Tool> {
    let cuts = as_it_cuts(tool);
    let same = |t: &&Tool| as_it_cuts(t) == cuts;
    tools.iter().filter(same).find(|t| t.id == tool.id).or_else(|| tools.iter().find(same))
}

/// Every height typed from the setup's zero in `op`, which means another place where the zero is
/// another: `[name, mm]`. One a pick, the stock or the part gives follows them, and is not one.
fn typed_heights(op: &Operation) -> Vec<(String, f64)> {
    // On a tilted plane they are measured from the plane, which is carried over.
    let OperationKind::ThreeAxis(strategy) = &op.kind else { return Vec::new() };
    let typed = |h: &HeightRef| h.from == HeightFrom::Absolute && !h.follows;
    let mut out = Vec::new();
    if let Some(passes) = super::manufacture_heights::passes_of(&op.kind) {
        match &passes.height_refs {
            Some(h) => {
                let named = [("Top", &h.top), ("Bottom", &h.bottom), ("Clearance", &h.clearance), ("Retract", &h.retract)];
                out.extend(named.into_iter().filter(|(_, h)| typed(h)).map(|(name, h)| (name.to_string(), h.offset)));
            }
            None => {
                let named =
                    [("Top", passes.top), ("Bottom", passes.bottom), ("Clearance", passes.clearance_height), ("Retract", passes.retract_height)];
                out.extend(named.map(|(name, z)| (name.to_string(), z)));
            }
        }
    }
    match strategy {
        Strategy::ThreadMill { top, bottom, .. } => {
            out.extend([("Top", top), ("Bottom", bottom)].into_iter().filter_map(|(name, z)| Some((name.to_string(), (*z)?))));
        }
        Strategy::Engrave(e) => out.push(("Top".to_string(), e.top)),
        _ => {}
    }
    out
}

/// Whether a point fixed in the design has the same numbers in both.
fn same_zero(a: &Wcs, b: &Wcs) -> bool {
    // The corners of a yard: a turn too small to see at the zero shows there.
    [[0.0; 3], [914.4, 0.0, 0.0], [0.0, 914.4, 0.0], [0.0, 0.0, 914.4]]
        .iter()
        .all(|p| to_wcs(b, from_wcs(a, *p)).iter().zip(p).all(|(x, y)| (x - y).abs() <= SAME_PLACE))
}

/// The tilted plane of `kind` in the same place of the design, seen from the zero of `to`.
fn carry_plane(kind: &mut OperationKind, from: &Wcs, to: &Wcs) {
    let OperationKind::Positional { origin, x_axis, z_axis, .. } = kind else { return };
    let zero = to_wcs(to, from_wcs(from, [0.0; 3]));
    let turned = |v: [f64; 3]| {
        let end = to_wcs(to, from_wcs(from, v));
        std::array::from_fn(|i| end[i] - zero[i])
    };
    *origin = to_wcs(to, from_wcs(from, *origin));
    (*x_axis, *z_axis) = (turned(*x_axis), turned(*z_axis));
}

/// How many of the picks of `kind` are on bodies `setup` doesn't machine, and of how many.
fn picks_elsewhere(kind: &OperationKind, machined: &[String]) -> (u32, u32) {
    fn look(v: &Value, machined: &[String], out: &mut (u32, u32)) {
        match v {
            Value::String(text) => {
                if let Some((body, _)) = text.rsplit_once("::") {
                    out.1 = out.1.saturating_add(1);
                    out.0 = out.0.saturating_add(u32::from(!machined.iter().any(|m| m == body)));
                }
            }
            Value::Array(all) => all.iter().for_each(|v| look(v, machined, out)),
            Value::Object(all) => all.values().for_each(|v| look(v, machined, out)),
            _ => {}
        }
    }
    let mut out = (0, 0);
    // Typed words can hold anything: only what names geometry is looked at.
    if !matches!(kind.strategy(), Some(Strategy::ManualNc(_))) {
        look(&serde_json::to_value(kind).unwrap_or_default(), machined, &mut out);
    }
    out
}

/// What is said once about a paste, whichever of its toolpaths it is about.
fn note(notes: &mut Vec<String>, line: String) {
    if !notes.contains(&line) {
        notes.push(line);
    }
}

/// The look for the picks of the toolpaths in `text` on the part of `setup`, for a thread of its own;
/// `None` when they are of this design, or there is nothing to look for.
///
/// # Errors
/// Why the text can't be pasted here, in words.
pub fn look(s: &Session, text: &str, setup: &str) -> std::result::Result<Option<PickLook>, String> {
    let copied = read(text)?;
    if copied.design == design(s) || copied.picks.is_empty() {
        return Ok(None);
    }
    let setup = s.doc.manufacture.setup(setup).ok_or("the setup is gone")?;
    let state = s.world_state().map_err(|e| e.to_string())?;
    Ok(Some(PickLook { state, bodies: machined_of(s, setup), shapes: copied.picks }))
}

/// The bodies picks are looked for on.
fn machined_of(s: &Session, setup: &Setup) -> Vec<String> {
    if setup.part_bodies.is_empty() { super::manufacture::body_names(s).unwrap_or_default() } else { setup.part_bodies.clone() }
}

fn paste(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.operation.paste";
    let r: OperationPasteParams = crate::schema::read(CMD, p)?;
    let copied = read(&r.text).map_err(|why| bad(CMD, why))?;
    let another_design = copied.design != design(s);
    let si = setup_index(CMD, s, &r.setup)?;
    let Some(setup) = s.doc.manufacture.setups.get(si).cloned() else { return Err(bad(CMD, format!("no setup {:?}", r.setup))) };
    let place = |id: &str| setup.operations.iter().position(|o| o.id == id).ok_or_else(|| bad(CMD, format!("no operation {id:?} in this setup")));
    let at = match (&r.after, &r.before) {
        (Some(_), Some(_)) => return Err(bad(CMD, "give `after` or `before`, not both")),
        (Some(id), None) => place(id)? + 1,
        (None, Some(id)) => place(id)?,
        (None, None) => setup.operations.len(),
    };
    if setup.operations.len() + copied.toolpaths.len() > mfg::MAX_OPERATIONS {
        return Err(bad(CMD, "too many toolpaths in this setup"));
    }
    let top = tops(s, &setup.id);
    let st = s.world_state()?;
    let found = match r.found {
        _ if !another_design => Found::new(),
        Some(given) if given.revision == s.revision => given.picks,
        _ => PickLook { state: st.clone(), bodies: machined_of(s, &setup), shapes: copied.picks }.run(&|| false).unwrap_or_default(),
    };
    let mut notes = Vec::new();
    // The tools first: everything is worked out before anything is changed.
    let mut added: Vec<Tool> = Vec::new();
    let mut tool_ids: Vec<(String, String)> = Vec::new();
    for tool in &copied.tools {
        let mut tool = tool.clone();
        mfg::check_tool(&tool).map_err(|e| bad(CMD, e))?;
        let job = &s.doc.manufacture.tools;
        if let Some(same) = same_tool(job, &tool) {
            tool_ids.push((tool.id.clone(), same.id.clone()));
            continue;
        }
        let was = (tool.id.clone(), tool.number);
        let taken = |n: u32| job.iter().chain(&added).any(|t| t.number == n);
        if taken(tool.number) {
            tool.number = (1..=u32::try_from(mfg::MAX_TOOLS).unwrap_or(u32::MAX))
                .find(|n| !taken(*n))
                .ok_or_else(|| bad(CMD, "too many tools in the program"))?;
            // Its registers go with its number, as they did.
            for register in [&mut tool.length_offset, &mut tool.diameter_offset] {
                if *register == was.1 {
                    *register = tool.number;
                }
            }
            note(&mut notes, format!("Added T{}, it was T{} where it was copied", tool.number, was.1));
        } else {
            note(&mut notes, format!("Added T{}", tool.number));
        }
        if job.len() + added.len() >= mfg::MAX_TOOLS {
            return Err(bad(CMD, "too many tools in the program"));
        }
        tool.id = new_id(s, "tool")?;
        tool_ids.push((was.0, tool.id.clone()));
        added.push(tool);
    }
    let mut made: Vec<Operation> = Vec::with_capacity(copied.toolpaths.len());
    for one in copied.toolpaths {
        let Some(from) = copied.setups.get(one.setup) else { continue };
        let mut op = one.operation;
        // A design saved under another name keeps its setups' ids.
        let elsewhere = another_design || from.id != setup.id;
        if elsewhere && matches!(op.kind, OperationKind::ThreeAxis(Strategy::Locked(_)) | OperationKind::MultiAxis(_)) {
            return Err(bad(CMD, format!("{:?} is an imported toolpath, whose moves only fit the setup they were made for", op.name)));
        }
        for named in std::iter::once(&mut op.tool).chain(checked_tool_mut(&mut op.kind)) {
            if let Some((_, id)) = tool_ids.iter().find(|(was, _)| was == named) {
                named.clone_from(id);
            }
        }
        op.name = copy_name(&op.name, |name| setup.operations.iter().chain(&made).any(|o| o.name == name));
        op.copy_of = None;
        if let Some(i) = &mut op.imported {
            // What it is compared with stays with the copied one.
            (i.original, i.compared, i.waits) = (None, None, false);
        }
        correct_no_tool_twice(&mut op.kind);
        if one.edited {
            note(&mut notes, trims_left(&op));
        }
        let mut look = op.pasted.take().unwrap_or_default();
        let mut not_here = Vec::new();
        if another_design {
            let had = holes_of(&mut op.kind).map_or(0, |h| h.len());
            look = Pasted::default();
            let settled = settle(&mut op, &found).map_err(|_| bad(CMD, format!("{:?} can't be pasted into another design", op.name)))?;
            (look.missing, look.picks, look.no_picks) = (settled.missing, settled.of, settled.emptied);
            not_here = settled.heights;
            all_of_size(s, &st, &setup, (&mut op, had), &mut look, &mut notes);
            if look.missing == 0 {
                look.picks = 0;
            }
        }
        if elsewhere {
            into_another(s, &setup, from, top, (&mut op, &mut look), another_design, &mut notes);
        }
        // Typed there now, whatever the zero is.
        not_here.retain(|(name, _)| !look.heights.iter().any(|(n, _)| n == name));
        look.heights.extend(not_here);
        op.pasted = (look != Pasted::default()).then_some(look);
        mfg::check_operation(&mut op).map_err(|e| bad(CMD, e))?;
        let tool = s.doc.manufacture.tool(&op.tool).or_else(|| added.iter().find(|t| t.id == op.tool));
        if let Some(tool) = tool {
            mfg::check_operation_tool(&op, tool).map_err(|e| bad(CMD, e))?;
        }
        op.id = new_id(s, "op")?;
        made.push(op);
    }
    let operations: Vec<String> = made.iter().map(|o| o.id.clone()).collect();
    if another_design {
        for op in &mut made {
            math_left(s, &added, op, &mut notes);
        }
    }
    let m = manufacture(s);
    m.keep_posted_toolpaths(&setup.id);
    m.tools.extend(added);
    if let Some(into) = m.setups.get_mut(si) {
        into.operations.splice(at..at, made);
    }
    serde_json::to_value(OperationsPasted { operations, notes }).map_err(|e| bad(CMD, e.to_string()))
}

/// The holes `kind` picks, where picking them by size means every hole of that size.
fn holes_of(kind: &mut OperationKind) -> Option<&mut Vec<String>> {
    let (OperationKind::ThreeAxis(strategy) | OperationKind::Positional { strategy, .. }) = kind else { return None };
    match strategy {
        Strategy::Drill { holes, .. } | Strategy::Bore { holes, .. } | Strategy::ThreadMill { holes, internal: true, .. } => Some(holes),
        _ => None,
    }
}

/// Holes picked by size take this part's holes of the size: that is what the setting means. `had`: how
/// many it picked where it was copied; those that aren't here are not missed then.
fn all_of_size(
    s: &Session,
    st: &solidcraft_doc::ModelState,
    setup: &Setup,
    (op, had): (&mut Operation, usize),
    look: &mut Pasted,
    notes: &mut Vec<String>,
) {
    let Some(sizes) = op.same_size.clone() else { return };
    let plane = super::manufacture_heights::plane_of(op);
    let Some(holes) = holes_of(&mut op.kind) else { return };
    let here: Vec<String> = holes_of_size(s, st, setup, plane.as_ref(), &sizes).into_iter().filter(|h| !sizes.left_out.contains(h)).collect();
    if here.is_empty() {
        return;
    }
    let gone = u32::try_from(had.saturating_sub(holes.len())).unwrap_or(u32::MAX);
    (look.missing, look.picks) = (look.missing.saturating_sub(gone), look.picks.saturating_sub(gone));
    look.no_picks &= look.missing > 0;
    note(notes, format!("{}: {} {} of its size here", op.name, here.len(), if here.len() == 1 { "hole" } else { "holes" }));
    *holes = here;
}

/// Leaves out the math of `op` that doesn't come to its numbers in this design: a value it names isn't
/// here, or is another. The numbers stay as they were.
fn math_left(s: &Session, added: &[Tool], op: &mut Operation, notes: &mut Vec<String>) {
    if op.formulas.is_empty() {
        return;
    }
    let mut doc = s.doc.clone();
    Arc::make_mut(&mut Arc::make_mut(&mut doc).manufacture).tools.extend(added.iter().cloned());
    let wrong: Vec<String> = super::manufacture_formulas::faults(&doc, op).into_iter().map(|(field, ..)| field).collect();
    if !wrong.is_empty() {
        op.formulas.retain(|f| !wrong.contains(&f.field));
        note(notes, format!("{}: math that doesn't work in this design was left out, its numbers are as they were", op.name));
    }
}

fn trims_left(op: &Operation) -> String {
    format!("{}: its trims were not copied", op.name)
}

/// `op`, moved out of the setup `from` into `to`, which is turned another way: the same as cutting it
/// and pasting it there.
pub(super) fn turned_into(s: &Session, op: &mut Operation, from: &Setup, to: &Setup, notes: &mut Vec<String>) {
    let mut look = op.pasted.take().unwrap_or_default();
    if !op.edits.is_empty() {
        op.edits.clear();
        note(notes, trims_left(op));
    }
    into_another(s, to, &From::of(s, from), tops(s, &to.id), (op, &mut look), false, notes);
    op.pasted = (look != Pasted::default()).then_some(look);
}

/// Settles `op`, copied out of the setup `from`, for `setup`, another one: what it
/// needs looked at goes in `look`, what is only worth knowing in `notes`. `settled`: it came from
/// another design, and its picks are settled already ([`settle`]).
fn into_another(
    s: &Session,
    setup: &Setup,
    from: &From,
    (top, stands): (Option<f64>, Option<f64>),
    (op, look): (&mut Operation, &mut Pasted),
    settled: bool,
    notes: &mut Vec<String>,
) {
    let zero = same_zero(&from.wcs, &setup.wcs);
    if !zero {
        carry_plane(&mut op.kind, &from.wcs, &setup.wcs);
    }
    let same_top = match (from.stock_top, top) {
        (Some(a), Some(b)) => (a - b).abs() <= SAME_PLACE,
        (a, b) => a.is_none() && b.is_none(),
    };
    if !zero || !same_top {
        look.heights = typed_heights(op);
        let low = |(name, z): &(String, f64)| ["Clearance", "Retract"].contains(&name.as_str()) && stands.is_some_and(|top| *z < top);
        look.stands = stands.filter(|_| look.heights.iter().any(low));
    }
    // A place in X and Y says nothing of another part, wherever its zero is.
    look.places |= (settled || !zero) && typed_places(&op.kind);
    if !settled {
        picks_of_the_design(s, setup, op, look);
    }
    look.typed_lines |= matches!(op.kind.strategy(), Some(Strategy::ManualNc(m)) if matches!(m.action, ManualAction::PassThrough { .. }));
    let ignored = op.fixtures_ignored.len();
    op.fixtures_ignored.retain(|f| !settled && setup.fixture_bodies.contains(f));
    if op.fixtures_ignored.len() < ignored {
        note(notes, format!("{} keeps off this setup's fixtures: the ones it ignored are not here", op.name));
    }
    if from.material != material_of(setup) {
        note(notes, "The two setups' materials are not the same: check the speeds and feeds".into());
    }
    sets_zero(op, setup, notes);
}

/// Counts the picks of `op` that are on bodies `setup` doesn't machine, by name: they are of this design.
fn picks_of_the_design(s: &Session, setup: &Setup, op: &Operation, look: &mut Pasted) {
    let mut machined = machined_of(s, setup);
    machined.extend(op.model.iter().flat_map(|m| m.bodies.iter().cloned()));
    (look.missing, look.picks) = picks_elsewhere(&op.kind, &machined);
    if look.missing == 0 {
        look.picks = 0;
    }
}

/// Says that `op`, a probe that sets the zero, sets `setup`'s now.
fn sets_zero(op: &Operation, setup: &Setup, notes: &mut Vec<String>) {
    if let Some(Strategy::Probe(probe)) = op.kind.strategy()
        && matches!(probe.update, ProbeUpdate::WorkOffset)
    {
        note(notes, format!("{} sets this setup's own zero now, {}", op.name, super::manufacture_machine_check::offset_name(setup.wcs.offset)))
    }
}

/// What a move of `op` from the setup at `from` to the one at `to` changes beyond itself: the zero a
/// probe sets, and the stock of a setup that starts from what either of the two leaves.
pub(super) fn moved_notes(m: &mfg::Manufacture, op: &Operation, from: usize, to: usize, notes: &mut Vec<String>) {
    let (Some(old), Some(new)) = (m.setups.get(from), m.setups.get(to)) else { return };
    sets_zero(op, new, notes);
    if matches!(op.kind.strategy(), Some(Strategy::Probe(_) | Strategy::ManualNc(_))) {
        return;
    }
    for later in &m.setups {
        if let model::Stock::FromSetup { setup, .. } = &later.stock
            && (*setup == old.id || *setup == new.id)
        {
            note(
                notes,
                format!("{}'s stock changes: it starts from what {} leaves", later.name, if *setup == old.id { &old.name } else { &new.name }),
            );
        }
    }
}

/// Whether `kind` holds a place typed or picked as numbers from the setup's zero.
fn typed_places(kind: &OperationKind) -> bool {
    let OperationKind::ThreeAxis(strategy) = kind else { return false };
    match strategy {
        Strategy::Engrave(_) | Strategy::DovetailFlanks { .. } => true,
        Strategy::Adaptive3d { boundary, .. }
        | Strategy::Parallel3d { boundary, .. }
        | Strategy::Scallop3d { boundary, .. }
        | Strategy::Pencil3d { boundary, .. }
        | Strategy::Contour3d { boundary, .. }
        | Strategy::SteepShallow3d { boundary, .. } => matches!(boundary, Boundary3d::Region { .. }),
        _ => false,
    }
}

/// Why no toolpath is made of a pasted one with none of its picks here: with nothing picked, some
/// cut the whole part.
pub(super) fn waits_for_picks(s: &Session, op_id: &str) -> Option<String> {
    let mfg = &s.doc.manufacture;
    let (si, oi) = mfg.find_operation(op_id)?;
    let look = mfg.setups.get(si)?.operations.get(oi)?.pasted.as_ref().filter(|p| p.no_picks)?;
    Some(model::PasteCheck::Picks { missing: look.missing, of: look.picks }.words(&|_| String::new()))
}

/// `toolpath` with what a paste left to look at in its operation ([`model::Pasted`]) in red. Asked
/// each time a toolpath is handed out: looking at it changes nothing it is made from.
pub(super) fn with_paste_findings(s: &Session, op_id: &str, toolpath: Arc<Toolpath>) -> Arc<Toolpath> {
    let mfg = &s.doc.manufacture;
    let op = mfg.find_operation(op_id).and_then(|(si, oi)| mfg.setups.get(si)?.operations.get(oi));
    let Some(look) = op.and_then(|o| o.pasted.as_ref()) else { return toolpath };
    let at = toolpath.moves.first().map_or([0.0; 3], |m| m.to);
    let mut held = (*toolpath).clone();
    held.findings.extend(look.checks().into_iter().map(|check| Finding { at, kind: FindingKind::Pasted { check } }));
    Arc::new(held)
}

#[cfg(test)]
#[path = "manufacture_paste_tests.rs"]
mod tests;
