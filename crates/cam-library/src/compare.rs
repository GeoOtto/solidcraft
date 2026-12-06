//! A re-import, compared with the library already in use before anything is replaced: tools are
//! matched by id (the exporter's stable id), never by number or position, so a tool moved to
//! another pocket is a change to one tool, not a removal and an addition.

use std::collections::{HashMap, HashSet};

use serde_json::Value;
use solidcraft_cam_model::{Tool, ToolLibrary};

use crate::check::ToolRef;

/// Numbers closer than this are the same (a millimetre value written in inches and back).
const SAME_NUMBER: f64 = 1e-9;

/// What a re-import would change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comparison {
    /// Tools only in the new library, in its order.
    pub added: Vec<ToolRef>,
    /// Tools only in the old library, in its order.
    pub removed: Vec<ToolRef>,
    /// Tools in both whose data differs, in the new library's order.
    pub changed: Vec<Changed>,
    /// How many tools are in both and the same.
    pub unchanged: usize,
}

impl Comparison {
    /// Whether the re-import changes nothing.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

/// One tool in both libraries whose data differs.
#[derive(Clone, Debug, PartialEq)]
pub struct Changed {
    /// The tool as it is in the new library.
    pub tool: ToolRef,
    /// The fields that differ, as named in the file (`number`, `diameter`, `holder`, `presets`),
    /// sorted by name.
    pub fields: Vec<String>,
}

/// Compare a re-imported library (`new`) with the one in use (`old`), by tool id. An id used
/// twice in either library is matched on its first use only ([`crate::check`] refuses the
/// others).
pub fn compare(old: &ToolLibrary, new: &ToolLibrary) -> Comparison {
    let old_by_id = first_by_id(&old.tools);
    let new_ids: HashSet<&str> = new.tools.iter().map(|t| t.id.as_str()).collect();
    let mut out = Comparison::default();
    let mut seen: HashSet<&str> = HashSet::new();
    for (index, tool) in new.tools.iter().enumerate() {
        if !seen.insert(tool.id.as_str()) {
            continue;
        }
        match old_by_id.get(tool.id.as_str()) {
            None => out.added.push(ToolRef::of(index, tool)),
            Some(before) => {
                let fields = differing_fields(before, tool);
                if fields.is_empty() {
                    out.unchanged += 1;
                } else {
                    out.changed.push(Changed { tool: ToolRef::of(index, tool), fields });
                }
            }
        }
    }
    let mut seen_old: HashSet<&str> = HashSet::new();
    for (index, tool) in old.tools.iter().enumerate() {
        if seen_old.insert(tool.id.as_str()) && !new_ids.contains(tool.id.as_str()) {
            out.removed.push(ToolRef::of(index, tool));
        }
    }
    out
}

/// The library after a re-import: the new library, and, when `keep_removed`, the old library's
/// tools the new one no longer has, after it, in their old order.
pub fn replace(old: &ToolLibrary, new: &ToolLibrary, keep_removed: bool) -> ToolLibrary {
    let mut out = new.clone();
    if keep_removed {
        let new_ids: HashSet<&str> = new.tools.iter().map(|t| t.id.as_str()).collect();
        let mut seen: HashSet<&str> = HashSet::new();
        for tool in &old.tools {
            if !new_ids.contains(tool.id.as_str()) && seen.insert(tool.id.as_str()) {
                out.tools.push(tool.clone());
            }
        }
    }
    out
}

fn first_by_id(tools: &[Tool]) -> HashMap<&str, &Tool> {
    let mut map = HashMap::new();
    for tool in tools {
        map.entry(tool.id.as_str()).or_insert(tool);
    }
    map
}

/// The top-level fields of two tools that differ, compared as the file holds them.
pub(crate) fn differing_fields(a: &Tool, b: &Tool) -> Vec<String> {
    let (Ok(Value::Object(a)), Ok(Value::Object(b))) = (serde_json::to_value(a), serde_json::to_value(b)) else {
        return vec![String::new()];
    };
    let mut keys: Vec<&String> = a.keys().chain(b.keys()).collect();
    keys.sort();
    keys.dedup();
    keys.into_iter().filter(|k| !same(a.get(*k), b.get(*k))).cloned().collect()
}

/// Whether two JSON values are the same, numbers within [`SAME_NUMBER`].
fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (None | Some(Value::Null), None | Some(Value::Null)) => true,
        (Some(Value::Number(x)), Some(Value::Number(y))) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => (x - y).abs() <= SAME_NUMBER * x.abs().max(y.abs()).max(1.0),
            _ => x == y,
        },
        (Some(Value::Array(x)), Some(Value::Array(y))) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same(Some(x), Some(y))),
        (Some(Value::Object(x)), Some(Value::Object(y))) => x.keys().chain(y.keys()).all(|k| same(x.get(k), y.get(k))),
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

#[cfg(test)]
#[path = "compare_tests.rs"]
mod tests;
