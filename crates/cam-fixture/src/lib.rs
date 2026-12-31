//! SolidCraft CAM: fixture library files, and placing a setup's workholding around its stock.
//!
//! A fixture library is a folder: `library.json` (a [`FixtureLibrary`] from `solidcraft-cam-model`,
//! tagged `"format": "solidcraft-fixture-library/1"`) and the model files its fixtures name (STEP
//! files or SolidCraft designs), by paths relative to the folder. This crate reads one
//! ([`read`]), checks every fixture ([`check_fixture`]), writes one ([`write`]) and places a
//! setup's workholding ([`place`]). It reads no model file: the app reads those through the kernel.
//!
//! Every file is hostile input: a damaged fixture is left out and reported, never a panic, and the
//! rest of the library still loads. A shop's own fixture models live in its library folder, never
//! in SolidCraft's repository (`cam-plan/INTERFACES.md`).
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#![forbid(unsafe_code)]

pub mod answers;
pub mod built;
pub mod edit;
pub mod holding;
pub mod joint;
pub mod kept;
pub mod left_on;
pub mod levels;
pub mod number;
pub mod pair;
pub mod place;
pub mod reversed;
pub mod saved;
pub mod soft_blank;
pub mod zero_places;

use serde_json::{Map, Value};
use solidcraft_cam_model::{FixtureDef, FixtureKind, FixtureLibrary, Frame, PartRole};
use solidcraft_format::{Family, FormatError, Formats, Newer};

pub use place::{
    Joint, PlaceError, PlacedBody, PlacedFixture, PlacedParallel, PlacedRun, Placement, StockBox, along_line, bottom_of, hold_stock_in, jaw_line,
    jaw_points, joints, mount_place, offset_on_machine, on_a_flat_face, place, place_runs, place_setup, stock_bounds,
};

/// The largest fixture library file read, in bytes.
pub const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
/// The most fixtures one library may hold.
pub const MAX_FIXTURES: usize = 5_000;
/// The most bodies, parts, jaw sets, stations or configurations one fixture may hold.
pub const MAX_ITEMS: usize = 1_000;
/// The most datums (named places for a zero) one fixture may hold.
pub const MAX_DATUMS: usize = 64;
/// Largest length a fixture may hold, mm (100 m): bounds hostile input, never a real fixture.
pub const MAX_LENGTH: f64 = 100_000.0;
/// The file a library folder holds its list in.
pub const LIBRARY_FILE: &str = "library.json";

/// The fixture library file family: its format tag and versions.
pub const FAMILY: Family<'static, LibraryError> = Family {
    app: "SolidCraft",
    noun: "fixture library",
    prefix: "solidcraft-fixture-library/",
    legacy_prefix: None,
    untagged: Some(1),
    aliases: &[],
    formats: Formats { hand: &[], folded: &[], pending: &[] },
};

/// Why a fixture library file was refused as a whole. A single bad fixture is not a refusal: it is
/// left out and listed in [`Imported::problems`].
#[derive(Clone, Debug, PartialEq)]
pub enum LibraryError {
    NotJson(String),
    Format(FormatError),
    TooLarge(String),
    Damaged(String),
    /// Refused on writing: these fixtures would not read back.
    Invalid(Vec<Problem>),
}

impl From<FormatError> for LibraryError {
    fn from(e: FormatError) -> Self {
        LibraryError::Format(e)
    }
}

impl std::fmt::Display for LibraryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LibraryError::NotJson(why) => write!(f, "not a fixture library: {why}"),
            LibraryError::Format(e) => write!(f, "{e}"),
            LibraryError::TooLarge(why) => write!(f, "fixture library too large: {why}"),
            LibraryError::Damaged(why) => write!(f, "damaged fixture library: {why}"),
            LibraryError::Invalid(problems) => {
                let all: Vec<String> = problems.iter().map(ToString::to_string).collect();
                write!(f, "fixture library not saved: {}", all.join("; "))
            }
        }
    }
}

impl std::error::Error for LibraryError {}

/// Something wrong with one fixture: it is left out.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    /// The fixture's place in the file, from 0.
    pub index: usize,
    /// Its id, when it has one.
    pub id: Option<String>,
    pub message: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.id {
            Some(id) => write!(f, "fixture `{id}`: {}", self.message),
            None => write!(f, "fixture {}: {}", self.index + 1, self.message),
        }
    }
}

/// A library as read, with the fixtures left out.
#[derive(Clone, Debug, PartialEq)]
pub struct Imported {
    pub library: FixtureLibrary,
    pub problems: Vec<Problem>,
    /// Set when a newer SolidCraft wrote the file.
    pub newer: Option<Newer>,
}

/// Read a fixture library file (the folder's `library.json`).
///
/// # Errors
/// [`LibraryError`] when it is not a fixture library, is too large, or its fixture list is
/// damaged. A fixture that does not read or fails [`check_fixture`] is left out and reported.
pub fn read(bytes: &[u8]) -> Result<Imported, LibraryError> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(LibraryError::TooLarge(format!("{} bytes, the limit is {MAX_FILE_BYTES}", bytes.len())));
    }
    let mut json: Value = serde_json::from_slice(bytes).map_err(|e| LibraryError::NotJson(e.to_string()))?;
    let (version, applied) = FAMILY.take_version(&mut json)?;
    let newer = FAMILY.newer(version, applied.as_deref());
    FAMILY.upgrade(&mut json, version, applied.as_deref())?;
    let Value::Object(mut obj) = json else {
        return Err(LibraryError::Damaged("expected a JSON object".into()));
    };
    let name = match obj.remove("name") {
        Some(Value::String(s)) => s,
        Some(_) => return Err(LibraryError::Damaged("`name` is not text".into())),
        None => String::new(),
    };
    let entries = match obj.remove("fixtures") {
        Some(Value::Array(list)) => list,
        Some(_) => return Err(LibraryError::Damaged("`fixtures` is not a list".into())),
        None => return Err(LibraryError::Damaged("no `fixtures`".into())),
    };
    if entries.len() > MAX_FIXTURES {
        return Err(LibraryError::TooLarge(format!("{} fixtures, the limit is {MAX_FIXTURES}", entries.len())));
    }
    // A default naming a fixture left out below is kept, so a later fix brings it back; a reader
    // falls back to no default when it names none of the fixtures read.
    let default_fixture = match obj.remove("default_fixture") {
        Some(Value::String(s)) => Some(s),
        None | Some(Value::Null) => None,
        Some(_) => return Err(LibraryError::Damaged("`default_fixture` is not text".into())),
    };
    let mut problems = Vec::new();
    let mut fixtures: Vec<FixtureDef> = Vec::with_capacity(entries.len());
    for (index, entry) in entries.into_iter().enumerate() {
        let id = entry.get("id").and_then(Value::as_str).map(str::to_owned);
        match serde_json::from_value::<FixtureDef>(entry) {
            Ok(def) => {
                if fixtures.iter().any(|f| f.id == def.id) {
                    problems.push(Problem { index, id, message: "its id is already used by an earlier fixture".into() });
                } else if let Err(message) = check_fixture(&def) {
                    problems.push(Problem { index, id, message });
                } else {
                    fixtures.push(def);
                }
            }
            Err(e) => problems.push(Problem { index, id, message: format!("does not read: {e}") }),
        }
    }
    Ok(Imported { library: FixtureLibrary { name, fixtures, default_fixture }, problems, newer })
}

/// Write a fixture library file: pretty JSON with its format tag. Refused when any fixture fails
/// [`check_fixture`] or two share an id, so a saved file always opens whole.
///
/// # Errors
/// [`LibraryError::Invalid`] naming each such fixture.
pub fn write(library: &FixtureLibrary) -> Result<String, LibraryError> {
    serde_json::to_string_pretty(&Value::Object(to_json(library)?)).map_err(|e| LibraryError::Damaged(e.to_string()))
}

/// The library checked and as it is saved, its format tag first.
fn to_json(library: &FixtureLibrary) -> Result<Map<String, Value>, LibraryError> {
    let mut problems = Vec::new();
    for (index, def) in library.fixtures.iter().enumerate() {
        let id = Some(def.id.clone());
        if library.fixtures[..index].iter().any(|f| f.id == def.id) {
            problems.push(Problem { index, id, message: "its id is already used by an earlier fixture".into() });
        } else if let Err(message) = check_fixture(def) {
            problems.push(Problem { index, id, message });
        }
    }
    if let Some(d) = &library.default_fixture
        && !library.fixtures.iter().any(|f| &f.id == d)
    {
        problems.push(Problem { index: library.fixtures.len(), id: Some(d.clone()), message: "the default fixture is not in the library".into() });
    }
    if !problems.is_empty() {
        return Err(LibraryError::Invalid(problems));
    }
    let body = serde_json::to_value(library).map_err(|e| LibraryError::Damaged(e.to_string()))?;
    let mut out = Map::new();
    out.insert("format".into(), Value::String(FAMILY.format_string(FAMILY.current())));
    if let Value::Object(fields) = body {
        out.extend(fields);
    }
    Ok(out)
}

fn length(name: &str, v: f64) -> Result<(), String> {
    if v.is_finite() && v.abs() <= MAX_LENGTH { Ok(()) } else { Err(format!("`{name}` must be a finite length of at most {MAX_LENGTH} mm")) }
}

fn positive(name: &str, v: f64) -> Result<(), String> {
    length(name, v)?;
    if v > 0.0 { Ok(()) } else { Err(format!("`{name}` must be above 0")) }
}

fn frame(name: &str, f: &Frame) -> Result<(), String> {
    f.origin.iter().try_for_each(|&c| length(name, c))?;
    place::rigid(f, name).map(|_| ()).map_err(|e| e.0)
}

fn items(name: &str, n: usize) -> Result<(), String> {
    if n <= MAX_ITEMS { Ok(()) } else { Err(format!("more than {MAX_ITEMS} {name}")) }
}

fn text(name: &str, s: &str) -> Result<(), String> {
    if s.trim().is_empty() || s.chars().count() > 500 { Err(format!("`{name}` must be text of 1 to 500 characters")) } else { Ok(()) }
}

/// 64 lower-case hex digits.
fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A model path: relative to the library folder, `/` between names, no `..`, no drive or root.
pub fn model_path_is_valid(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1000
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains(':')
        && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

/// Check one fixture: every value in range, every frame unit and square, every reference found,
/// and the pieces its kind needs. The message names the first thing wrong.
///
/// # Errors
/// The first problem, in words for the person who made the fixture.
pub fn check_fixture(def: &FixtureDef) -> Result<(), String> {
    text("id", &def.id)?;
    text("name", &def.name)?;
    text("source", &def.source)?;
    if !model_path_is_valid(&def.model.path) {
        return Err("the model's path must be relative to the library folder, with `/` between names and no `..`".into());
    }
    if !is_sha256(&def.model.sha256) {
        return Err("the model's sha256 must be 64 lower-case hex digits".into());
    }
    if let Some(link) = &def.proshop
        && !edit::proshop_link_is_valid(link)
    {
        return Err(format!("the ProShop link must start with https:// and be at most {} characters, with no spaces", edit::MAX_LINK_CHARS));
    }
    items("parts", def.parts.len())?;
    items("jaw sets", def.jaw_sets.len())?;
    items("mounts", def.mounts.len())?;
    items("stations", def.stations.len())?;
    items("configurations", def.configs.len())?;
    if def.parts.is_empty() {
        return Err("it needs at least one part".into());
    }
    for p in &def.parts {
        text("part name", &p.name)?;
        items("bodies", p.bodies.len())?;
        if p.bodies.is_empty() {
            return Err(format!("part `{}` has no bodies", p.name));
        }
    }
    for f in def.mounts.iter() {
        frame("mount", f)?;
    }
    for f in def.stations.iter() {
        frame("station", f)?;
    }
    if def.datums.len() > MAX_DATUMS {
        return Err(format!("more than {MAX_DATUMS} datums"));
    }
    for (i, d) in def.datums.iter().enumerate() {
        text("datum id", &d.id)?;
        text("datum name", &d.name)?;
        frame("datum", &d.frame)?;
        if def.datums[..i].iter().any(|e| e.id == d.id) {
            return Err(format!("datum id `{}` is used twice", d.id));
        }
        if d.moves_with_jaw && def.slide.is_none() {
            return Err(format!("datum `{}` moves with the jaw, but the fixture has no slide", d.id));
        }
        if d.moves_with_jaw && d.on_fixed_jaw {
            return Err(format!("datum `{}` is on both jaws: say which one it rides", d.id));
        }
        if d.on_fixed_jaw && def.slide.is_none() {
            return Err(format!("datum `{}` rides the fixed jaw, but the fixture has no slide", d.id));
        }
    }
    if let Some(seat) = &def.seat {
        frame("seat", &seat.frame)?;
        positive("jaw height", seat.jaw_height)?;
        if let Some(w) = seat.jaw_width {
            length("jaw width", w)?;
            positive("jaw width", w)?;
        }
    }
    if let Some(sl) = &def.slide {
        let Some(seat) = &def.seat else { return Err("a fixture with a slide needs a seat".into()) };
        length("model opening", sl.model_opening)?;
        positive("most opening", sl.open_max)?;
        if sl.model_opening < 0.0 || sl.model_opening > sl.open_max {
            return Err("the model's opening must be between 0 and the most opening".into());
        }
        // The slide must be along the seat's Y.
        let s = place::rigid(&seat.frame, "seat").map_err(|e| e.0)?;
        let axis = solidcraft_math::Vec3::new(sl.axis[0], sl.axis[1], sl.axis[2]);
        let along = s.inverse().vector(axis);
        if !(along.x.abs() <= place::FRAME_TOL && along.z.abs() <= place::FRAME_TOL && (along.y.abs() - 1.0).abs() <= place::FRAME_TOL) {
            return Err("the slide axis must be a unit direction along the seat's Y".into());
        }
        if !def.parts.iter().any(|p| p.role == PartRole::MovingJaw) && def.jaw_sets.iter().all(|j| j.moving_bodies.is_empty()) {
            return Err("a fixture with a slide needs a moving jaw".into());
        }
    }
    if let Some(min) = def.min_grip {
        length("least grip", min)?;
        if min < 0.0 {
            return Err("`least grip` must not be negative".into());
        }
    }
    if let Some(r) = &def.dovetail {
        if !(r.angle.is_finite() && (0.0..std::f64::consts::FRAC_PI_2).contains(&r.angle)) {
            return Err("the dovetail's angle must be from 0 up to a right angle".into());
        }
        positive("dovetail height", r.height)?;
        positive("least tenon width", r.width_min)?;
        positive("most tenon width", r.width_max)?;
        if r.width_min > r.width_max {
            return Err("the least tenon width is more than the most".into());
        }
    }
    for (i, j) in def.jaw_sets.iter().enumerate() {
        text("jaw set name", &j.name)?;
        items("jaw bodies", j.fixed_bodies.len() + j.moving_bodies.len())?;
        if def.jaw_sets[..i].iter().any(|o| o.name == j.name) {
            return Err(format!("two jaw sets are named `{}`", j.name));
        }
        if let Some(m) = &j.model {
            if !model_path_is_valid(&m.path) {
                return Err(format!(
                    "jaw set `{}`: its model's path must be relative to the library folder, with `/` between names and no `..`",
                    j.name
                ));
            }
            if !is_sha256(&m.sha256) {
                return Err(format!("jaw set `{}`: its model's sha256 must be 64 lower-case hex digits", j.name));
            }
            let has_jaws = def.parts.iter().any(|p| matches!(p.role, PartRole::FixedJaw | PartRole::MovingJaw));
            if has_jaws && j.replaces.is_empty() {
                return Err(format!("jaw set `{}` has its own model, so it must name the fixture's jaw bodies it replaces", j.name));
            }
        }
        if let Some(f) = &j.frame {
            frame("jaw set frame", f)?;
        }
        if let Some(p) = &j.pair {
            // Two different jaws picked in a setup (`pair`): the moving one can be of a file of its own.
            for n in p.fixed.iter().chain(&p.moving) {
                text("jaw set name", n)?;
            }
            if let Some(m) = &p.moving_model
                && !(model_path_is_valid(&m.path) && is_sha256(&m.sha256))
            {
                return Err(format!("jaw set `{}`: its moving jaw's model needs a path in the library folder and a sha256", j.name));
            }
            if let Some(f) = &p.moving_frame {
                frame("jaw set's moving frame", f)?;
            }
            for b in p.blank.iter().flat_map(|b| b.iter()) {
                // 0 is a size nobody typed yet.
                for (what, mm) in [("thickness", b.thickness), ("height", b.height), ("width", b.width)] {
                    length("a soft jaw's size", mm)?;
                    if mm < 0.0 {
                        return Err(format!("jaw set `{}`: a soft jaw's {what} must be more than 0", j.name));
                    }
                }
                if let Some(own) = &b.own {
                    for mm in [own.back, own.bottom, own.height, own.width, own.middle] {
                        length("a hard jaw's size", mm)?;
                    }
                    items("bodies of a hard jaw", own.takes.len())?;
                    for n in &own.takes {
                        text("body name", n)?;
                    }
                }
            }
            if let Some(step) = &p.step {
                positive("the step's depth", step.deep)?;
                positive("how far back the step's edge is", step.back)?;
                length("the step's depth", step.deep)?;
                length("how far back the step's edge is", step.back)?;
            }
        }
        if let Some(d) = j.grip_inset {
            // Below 0 the grip faces stand forward of the jaw faces (stepped soft jaws).
            length("jaw set's grip inset", d)?;
        }
        items("replaced bodies", j.replaces.len())?;
        for b in &j.replaces {
            if !def.parts.iter().any(|p| p.bodies.iter().any(|x| x == b)) {
                return Err(format!("jaw set `{}` replaces body `{b}`, which no part of the fixture has", j.name));
            }
        }
        if let Some(seat) = &j.seat {
            frame("jaw set seat", &seat.frame)?;
            positive("jaw set's jaw height", seat.jaw_height)?;
            if let Some(w) = seat.jaw_width {
                length("jaw set's jaw width", w)?;
                positive("jaw set's jaw width", w)?;
            }
        }
    }
    for (i, c) in def.configs.iter().enumerate() {
        text("configuration name", &c.name)?;
        if def.configs[..i].iter().any(|o| o.name == c.name) {
            return Err(format!("two configurations are named `{}`", c.name));
        }
        if c.plain_jaws && c.jaw_set.is_some() {
            return Err(format!("configuration `{}` names a jaw set and plain jaws both", c.name));
        }
        if let Some(j) = &c.jaw_set
            && !def.jaw_sets.iter().any(|s| &s.name == j)
        {
            return Err(format!("configuration `{}` names jaw set `{j}`, which it does not have", c.name));
        }
        if let Some(g) = c.grip {
            positive("grip", g)?;
        }
        if let Some(cut) = &c.cut {
            check_cut(cut)?;
        }
        if let Some(p) = &c.parallels {
            check_parallels(p, c.grip)?;
        }
        if let Some(r) = &c.reversed {
            check_reversed(r)?;
        }
        if let Some(mm) = c.opening.typed() {
            length("opening", mm)?;
            if mm < 0.0 && !def.slide.is_some_and(|s| s.centering) {
                return Err("`opening` below 0 (jaws flipped past closed) is only for a centering vise".into());
            }
        }
    }
    match def.kind {
        FixtureKind::Vise if def.slide.is_none() => Err("a vise needs a slide and a seat".into()),
        FixtureKind::Dovetail if def.seat.is_none() || def.dovetail.is_none() => Err("a dovetail fixture needs a seat and its tenon's sizes".into()),
        FixtureKind::Plate if def.stations.is_empty() => Err("a plate needs at least one station".into()),
        _ => Ok(()),
    }
}

/// Jaws cut to the part: how far it goes in and the room round it, each a length of 0 or more.
///
/// # Errors
/// Which one is not, in words.
pub fn check_cut(cut: &solidcraft_cam_model::JawCut) -> Result<(), String> {
    for (what, d) in [("how far the part goes into the jaws", cut.into), ("the clearance round the part", cut.clearance)] {
        if !(d.is_finite() && (0.0..=MAX_LENGTH).contains(&d)) {
            return Err(format!("{what} must be a length of 0 or more"));
        }
    }
    Ok(())
}

/// Jaws turned end for end: numbers that can be used, and no more of them than a fixture has jaws.
///
/// # Errors
/// What is wrong, in words.
pub fn check_reversed(r: &solidcraft_cam_model::ReversedJaws) -> Result<(), String> {
    let jaws = || r.turns.iter().flat_map(|t| [&t.fixed, &t.moving]).flatten();
    if r.turns.len() > MAX_ITEMS + 1 || jaws().any(|t| t.bodies.len() > MAX_ITEMS) {
        return Err(format!("the reversed jaws list more than {MAX_ITEMS} jaws"));
    }
    if jaws().any(|t| !reversed::usable(t)) {
        return Err("the reversed jaws' numbers must be lengths".into());
    }
    Ok(())
}

/// A pair of parallels: lengths above 0, and no typed grip beside them (theirs decides it).
///
/// # Errors
/// What is wrong, for the person who typed it.
pub fn check_parallels(p: &solidcraft_cam_model::Parallels, grip: Option<f64>) -> Result<(), String> {
    for (name, v) in [
        ("parallel height", p.height),
        ("fixed-jaw parallel's thickness", p.fixed_thickness),
        ("moving-jaw parallel's thickness", p.moving_thickness),
    ]
    .into_iter()
    .chain(p.length.map(|l| ("parallels' length", l)))
    {
        length(name, v)?;
        positive(name, v)?;
    }
    if grip.is_some() {
        return Err("give the parallels or the grip, not both: the parallels' height sets the grip".into());
    }
    Ok(())
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
