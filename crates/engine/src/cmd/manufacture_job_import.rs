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

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;
use solidcraft_cam_import as import;
use solidcraft_doc::manufacture::{self as mfg, model};
use solidcraft_doc::manufacture_locked as locked;

use super::CommandSpec;
use super::manufacture::{body_names, check_name, new_id, stock_around};
use crate::params::bad;
use crate::schema::manufacture::StockAround;
use crate::schema::manufacture_job_import::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const IMPORT: TypedContract<JobImportParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new("cam.job.import", "Import CAM Job", crate::checked!("cam.job.import", job_import))
    .icon("import")
    .contract(&IMPORT)
    .output(output_schema_for::<JobImported>)
    .params("path: the folder of an exported job (job.json, moves/, model) → setups: [id], operations: [id], tools_added, model?, notes: [text]")];

fn job_import(s: &mut Session, p: &Value) -> Result<Value> {
    const CMD: &str = "cam.job.import";
    let r: JobImportParams = crate::schema::read(CMD, p)?;
    let job = import::read(&import::FolderBundle::new(&r.path)).map_err(|e| bad(CMD, e.to_string()))?;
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
        return Err(bad(CMD, "too many tools in the program"));
    }

    let known = body_names(s)?;
    let part_bodies: Vec<String> = known.iter().filter(|b| s.body_visible(b)).cloned().collect();
    let mut setup_ids: BTreeMap<String, usize> = BTreeMap::new();
    let mut made_setups = Vec::new();
    for theirs in job.setups {
        let name = check_name(CMD, &theirs.name)?;
        let mut wcs = theirs.wcs;
        mfg::check_wcs(&mut wcs).map_err(|e| bad(CMD, format!("setup {name:?}: {e}")))?;
        let (stock, stock_rule) = match theirs.stock {
            Some(mut stock) => {
                // Stock from an earlier setup names it by the job's id: point it at the setup made
                // here (cam-import only lets a setup name one before it).
                if let model::Stock::FromSetup { setup, .. } = &mut stock {
                    let at = *setup_ids.get(setup.as_str()).ok_or_else(|| bad(CMD, format!("setup {name:?}: its stock's setup did not come in")))?;
                    setup.clone_from(&program.setups[at].id);
                }
                mfg::check_stock(&stock).map_err(|e| bad(CMD, format!("setup {name:?}: {e}")))?;
                (stock, None)
            }
            // The export gave no stock: a box around the part, as a new setup starts with.
            None if !part_bodies.is_empty() => {
                let (stock, rule) = stock_around(CMD, s, &wcs, &part_bodies, StockAround::default())?;
                (stock, Some(rule))
            }
            None => {
                return Err(bad(
                    CMD,
                    format!("setup {name:?} has no stock and this design has no part to size one from: open the job's model first"),
                ));
            }
        };
        let id = new_id(s, "setup")?;
        setup_ids.insert(theirs.id, program.setups.len());
        made_setups.push(id.clone());
        program.setups.push(model::Setup {
            id,
            name,
            op_number: None,
            machine: None,
            wcs,
            zero_from: None,
            stock,
            stock_rule,
            fixture_bodies: Vec::new(),
            workholding: Vec::new(),
            findings: Vec::new(),
            part_bodies: part_bodies.clone(),
            operations: Vec::new(),
            material: None,
            material_text: None,
        });
    }
    if program.setups.len() > mfg::MAX_SETUPS {
        return Err(bad(CMD, "too many setups in the program"));
    }

    let st = s.world_state()?;
    let mut made_operations = Vec::new();
    let mut rebuilt_operations = Vec::new();
    let mut cleared = Vec::new();
    for theirs in job.operations {
        // An operation whose source toolpath was out of date has no moves to lock; making it from
        // its rebuild block alone comes with the Fusion migration's step-3 import (plan
        // `Plan - Fusion migration (2026-12-10).md`). Until then it is named, never stored empty.
        if theirs.out_of_date {
            notes.push(format!("Operation {} was not brought in: its toolpath was out of date in the other program", theirs.operation.name));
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
                    Some(r) => match rebuilt_op(new_id(s, "op")?, &st, &program, at, &op, &theirs.moves, r, &job.source) {
                        Ok(live) => Some(live),
                        Err(why) => {
                            notes.push(format!("Operation {name:?} came in as an imported toolpath only, not rebuilt: {why}"));
                            None
                        }
                    },
                };
                if let Some(live) = live {
                    if program.setups[at].operations.len() + 2 > mfg::MAX_OPERATIONS {
                        notes.push(format!("Operation {name:?} came in as an imported toolpath only, not rebuilt: its setup is full"));
                    } else {
                        op.name = original_name(&op.name);
                        op.suppressed = true;
                        made_operations.push(live.id.clone());
                        rebuilt_operations.push(live.id.clone());
                        program.setups[at].operations.push(live);
                    }
                }
                made_operations.push(op.id.clone());
                program.setups[at].operations.push(op);
            }
            Err(why) => notes.push(format!("Operation {name:?} was left out: {why}")),
        }
    }
    notes.extend(cleared.iter().map(|name| {
        format!("Operation {name:?} said it was already checked; that was cleared, so it shows as not checked until this design's part check runs")
    }));
    if made_operations.is_empty() {
        return Err(bad(CMD, format!("nothing could be imported from this job. {}", notes.join(" "))));
    }

    let doc = s.doc_mut();
    doc.manufacture = Arc::new(program);
    doc.plugin_data = stored;
    serde_json::to_value(JobImported {
        setups: made_setups,
        operations: made_operations,
        rebuilt: rebuilt_operations,
        tools_added,
        model: job.model,
        notes,
    })
    .map_err(|e| bad(CMD, e.to_string()))
}

/// The name the kept original takes beside its rebuilt operation, within the name length.
fn original_name(name: &str) -> String {
    const SUFFIX: &str = " (imported original)";
    let keep = mfg::MAX_NAME_CHARS.saturating_sub(SUFFIX.chars().count());
    format!("{}{SUFFIX}", name.chars().take(keep).collect::<String>())
}

/// The live operation `id` that `locked` (an imported operation of setup `at`) is rebuilt as from
/// the exporter's block `r`, checked as a hand-made one is. `Err` says why it isn't.
#[allow(clippy::too_many_arguments)]
fn rebuilt_op(
    id: String,
    st: &solidcraft_doc::ModelState,
    program: &mfg::Manufacture,
    at: usize,
    locked: &model::Operation,
    moves: &[model::Move],
    r: &import::Rebuild,
    source: &str,
) -> std::result::Result<model::Operation, String> {
    let setup = &program.setups[at];
    let tool = program.tool(&locked.tool).ok_or("its tool was left out")?;
    let made = super::manufacture_rebuild::rebuild(st, setup, locked, tool, moves, r)?;
    let words = [source.trim(), r.source_type.trim()].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(": ");
    let mut live = model::Operation {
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
        imported: Some(model::ImportedFrom {
            source: words.chars().take(model::ImportedFrom::MAX_TEXT_CHARS).collect(),
            original: Some(locked.id.clone()),
            gaps: made.gaps.into_iter().take(model::ImportedFrom::MAX_GAPS).collect(),
            compared: None,
        }),
    };
    mfg::check_operation(&mut live)?;
    mfg::check_operation_tool(&live, tool)?;
    Ok(live)
}

#[cfg(test)]
#[path = "manufacture_job_import_tests.rs"]
mod tests;
