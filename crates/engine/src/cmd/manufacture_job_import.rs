//! `cam.job.import`: bring a job exported from another CAM program into the design's machining
//! program. The bundle (`solidcraft-cam-job/1`, read and checked by `solidcraft-cam-import`) gives
//! setups, tools and operations; every operation becomes an imported (locked) toolpath whose
//! moves are kept with the design ([`solidcraft_doc::manufacture_locked`]) and never regenerated.
//! One the exporter describes in Millmold's terms (its `rebuild` block) is also rebuilt as a live
//! operation, its picks found on the exact model ([`super::manufacture_rebuild`]), with the
//! imported toolpath kept suppressed directly under it to compare with.
//!
//! Nothing is trusted on the way in: each tool and operation is checked as a hand-made one is,
//! one that is refused is left out and named in the reply, and an operation arrives unchecked
//! (`checked: None`), so it carries a "not checked" warning until the part check has run here; it
//! still posts, with that warning (George, 2026-12-08). The design changes only
//! when the whole job has been read.
//!
//! `cam.job.open` is the whole hand-over in one step: a new, unsaved design from the bundle's own
//! model, then the job brought into it. The design it is run on is never written over.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use solidcraft_cam_import as import;
use solidcraft_doc::manufacture::{self as mfg, model};
use solidcraft_doc::manufacture_locked as locked;
use solidcraft_doc::{FeatureKind, PlaneRef};

use super::CommandSpec;
use super::manufacture::{body_names, box_in, check_name, new_id, stock_around, stock_box};
use crate::params::bad;
use crate::schema::manufacture::StockAround;
use crate::schema::manufacture_job_import::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const IMPORT: TypedContract<JobImportParams> = TypedContract::new();
const OPEN: TypedContract<JobOpenParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[
    CommandSpec::new("cam.job.import", "Import CAM Job", crate::checked!("cam.job.import", job_import))
        .icon("import")
        .contract(&IMPORT)
        .output(output_schema_for::<JobImported>)
        .params("path: the folder of an exported job (job.json, moves/, model) → setups: [id], operations: [id], tools_added, model?, editable: [name], locked: [name], left_out: [text], notes: [text]"),
    CommandSpec::new("cam.job.open", "Open Fusion Export", crate::checked!("cam.job.open", job_open))
        .any_part()
        .icon("import")
        .noundo()
        .contract(&OPEN)
        .output(output_schema_for::<JobOpened>)
        .params("path: the folder of an exported job (job.json, moves/, model.step), or a folder holding such folders (the newest is opened) → a new, unsaved design from the job's own model with the job in it; path, name, bodies: [name], job (as cam.job.import answers), warnings: [text]"),
];

fn job_import(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.job.import";
    let r: JobImportParams = crate::schema::read(CMD, p)?;
    let job = import::read(&import::FolderBundle::new(&r.path)).map_err(|e| bad(CMD, e.to_string()))?;
    let made = bring_in(s, CMD, job)?;
    serde_json::to_value(made).map_err(|e| bad(CMD, e.to_string()))
}

/// The folder an exporter keeps a part's exports in, inside the part's `CAM_Data`.
const EXPORTS: &str = "Fusion export";

/// What an exporter calls a folder it is still writing.
const UNFINISHED: &str = ".partial";

/// How many folders are looked in for the newest export.
const MAX_LOOKED_IN: usize = 2_000;

/// The export folder `given` means: itself when it holds a job, else the newest export in it, in
/// its `Fusion export` folder, or in a part folder's `CAM_Data/Fusion export`. A folder still being
/// written is never taken.
fn export_folder(given: &Path) -> std::result::Result<PathBuf, String> {
    let unfinished = |p: &Path| p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().ends_with(UNFINISHED));
    if unfinished(given) {
        return Err("this export isn't finished yet: wait for it, or export again".into());
    }
    if given.join(import::JOB_FILE).is_file() {
        return Ok(given.to_path_buf());
    }
    std::fs::read_dir(given).map_err(|e| format!("the folder can't be opened ({e})"))?;
    for holder in [given.join("CAM_Data").join(EXPORTS), given.join(EXPORTS), given.to_path_buf()] {
        let Ok(entries) = std::fs::read_dir(&holder) else { continue };
        let newest = entries
            .take(MAX_LOOKED_IN)
            .flatten()
            .map(|e| e.path())
            .filter(|p| !unfinished(p))
            .filter_map(|p| Some((std::fs::metadata(p.join(import::JOB_FILE)).ok()?.modified().ok()?, p)))
            .max();
        if let Some((_, folder)) = newest {
            return Ok(folder);
        }
    }
    Err("there is no export in this folder: pick the folder that holds job.json".into())
}

fn job_open(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.job.open";
    let r: JobOpenParams = crate::schema::read(CMD, p)?;
    solidcraft_io::vfs::check(&r.path).map_err(|e| bad(CMD, e.to_string()))?;
    let folder = export_folder(Path::new(&r.path)).map_err(|e| bad(CMD, e))?;
    let job = import::read(&import::FolderBundle::new(&folder)).map_err(|e| bad(CMD, e.to_string()))?;
    let Some(model) = &job.model else {
        return Err(bad(CMD, "this export has no model, so there is nothing to open: export it again with its model"));
    };
    let model = import::file_in(&folder, model).map_err(|e| bad(CMD, e))?;
    // The job names its bodies as the model file's solids are named, so they come in by those names.
    let mut fresh = Session::default();
    fresh.set_validation(s.validation());
    let opened = fresh.execute("doc.open", &serde_json::json!({ "path": model.to_string_lossy(), "names": "solid" }))?;
    let texts = |key: &str| -> Vec<String> { opened[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect() };
    let (bodies, warnings) = (texts("bodies"), texts("warnings"));
    let job = bring_in(&mut fresh, CMD, job)?;
    // Named after the export, which says the design and its version; `model` says neither.
    let name = folder.file_name().map_or_else(|| fresh.doc.name.clone(), |n| n.to_string_lossy().into_owned());
    fresh.doc_mut().name.clone_from(&name);
    fresh.undo.clear();
    s.replace_design(fresh);
    let (part, sheet_folder) = part_of(&folder).unzip();
    serde_json::to_value(JobOpened {
        path: folder.to_string_lossy().into_owned(),
        name,
        part,
        sheet_folder: sheet_folder.flatten(),
        bodies,
        job,
        warnings,
    })
    .map_err(|e| bad(CMD, e.to_string()))
}

/// The part an export is kept with, when it lies in a part folder's `CAM_Data/Fusion export`: the
/// part folder's name, and its `G-Code` folder when it has one. Never guessed from any other place.
fn part_of(export: &Path) -> Option<(String, Option<String>)> {
    let named = |p: &Path, name: &str| p.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(name));
    let exports = export.parent().filter(|p| named(p, EXPORTS))?;
    let cam_data = exports.parent().filter(|p| named(p, "CAM_Data"))?;
    let part = cam_data.parent()?;
    Some((part.file_name()?.to_string_lossy().into_owned(), super::manufacture_job::programs_in(part)))
}

/// The design's bodies by the name the job's model file gives their solid. The design tells a solid
/// placed more than once apart by adding to its name: `Jaw`, `Jaw (Vise:2)`, `Jaw (2)`.
struct Placements(BTreeMap<String, Vec<String>>);

impl Placements {
    fn of_design(s: &Session, listed: &[import::ImportedBody]) -> Result<Placements> {
        let is_listed = |name: &str| listed.iter().any(|b| b.name == name);
        let mut by_solid: BTreeMap<String, Vec<String>> = BTreeMap::new();
        // In the model file's order, which the job counts in: down the assembly, each branch to its
        // end before the next. The design lists its bodies level by level, so a copy inside a
        // sub-assembly came after one beside it that the file has later.
        // Opening the file makes its occurrences in its own order.
        let place_in: BTreeMap<u64, usize> = s.doc.occurrences.iter().enumerate().rev().map(|(i, o)| (o.id, i)).collect();
        let branch = |path: &[u64]| -> Vec<usize> { path.iter().map(|o| place_in.get(o).copied().unwrap_or(usize::MAX)).collect() };
        let branches: BTreeMap<String, Vec<usize>> =
            s.doc.body_frames(&s.model.state()).into_iter().map(|(name, _, path, _)| (name, branch(&path))).collect();
        let world = s.world_state()?;
        let mut bodies: Vec<_> = world.bodies.iter().collect();
        bodies.sort_by_key(|b| branches.get(&b.name));
        for body in bodies {
            // A body the job lists under its whole name is that one, never a numbered other.
            let whole = [body.name.as_str(), body.definition_name()].into_iter().find(|n| is_listed(n));
            let solid = whole.unwrap_or_else(|| without_number(body.definition_name()));
            by_solid.entry(solid.to_string()).or_default().push(body.name.clone());
        }
        Ok(Placements(by_solid))
    }

    /// The design's names for the solid `name`, in the model file's order.
    fn of(&self, name: &str) -> &[String] {
        self.0.get(name).map_or(&[], Vec::as_slice)
    }
}

/// `Jaw` for `Jaw (2)`; any other name as it is.
fn without_number(name: &str) -> &str {
    let numbered = name.strip_suffix(')').and_then(|n| n.rsplit_once(" ("));
    match numbered {
        Some((base, n)) if !base.is_empty() && n.parse::<u32>().is_ok_and(|n| n >= 2) => base,
        _ => name,
    }
}

/// Brings a job read from its folder into the design's program. The design changes only when all of
/// it has been taken in.
fn bring_in(s: &mut Session, cmd: &'static str, job: import::ImportedJob) -> Result<JobImported> {
    let missing = |n: &&import::Note| matches!(n, import::Note::OperationRefused { .. } | import::Note::NotExported { .. });
    let mut left_out: Vec<String> = job.notes.iter().filter(missing).map(ToString::to_string).collect();
    let (mut editable, mut held_as_is) = (Vec::new(), Vec::new());
    let mut model_unsaid = 0_usize;
    let mut notes: Vec<String> = job.notes.iter().map(ToString::to_string).collect();

    let mut program = (*s.doc.manufacture).clone();
    let mut stored = s.doc.plugin_data.clone();

    // Tools: one the program already holds unchanged is reused; one whose id is taken by a
    // different tool comes in under a new id, and its operations follow it.
    let mut tool_ids: BTreeMap<String, String> = BTreeMap::new();
    let mut tools_added = 0;
    for mut tool in job.tools {
        let theirs = tool.id.clone();
        if let Err(why) = mfg::check_tool(&tool) {
            notes.push(format!("Tool {theirs:?} was left out: {why}"));
            continue;
        }
        match program.tool(&theirs) {
            Some(held) if *held == tool => {}
            Some(_) => {
                tool.id = new_id(s, "tool")?;
                program.tools.push(tool.clone());
                tools_added += 1;
            }
            None => {
                program.tools.push(tool.clone());
                tools_added += 1;
            }
        }
        tool_ids.insert(theirs, tool.id);
    }
    if program.tools.len() > mfg::MAX_TOOLS {
        return Err(bad(cmd, "too many tools in the program"));
    }

    let known = body_names(s)?;
    let fixtures = super::manufacture_fixture_piece::fixture_piece_bodies(s);
    let part_bodies: Vec<String> = known.iter().filter(|b| s.body_visible(b) && !fixtures.contains(*b)).cloned().collect();
    let placements = Placements::of_design(s, &job.bodies)?;
    let mut setup_ids: BTreeMap<String, usize> = BTreeMap::new();
    let mut made_setups = Vec::new();
    for theirs in job.setups {
        let name = check_name(cmd, &theirs.name)?;
        // Bodies the job names are used only where this design has them; the rest are named.
        let found = |list: &[String], what: &str, notes: &mut Vec<String>| -> Vec<String> {
            let mut kept = Vec::new();
            for b in list {
                if known.contains(b) {
                    kept.push(b.clone());
                } else {
                    notes.push(format!("Setup {name:?}: the job's {what} {b:?} is not in this design"));
                }
            }
            kept
        };
        let mut their_parts = found(&theirs.part_bodies, "part body", &mut notes);
        // The job counts a solid's placements in the model file's order; the first when it says none,
        // which is said, since it may be another one the setup cuts.
        if theirs.part_placement.is_none() {
            for part in &their_parts {
                let times = placements.of(part).len();
                if times > 1 {
                    notes.push(format!("Setup {name:?}: part {part:?} is in the model {times} times, and only the first is the setup's part"));
                }
            }
        }
        if let Some(which) = theirs.part_placement
            && let [part] = theirs.part_bodies.as_slice()
        {
            let placed = placements.of(part);
            match usize::try_from(which).ok().and_then(|n| placed.get(n - 1)) {
                Some(one) => their_parts = vec![one.clone()],
                None => notes.push(format!(
                    "Setup {name:?}: the job's part is placement {which} of {part:?}, which is in this design {} time(s), so the first is used",
                    placed.len()
                )),
            }
        }
        let setup_parts = if their_parts.is_empty() { part_bodies.clone() } else { their_parts };
        // A model file keeps a solid once however often it is placed, so the job has one name for
        // all of them: every one is a fixture, or the part check would run through the others.
        let mut fixture_bodies: Vec<String> = Vec::new();
        for b in &theirs.fixture_bodies {
            let placed = placements.of(b);
            if placed.is_empty() {
                notes.push(format!("Setup {name:?}: the job's fixture body {b:?} is not in this design"));
            } else if placed.len() > 1 {
                notes.push(format!("Setup {name:?}: fixture {b:?} is in the model {} times, and all of them are fixtures", placed.len()));
            }
            for one in placed {
                if !fixture_bodies.contains(one) {
                    fixture_bodies.push(one.clone());
                }
            }
        }
        for f in &theirs.fixtures {
            // Placing a library fixture needs its seat and place, which the job doesn't give yet:
            // the model's own fixture body is checked instead.
            let instead = match &f.body {
                Some(b) if fixture_bodies.contains(b) => format!("its body {b:?} from the model is used instead"),
                _ => "nothing stands in for it, so the part check can't see it".to_string(),
            };
            notes.push(format!("Setup {name:?}: library fixture {:?} was not placed ({instead})", f.library));
        }
        let machine = match theirs.machine {
            Some(m) if program.machines.iter().any(|x| x.id == m) => Some(m),
            // A new design has no machines yet: one of the shop's is added, as picking it on the
            // setup does.
            Some(m) => match super::manufacture_machine_library::machines_of(s).into_iter().find(|x| x.id == m) {
                Some(shop) if program.machines.len() < mfg::MAX_MACHINES => {
                    program.machines.push(shop);
                    Some(m)
                }
                _ => {
                    notes.push(format!("Setup {name:?}: machine {m:?} is not one of this design's or the shop's machines, so none is set"));
                    None
                }
            },
            None => None,
        };
        let mut theirs_stock = theirs.stock;
        if let Some(model::Stock::Body { body, .. }) = &theirs_stock {
            if !known.contains(body) {
                // Under go-through the setup still comes in, with stock sized from the part.
                notes.push(format!("Setup {name:?}: its stock body {body:?} is not in this design, so its stock is a box around the part"));
                theirs_stock = None;
            } else if let Some(b) = job.bodies.iter().find(|b| &b.name == body)
                && !matches!(b.role, import::BodyRole::Stock | import::BodyRole::Part)
            {
                notes.push(format!(
                    "Setup {name:?}: its stock body {body:?} is listed as a {} body, not stock",
                    format!("{:?}", b.role).to_lowercase()
                ));
            }
        }
        let mut wcs = theirs.wcs;
        mfg::check_wcs(&mut wcs).map_err(|e| bad(cmd, format!("setup {name:?}: {e}")))?;
        let (stock, stock_rule) = match theirs_stock {
            Some(mut stock) => {
                // Stock from an earlier setup names it by the job's id: point it at the setup made
                // here (cam-import only lets a setup name one before it).
                if let model::Stock::FromSetup { setup, .. } = &mut stock {
                    let at = *setup_ids.get(setup.as_str()).ok_or_else(|| bad(cmd, format!("setup {name:?}: its stock's setup did not come in")))?;
                    setup.clone_from(&program.setups[at].id);
                }
                mfg::check_stock(&stock).map_err(|e| bad(cmd, format!("setup {name:?}: {e}")))?;
                (stock, None)
            }
            // The export gave no stock: a box around the part, as a new setup starts with.
            None if !setup_parts.is_empty() => {
                let (stock, rule) = stock_around(cmd, s, &wcs, &setup_parts, StockAround::default())?;
                (stock, Some(rule))
            }
            None => {
                return Err(bad(
                    cmd,
                    format!("setup {name:?} has no stock and this design has no part to size one from: open the job's model first"),
                ));
            }
        };
        let id = new_id(s, "setup")?;
        setup_ids.insert(theirs.id, program.setups.len());
        made_setups.push(id.clone());
        program.setups.push(model::Setup {
            fixture_avoid: None,
            id,
            name,
            op_number: theirs.op_number,
            machine,
            wcs,
            zero_from: None,
            made_by: None,
            offset_place: None,
            run_on: Vec::new(),
            run_order: Default::default(),
            stock,
            stock_rule,
            fixture_bodies,
            workholding: Vec::new(),
            fixture_links: Vec::new(),
            stock_piece: None,
            stock_typed: None,
            copy_of: None,
            findings: Vec::new(),
            part_bodies: setup_parts,
            operations: Vec::new(),
            material: None,
            material_text: None,
        });
    }
    if program.setups.len() > mfg::MAX_SETUPS {
        return Err(bad(cmd, "too many setups in the program"));
    }

    let st = s.world_state()?;
    let mut made_operations = Vec::new();
    let mut rebuilt_operations = Vec::new();
    let mut sketches = Vec::new();
    let mut cleared = Vec::new();
    for theirs in job.operations {
        if theirs.optional || theirs.protected {
            let marks = [(theirs.optional, "optional"), (theirs.protected, "protected")]
                .into_iter()
                .filter(|m| m.0)
                .map(|m| m.1)
                .collect::<Vec<_>>()
                .join(" and ");
            notes.push(format!("{:?} was {marks} in the other program", theirs.operation.name));
        }
        let model_not_said = theirs.rebuild.as_ref().is_some_and(|r| !r.on_setup_part);
        // An operation whose source toolpath was out of date has no moves to lock: it becomes the
        // live operation its rebuild block describes, with no original kept to compare against
        // (George, 2026-12-10: never recalculated in the other program).
        if theirs.out_of_date {
            let name = theirs.operation.name.clone();
            match out_of_date_op(new_id(s, "op")?, &st, &program, &setup_ids, &tool_ids, theirs, &job.source) {
                Ok((at, live, drawn)) => {
                    sketches.extend(drawn.map(|d| (at, program.setups[at].operations.len(), d)));
                    made_operations.push(live.id.clone());
                    rebuilt_operations.push(live.id.clone());
                    model_unsaid += usize::from(model_not_said);
                    editable.push(name);
                    program.setups[at].operations.push(live);
                }
                Err(why) => leave_out(&mut notes, &mut left_out, &name, &why),
            }
            continue;
        }
        let mut op = theirs.operation;
        let name = op.name.clone();
        let mut claimed = false;
        let bring = || -> std::result::Result<usize, String> {
            let at = *setup_ids.get(&theirs.setup).ok_or("its setup was not imported")?;
            op.tool = tool_ids.get(&op.tool).cloned().ok_or("its tool was left out")?;
            // The item is named by its own checksum, so two jobs never share or overwrite one. A
            // job's word that it was checked, or which model it was made for, is never taken: only
            // this design's own part check sets `checked`, and the model is set once one is
            // imported here and its hash is known.
            let l = locked::locked_of_mut(&mut op.kind).ok_or("it is not an imported toolpath")?;
            l.moves = format!("{}.json", l.moves_hash);
            l.model = None;
            claimed = l.checked.take().is_some();
            mfg::check_operation(&mut op)?;
            let tool = program.tool(&op.tool).ok_or("its tool was left out")?;
            mfg::check_operation_tool(&op, tool)?;
            if program.setups[at].operations.len() >= mfg::MAX_OPERATIONS {
                return Err("its setup is full".into());
            }
            let l = locked::locked_of(&op.kind).ok_or("it is not an imported toolpath")?;
            locked::put(&mut stored, l, theirs.bytes, matches!(op.kind, model::OperationKind::MultiAxis(_)))?;
            Ok(at)
        };
        match bring() {
            Ok(at) => {
                if claimed {
                    cleared.push(name.clone());
                }
                op.id = new_id(s, "op")?;
                // Rebuilt as a live operation when the exporter said what it is; the imported
                // toolpath is then kept suppressed directly under it, to compare with.
                let live = match &theirs.rebuild {
                    None => None,
                    Some(r) => {
                        match rebuilt_op(new_id(s, "op")?, &st, &program, at, stock_of(s, &program, at, 0), &op, &theirs.moves, r, &job.source) {
                            Ok(live) => Some(live),
                            Err(why) => {
                                notes.push(format!("{name:?} came in as an imported toolpath only, not rebuilt: {why}"));
                                if let Some(l) = locked::locked_of_mut(&mut op.kind) {
                                    l.why = why.chars().take(mfg::MAX_LOCKED_REASON_CHARS).collect();
                                }
                                None
                            }
                        }
                    }
                };
                let mut rebuilt = false;
                if let Some((live, drawn)) = live {
                    if program.setups[at].operations.len() + 2 > mfg::MAX_OPERATIONS {
                        notes.push(format!("{name:?} came in as an imported toolpath only, not rebuilt: its setup is full"));
                        if let Some(l) = locked::locked_of_mut(&mut op.kind) {
                            l.why = "its setup is full".into();
                        }
                    } else {
                        let mut live = live;
                        let waits = live.imported.as_ref().is_some_and(|i| i.waits);
                        sketches.extend(drawn.map(|d| (at, program.setups[at].operations.len(), d)));
                        live.suppressed = op.suppressed || waits;
                        op.name = original_name(&op.name);
                        if let Some(l) = locked::locked_of_mut(&mut op.kind) {
                            l.why.clear();
                        }
                        // Only one of the two is ever on.
                        op.suppressed |= !waits;
                        made_operations.push(live.id.clone());
                        rebuilt_operations.push(live.id.clone());
                        model_unsaid += usize::from(model_not_said);
                        program.setups[at].operations.push(live);
                        rebuilt = true;
                    }
                }
                if rebuilt { &mut editable } else { &mut held_as_is }.push(name);
                made_operations.push(op.id.clone());
                program.setups[at].operations.push(op);
            }
            Err(why) => leave_out(&mut notes, &mut left_out, &name, &why),
        }
    }
    // Rebuilt on the setup's part, which may not be what the other program cut it from.
    if model_unsaid > 0 {
        let (are, them) = if model_unsaid == 1 { ("toolpath was", "it") } else { ("toolpaths were", "them") };
        notes.push(format!(
            "The export doesn't say if {model_unsaid} editable {are} made on another model in the other program: check {them} against the part"
        ));
    }
    notes.extend(cleared.iter().map(|name| {
        format!("{name:?} said it was already checked; that was cleared, so it shows as not checked until this design's part check runs")
    }));
    for p in &job.programs {
        let number = p.number.map(|n| format!(" (number {n})")).unwrap_or_default();
        let comment = if p.comment.trim().is_empty() { String::new() } else { format!(", \"{}\"", p.comment.trim()) };
        notes.push(format!(
            "The other program posted {:?}{number}{comment} with {} toolpath(s); Millmold names and numbers its programs by its own rule",
            p.name,
            p.operations.len()
        ));
    }
    if made_operations.is_empty() {
        return Err(bad(cmd, format!("nothing could be imported from this job. {}", notes.join(" "))));
    }

    let doc = s.doc_mut();
    // The lines a trace follows that are no edge of the part, as a sketch named after it.
    for (at, op, drawn) in sketches {
        let Some(live) = program.setups.get_mut(at).and_then(|setup| setup.operations.get_mut(op)) else { continue };
        let kind = FeatureKind::Sketch { plane: PlaneRef::Custom { plane: drawn.plane }, sketch: drawn.sketch };
        // A name already in the design is no reason to lose the sketch.
        let made = match doc.add_feature(kind.clone(), Some(&format!("{} lines", live.name))) {
            Ok(made) => made,
            Err(_) => doc.add_feature(kind, None)?,
        };
        if let model::OperationKind::ThreeAxis(strategy) | model::OperationKind::Positional { strategy, .. } = &mut live.kind
            && let model::Strategy::Trace { sketch_curves, .. } = strategy
        {
            sketch_curves.iter_mut().for_each(|picked| picked.sketch = made);
        }
    }
    doc.manufacture = Arc::new(program);
    doc.plugin_data = stored;
    Ok(JobImported {
        setups: made_setups,
        operations: made_operations,
        rebuilt: rebuilt_operations,
        tools_added,
        model: job.model,
        editable,
        locked: held_as_is,
        left_out,
        notes,
    })
}

/// Names an operation that did not come in, and why, in the notes and in the list of those left out.
fn leave_out(notes: &mut Vec<String>, left_out: &mut Vec<String>, name: &str, why: &str) {
    let line = format!("{name:?} was left out: {why}");
    left_out.push(line.clone());
    notes.push(line);
}

/// The live operation an out-of-date imported operation becomes from its rebuild block alone, and
/// the index of its setup, with the sketch its lines are still to be drawn as, if any. It keeps no original: a gap line says there is nothing to compare it
/// with, and it stays "not compared".
fn out_of_date_op(
    id: String,
    st: &solidcraft_doc::ModelState,
    program: &mfg::Manufacture,
    setup_ids: &BTreeMap<String, usize>,
    tool_ids: &BTreeMap<String, String>,
    theirs: import::ImportedOperation,
    source: &str,
) -> std::result::Result<(usize, model::Operation, Option<super::manufacture_rebuild::NewSketch>), String> {
    let at = *setup_ids.get(&theirs.setup).ok_or("its setup was not imported")?;
    let r = theirs.rebuild.as_ref().ok_or("its toolpath was out of date and the job says nothing else about it")?;
    if program.setups[at].operations.len() >= mfg::MAX_OPERATIONS {
        return Err("its setup is full".into());
    }
    let mut template = theirs.operation;
    template.tool = tool_ids.get(&template.tool).cloned().ok_or("its tool was left out")?;
    let (mut live, drawn) = rebuilt_op(id, st, program, at, None, &template, &[], r, source)?;
    live.suppressed = template.suppressed;
    if let Some(imported) = &mut live.imported {
        imported.original = None;
        // First, so a full list never loses it: the posted program goes by it too.
        imported.gaps.insert(0, model::ImportedFrom::OUT_OF_DATE.into());
        imported.gaps.truncate(model::ImportedFrom::MAX_GAPS);
    }
    mfg::check_operation(&mut live)?;
    Ok((at, live, drawn))
}

/// The name the kept original takes beside its rebuilt operation, within the name length.
fn original_name(name: &str) -> String {
    const SUFFIX: &str = " (imported original)";
    let keep = mfg::MAX_NAME_CHARS.saturating_sub(SUFFIX.chars().count());
    format!("{}{SUFFIX}", name.chars().take(keep).collect::<String>())
}

/// The stock box of setup `at` of `program`, which is not in the design yet, in that setup's WCS: a
/// stock from an earlier setup is that one's box. `None` when it can't be measured.
fn stock_of(s: &Session, program: &mfg::Manufacture, at: usize, depth: usize) -> Option<([f64; 3], [f64; 3])> {
    let setup = program.setups.get(at)?;
    let model::Stock::FromSetup { setup: from, .. } = &setup.stock else {
        return stock_box("cam.job.import", s, &setup.wcs, &setup.stock, 0).ok();
    };
    if depth >= mfg::MAX_SETUPS {
        return None;
    }
    let before = program.setups.iter().position(|x| x.id == *from)?;
    Some(box_in(&program.setups[before].wcs, &setup.wcs, stock_of(s, program, before, depth + 1)?))
}

/// The live operation `id` that `locked` (an imported operation of setup `at`) is rebuilt as from
/// the exporter's block `r`, checked as a hand-made one is. `Err` says why it isn't.
#[allow(clippy::too_many_arguments)]
fn rebuilt_op(
    id: String,
    st: &solidcraft_doc::ModelState,
    program: &mfg::Manufacture,
    at: usize,
    stock: Option<([f64; 3], [f64; 3])>,
    locked: &model::Operation,
    moves: &[model::Move],
    r: &import::Rebuild,
    source: &str,
) -> std::result::Result<(model::Operation, Option<super::manufacture_rebuild::NewSketch>), String> {
    let setup = &program.setups[at];
    let tool = program.tool(&locked.tool).ok_or("its tool was left out")?;
    let made = super::manufacture_rebuild::rebuild(st, setup, stock, locked, tool, moves, r)?;
    let words = [source.trim(), r.source_type.trim()].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(": ");
    let mut live = model::Operation {
        copy_of: None,
        fixture_avoid: None,
        fixtures_ignored: Vec::new(),
        model: None,
        speed_up_light_cuts: true,
        pasted: None,
        free_feed: None,
        note: String::new(),
        formulas: Vec::new(),
        auto: Vec::new(),
        same_size: None,
        both_ways: made.both_ways,
        id,
        name: locked.name.clone(),
        tool: locked.tool.clone(),
        preset: None,
        spindle_rpm: locked.spindle_rpm,
        cutting_feed: locked.cutting_feed,
        plunge_feed: locked.plunge_feed,
        coolant: locked.coolant,
        compensation: locked.compensation,
        kind: made.kind,
        suppressed: false,
        edits: Vec::new(),
        feeds_source: model::FeedsSource::Typed,
        feeds_filled: Vec::new(),
        imported: Some(model::ImportedFrom {
            source: words.chars().take(model::ImportedFrom::MAX_TEXT_CHARS).collect(),
            original: Some(locked.id.clone()),
            gaps: made.gaps.into_iter().take(model::ImportedFrom::MAX_GAPS).collect(),
            compared: None,
            waits: made.waits,
        }),
    };
    mfg::check_operation(&mut live)?;
    mfg::check_operation_tool(&live, tool)?;
    Ok((live, made.sketch))
}

#[cfg(test)]
#[path = "manufacture_job_import_tests.rs"]
mod tests;
