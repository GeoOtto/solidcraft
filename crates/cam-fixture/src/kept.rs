//! What a library file has that this build has no place for stays in it when the library is saved:
//! the notes on a fixture ("GUESSED, not measured: ..."), written by hand or by a script, or a line
//! a newer build added within the same format.

use serde_json::{Map, Value};
use solidcraft_cam_model::FixtureLibrary;

/// [`crate::write`], keeping from `was` (the file's bytes as `library` was read from them) every
/// field [`crate::read`] has no place for, on the fixtures, jaw sets and saved setups still there.
///
/// # Errors
/// As [`crate::write`], and [`crate::LibraryError`] when `was` is not a library.
pub fn write_keeping(library: &FixtureLibrary, was: &[u8]) -> Result<String, crate::LibraryError> {
    let damaged = |e: serde_json::Error| crate::LibraryError::Damaged(e.to_string());
    let mut out = crate::to_json(library)?;
    let raw: Value = serde_json::from_slice(was).map_err(|e| crate::LibraryError::NotJson(e.to_string()))?;
    let known = serde_json::to_value(crate::read(was)?.library).map_err(damaged)?;
    if let (Value::Object(raw), Value::Object(mut known)) = (raw, known) {
        known.insert("format".into(), Value::Null);
        fields(&raw, &known, &mut out);
    }
    serde_json::to_string_pretty(&Value::Object(out)).map_err(damaged)
}

/// A field of `raw` that `known` (the same thing as this build reads it) lacks goes into `out`
/// (as it is saved); one this build knows and `out` lacks was taken out on purpose.
fn fields(raw: &Map<String, Value>, known: &Map<String, Value>, out: &mut Map<String, Value>) {
    for (key, was) in raw {
        match (known.get(key), out.get_mut(key)) {
            (None, None) => {
                out.insert(key.clone(), was.clone());
            }
            (Some(known), Some(out)) => within(was, known, out),
            _ => {}
        }
    }
}

fn within(raw: &Value, known: &Value, out: &mut Value) {
    match (raw, known, out) {
        (Value::Object(raw), Value::Object(known), Value::Object(out)) => fields(raw, known, out),
        // `known` is read from `raw`, so its items are in the same order.
        (Value::Array(raw), Value::Array(known), Value::Array(out)) if raw.len() == known.len() => {
            let same_count = out.len() == known.len();
            for (i, (raw, item)) in raw.iter().zip(known).enumerate() {
                let now = match called(item) {
                    Some(name) if known.iter().filter(|k| called(k) == Some(name)).count() == 1 => out.iter_mut().find(|o| called(o) == Some(name)),
                    Some(_) => None,
                    None if same_count => out.get_mut(i),
                    None => None,
                };
                if let Some(now) = now {
                    within(raw, item, now);
                }
            }
        }
        _ => {}
    }
}

/// What tells an item of a list from the others: its id, else its name.
fn called(item: &Value) -> Option<&str> {
    item.get("id").or_else(|| item.get("name")).and_then(Value::as_str)
}
