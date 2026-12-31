//! The shop's machine list (`machines.json`): the machines someone added or changed, in a folder
//! every PC reads. It holds only what a person types. The rest of a machine (its axes, pivots,
//! head, post options and times) comes from the built-in machine it started from, so a better
//! built-in reaches every machine made from it, and a hand-edited file can't move an axis.
//!
//! A built-in machine that isn't in the file is in the list as it is; one listed under `removed` is
//! not. Lengths mm, feeds mm/min.
//!
//! The file is hostile input: a machine that is damaged or outside its limits is left out and
//! named. A save changes that one machine in the file's own JSON and leaves everything else in it as
//! it was, also what this build has no place for.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use solidcraft_cam_model::{AxisKind, Machine};

/// The file's name in the machines folder.
pub const FILE: &str = "machines.json";
/// The format this build writes; a higher number is a newer build's file.
pub const FORMAT: &str = "solidcraft-machines";
pub const VERSION: u32 = 1;
/// A larger file is refused unread.
pub const MAX_FILE_BYTES: usize = 4 * 1024 * 1024;
/// The most machines the file may hold.
pub const MAX_MACHINES: usize = 500;
/// The longest name, id or ProShop name, in characters.
pub const MAX_CHARS: usize = 80;
/// The longest travel or table, and the furthest a table is under the spindle, mm (393 in).
const MAX_LENGTH: f64 = 10_000.0;
const MAX_RPM: f64 = 200_000.0;
/// The fastest feed or rapid, mm/min (7,874 in/min).
const MAX_FEED: f64 = 200_000.0;

/// One machine as the file holds it: the built-in it started from, and what was typed over it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// What saved jobs, templates and fixture places find the machine by. It never changes.
    pub id: String,
    /// The built-in machine it started from; its own id for a built-in that was changed.
    pub based_on: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub post: Option<String>,
    /// How far X, Y and Z travel, mm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub travel: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_spindle_rpm: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_feed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rapid_feed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub table: Option<Table>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_setter: Option<bool>,
    /// The tool library's file name, without `.json`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_library: Option<String>,
    /// Its names in ProShop. `None`: as the built-in's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proshop_resources: Option<Vec<String>>,
    /// The machine's STEP model.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<Model>,
    /// Who said its post is proved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proved: Option<Proved>,
}

/// A square table: its size, and how far it is under the spindle nose with Z home.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Table {
    /// Along X and Y, mm.
    pub size: [f64; 2],
    pub below_spindle: f64,
}

/// A STEP file in the machines folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Model {
    /// Its path in the folder.
    pub path: String,
    /// The file's SHA-256 when it was picked, so a changed file is said.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sha256: String,
}

/// The first program ran right on the machine.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Proved {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub by: String,
    /// The day, `yyyy-mm-dd`.
    pub on: String,
    /// What the post went by then ([`post_basis`]): when that has changed, it isn't proved any more.
    pub against: String,
}

/// The file as read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Machines {
    pub entries: Vec<Entry>,
    /// The built-in machines taken off the list.
    pub removed: Vec<String>,
    /// The machines left out, each with why.
    pub problems: Vec<Problem>,
    /// A newer build wrote it: read as far as it goes, never saved over.
    pub newer: bool,
}

/// A machine in the file that can't be used.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub id: String,
    pub why: String,
}

/// A machine of the list, whole.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub machine: Machine,
    /// The built-in it started from.
    pub based_on: String,
    /// What the file holds of it; `None` for a built-in nobody changed.
    pub entry: Option<Entry>,
}

impl Listed {
    /// Whether someone added it, against a built-in one.
    #[must_use]
    pub fn added(&self) -> bool {
        self.machine.id != self.based_on
    }
}

/// Read the file.
///
/// # Errors
/// Bytes that are too many, not JSON, or not a machine list. A single bad machine is not one: it is
/// in [`Machines::problems`].
pub fn read(bytes: &[u8]) -> Result<Machines, String> {
    let file = object(bytes)?;
    let mut out = Machines { newer: version(&file)? > VERSION, ..Machines::default() };
    let none = Vec::new();
    let items = match file.get("machines") {
        None => &none,
        Some(Value::Array(items)) => items,
        Some(_) => return Err(format!("the machines in {FILE} are not a list")),
    };
    if items.len() > MAX_MACHINES {
        return Err(format!("{FILE} holds more than {MAX_MACHINES} machines"));
    }
    for item in items {
        let id = item.get("id").and_then(Value::as_str).unwrap_or_default().to_string();
        match serde_json::from_value::<Entry>(item.clone()).map_err(|e| e.to_string()).and_then(|e| check(&e).map(|()| e)) {
            Ok(e) if out.entries.iter().any(|o| o.id == e.id) => out.problems.push(Problem { id, why: "it is in the file twice".into() }),
            Ok(e) => out.entries.push(e),
            Err(why) => out.problems.push(Problem { id, why }),
        }
    }
    if let Some(Value::Array(ids)) = file.get("removed") {
        out.removed = ids.iter().filter_map(Value::as_str).take(MAX_MACHINES).map(str::to_string).collect();
    }
    Ok(out)
}

fn object(bytes: &[u8]) -> Result<Map<String, Value>, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(format!("{FILE} is over {} MB", MAX_FILE_BYTES >> 20));
    }
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(file)) => Ok(file),
        Ok(_) => Err(format!("{FILE} is not a machine list")),
        Err(e) => Err(format!("{FILE} is damaged: {e}")),
    }
}

fn version(file: &Map<String, Value>) -> Result<u32, String> {
    let tag = file.get("format").and_then(Value::as_str).unwrap_or_default();
    match tag.split_once('/') {
        Some((FORMAT, v)) => v.parse().map_err(|_| format!("{FILE} is not a machine list")),
        _ => Err(format!("{FILE} is not a machine list")),
    }
}

/// Checks what a person typed for a machine.
///
/// # Errors
/// The first thing wrong, in the person's words.
pub fn check(e: &Entry) -> Result<(), String> {
    let word = |what: &str, s: &str| {
        if s.trim().is_empty() || s.trim() != s {
            return Err(format!("the machine needs {what}"));
        }
        if s.chars().count() > MAX_CHARS || s.chars().any(char::is_control) {
            return Err(format!("{what} can be at most {MAX_CHARS} letters"));
        }
        Ok(())
    };
    word("an id", &e.id)?;
    word("a machine to start from", &e.based_on)?;
    word("a name", &e.name)?;
    let within = |what: &str, v: f64, most: f64| {
        if v.is_finite() && v > 0.0 && v <= most { Ok(()) } else { Err(format!("{what} must be more than 0, and no larger than a machine can have")) }
    };
    for (axis, t) in ["X", "Y", "Z"].iter().zip(e.travel.iter().flatten()) {
        within(&format!("the {axis} travel"), *t, MAX_LENGTH)?;
    }
    for (what, v, most) in
        [("the top RPM", e.max_spindle_rpm, MAX_RPM), ("the fastest feed", e.max_feed, MAX_FEED), ("the rapid", e.rapid_feed, MAX_FEED)]
    {
        if let Some(v) = v {
            within(what, v, most)?;
        }
    }
    if let Some(t) = &e.table {
        within("the table's length", t.size[0], MAX_LENGTH)?;
        within("the table's width", t.size[1], MAX_LENGTH)?;
        within("the spindle to table distance", t.below_spindle, MAX_LENGTH)?;
    }
    if let Some(l) = &e.tool_library {
        word("a tool library name", l)?;
        if l.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']) || l.contains("..") || l.ends_with('.') {
            return Err("the tool library is a name, not a path".into());
        }
    }
    for r in e.proshop_resources.iter().flatten() {
        word("a ProShop name", r)?;
    }
    if e.proshop_resources.as_ref().is_some_and(|r| r.len() > 20) {
        return Err("a machine can have at most 20 ProShop names".into());
    }
    if let Some(m) = &e.model
        && !model_path_is_valid(&m.path)
    {
        return Err("the STEP file must be in the machines folder".into());
    }
    Ok(())
}

/// Whether `path` stays in the folder it is relative to, on every PC.
#[must_use]
pub fn model_path_is_valid(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    (lower.ends_with(".step") || lower.ends_with(".stp"))
        && path.len() <= 400
        && !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

/// The machine `e` is, made from the built-in it started from.
///
/// # Errors
/// What is wrong with it, or that this build has no such built-in.
pub fn machine(e: &Entry, built_in: &[Machine]) -> Result<Machine, String> {
    check(e)?;
    let find = |id: &str| built_in.iter().find(|m| m.id == id);
    let Some(base) = find(&e.based_on) else {
        return Err("it was started from a machine this version doesn't have".into());
    };
    if e.id != e.based_on && find(&e.id).is_some() {
        return Err("it has the id of a machine that comes with the app".into());
    }
    let mut m = base.clone();
    if e.id != e.based_on {
        m.id.clone_from(&e.id);
        // Places on that one machine: a G53 move to another's would be wrong on this one.
        m.home_centre = None;
        m.tool_change_position = None;
        m.pivot_measured = false;
        m.proshop_resources.clear();
        if let Some(t) = &mut m.table {
            t.measured = false;
        }
    }
    m.name.clone_from(&e.name);
    if let Some(post) = e.post.as_ref().filter(|p| **p != base.post) {
        let turns = |m: &Machine| m.head_axes.iter().chain(&m.table_axes).any(|a| a.kind == AxisKind::Rotary);
        let with_post = |like: bool| built_in.iter().find(|m| m.post == *post && (!like || turns(m) == turns(base)));
        let Some(donor) = with_post(true).or_else(|| with_post(false)) else {
            return Err(format!("this version has no post {post:?}"));
        };
        m.post.clone_from(post);
        m.post_defaults = donor.post_defaults.clone();
        (m.tcpc, m.dynamic_work_offset) = (donor.tcpc && base.tcpc, donor.dynamic_work_offset && base.dynamic_work_offset);
        m.tool_change_position = None;
        m.home_centre = None;
    }
    if let Some(travel) = e.travel {
        for (address, length) in ['X', 'Y', 'Z'].into_iter().zip(travel) {
            let own = m.head_axes.iter_mut().chain(&mut m.table_axes).filter(|a| a.address == address && a.kind == AxisKind::Linear);
            for a in own {
                // Home stays where it is; the other end moves.
                a.limits.min = Some(a.limits.max.unwrap_or(0.0) - length);
            }
        }
    }
    m.max_spindle_rpm = e.max_spindle_rpm.unwrap_or(m.max_spindle_rpm);
    m.max_feed = e.max_feed.unwrap_or(m.max_feed);
    m.rapid_feed = e.rapid_feed.unwrap_or(m.rapid_feed);
    let half = |address: char| {
        let a = m.head_axes.iter().chain(&m.table_axes).find(|a| a.address == address && a.kind == AxisKind::Linear)?;
        Some((a.limits.min? + a.limits.max?) / 2.0)
    };
    let (x, y) = (half('X'), half('Y'));
    // A round table turns about the pivots, which aren't typed here.
    if let Some(top) = m.table.as_mut().filter(|t| !t.round) {
        let typed = e.table.filter(|t| t.size != top.size || t.below_spindle != -top.middle[2]);
        if let Some(t) = typed {
            top.size = t.size;
            top.middle[2] = -t.below_spindle;
        }
        // Not measured, the middle is taken as the middle of X and Y travel, as for the built-in ones.
        if !top.measured
            && let (Some(x), Some(y)) = (x, y)
        {
            (top.middle[0], top.middle[1]) = (x, y);
        }
    }
    m.tool_setter = e.tool_setter.or(m.tool_setter);
    if e.tool_library.is_some() {
        m.tool_library.clone_from(&e.tool_library);
    }
    if let Some(r) = &e.proshop_resources {
        m.proshop_resources.clone_from(r);
    }
    Ok(m)
}

/// The whole list: the built-in machines in their order (as changed, less the removed), then the
/// added ones. One that can't be made is named in the second list, and a built-in then stands as
/// it came.
#[must_use]
pub fn list(file: &Machines, built_in: &[Machine]) -> (Vec<Listed>, Vec<Problem>) {
    let mut problems = file.problems.clone();
    let mut out = Vec::new();
    for b in built_in.iter().filter(|b| !file.removed.contains(&b.id)) {
        let entry = file.entries.iter().find(|e| e.id == b.id);
        let made = entry.map(|e| (e, machine(e, built_in)));
        out.push(match made {
            Some((e, Ok(machine))) => Listed { machine, based_on: b.id.clone(), entry: Some(e.clone()) },
            Some((e, Err(why))) => {
                problems.push(Problem { id: e.id.clone(), why });
                Listed { machine: b.clone(), based_on: b.id.clone(), entry: None }
            }
            None => Listed { machine: b.clone(), based_on: b.id.clone(), entry: None },
        });
    }
    for e in file.entries.iter().filter(|e| !built_in.iter().any(|b| b.id == e.id)) {
        match machine(e, built_in) {
            Ok(machine) => out.push(Listed { machine, based_on: e.based_on.clone(), entry: Some(e.clone()) }),
            Err(why) => problems.push(Problem { id: e.id.clone(), why }),
        }
    }
    (out, problems)
}

/// What the file would hold of `m` with nothing left to the built-in: a form starts from this.
#[must_use]
pub fn entry_of(m: &Machine, based_on: &str) -> Entry {
    let travel = ['X', 'Y', 'Z'].map(|a| m.travel(a));
    Entry {
        id: m.id.clone(),
        based_on: based_on.to_string(),
        name: m.name.clone(),
        post: Some(m.post.clone()),
        travel: match travel {
            [Some(x), Some(y), Some(z)] => Some([x, y, z]),
            _ => None,
        },
        max_spindle_rpm: Some(m.max_spindle_rpm),
        max_feed: Some(m.max_feed),
        rapid_feed: Some(m.rapid_feed),
        table: m.table.as_ref().filter(|t| !t.round).map(|t| Table { size: t.size, below_spindle: -t.middle[2] }),
        tool_setter: m.tool_setter,
        tool_library: m.tool_library.clone(),
        proshop_resources: (!m.proshop_resources.is_empty()).then(|| m.proshop_resources.clone()),
        model: None,
        proved: None,
    }
}

/// `e` with only what differs from the built-in machine it started from, so a better built-in still
/// reaches the rest.
#[must_use]
pub fn lean(e: &Entry, built_in: &[Machine]) -> Entry {
    let mut out = e.clone();
    let blank = Entry { id: e.id.clone(), based_on: e.based_on.clone(), name: e.name.clone(), ..Entry::default() };
    let Ok(m) = machine(&blank, built_in) else { return out };
    let base = entry_of(&m, &e.based_on);
    fn same<T: PartialEq>(typed: &mut Option<T>, base: &Option<T>) {
        if typed == base {
            *typed = None;
        }
    }
    same(&mut out.post, &base.post);
    same(&mut out.travel, &base.travel);
    same(&mut out.max_spindle_rpm, &base.max_spindle_rpm);
    same(&mut out.max_feed, &base.max_feed);
    same(&mut out.rapid_feed, &base.rapid_feed);
    same(&mut out.table, &base.table);
    same(&mut out.tool_setter, &base.tool_setter);
    same(&mut out.tool_library, &base.tool_library);
    same(&mut out.proshop_resources, &base.proshop_resources);
    out
}

/// An id for a machine called `name` that none of `taken` has.
#[must_use]
pub fn new_id(name: &str, taken: &[&str]) -> String {
    let mut slug = String::new();
    for c in name.chars().take(MAX_CHARS - 10) {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    let slug = if slug.is_empty() { "machine" } else { slug };
    let free = |id: &String| !taken.contains(&id.as_str());
    let first = slug.to_string();
    if free(&first) {
        return first;
    }
    (2..).map(|n: u32| format!("{slug}-{n}")).find(free).unwrap_or(first)
}

/// Everything about `m` that decides what its post writes and how the machine then moves, with the
/// post's own `revision`: a post is proved for as long as this stays the same. Not in it: the name,
/// travels, model and times.
#[must_use]
pub fn post_basis(m: &Machine, revision: u32) -> String {
    let rotary: Vec<_> = m.head_axes.iter().chain(&m.table_axes).filter(|a| a.kind == AxisKind::Rotary).collect();
    let basis = serde_json::json!([
        m.post,
        revision,
        m.post_defaults,
        m.home_centre,
        m.tool_change_position,
        m.tool_setter,
        rotary,
        m.tcpc,
        m.dynamic_work_offset
    ]);
    basis.to_string()
}

/// One change to the file.
#[derive(Clone, Copy, Debug)]
pub enum Change<'a> {
    /// This machine added, or changed. A built-in that was removed is back.
    Put(&'a Entry),
    /// This machine taken off the list; `built_in` ones are remembered as removed.
    Remove { id: &'a str, built_in: bool },
    /// A removed built-in back as it comes.
    Restore(&'a str),
}

/// The file's text with `change` in it; `was` is the file as it is now, `None` for no file yet.
///
/// # Errors
/// A file that isn't a machine list, one a newer build wrote, or a machine that isn't right.
pub fn write(was: Option<&[u8]>, change: Change<'_>) -> Result<String, String> {
    let mut file = match was {
        Some(bytes) => object(bytes)?,
        None => Map::from_iter([("format".to_string(), Value::from(format!("{FORMAT}/{VERSION}")))]),
    };
    if version(&file)? > VERSION {
        return Err(format!("{FILE} was saved by a newer version; update this PC first, or what that one added would be lost"));
    }
    let mut take = |key: &str| match file.remove(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => Ok(items),
        Some(_) => Err(format!("{FILE} is damaged: {key:?} is not a list")),
    };
    let (mut machines, mut removed) = (take("machines")?, take("removed")?);
    let at = |machines: &[Value], id: &str| machines.iter().position(|m| m.get("id").and_then(Value::as_str) == Some(id));
    match change {
        Change::Put(e) => {
            check(e)?;
            removed.retain(|r| r.as_str() != Some(e.id.as_str()));
            let new = serde_json::to_value(e).map_err(|e| e.to_string())?;
            let (i, full) = (at(&machines, &e.id), machines.len() >= MAX_MACHINES);
            match i.and_then(|i| machines.get_mut(i)) {
                Some(old) => *old = over(old, new),
                None if full => return Err("the machine list is full".into()),
                None => machines.push(new),
            }
        }
        Change::Remove { id, built_in } => {
            while let Some(i) = at(&machines, id) {
                machines.remove(i);
            }
            if built_in && !removed.iter().any(|r| r.as_str() == Some(id)) {
                removed.push(Value::from(id));
            }
        }
        Change::Restore(id) => removed.retain(|r| r.as_str() != Some(id)),
    }
    file.insert("machines".into(), Value::Array(machines));
    if !removed.is_empty() {
        file.insert("removed".into(), Value::Array(removed));
    }
    let text = serde_json::to_string_pretty(&Value::Object(file)).map_err(|e| e.to_string())?;
    if text.len() > MAX_FILE_BYTES {
        return Err("the machine list is full".into());
    }
    Ok(text)
}

/// `new` with every field of `old` that this build has no place for.
fn over(old: &Value, new: Value) -> Value {
    const KNOWN: [&str; 14] = [
        "id",
        "based_on",
        "name",
        "post",
        "travel",
        "max_spindle_rpm",
        "max_feed",
        "rapid_feed",
        "table",
        "tool_setter",
        "tool_library",
        "proshop_resources",
        "model",
        "proved",
    ];
    let (Value::Object(old), Value::Object(mut new)) = (old, new.clone()) else { return new };
    for (key, value) in old {
        if !KNOWN.contains(&key.as_str()) {
            new.insert(key.clone(), value.clone());
        }
    }
    Value::Object(new)
}

#[cfg(test)]
#[path = "machines_tests.rs"]
mod tests;
