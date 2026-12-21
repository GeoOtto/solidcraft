//! Saving a shared library that someone else saved since it was opened: a three-way merge, tool
//! by tool, by id. `base` is the library as it was opened, `mine` as it is about to be saved,
//! `theirs` as the file holds it now. A tool only one side changed takes that side's change, so
//! two people editing different tools both keep their work; a tool both changed differently is a
//! [`Conflict`] for a person to settle, and nothing is lost meanwhile.

use std::collections::{HashMap, HashSet};

use solidcraft_cam_model::{Tool, ToolLibrary};

use crate::compare::differing_fields;

/// One tool both sides changed differently (or one side changed and the other removed).
#[derive(Clone, Debug, PartialEq)]
pub struct Conflict {
    pub id: String,
    /// The tool as this save has it; `None` when this save removed it.
    pub mine: Option<Tool>,
    /// The tool as the file has it now; `None` when someone else removed it.
    pub theirs: Option<Tool>,
    /// The fields the two versions differ in (empty when one side removed the tool).
    pub fields: Vec<String>,
}

/// Which version of a conflicting tool to keep.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Mine,
    Theirs,
}

/// The merged library, and the conflicts still to settle. Until a conflict is settled the
/// library holds the file's version (`theirs`) of that tool, so saving it as it is loses no one
/// else's work.
#[derive(Clone, Debug, PartialEq)]
pub struct Merged {
    pub library: ToolLibrary,
    pub conflicts: Vec<Conflict>,
}

impl Merged {
    /// T numbers more than one tool of the merged library holds, with those tools' ids in
    /// library order: for example two people each adding a new tool as T12. A post refuses such a
    /// library, so a save should show these and let a person renumber before writing. Read from
    /// the library as it stands, so it follows [`Merged::resolve`].
    pub fn number_clashes(&self) -> Vec<(u32, Vec<String>)> {
        let mut by_number: std::collections::BTreeMap<u32, Vec<String>> = std::collections::BTreeMap::new();
        for tool in &self.library.tools {
            by_number.entry(tool.number).or_default().push(tool.id.clone());
        }
        by_number.into_iter().filter(|(_, ids)| ids.len() > 1).collect()
    }

    /// Settle one conflict by keeping one side. Returns false when there is no conflict with
    /// that id.
    pub fn resolve(&mut self, id: &str, keep: Side) -> bool {
        let Some(at) = self.conflicts.iter().position(|c| c.id == id) else {
            return false;
        };
        let conflict = self.conflicts.remove(at);
        let chosen = match keep {
            Side::Mine => conflict.mine,
            Side::Theirs => conflict.theirs,
        };
        let slot = self.library.tools.iter().position(|t| t.id == id);
        match (slot, chosen) {
            (Some(i), Some(tool)) => {
                if let Some(t) = self.library.tools.get_mut(i) {
                    *t = tool;
                }
            }
            (Some(i), None) => {
                self.library.tools.remove(i);
            }
            (None, Some(tool)) => self.library.tools.push(tool),
            (None, None) => {}
        }
        true
    }
}

fn same(a: &Tool, b: &Tool) -> bool {
    differing_fields(a, b).is_empty()
}

fn by_id(tools: &[Tool]) -> HashMap<&str, &Tool> {
    let mut map = HashMap::new();
    for tool in tools {
        map.entry(tool.id.as_str()).or_insert(tool);
    }
    map
}

/// Merge `mine` (this save) and `theirs` (the file now) from their common `base` (the file as
/// it was opened). The result keeps `theirs`' order, with tools only this save added after it in
/// this save's order. The name and source are this save's when it changed them, else the file's.
pub fn merge(base: &ToolLibrary, mine: &ToolLibrary, theirs: &ToolLibrary) -> Merged {
    let (b, m, t) = (by_id(&base.tools), by_id(&mine.tools), by_id(&theirs.tools));
    let mut tools = Vec::new();
    let mut conflicts = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    let ids = theirs.tools.iter().chain(&mine.tools).chain(&base.tools).map(|tool| tool.id.as_str());
    for id in ids {
        if !seen.insert(id) {
            continue;
        }
        let (was, mine_now, theirs_now) = (b.get(id).copied(), m.get(id).copied(), t.get(id).copied());
        let changed = |now: Option<&Tool>| match (was, now) {
            (Some(a), Some(b)) => !same(a, b),
            (None, None) => false,
            _ => true,
        };
        let keep = match (changed(mine_now), changed(theirs_now)) {
            (false, _) => theirs_now,
            (true, false) => mine_now,
            (true, true) => match (mine_now, theirs_now) {
                (Some(a), Some(b)) if same(a, b) => theirs_now,
                (None, None) => None,
                _ => {
                    let fields = match (mine_now, theirs_now) {
                        (Some(a), Some(b)) => differing_fields(a, b),
                        _ => Vec::new(),
                    };
                    conflicts.push(Conflict { id: id.to_string(), mine: mine_now.cloned(), theirs: theirs_now.cloned(), fields });
                    theirs_now
                }
            },
        };
        if let Some(tool) = keep {
            tools.push(tool.clone());
        }
    }
    let name = if mine.name != base.name { mine.name.clone() } else { theirs.name.clone() };
    let source = if mine.source != base.source { mine.source.clone() } else { theirs.source.clone() };
    let set_by = if mine.set_by != base.set_by { mine.set_by.clone() } else { theirs.set_by.clone() };
    Merged { library: ToolLibrary { name, source, tools, set_by }, conflicts }
}

#[cfg(test)]
#[path = "merge_tests.rs"]
mod tests;
