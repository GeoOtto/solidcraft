//! The fixes a toolpath made before them must not outlive: a job file keeps toolpaths, and one that
//! could have gouged, crashed or left stock is never taken from it.

use serde_json::Value;
use solidcraft_doc::manufacture::model::Operation;

/// Named fixes, by the kind of toolpath, that make one from before them not to be trusted: it could
/// have gouged, crashed or left stock. Whoever makes such a fix adds a name here for every kind it
/// touches, and never takes one away.
const FIXES: &[(&str, &[&str])] = &[
    ("adaptive2d", &["crumb_after_its_floor", "middle_of_a_near_ring"]),
    ("adaptive3d", &["skin_over_the_flutes", "crumb_after_its_floor", "middle_of_a_near_ring", "skin_off_where_the_shank_goes"]),
];

/// The names of the fixes the toolpaths of `op`'s kind have in this version.
pub(super) fn fixes_of(op: &Operation) -> String {
    let kind = serde_json::to_value(&op.kind).ok();
    let named =
        kind.as_ref().and_then(|k| k.get("strategy").and_then(Value::as_str).or_else(|| k.get("kind").and_then(Value::as_str))).unwrap_or_default();
    FIXES.iter().filter(|(k, _)| *k == named).flat_map(|(_, names)| names.iter().copied()).collect::<Vec<_>>().join(",")
}
