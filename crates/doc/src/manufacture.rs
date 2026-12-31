//! A design's machining program: the Manufacture workspace's setups and operations, the tools they
//! use and the machines they run on, saved with the design in the shared CAM model's JSON
//! (`solidcraft-cam-model`). The `cam.*` commands make and edit it; toolpaths, simulation and posts
//! read it. Nothing here is geometry: bodies, faces and edges are named, and the strategy crates
//! resolve them.

use serde::{Deserialize, Serialize};

pub use solidcraft_cam_model as model;
use solidcraft_cam_model::{
    Boundary3d, BoundaryAround, CutDirection, FeedFrom, FeedsSource, HeightFrom, HeightRef, HeightRefs, HoleChamfer, Machine, Operation, OperationKind, Passes, Setup,
    SetupFinding, Stock, StockRule, Strategy, SurfaceGroup, SurfaceRole, Tool, Wcs,
};

/// Setups a design may hold.
pub const MAX_SETUPS: usize = 200;
/// Operations one setup may hold.
pub const MAX_OPERATIONS: usize = 500;
/// Tools a design's program may hold.
pub const MAX_TOOLS: usize = 5000;
/// Machines a design's program may hold.
pub const MAX_MACHINES: usize = 100;
/// Longest name (setup, operation) in characters.
pub const MAX_NAME_CHARS: usize = 200;
/// Largest length any CAM value may have, mm (100 m): bounds hostile input, never a real part.
pub const MAX_LENGTH: f64 = 100_000.0;
/// Fastest spindle or feed a value may hold (rpm, mm/min).
pub const MAX_RATE: f64 = 1_000_000.0;

/// The design's machining program. Empty in a design that has none, and then not saved.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Manufacture {
    /// The CAM model version it was saved with ([`solidcraft_cam_model::MODEL_VERSION`]).
    #[serde(default = "model_version")]
    pub model_version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<Tool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub machines: Vec<Machine>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setups: Vec<Setup>,
    /// Customer prints whose callouts were put on the model (`print.to_model`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prints: Vec<crate::manufacture_print::PrintRecord>,
    /// The short part name typed for a control that can't take the shop's whole program name (the
    /// Mazak: `11D6` in `11D6_OP50-1B`). `None`: the end of the part number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_part: Option<String>,
    /// The setups' saved programs, in the order the panel lists them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nc_programs: Vec<crate::manufacture_program::NcProgram>,
    /// Components that were a setup's fixture, cut jaws or stock and that no setup uses any more: a
    /// person changed them, so they stay in the design, and they are still never its part.
    #[serde(default, skip_serializing_if = "std::collections::BTreeSet::is_empty")]
    pub unused_pieces: std::collections::BTreeSet<u64>,
}

/// The longest short part name, in characters: the Mazak's 16 less the shortest ending.
pub const MAX_SHORT_PART: usize = 8;

/// Checks a short part name: letters, digits, `+ - _ .`, not starting with a period or a zero,
/// which is what the Mazak's control takes (operating manual CD55SG0011E, 3-4).
pub fn check_short_part(name: &str) -> Result<(), Refusal> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || "+-_.".contains(c);
    if name.is_empty() || name.len() > MAX_SHORT_PART || !name.chars().all(allowed) || name.starts_with(['0', '.']) {
        return Err(format!("a short part name is 1 to {MAX_SHORT_PART} letters, digits or + - _ . and does not start with 0 or a period"));
    }
    Ok(())
}

fn model_version() -> u32 {
    solidcraft_cam_model::MODEL_VERSION
}

/// The keys a design body's bare name is saved under in a setup. (`bodies` is a fixture model's own,
/// but for the ones in an operation's `model` and in what its boundary's box or its contour goes round.)
const BODY_KEYS: [&str; 4] = ["part_bodies", "fixture_bodies", "body", "also"];

/// Puts the new names of `renames` in `saved`, a part of a saved setup kept under `key`: a body's bare
/// name, and a pick, `<body>::<face or edge>`. A library fixture names the bodies of its own model, so
/// those stay. Whether any changed.
fn follow_bodies(saved: &mut serde_json::Value, key: &str, renames: &std::collections::HashMap<&str, &str>) -> bool {
    use serde_json::Value;
    match saved {
        Value::String(text) => {
            let renamed = match text.rsplit_once("::") {
                Some((body, name)) => renames.get(body).map(|new| format!("{new}::{name}")),
                None => None,
            };
            let bare = || BODY_KEYS.contains(&key).then(|| renames.get(text.as_str()).map(|new| new.to_string())).flatten();
            match renamed.or_else(bare) {
                Some(new) => {
                    *text = new;
                    true
                }
                None => false,
            }
        }
        // Every one is followed, so no short cut at the first.
        Value::Array(items) => items.iter_mut().fold(false, |any, v| follow_bodies(v, key, renames) | any),
        Value::Object(fields) => {
            let on_library = fields.contains_key("fixture");
            fields.iter_mut().filter(|(k, _)| k.as_str() != "workholding" && !(on_library && k.as_str() == "body")).fold(false, |any, (k, v)| {
                follow_bodies(v, if ["model", "around", "silhouette"].contains(&key) && k == "bodies" { "part_bodies" } else { k }, renames) | any
            })
        }
        _ => false,
    }
}

impl Manufacture {
    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
            && self.machines.is_empty()
            && self.setups.is_empty()
            && self.prints.is_empty()
            && self.short_part.is_none()
            && self.nc_programs.is_empty()
            && self.unused_pieces.is_empty()
    }

    pub fn setup(&self, id: &str) -> Option<&Setup> {
        self.setups.iter().find(|s| s.id == id)
    }

    pub fn setup_mut(&mut self, id: &str) -> Option<&mut Setup> {
        self.setups.iter_mut().find(|s| s.id == id)
    }

    /// Follows design bodies renamed (`renames`: old name to new) in every setup: its part, stock and
    /// fixture bodies, its zero, and the picks of its toolpaths and the fixtures they ignore. Whether anything named one of them.
    pub fn rename_bodies(&mut self, renames: &std::collections::HashMap<&str, &str>) -> bool {
        let mut any = false;
        for setup in &mut self.setups {
            let Ok(mut saved) = serde_json::to_value(&*setup) else { continue };
            if !follow_bodies(&mut saved, "", renames) {
                continue;
            }
            match serde_json::from_value(saved) {
                Ok(renamed) => {
                    let fixtures = std::mem::replace(setup, renamed).fixture_bodies;
                    // A toolpath ignores a fixture from the library by its id, which may read like a body.
                    for name in setup.operations.iter_mut().flat_map(|op| &mut op.fixtures_ignored).filter(|n| fixtures.contains(n)) {
                        if let Some(new) = renames.get(name.as_str()) {
                            *name = new.to_string();
                        }
                    }
                    any = true;
                }
                Err(e) => log::warn!("setup {} doesn't follow a renamed body: {e}", setup.id),
            }
        }
        any
    }

    /// Before a toolpath comes into setup `id`: its programs that were posted keep the toolpaths
    /// they have, also one that was saved as taking all of the setup's.
    pub fn keep_posted_toolpaths(&mut self, id: &str) {
        let Some(setup) = self.setups.iter().find(|s| s.id == id) else { return };
        for p in self.nc_programs.iter_mut().filter(|p| p.setup == id && p.last_post.is_some() && p.operations.is_none()) {
            p.operations = Some(setup.operations.iter().map(|o| o.id.clone()).collect());
        }
    }

    /// Calls setup `id` `name`, and what the setup made after it says of it by its old name too.
    pub fn rename_setup(&mut self, id: &str, name: &str) {
        let Some(setup) = self.setup_mut(id) else { return };
        let was = std::mem::replace(&mut setup.name, name.to_string());
        self.setup_renamed(id, &was);
    }

    /// What the setups cut from setup `id`'s stock say of it by its old name `was` says its name now,
    /// and so do the other versions of its op that had that name: they are one op, and their
    /// programs one name.
    pub fn setup_renamed(&mut self, id: &str, was: &str) {
        let Some(setup) = self.setup(id).filter(|x| x.name != was) else { return };
        let (name, op) = (setup.name.clone(), setup.op_id().to_string());
        let mut renamed = vec![id.to_string()];
        for x in self.setups.iter_mut().filter(|x| x.op_id() == op && x.name == was) {
            x.name.clone_from(&name);
            renamed.push(x.id.clone());
        }
        let from_one = |x: &model::Setup| matches!(&x.stock, Stock::FromSetup { setup, .. } if renamed.contains(setup));
        for x in self.setups.iter_mut().filter(|x| from_one(x)) {
            for f in &mut x.findings {
                if let SetupFinding::PieceNotCopied { from, .. } = f
                    && from == was
                {
                    from.clone_from(&name);
                }
            }
        }
    }

    /// The design components that are or show a fixture, cut jaws or the stock of any setup, or were
    /// and stayed in the design: never the part, so what is made or counted from the whole design
    /// leaves them out.
    pub fn workholding(&self) -> std::collections::BTreeSet<u64> {
        self.workholding_used().into_iter().chain(self.unused_pieces.iter().copied()).filter(|c| *c != 0).collect()
    }

    /// The ones of [`Self::workholding`] that a setup has now.
    pub fn workholding_used(&self) -> std::collections::BTreeSet<u64> {
        let uses = self.setups.iter().flat_map(|s| &s.workholding);
        let own = uses.flat_map(|u| [&u.piece, &u.jaws]).flatten().map(|p| p.component);
        let linked = self.setups.iter().flat_map(|s| &s.fixture_links).map(|l| l.component);
        let stock = self.setups.iter().filter_map(|s| s.stock_piece.as_ref()).map(|p| p.component);
        own.chain(linked).chain(stock).filter(|c| *c != 0).collect()
    }

    /// The setup holding operation `id`, and the operation's index in it.
    pub fn find_operation(&self, id: &str) -> Option<(usize, usize)> {
        self.setups.iter().enumerate().find_map(|(si, s)| s.operations.iter().position(|o| o.id == id).map(|oi| (si, oi)))
    }

    pub fn tool(&self, id: &str) -> Option<&Tool> {
        self.tools.iter().find(|t| t.id == id)
    }

    /// Operations that cut with tool `id`, by id.
    pub fn operations_using_tool(&self, id: &str) -> Vec<String> {
        self.setups.iter().flat_map(|s| s.operations.iter()).filter(|o| o.tool == id).map(|o| o.id.clone()).collect()
    }
}

/// Why a value can't be saved, in words for the person who typed it.
pub type Refusal = String;

fn finite(name: &str, v: f64) -> Result<(), Refusal> {
    if v.is_finite() && v.abs() <= MAX_LENGTH.max(MAX_RATE) { Ok(()) } else { Err(format!("`{name}` must be a finite number")) }
}

fn length(name: &str, v: f64) -> Result<(), Refusal> {
    if v.is_finite() && v.abs() <= MAX_LENGTH { Ok(()) } else { Err(format!("`{name}` must be a finite length of at most {MAX_LENGTH} mm")) }
}

fn non_negative_length(name: &str, v: f64) -> Result<(), Refusal> {
    length(name, v)?;
    if v < 0.0 { Err(format!("`{name}` must not be negative")) } else { Ok(()) }
}

fn positive_length(name: &str, v: f64) -> Result<(), Refusal> {
    length(name, v)?;
    if v > 0.0 { Ok(()) } else { Err(format!("`{name}` must be above 0")) }
}

fn rate(name: &str, v: f64) -> Result<(), Refusal> {
    if v.is_finite() && (0.0..=MAX_RATE).contains(&v) { Ok(()) } else { Err(format!("`{name}` must be between 0 and {MAX_RATE}")) }
}

fn point(name: &str, p: &[f64; 3]) -> Result<(), Refusal> {
    p.iter().try_for_each(|&c| length(name, c))
}

fn norm(v: &[f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn dot(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// A direction: finite and not zero. Normalised by the caller with [`unit`].
fn direction(name: &str, v: &[f64; 3]) -> Result<(), Refusal> {
    if v.iter().all(|c| c.is_finite()) && norm(v) > 1e-9 { Ok(()) } else { Err(format!("`{name}` must be a direction, not zero")) }
}

/// `v` scaled to length 1; a zero vector stays zero (callers check [`direction`] first).
pub fn unit(v: [f64; 3]) -> [f64; 3] {
    let n = norm(&v);
    if n > 1e-12 { [v[0] / n, v[1] / n, v[2] / n] } else { v }
}

/// A name a person typed: not blank, not too long.
pub fn name_is_valid(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= MAX_NAME_CHARS
}

/// Checks a setup's material: the materials-file id and the job's own words, each not blank and
/// not too long when set. Whether the id is in the shop's file is not known here; an unknown id
/// is treated as no material when feeds are worked out.
pub fn check_material(material: Option<&str>, material_text: Option<&str>) -> Result<(), Refusal> {
    for (field, value) in [("material", material), ("material_text", material_text)] {
        if let Some(v) = value
            && !name_is_valid(v)
        {
            return Err(format!("`{field}` must not be blank or longer than {MAX_NAME_CHARS} characters"));
        }
    }
    Ok(())
}

/// Checks a setup's material fields ([`check_material`]); every command that changes a setup
/// runs it, and a loaded design is cleaned with [`drop_bad_names`].
pub fn check_setup_material(setup: &Setup) -> Result<(), Refusal> {
    check_material(setup.material.as_deref(), setup.material_text.as_deref())
}

/// The file a machine's tool library is read from, inside the shared tool library folder:
/// `<name>.json`, after [`check_tool_library`]. Whatever opens a machine's library builds the
/// path only through this, so a name that skipped the machine check still can't leave the folder.
pub fn library_file_name(name: &str) -> Result<String, Refusal> {
    check_tool_library(Some(name))?;
    Ok(format!("{name}.json"))
}

/// Clears the setup materials and machine tool library names a loaded design holds that fail
/// [`check_setup_material`] or [`check_tool_library`], so a hostile file opens with those fields
/// unset instead of failing to open (the design's real work is kept). Returns what was cleared,
/// one line each.
pub fn drop_bad_names(m: &mut Manufacture) -> Vec<String> {
    let mut dropped = Vec::new();
    for setup in &mut m.setups {
        if check_material(setup.material.as_deref(), None).is_err() {
            setup.material = None;
            dropped.push(format!("setup {:?}: material cleared", setup.name));
        }
        if check_material(None, setup.material_text.as_deref()).is_err() {
            setup.material_text = None;
            dropped.push(format!("setup {:?}: material text cleared", setup.name));
        }
        if let Some(why) = setup.offset_place.as_ref().and_then(model::OffsetPlace::problem) {
            setup.offset_place = None;
            dropped.push(format!("setup {:?}: work offset place cleared ({why})", setup.name));
        }
        if setup.run_on.len() > MAX_WORKHOLDING {
            setup.run_on.truncate(MAX_WORKHOLDING);
            dropped.push(format!("setup {:?}: only the first {MAX_WORKHOLDING} other vises it runs on were kept", setup.name));
        }
        // Entries broken as data go, each named; a vise that no longer matches the holding one
        // stays and is said as a finding (Verify Vera, #616).
        let holder = model::holding_use(&setup.workholding).map(|u| u.use_id().to_string());
        let mut kept: Vec<model::RunOn> = Vec::new();
        for r in std::mem::take(&mut setup.run_on) {
            let why = if !setup.workholding.iter().any(|u| u.use_id() == r.use_id) {
                Some("the setup has no such vise")
            } else if kept.iter().any(|k| k.use_id == r.use_id) {
                Some("listed twice")
            } else if holder.as_deref() == Some(r.use_id.as_str()) {
                Some("it holds the setup's own stock")
            } else {
                None
            };
            match why {
                Some(why) => dropped.push(format!("setup {:?}: vise {:?} taken off the vises it also runs on ({why})", setup.name, r.use_id)),
                None => kept.push(r),
            }
        }
        setup.run_on = kept;
        for r in &mut setup.run_on {
            if let Some(why) = r.offset_place.as_ref().and_then(model::OffsetPlace::problem) {
                r.offset_place = None;
                dropped.push(format!("setup {:?}: the work offset place of vise {:?} cleared ({why})", setup.name, r.use_id));
            }
        }
        refresh_run_findings(setup);
        let links = std::mem::take(&mut setup.fixture_links);
        for link in links {
            if let Some(why) = fixture_link_problem(&link, &setup.fixture_links) {
                dropped.push(format!("setup {:?}: fixture link {:?} dropped ({why})", setup.name, link.use_id));
            } else {
                setup.fixture_links.push(link);
            }
        }
    }
    for machine in &mut m.machines {
        if check_tool_library(machine.tool_library.as_deref()).is_err() {
            machine.tool_library = None;
            dropped.push(format!("machine {:?}: tool library name cleared", machine.name));
        }
    }
    dropped.extend(crate::manufacture_print::tidy_prints(&mut m.prints));
    dropped
}

/// Why a setup's fixture link can't be kept beside the ones already kept, if it can't: a use id
/// that is not a fixture's name, no design part (component 0), a jaw set name that can't be one,
/// a use linked twice to one file (the same jaw set), more placements than a setup may hold, or
/// more links than a setup may hold fixtures. Two uses may share a design part (three of one
/// vise).
fn fixture_link_problem(link: &model::FixtureLink, kept: &[model::FixtureLink]) -> Option<&'static str> {
    if kept.len() >= MAX_WORKHOLDING {
        Some("more links than a setup holds fixtures")
    } else if link.use_id.is_empty() {
        // A use's name is never empty (`FixtureUse::use_id` falls back to its fixture's id).
        Some("no fixture named")
    } else if !name_is_valid(&link.use_id) || link.use_id.chars().count() > MAX_FIXTURE_USE_ID {
        Some("not a fixture's name")
    } else if link.component == 0 {
        Some("no design part")
    } else if link.jaw_set.as_ref().is_some_and(|n| !name_is_valid(n)) {
        Some("not a jaw set's name")
    } else if link.occurrences.len() > MAX_WORKHOLDING || link.occurrences.contains(&0) {
        Some("placements that can't be right")
    } else if kept.iter().any(|k| k.use_id == link.use_id && k.jaw_set == link.jaw_set) {
        Some("fixture linked twice")
    } else {
        None
    }
}

/// Checks a machine's tool library name: a plain file name in the shared tool library folder,
/// never a path (no slashes, no `..`, no drive letter).
pub fn check_tool_library(name: Option<&str>) -> Result<(), Refusal> {
    match name.and_then(model::library_name_problem) {
        Some(_) => Err("`tool_library` must be a plain library file name, not a path".into()),
        None => Ok(()),
    }
}

/// Checks a setup's work offset place on the machine (`None` is fine: not known).
pub fn check_offset_place(place: Option<&model::OffsetPlace>) -> Result<(), Refusal> {
    match place.and_then(model::OffsetPlace::problem) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

/// Checks a work coordinate system and makes its axes unit length. X and Z must be at right angles.
pub fn check_wcs(wcs: &mut Wcs) -> Result<(), Refusal> {
    point("wcs.origin", &wcs.origin)?;
    direction("wcs.x_axis", &wcs.x_axis)?;
    direction("wcs.z_axis", &wcs.z_axis)?;
    wcs.x_axis = unit(wcs.x_axis);
    wcs.z_axis = unit(wcs.z_axis);
    if dot(&wcs.x_axis, &wcs.z_axis).abs() > 1e-6 {
        return Err("`wcs.x_axis` and `wcs.z_axis` must be at right angles".into());
    }
    if !wcs.offset.is_valid() {
        return Err("`wcs.offset` must be G54 to G59, or G154 P1 to P99".into());
    }
    Ok(())
}

/// Checks a stock definition. Body and setup references are checked by the caller, which knows
/// the design's bodies and setups.
pub fn check_stock(stock: &Stock) -> Result<(), Refusal> {
    match stock {
        Stock::Box { min, max, tenon } => {
            point("stock.min", min)?;
            point("stock.max", max)?;
            if (0..3).any(|i| max[i] - min[i] <= 1e-9) {
                return Err("`stock.max` must be above `stock.min` on every axis".into());
            }
            if let Some(t) = tenon {
                check_tenon(t, min, max)?;
            }
        }
        Stock::Cylinder { center, radius, z_min, z_max } => {
            point("stock.center", center)?;
            non_negative_length("stock.radius", *radius)?;
            length("stock.z_min", *z_min)?;
            length("stock.z_max", *z_max)?;
            if *radius <= 1e-9 || z_max - z_min <= 1e-9 {
                return Err("a cylinder stock needs a radius and `z_max` above `z_min`".into());
            }
        }
        Stock::Tube { center, outer_radius, inner_radius, z_min, z_max } => {
            point("stock.center", center)?;
            non_negative_length("stock.outer_radius", *outer_radius)?;
            non_negative_length("stock.inner_radius", *inner_radius)?;
            length("stock.z_min", *z_min)?;
            length("stock.z_max", *z_max)?;
            if *inner_radius <= 1e-9 || outer_radius - inner_radius <= 1e-9 || z_max - z_min <= 1e-9 {
                return Err("a tube stock needs `inner_radius` above 0 and below `outer_radius`, and `z_max` above `z_min`".into());
            }
        }
        Stock::Body { .. } => {
            let bodies = stock.bodies();
            if bodies.iter().any(|b| b.trim().is_empty()) {
                return Err("`stock.body` and `stock.also` must name bodies".into());
            }
            if let Some(twice) = bodies.iter().enumerate().find(|(i, b)| bodies[..*i].contains(b)).map(|(_, b)| b) {
                return Err(format!("the stock names the body {twice:?} twice"));
            }
        }
        Stock::FromSetup { setup, .. } if setup.trim().is_empty() => return Err("`stock.setup` must name a setup".into()),
        Stock::FromSetup { cuts, tenon, .. } => {
            if let Some(t) = tenon {
                check_tenon_sizes("stock.tenon", t)?;
            }
            if cuts.len() > MAX_SAW_CUTS {
                return Err(format!("a stock may have at most {MAX_SAW_CUTS} saw cuts"));
            }
            for c in cuts {
                point("stock.cuts.point", &c.point)?;
                let n = c.normal;
                if !(n.iter().all(|v| v.is_finite()) && n.iter().map(|v| v * v).sum::<f64>() > 1e-18) {
                    return Err("a saw cut's `normal` must be a direction, not zero".into());
                }
                if c.note.chars().count() > 500 {
                    return Err("a saw cut's `note` is longer than 500 characters".into());
                }
            }
        }
    }
    Ok(())
}

/// The most saw cuts between two setups.
pub const MAX_SAW_CUTS: usize = 20;

/// The most fixtures one operation may ignore (`Operation.fixtures_ignored`).
pub const MAX_FIXTURES_IGNORED: usize = 50;

/// The longest text saying where one filled speed or feed came from.
pub const MAX_FEED_WORDS: usize = 400;

/// Checks fixture avoid distances (`Setup.fixture_avoid`, `Operation.fixture_avoid`): each a
/// finite length of at least zero. `None` is fine (it follows the setup, then the shop default).
pub fn check_fixture_avoid(name: &str, avoid: Option<&solidcraft_cam_model::FixtureAvoid>) -> Result<(), Refusal> {
    let Some(a) = avoid else { return Ok(()) };
    if !a.is_valid() || a.radial > MAX_LENGTH || a.axial > MAX_LENGTH {
        return Err(format!("`{name}` must hold `radial` and `axial` lengths of at least 0 and at most {MAX_LENGTH} mm"));
    }
    Ok(())
}

/// Checks where an operation's filled speeds and feeds came from: each value once, in few words.
fn check_feeds_filled(op: &Operation) -> Result<(), Refusal> {
    if !op.feeds_filled.is_empty() && is_manual_nc(op) {
        return Err("a Manual NC entry has no speeds or feeds: `feeds_filled` must be empty".into());
    }
    for (i, f) in op.feeds_filled.iter().enumerate() {
        if op.feeds_filled[..i].iter().any(|g| g.field == f.field) {
            return Err(format!("`feeds_filled[{i}]` names a value twice"));
        }
        let words = match &f.from {
            FeedFrom::ShopRow { row } => row,
            FeedFrom::NearestDiameter { row, row_diameter } => {
                if !row_diameter.is_finite() || *row_diameter <= 0.0 {
                    return Err(format!("`feeds_filled[{i}]`: `row_diameter` must be above 0"));
                }
                row
            }
            FeedFrom::ToolPreset { name } => name,
            FeedFrom::MaterialsFile { material } => material,
            FeedFrom::BuiltIn { why } => why,
        };
        if words.chars().count() > MAX_FEED_WORDS {
            return Err(format!("`feeds_filled[{i}]` says more than {MAX_FEED_WORDS} characters"));
        }
    }
    Ok(())
}

/// Checks the fixtures an operation ignores: at most [`MAX_FIXTURES_IGNORED`] distinct names,
/// each a fixture's id within its setup (which the caller, knowing the setup, may check further).
pub fn check_fixtures_ignored(ignored: &[String]) -> Result<(), Refusal> {
    if ignored.len() > MAX_FIXTURES_IGNORED {
        return Err(format!("`fixtures_ignored` holds more than {MAX_FIXTURES_IGNORED} fixtures"));
    }
    for (i, n) in ignored.iter().enumerate() {
        if !name_is_valid(n) || n.chars().count() > MAX_FIXTURE_USE_ID {
            return Err(format!("`fixtures_ignored[{i}]` must be a fixture's name of at most {MAX_FIXTURE_USE_ID} characters"));
        }
        if ignored[..i].contains(n) {
            return Err(format!("`fixtures_ignored` names `{n}` twice"));
        }
    }
    Ok(())
}

/// The most bodies one operation's own model may name (`Operation.model`).
pub const MAX_MODEL_BODIES: usize = 100;

/// Checks an operation's own model: one to [`MAX_MODEL_BODIES`] distinct body names. A design may
/// have lost one of them since; that is the toolpath's to say, not a reason to refuse the file.
pub fn check_own_model(model: Option<&solidcraft_cam_model::OwnModel>) -> Result<(), Refusal> {
    let Some(model) = model else { return Ok(()) };
    if model.bodies.is_empty() {
        return Err("`model.bodies` names no body; leave `model` out for the setup's part".into());
    }
    if model.bodies.len() > MAX_MODEL_BODIES {
        return Err(format!("`model.bodies` names more than {MAX_MODEL_BODIES} bodies"));
    }
    for (i, n) in model.bodies.iter().enumerate() {
        if n.trim().is_empty() {
            return Err(format!("`model.bodies[{i}]` must be a body's name"));
        }
        if model.bodies[..i].contains(n) {
            return Err(format!("`model.bodies` names `{n}` twice"));
        }
    }
    Ok(())
}

/// The most fixtures one setup's workholding may hold.
pub const MAX_WORKHOLDING: usize = 50;

/// The most characters in a fixture's own id within its setup (`FixtureUse.id`).
pub const MAX_FIXTURE_USE_ID: usize = 64;
/// The longest id or name of the built fixture a use came in with, in characters.
pub const MAX_GROUP_TEXT: usize = 500;

/// The sides of the box a workholding is checked around when the stock's own size isn't known, mm.
const STAND_IN: f64 = 1000.0;

/// A joint by a point of a fixture's own ([`model::PieceJoint`]), and that what else says where the
/// fixture stands goes with it. The error goes on from the joint's name.
fn check_piece_joint(u: &solidcraft_cam_model::FixtureUse, j: &model::PieceJoint) -> Result<(), Refusal> {
    for (what, frame) in [("own", &j.own), ("target", &j.target)] {
        solidcraft_cam_fixture::place::rigid(frame, "joint").map_err(|e| format!(".{what}: {e}"))?;
        point("workholding.joint", &frame.origin)?;
    }
    if j.offset.iter().any(|v| !v.is_finite() || v.abs() > solidcraft_cam_fixture::MAX_LENGTH) || !(j.angle.abs() <= 360.0) {
        return Err(": its offsets must be lengths, and its angle -360 to 360 degrees".into());
    }
    if u.joined.is_some() {
        return Err(": a fixture is joined by its jaws or by a point of its own, not both".into());
    }
    let Some(to) = &j.to else {
        let on = u.config.on.as_ref().is_some_and(|m| m.at.is_some());
        return if on { Ok(()) } else { Err(" is to another fixture, so `config.on` must name it and `config.on.at` say where".into()) };
    };
    if u.config.on.is_some() || u.at.is_none() {
        return Err(" is to the part or stock, so the fixture needs `at` and stands on no other".into());
    }
    for (what, pick) in [("to", &to.to), ("facing", &to.facing)] {
        pick.check().map_err(|e| format!(".to.{what}: {e}"))?;
        if !matches!(pick, model::ZeroPick::Part { .. } | model::ZeroPick::Stock { .. } | model::ZeroPick::Unknown) {
            return Err(format!(".to.{what} must be a place of the part or the stock"));
        }
    }
    if let Some(near) = &to.near {
        point("workholding.joint.to.near", near)?;
    }
    if [to.along, to.out].iter().flatten().any(|v| !v.is_finite() || v.abs() > 1.0 + 1e-6) {
        return Err(".to: `along` and `out` must be directions".into());
    }
    Ok(())
}

/// A setup's workholding: each fixture's definition checked as a library entry would be
/// (`solidcraft_cam_fixture::check_fixture`), each id once (the definition's and the use's own), and every reference it makes (jaw
/// sets, the fixture and station it stands on, a place for one nothing stands on) found, each work
/// offset a register that exists and given to one fixture at most, by
/// placing it around the setup's stock. A body stock or an earlier setup's result has no box here,
/// so its references are checked around a stand-in box. Placement warnings (a shallow grip, an
/// opening past the jaws' range, a tenon that does not fit) are not refusals.
pub fn check_workholding(workholding: &[solidcraft_cam_model::FixtureUse], stock: &Stock) -> Result<(), Refusal> {
    if workholding.len() > MAX_WORKHOLDING {
        return Err(format!("`workholding` holds more than {MAX_WORKHOLDING} fixtures"));
    }
    for (i, u) in workholding.iter().enumerate() {
        solidcraft_cam_fixture::check_fixture(&u.def).map_err(|e| format!("`workholding[{i}]` ({}): {e}", u.def.id))?;
        if u.id.chars().count() > MAX_FIXTURE_USE_ID || u.id.chars().any(char::is_control) {
            return Err(format!("`workholding[{i}].id` must be at most {MAX_FIXTURE_USE_ID} characters, none of them control characters"));
        }
        if workholding[..i].iter().any(|o| o.use_id() == u.use_id()) {
            return Err(format!("`workholding[{i}]`: two fixtures in a setup can not both be known as `{}`", u.use_id()));
        }
        if let Some(o) = u.offset {
            if !o.is_valid() {
                return Err(format!("`workholding[{i}].offset` must be G54 to G59 or an extended offset P1 to P99"));
            }
            if workholding[..i].iter().any(|w| w.offset == Some(o)) {
                return Err(format!("`workholding[{i}].offset`: two fixtures in a setup can not run in the same work offset"));
            }
        }
        if let Some(at) = u.config.on.as_ref().and_then(|m| m.at.as_ref()) {
            solidcraft_cam_fixture::place::rigid(at, "place on the fixture").map_err(|e| format!("`workholding[{i}].config.on.at`: {e}"))?;
            point("workholding.config.on.at", &at.origin)?;
        }
        if let Some(j) = &u.joined {
            j.to.check().map_err(|e| format!("`workholding[{i}].joined.to`: {e}"))?;
            // A spot on the part or stock, never on a fixture: the vise can't stand on itself.
            if !matches!(j.to, model::ZeroPick::Part { .. } | model::ZeroPick::Stock { .. } | model::ZeroPick::Unknown) {
                return Err(format!("`workholding[{i}].joined.to` must be a point of the part or the stock"));
            }
            point("workholding.joined.at", &j.at)?;
            if let Some(near) = &j.near {
                point("workholding.joined.near", near)?;
            }
            if j.offset.iter().any(|v| !v.is_finite() || v.abs() > solidcraft_cam_fixture::MAX_LENGTH) || !(-1..=1).contains(&j.point.end) {
                return Err(format!("`workholding[{i}].joined`: its offsets must be lengths, and `point.end` -1, 0 or 1"));
            }
        }
        if let Some(j) = &u.joint {
            check_piece_joint(u, j).map_err(|e| format!("`workholding[{i}].joint`{e}"))?;
        }
        if let Some(g) = &u.group {
            let named = |t: &str| !t.trim().is_empty() && t.chars().count() <= MAX_GROUP_TEXT && !t.chars().any(char::is_control);
            if ![&g.id, &g.assembly, &g.name].into_iter().all(|t| named(t)) {
                return Err(format!("`workholding[{i}].group`: its id, assembly and name must be text of 1 to {MAX_GROUP_TEXT} characters"));
            }
            if g.proshop.as_deref().is_some_and(|l| !solidcraft_cam_fixture::edit::proshop_link_is_valid(l)) {
                return Err(format!("`workholding[{i}].group.proshop` must be an https:// link"));
            }
        }
        if let Some(at) = &u.at {
            solidcraft_cam_fixture::place::rigid(at, "place").map_err(|e| format!("`workholding[{i}].at`: {e}"))?;
            point("workholding.at", &at.origin)?;
        }
    }
    if workholding.is_empty() {
        return Ok(());
    }
    // Wide enough that nothing meant for the real stock, such as the parallels under it, is refused
    // for want of room; what doesn't fit the real one is said where it is placed.
    let stand_in = match stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => Some(([0.0, 0.0, -STAND_IN], [STAND_IN, STAND_IN, 0.0])),
        _ => None,
    };
    solidcraft_cam_fixture::place(workholding, stock, stand_in).map(|_| ()).map_err(|e| format!("`workholding`: {e}"))
}

/// Stores, as red [`model::SetupFinding::RunLeftOut`] findings, the vises a setup also runs on
/// ([`Setup::run_on`]) that face another way than the one holding the stock, and those that
/// can't be placed; the ones stored before are taken off first. A copy is the holding vise's part
/// moved, never turned (Verify Vera, plan #608). Nothing is refused (George's go-through rule):
/// [`Setup::runs`] leaves those vises out, and the setup sheet, Post and Simulate say so. The
/// other reasons a listed vise can't run need no placing and are worked out each time
/// ([`Setup::run_findings`]). Called whenever the workholding or `run_on` changes, and on load.
pub fn refresh_run_findings(setup: &mut Setup) {
    refresh_stored_run_findings(setup);
}

/// The copy of `setup` that the sheet, Post and Simulate read: its stored run findings made
/// fresh ([`refresh_run_findings`]), then the findings worked out each time added
/// ([`Setup::with_pre_op_findings`]: the pre-op link, the offset, the runs). In that order, so the
/// refresh never takes off a worked-out run finding (Verify Vera, #616).
#[must_use]
pub fn setup_for_readers(setups: &[Setup], setup: &Setup) -> Setup {
    let mut fresh = setup.clone();
    refresh_run_findings(&mut fresh);
    fresh.with_pre_op_findings(setups)
}

/// A vise of a setup, and why the same part can't be cut in it too ([`same_part`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SamePart {
    /// The vise: a [`model::FixtureUse::use_id`] of the setup's workholding.
    pub use_id: String,
    /// `None`: it can be, or it is the one holding the stock.
    pub why: Option<String>,
}

/// The vises of `setup`, the one holding the stock first, and for each other one why the same part
/// can't be cut in it too once it is set up alike ([`Setup::hold_alike`]), if it can't. Empty with
/// fewer than two.
#[must_use]
pub fn same_part(setup: &Setup) -> Vec<SamePart> {
    let Some(holder) = model::holding_use(&setup.workholding) else { return Vec::new() };
    let others: Vec<&str> =
        setup.workholding.iter().filter(|u| u.def.seat.is_some() && u.use_id() != holder.use_id()).map(model::FixtureUse::use_id).collect();
    if others.is_empty() {
        return Vec::new();
    }
    let mut out = vec![SamePart { use_id: holder.use_id().to_string(), why: None }];
    for id in others {
        let mut with = Setup { operations: Vec::new(), ..setup.clone() };
        let at = with.run_on.iter().position(|r| r.use_id == id).unwrap_or_else(|| {
            with.run_on.push(model::RunOn { use_id: id.to_string(), offset_place: None });
            with.run_on.len() - 1
        });
        with.hold_alike();
        refresh_run_findings(&mut with);
        let stored = || {
            with.findings.iter().find_map(|f| match f {
                model::SetupFinding::RunLeftOut { fixture, why } if fixture == id => Some(why.clone()),
                _ => None,
            })
        };
        let why = with.run_problem(at).or_else(stored).map(|why| why.split_once(" is left out: ").map_or(why.clone(), |(_, w)| w.to_string()));
        out.push(SamePart { use_id: id.to_string(), why });
    }
    out
}

fn refresh_stored_run_findings(setup: &mut Setup) {
    setup.findings.retain(|f| !matches!(f, model::SetupFinding::RunLeftOut { .. }));
    let Some(holder) = solidcraft_cam_model::holding_use(&setup.workholding) else { return };
    let holder = holder.use_id().to_string();
    let mut usable: Vec<String> = Vec::new();
    for (i, r) in setup.run_on.iter().enumerate() {
        if r.use_id != holder && setup.run_problem(i).is_none() && !usable.contains(&r.use_id) {
            usable.push(r.use_id.clone());
        }
    }
    if usable.is_empty() {
        return;
    }
    let stand_in = match &setup.stock {
        Stock::Body { .. } | Stock::FromSetup { .. } => Some(([0.0, 0.0, -1.0], [1.0, 1.0, 0.0])),
        _ => None,
    };
    let placed = solidcraft_cam_fixture::place(&setup.workholding, &setup.stock, stand_in).ok();
    let frame_of = |id: &str| placed.as_ref().and_then(|p| p.fixtures.iter().find(|f| f.id == id)).map(|f| f.frame);
    let same = |p: [f64; 3], q: [f64; 3]| p.iter().zip(q).all(|(x, y)| (x - y).abs() <= 1e-9);
    let mut found = Vec::new();
    for name in usable {
        let why = match (frame_of(&holder), frame_of(&name)) {
            (Some(a), Some(b)) if same(a.x_axis, b.x_axis) && same(a.z_axis, b.z_axis) => continue,
            (Some(_), Some(_)) => format!("{name} is left out: it faces another way than {holder}, and a copy must face the same way"),
            _ => format!("{name} is left out: the vises could not be placed on the table"),
        };
        found.push(model::SetupFinding::RunLeftOut { fixture: name, why });
    }
    setup.findings.extend(found);
}

/// Checks how a stock was sized: offsets finite lengths of at least 0, a rounding step above 0.
pub fn check_stock_rule(r: &StockRule) -> Result<(), Refusal> {
    if let StockRule::RelativeBox { extra: Some(extra), .. } = r
        && !extra.iter().all(|v| v.is_finite() && v.abs() <= MAX_LENGTH)
    {
        return Err("`stock_rule.extra` must be finite lengths".into());
    }
    let (StockRule::RelativeBox { side, top, bottom, round_to, .. } | StockRule::RelativeCylinder { side, top, bottom, round_to }) = r;
    non_negative_length("stock_rule.side", *side)?;
    non_negative_length("stock_rule.top", *top)?;
    non_negative_length("stock_rule.bottom", *bottom)?;
    if let Some(step) = round_to {
        non_negative_length("stock_rule.round_to", *step)?;
        if *step <= 1e-6 {
            return Err("`stock_rule.round_to` must be above 0".into());
        }
    }
    Ok(())
}

/// A dovetail tenon on box stock: its sizes, and room for it in the box. The tenon is the box's
/// bottom `height`, `width` wide at its root (where it meets the stock) and widening away from it
/// at `angle`; its far face ([`solidcraft_cam_model::Tenon::far_width`]) must fit across the box,
/// so the box's outline from above stays the stock's outline (`cam_model::Tenon`).
fn check_tenon(t: &solidcraft_cam_model::Tenon, min: &[f64; 3], max: &[f64; 3]) -> Result<(), Refusal> {
    check_tenon_sizes("stock.tenon", t)?;
    if t.height > max[2] - min[2] {
        return Err("`stock.tenon.height` must be above 0 and at most the stock's height".into());
    }
    let across = match t.along {
        solidcraft_cam_model::StockAxis::X => max[1] - min[1],
        solidcraft_cam_model::StockAxis::Y => max[0] - min[0],
    };
    let foot = t.far_width();
    if !(foot.is_finite() && foot <= across) {
        return Err("the dovetail tenon is wider at its foot than the stock across it".into());
    }
    Ok(())
}

/// A tenon's own sizes, wherever it is (`name` is the field it is under): a width and height
/// above 0 and an angle from 0 up to a right angle.
fn check_tenon_sizes(name: &str, t: &solidcraft_cam_model::Tenon) -> Result<(), Refusal> {
    length(&format!("{name}.width"), t.width)?;
    length(&format!("{name}.height"), t.height)?;
    if !t.angle.is_finite() || !(0.0..std::f64::consts::FRAC_PI_2).contains(&t.angle) {
        return Err(format!("`{name}.angle` must be from 0 up to a right angle (radians)"));
    }
    if t.width <= 1e-9 {
        return Err(format!("`{name}.width` must be above 0"));
    }
    if t.height <= 1e-9 {
        return Err(format!("`{name}.height` must be above 0"));
    }
    if !t.far_width().is_finite() || t.far_width() > MAX_LENGTH {
        return Err(format!("`{name}` is wider at its far face than {MAX_LENGTH} mm"));
    }
    Ok(())
}

fn check_passes(p: &Passes) -> Result<(), Refusal> {
    length("passes.top", p.top)?;
    length("passes.bottom", p.bottom)?;
    if p.bottom > p.top {
        return Err("`passes.bottom` must not be above `passes.top`".into());
    }
    non_negative_length("passes.stepdown", p.stepdown)?;
    non_negative_length("passes.stepover", p.stepover)?;
    length("passes.radial_stock_to_leave", p.radial_stock_to_leave)?;
    length("passes.axial_stock_to_leave", p.axial_stock_to_leave)?;
    length("passes.clearance_height", p.clearance_height)?;
    length("passes.retract_height", p.retract_height)?;
    if p.clearance_height < p.retract_height {
        return Err("`passes.clearance_height` must not be below `passes.retract_height`".into());
    }
    if let Some(a) = p.ramp_angle
        && !(a.is_finite() && a > 0.0 && a <= std::f64::consts::FRAC_PI_2)
    {
        return Err("`passes.ramp_angle` must be above 0 and at most a right angle (radians)".into());
    }
    if let Some(d) = p.helix_diameter {
        non_negative_length("passes.helix_diameter", d)?;
        if d <= 0.0 {
            return Err("`passes.helix_diameter` must be above 0".into());
        }
    }
    if let Some(h) = p.feed_height {
        non_negative_length("passes.feed_height", h)?;
    }
    non_negative_length("passes.lead_radius", p.lead_radius)?;
    non_negative_length("passes.overlap", p.overlap)?;
    if let Some(l) = &p.leads {
        check_leads("passes.leads", l)?;
    }
    if let Some(h) = &p.height_refs {
        check_height_refs(h)?;
    }
    Ok(())
}

/// Arc on and arc off: lengths finite and not negative, a turn above 0 and at most a half turn.
fn check_leads(name: &str, l: &solidcraft_cam_model::Leads) -> Result<(), Refusal> {
    non_negative_length(&format!("{name}.radius"), l.radius)?;
    non_negative_length(&format!("{name}.straight"), l.straight)?;
    if !(l.sweep.is_finite() && l.sweep > 0.0 && l.sweep <= std::f64::consts::PI) {
        return Err(format!("`{name}.sweep` must be above 0 and at most a half turn (radians)"));
    }
    Ok(())
}

/// Height references: finite offsets, a picked face named like any other reference, and the
/// top never measured from itself.
fn check_height_refs(h: &HeightRefs) -> Result<(), Refusal> {
    if h.top.from == HeightFrom::Top {
        return Err("`passes.height_refs.top` can't be measured from the top itself".into());
    }
    for (name, r) in [("top", &h.top), ("bottom", &h.bottom), ("clearance", &h.clearance), ("retract", &h.retract)] {
        check_height_ref(&format!("passes.height_refs.{name}"), r)?;
    }
    Ok(())
}

fn check_height_ref(name: &str, r: &HeightRef) -> Result<(), Refusal> {
    length(&format!("{name}.offset"), r.offset)?;
    if let HeightFrom::Face { face } = &r.from {
        refs(&format!("{name}.face"), std::slice::from_ref(face))?;
    }
    Ok(())
}

/// The passes an operation cuts with, when its strategy has them.
fn passes_of(kind: &OperationKind) -> Option<&Passes> {
    let strategy = match kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => s,
        OperationKind::MultiAxis(solidcraft_cam_model::MultiAxisStrategy::Swarf { passes, .. }) => return Some(passes),
        OperationKind::MultiAxis(_) => return None,
    };
    match strategy {
        Strategy::Face { passes, .. }
        | Strategy::Contour2d { passes, .. }
        | Strategy::Slot { passes, .. }
        | Strategy::Pocket2d { passes, .. }
        | Strategy::Adaptive2d { passes, .. }
        | Strategy::Adaptive3d { passes, .. }
        | Strategy::Parallel3d { passes, .. }
        | Strategy::Flow3d { passes, .. }
        | Strategy::Blend3d { passes, .. }
        | Strategy::Scallop3d { passes, .. }
        | Strategy::Pencil3d { passes, .. }
        | Strategy::Contour3d { passes, .. }
        | Strategy::SteepShallow3d { passes, .. }
        | Strategy::Bore { passes, .. }
        | Strategy::Trace { passes, .. } => Some(passes),
        _ => None,
    }
}

/// Checks a machine as it is taken into a design: its post defaults (`PostOptions::check`), which
/// a machine file may carry with any values.
pub fn check_machine(m: &Machine) -> Result<(), Refusal> {
    check_tool_library(m.tool_library.as_deref()).map_err(|e| format!("machine {:?}: {e}", m.id))?;
    m.post_defaults.check_for(m).map_err(|e| format!("machine {:?} post defaults: {e}", m.id))
}

/// Checks what an operation asks of its tool: a set helix must cut a hole wider than the tool.
pub fn check_operation_tool(op: &Operation, tool: &Tool) -> Result<(), Refusal> {
    if is_manual_nc(op) {
        return Err(format!("a Manual NC entry has no tool; tool {} can't be given to it", tool.id));
    }
    let probing = matches!(&op.kind, OperationKind::ThreeAxis(Strategy::Probe(_)) | OperationKind::Positional { strategy: Strategy::Probe(_), .. });
    if probing != (tool.kind == solidcraft_cam_model::ToolKind::Probe) {
        return Err(if probing {
            format!("a probing toolpath needs a probe; tool {} is not one", tool.id)
        } else {
            format!("tool {} is a probe; it can only be used by a probing toolpath", tool.id)
        });
    }
    if let Some(d) = passes_of(&op.kind).and_then(|p| p.helix_diameter)
        && d <= tool.diameter
    {
        return Err(format!("`passes.helix_diameter` must be wider than tool {}'s {} mm diameter", tool.id, tool.diameter));
    }
    Ok(())
}

fn refs(name: &str, items: &[String]) -> Result<(), Refusal> {
    if items.len() > 100_000 || items.iter().any(|i| i.trim().is_empty()) {
        return Err(format!("`{name}` must name design items"));
    }
    Ok(())
}

/// The slopes a 3D finish is held to, radians from flat: from the flattest to the steepest.
fn check_slopes(from: f64, to: f64) -> Result<(), String> {
    if from.is_finite() && to.is_finite() && from >= 0.0 && from < to && to <= std::f64::consts::FRAC_PI_2 {
        Ok(())
    } else {
        Err("`slope_from` must be flatter than `slope_to`, both from 0 to 90 degrees, in radians".into())
    }
}

/// A contour's tabs: a width and height above 0, 1 to `MAX_TABS` evenly spaced, or picked
/// A widest opening to ride over, when one is given: a width above 0.
fn check_cap(cap: Option<f64>) -> Result<(), String> {
    match cap {
        Some(w) if !(w.is_finite() && w > 0.0) => Err("`cap_openings` must be a width above 0".into()),
        _ => Ok(()),
    }
}

/// points that are finite and at most `MAX_TABS`.
fn check_tabs(t: &solidcraft_cam_model::Tabs) -> Result<(), Refusal> {
    use solidcraft_cam_model::{MAX_TABS, TabPlacement};
    non_negative_length("tabs.width", t.width)?;
    non_negative_length("tabs.height", t.height)?;
    if t.width <= 0.0 || t.height <= 0.0 {
        return Err("`tabs.width` and `tabs.height` must be above 0".into());
    }
    match &t.placement {
        TabPlacement::Even { count } if !(1..=MAX_TABS).contains(count) => Err(format!("`tabs.count` must be 1 to {MAX_TABS}")),
        TabPlacement::At { points } if points.is_empty() || points.len() > MAX_TABS as usize => {
            Err(format!("`tabs.points` must hold 1 to {MAX_TABS} points"))
        }
        TabPlacement::At { points } if points.iter().flatten().any(|v| !v.is_finite()) => Err("`tabs.points` must be finite".into()),
        _ => Ok(()),
    }
}

/// The most a facing pass may run past the stock, and the largest arc at its ends (mm).
const MAX_FACE_END: f64 = 1000.0;

fn check_strategy(s: &Strategy) -> Result<(), Refusal> {
    match s {
        Strategy::Face { passes, ends, finish_depth, outline, boundary, .. } => {
            check_passes(passes)?;
            refs("outline", outline)?;
            if let Some(boundary) = boundary {
                if !outline.is_empty() {
                    return Err("a face with a `boundary` picks no `outline`".into());
                }
                if !matches!(boundary, Boundary3d::Box { .. } | Boundary3d::Circle { .. } | Boundary3d::Chain { .. } | Boundary3d::Sketch { .. }) {
                    return Err("a face's `boundary` must be a `box`, `circle`, `chain` or `sketch`".into());
                }
                check_boundary(boundary)?;
            }
            non_negative_length("finish_depth", *finish_depth)?;
            if let Some(e) = ends
                && ![e.extension, e.arc_radius].iter().all(|v| v.is_finite() && (0.0..=MAX_FACE_END).contains(v))
            {
                return Err(format!("`ends` must be 0 to {MAX_FACE_END} mm"));
            }
            Ok(())
        }
        Strategy::Contour2d { edges, passes, stepovers, finish_passes, finish_stepover, tabs, entry, sides, side, silhouette, .. } => {
            refs("edges", edges)?;
            if let Some(around) = silhouette {
                check_around("silhouette", around)?;
                if !edges.is_empty() || *side != solidcraft_cam_model::Side::Outside {
                    return Err("a contour round a `silhouette` picks no `edges` and has its `side` outside".into());
                }
            }
            if sides.len() > edges.len() || sides.iter().any(|s| s.edge.trim().is_empty()) {
                return Err("`sides` must name picked edges, each once at most".into());
            }
            check_passes(passes)?;
            if !(1..=MAX_CONTOUR_PASSES).contains(stepovers) {
                return Err(format!("`stepovers` must be 1 to {MAX_CONTOUR_PASSES}"));
            }
            if *finish_passes > MAX_CONTOUR_PASSES {
                return Err(format!("`finish_passes` must be 0 to {MAX_CONTOUR_PASSES}"));
            }
            if *stepovers > 1 && passes.stepover <= 0.0 {
                return Err("`stepover` must be above 0 for more than one roughing pass".into());
            }
            non_negative_length("finish_stepover", *finish_stepover)?;
            if *finish_passes > 1 && *finish_stepover <= 0.0 {
                return Err("`finish_stepover` must be above 0 for more than one finishing pass".into());
            }
            if let Some(t) = tabs {
                check_tabs(t)?;
            }
            if let Some(p) = entry
                && !p.iter().all(|v| v.is_finite())
            {
                return Err("`entry` must be a finite point".into());
            }
            Ok(())
        }
        Strategy::Slot { edges, passes } => {
            refs("edges", edges)?;
            check_passes(passes)
        }
        Strategy::Pocket2d { faces, passes, .. } => {
            refs("faces", faces)?;
            check_passes(passes)
        }
        Strategy::Adaptive2d { faces, passes, optimal_load, corner_to_leave, .. } => {
            refs("faces", faces)?;
            non_negative_length("optimal_load", *optimal_load)?;
            if let Some(r) = corner_to_leave {
                non_negative_length("corner_to_leave", *r)?;
            }
            check_passes(passes)
        }
        Strategy::Adaptive3d { faces, passes, optimal_load, tolerance, boundary, surfaces, rest: _, fine_stepdown, flats: _, new_passes: _, between_passes: _, corner_to_leave, past_part, cap_openings, cover_undrilled: _ } => {
            check_cap(*cap_openings)?;
            if let Some(past) = past_part {
                non_negative_length("past_part", *past)?;
            }
            non_negative_length("optimal_load", *optimal_load)?;
            if let Some(f) = fine_stepdown {
                positive_length("fine_stepdown", *f)?;
            }
            if let Some(r) = corner_to_leave {
                non_negative_length("corner_to_leave", *r)?;
            }
            check_3d(faces, passes, *tolerance, boundary, surfaces)
        }
        Strategy::Chamfer2d { edges, width, tip_offset, leads, cusp, .. } => {
            refs("edges", edges)?;
            non_negative_length("width", *width)?;
            non_negative_length("tip_offset", *tip_offset)?;
            positive_length("cusp", *cusp)?;
            match leads {
                Some(l) => check_leads("leads", l),
                None => Ok(()),
            }
        }
        Strategy::Drill { holes, cycle, chamfer, break_through, bottom_face, feed_height, top, .. } => {
            refs("holes", holes)?;
            refs("bottom_face", bottom_face.as_slice())?;
            non_negative_length("break_through", *break_through)?;
            if let Some(h) = feed_height {
                positive_length("feed_height", *h)?;
            }
            if let Some(t) = top {
                length("top.z", t.z)?;
                match t.from.as_deref() {
                    Some(r) if r.from == HeightFrom::Top => return Err("`top` can't be measured from the top itself".into()),
                    Some(r) => check_height_ref("top.from", r)?,
                    None => {}
                }
            }
            match chamfer {
                Some(HoleChamfer::Width { width }) => positive_length("chamfer width", *width)?,
                Some(HoleChamfer::TopDiameter { diameter }) => positive_length("chamfer top diameter", *diameter)?,
                None => {}
            }
            check_cycle(cycle)
        }
        Strategy::ThreadMill { holes, pitch, thread, starts, major_diameter, thread_depth, top, bottom, teeth_per_step, radial_passes, .. } => {
            refs("holes", holes)?;
            non_negative_length("pitch", *pitch)?;
            if *pitch <= 0.0 {
                return Err("`pitch` must be above 0".into());
            }
            if thread.as_ref().is_some_and(|t| t.trim().is_empty() || t.chars().count() > MAX_THREAD_NAME_CHARS) {
                return Err(format!("`thread` must name a thread in at most {MAX_THREAD_NAME_CHARS} characters"));
            }
            if !(1..=MAX_THREAD_STARTS).contains(starts) {
                return Err(format!("`starts` must be 1 to {MAX_THREAD_STARTS}"));
            }
            if !(1..=MAX_RADIAL_PASSES).contains(radial_passes) {
                return Err(format!("`radial_passes` must be 1 to {MAX_RADIAL_PASSES}"));
            }
            if teeth_per_step.is_some_and(|m| !(1..=MAX_THREAD_TEETH).contains(&m)) {
                return Err(format!("`teeth_per_step` must be 1 to {MAX_THREAD_TEETH}"));
            }
            for (name, v) in [("major_diameter", major_diameter), ("thread_depth", thread_depth)] {
                if let Some(v) = v {
                    non_negative_length(name, *v)?;
                    if *v <= 0.0 {
                        return Err(format!("`{name}` must be above 0"));
                    }
                }
            }
            if let Some(t) = top {
                length("top", *t)?;
            }
            if let Some(b) = bottom {
                length("bottom", *b)?;
            }
            if let (Some(t), Some(b)) = (top, bottom)
                && b >= t
            {
                return Err("`bottom` must be below `top`".into());
            }
            Ok(())
        }
        Strategy::Parallel3d { faces, passes, angle, tolerance, boundary, surfaces, cap_openings, slope_from, slope_to, .. } => {
            finite("angle", *angle)?;
            check_slopes(*slope_from, *slope_to)?;
            check_cap(*cap_openings)?;
            check_3d(faces, passes, *tolerance, boundary, surfaces)
        }
        Strategy::Flow3d { faces, passes, cusp, extension, tolerance, surfaces, .. } => {
            if !(extension.is_finite() && *extension >= 0.0) {
                return Err("`extension` must be a length, 0 or more".into());
            }
            if let Some(c) = cusp
                && !(c.is_finite() && *c > 0.0)
            {
                return Err("`cusp` must be a height above 0".into());
            }
            check_3d(faces, passes, *tolerance, &Boundary3d::Part, surfaces)
        }
        Strategy::Blend3d { faces, passes, extension, curves, cusp, tolerance, surfaces, .. } => {
            if let Some(c) = curves {
                refs("curves.start", &c.start)?;
                refs("curves.end", &c.end)?;
            }
            if let Some(c) = cusp
                && !(c.is_finite() && *c > 0.0)
            {
                return Err("`cusp` must be a height above 0".into());
            }
            if !(extension.is_finite() && *extension >= 0.0) {
                return Err("`extension` must be a length, 0 or more".into());
            }
            check_3d(faces, passes, *tolerance, &Boundary3d::Part, surfaces)
        }
        Strategy::Scallop3d { faces, passes, tolerance, boundary, surfaces, .. }
        | Strategy::Pencil3d { faces, passes, tolerance, boundary, surfaces } => check_3d(faces, passes, *tolerance, boundary, surfaces),
        Strategy::Contour3d { faces, passes, tolerance, boundary, surfaces, slope, slope_to, cusp, past_part, .. } => {
            if let Some(past) = past_part {
                non_negative_length("past_part", *past)?;
            }
            if !(slope.is_finite() && *slope > 0.0 && *slope < std::f64::consts::FRAC_PI_2) {
                return Err("`slope` must be an angle between 0 and 90 degrees, in radians".into());
            }
            if !(slope_to.is_finite() && slope_to > slope && *slope_to <= std::f64::consts::FRAC_PI_2) {
                return Err("`slope_to` must be steeper than `slope` and at most 90 degrees, in radians".into());
            }
            if let Some(c) = cusp
                && !(c.is_finite() && *c > 0.0)
            {
                return Err("`cusp` must be a height above 0".into());
            }
            check_3d(faces, passes, *tolerance, boundary, surfaces)
        }
        Strategy::SteepShallow3d {
            faces,
            passes,
            slope,
            tolerance,
            boundary,
            surfaces,
            cusp,
            overlap,
            shallow_angle,
            edge_band,
            cap_openings,
            slope_from,
            slope_to,
            past_part,
            ..
        } => {
            if let Some(past) = past_part {
                non_negative_length("past_part", *past)?;
            }
            check_cap(*cap_openings)?;
            check_slopes(*slope_from, *slope_to)?;
            if !(slope.is_finite() && *slope > 0.0 && *slope < std::f64::consts::FRAC_PI_2) {
                return Err("`slope` must be an angle between 0 and 90 degrees, in radians".into());
            }
            if let Some(c) = cusp
                && !(c.is_finite() && *c > 0.0)
            {
                return Err("`cusp` must be a height above 0".into());
            }
            if let Some(o) = overlap {
                non_negative_length("overlap", *o)?;
            }
            if shallow_angle.is_some_and(|a| !a.is_finite()) {
                return Err("`shallow_angle` must be an angle in radians".into());
            }
            if !(edge_band.is_finite() && (0.0..=solidcraft_cam_model::MAX_EDGE_BAND).contains(edge_band)) {
                return Err(format!("`edge_band` must be a share of the tool diameter from 0 to {}", solidcraft_cam_model::MAX_EDGE_BAND));
            }
            check_3d(faces, passes, *tolerance, boundary, surfaces)
        }
        Strategy::Bore { holes, passes, pitch, radial_passes, finishing_passes, direction, break_through, .. } => {
            refs("holes", holes)?;
            check_passes(passes)?;
            if let Some(past) = break_through {
                non_negative_length("break_through", *past)?;
            }
            if passes.bottom >= passes.top {
                return Err("`passes.bottom` must be below `passes.top`: a bore needs depth".into());
            }
            if let Some(p) = pitch {
                length("pitch", *p)?;
                if *p <= 0.0 {
                    return Err("`pitch` must be above 0: a bore goes down on a helix".into());
                }
            }
            if !(1..=MAX_BORE_PASSES).contains(finishing_passes) {
                return Err(format!("`finishing_passes` must be 1 to {MAX_BORE_PASSES}"));
            }
            if radial_passes.is_some_and(|n| !(1..=MAX_BORE_PASSES).contains(&n)) {
                return Err(format!("`radial_passes` must be 1 to {MAX_BORE_PASSES}, or left out to clear the whole hole"));
            }
            if *direction == CutDirection::Both {
                return Err("`direction` of a bore must be climb or conventional".into());
            }
            Ok(())
        }
        Strategy::Trace { curves, sketch_curves, passes, axial_offset, chamfer } => {
            refs("curves", curves)?;
            if sketch_curves.len() > 10_000 {
                return Err("`sketch_curves` names too many sketches".into());
            }
            sketch_curves.iter().try_for_each(|s| refs("sketch_curves.curves", &s.curves))?;
            check_passes(passes)?;
            length("axial_offset", *axial_offset)?;
            if let Some(c) = chamfer {
                non_negative_length("chamfer.width", c.width)?;
                if c.width <= 0.0 {
                    return Err("`chamfer.width` must be above 0".into());
                }
                non_negative_length("chamfer.tip_offset", c.tip_offset)?;
            }
            Ok(())
        }
        Strategy::Engrave(e) => check_engrave(e),
        Strategy::Probe(p) => {
            refs("target", &p.target)?;
            if p.picks.len() > solidcraft_cam_model::MAX_PROBE_PICKS {
                return Err(format!("`picks` must be at most {} faces", solidcraft_cam_model::MAX_PROBE_PICKS));
            }
            if p.picks.iter().any(|k| solidcraft_cam_model::Probe::pick_name(k).is_none_or(|n| n.trim().is_empty())) {
                return Err("`picks` must each be a face or a round wall of the stock or a fixture; part faces go in `target`".into());
            }
            for (name, v) in [("overtravel", p.overtravel), ("clearance", p.clearance)] {
                length(name, v)?;
                if v <= 0.0 {
                    return Err(format!("`{name}` must be above zero"));
                }
            }
            rate("feed", p.feed)?;
            if p.feed <= 0.0 {
                return Err("`feed` must be above zero".into());
            }
            p.update.check(p.probe)?;
            p.angle.check()?;
            non_negative_length("stock_left", p.stock_left)?;
            if let Some(depth) = p.depth {
                length("depth", depth)?;
                if depth <= 0.0 {
                    return Err("`depth` must be above zero".into());
                }
            }
            match &p.update {
                solidcraft_cam_model::ProbeUpdate::WorkOffset => {}
                solidcraft_cam_model::ProbeUpdate::ToolOffset { null_band, limit, .. } => {
                    non_negative_length("update.null_band", *null_band)?;
                    length("update.limit", *limit)?;
                }
                solidcraft_cam_model::ProbeUpdate::CheckSize { tolerance } => length("update.tolerance", *tolerance)?,
            }
            Ok(())
        }
        Strategy::Scribe { curves, depth, passes } => {
            refs("curves", curves)?;
            if curves.is_empty() {
                return Err("`curves` must name at least one imported curve to scribe".into());
            }
            non_negative_length("depth", *depth)?;
            check_passes(passes)
        }
        Strategy::DovetailFlanks { tenon, at, radial_stock, axial_stock, radial_passes, stepover, direction, passes } => {
            check_tenon_sizes("tenon", tenon)?;
            for v in at {
                length("at", *v)?;
            }
            non_negative_length("radial_stock", *radial_stock)?;
            non_negative_length("axial_stock", *axial_stock)?;
            if *radial_passes == 0 || *radial_passes > 100 {
                return Err("`radial_passes` must be from 1 to 100".into());
            }
            if *radial_passes > 1 {
                positive_length("stepover", *stepover)?;
            } else {
                non_negative_length("stepover", *stepover)?;
            }
            if *direction == CutDirection::Both {
                return Err("a dovetail flank is cut one way: `direction` is climb or conventional".into());
            }
            check_passes(passes)
        }
        Strategy::Locked(l) => check_locked(l),
        Strategy::ManualNc(m) => m.check(),
    }
}

/// Whether `op` is a Manual NC entry (in any kind, so a tilted one is found and refused).
pub fn is_manual_nc(op: &Operation) -> bool {
    matches!(&op.kind, OperationKind::ThreeAxis(Strategy::ManualNc(_)) | OperationKind::Positional { strategy: Strategy::ManualNc(_), .. })
}

/// What a Manual NC entry may not carry (plan "Manual NC"): it has no tool, no speeds or feeds,
/// no coolant, no hand edits and no work plane.
fn check_manual_op(op: &Operation) -> Result<(), Refusal> {
    if matches!(op.kind, OperationKind::Positional { .. }) {
        return Err("a Manual NC entry has no work plane: make it a 3-axis toolpath".into());
    }
    if !op.tool.trim().is_empty() || op.preset.is_some() {
        return Err("a Manual NC entry has no tool: leave `tool` empty and `preset` unset".into());
    }
    if op.spindle_rpm != 0.0 || op.cutting_feed != 0.0 || op.plunge_feed != 0.0 {
        return Err("a Manual NC entry has no speeds or feeds: `spindle_rpm`, `cutting_feed` and `plunge_feed` must be 0".into());
    }
    if op.coolant != solidcraft_cam_model::Coolant::Off {
        return Err("a Manual NC entry has no coolant: `coolant` must be off".into());
    }
    if op.compensation != solidcraft_cam_model::Compensation::Computer {
        return Err("a Manual NC entry has no cutter compensation".into());
    }
    if !op.edits.is_empty() {
        return Err("a Manual NC entry has nothing to edit: `edits` must be empty".into());
    }
    if !op.note.is_empty() {
        return Err("a Manual NC entry has its own text: `note` must be empty".into());
    }
    Ok(())
}

/// Most moves one imported (locked) toolpath holds.
pub const MAX_LOCKED_MOVES: u32 = 2_000_000;
/// Largest stored move item of one locked toolpath, uncompressed (bytes). A reader decompresses
/// as a stream and stops at this, before any count is trusted.
pub const MAX_LOCKED_ITEM_BYTES: u64 = 64 * 1024 * 1024;
/// Largest total of every locked toolpath's stored items in one design, uncompressed (bytes).
pub const MAX_LOCKED_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
/// Longest `source` text of a locked toolpath, characters.
pub const MAX_LOCKED_SOURCE_CHARS: usize = 2000;
/// Longest reason an imported toolpath is locked, in characters.
pub const MAX_LOCKED_REASON_CHARS: usize = 300;

/// A SHA-256 written as 64 lower-case hex digits.
fn sha256_hex(name: &str, h: &str) -> Result<(), Refusal> {
    if h.len() == 64 && h.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        Ok(())
    } else {
        Err(format!("`{name}` must be a SHA-256 in 64 lower-case hex digits"))
    }
}

/// Checks what an imported toolpath stores in the design. Its moves are a separate item, checked
/// against `moves_hash`, `move_count` and `bounds` when they are read (never here).
pub fn check_locked(l: &solidcraft_cam_model::LockedToolpath) -> Result<(), Refusal> {
    if !name_is_valid(&l.moves) {
        return Err(format!("`moves` must name the stored move list (at most {MAX_NAME_CHARS} characters)"));
    }
    sha256_hex("moves_hash", &l.moves_hash)?;
    if l.move_count == 0 || l.move_count > MAX_LOCKED_MOVES {
        return Err(format!("an imported toolpath holds 1 to {MAX_LOCKED_MOVES} moves"));
    }
    point("bounds", &l.bounds[0])?;
    point("bounds", &l.bounds[1])?;
    if (0..3).any(|i| l.bounds[0][i] > l.bounds[1][i]) {
        return Err("`bounds` must be the lowest corner, then the highest".into());
    }
    if let Some(m) = &l.model {
        if !name_is_valid(&m.import) {
            return Err("`model.import` must name the import feature".into());
        }
        sha256_hex("model.hash", &m.hash)?;
    }
    if let Some(k) = &l.checked {
        for (name, h) in [
            ("checked.moves", &k.moves),
            ("checked.model", &k.model),
            ("checked.tool", &k.tool),
            ("checked.wcs", &k.wcs),
            ("checked.stock", &k.stock),
            ("checked.fixtures", &k.fixtures),
        ] {
            sha256_hex(name, h)?;
        }
    }
    if l.source.chars().count() > MAX_LOCKED_SOURCE_CHARS {
        return Err(format!("`source` must be at most {MAX_LOCKED_SOURCE_CHARS} characters"));
    }
    if l.why.chars().count() > MAX_LOCKED_REASON_CHARS {
        return Err(format!("`why` must be at most {MAX_LOCKED_REASON_CHARS} characters"));
    }
    Ok(())
}

/// Checks where a rebuilt operation came from: texts within their caps, and `original` a name.
/// Whether `original` is still in the setup is not checked here: the programmer deletes it once
/// happy, and an operation it names that is gone is simply no longer compared with.
pub fn check_imported(i: &solidcraft_cam_model::ImportedFrom) -> Result<(), Refusal> {
    use solidcraft_cam_model::ImportedFrom;
    if i.source.chars().count() > ImportedFrom::MAX_TEXT_CHARS {
        return Err(format!("`imported.source` must be at most {} characters", ImportedFrom::MAX_TEXT_CHARS));
    }
    if let Some(o) = &i.original
        && !name_is_valid(o)
    {
        return Err(format!("`imported.original` must name an operation (at most {MAX_NAME_CHARS} characters)"));
    }
    if i.gaps.len() > ImportedFrom::MAX_GAPS || i.gaps.iter().any(|g| g.trim().is_empty() || g.chars().count() > ImportedFrom::MAX_TEXT_CHARS) {
        return Err(format!(
            "`imported.gaps` holds at most {} lines, each set and at most {} characters",
            ImportedFrom::MAX_GAPS,
            ImportedFrom::MAX_TEXT_CHARS
        ));
    }
    if let Some(c) = &i.compared {
        sha256_hex("imported.compared.key", &c.key)?;
        if !(c.cell.is_finite() && c.cell > 0.0 && c.cell <= MAX_LENGTH) {
            return Err("`imported.compared.cell` must be a grid size above 0".into());
        }
        non_negative_length("imported.compared.deeper", c.deeper)?;
        non_negative_length("imported.compared.leaves", c.leaves)?;
        for at in [&c.deeper_at, &c.leaves_at].into_iter().flatten() {
            point("imported.compared", at)?;
        }
    }
    Ok(())
}

/// Under the control's comp an imported toolpath is a nominal path, and the control must be told
/// which side: `Outside` or `Inside`, and none under computer comp.
fn check_locked_comp(l: &solidcraft_cam_model::LockedToolpath, comp: solidcraft_cam_model::Compensation) -> Result<(), Refusal> {
    use solidcraft_cam_model::{Compensation, Side};
    match (comp, l.comp_side) {
        (Compensation::Computer, None) => Ok(()),
        (Compensation::Computer, Some(_)) => Err("an imported toolpath under computer comp has no `comp_side`".into()),
        (_, Some(Side::Outside | Side::Inside)) => Ok(()),
        (_, _) => Err("an imported toolpath under control or wear comp needs `comp_side` outside or inside".into()),
    }
}

/// Most finishing turns a bore may have.
pub const MAX_BORE_PASSES: u32 = 100;

/// Largest 3D tolerance (mm): looser than this is not a toolpath.
pub const MAX_TOLERANCE_3D: f64 = 5.0;
/// Most points in a 3D boundary region, over all its loops.
pub const MAX_BOUNDARY_POINTS: usize = 100_000;

/// What every 3D strategy shares: faces (empty is every part face), passes, tolerance, boundary.
fn check_3d(faces: &[String], passes: &Passes, tolerance: f64, boundary: &Boundary3d, surfaces: &[SurfaceGroup]) -> Result<(), Refusal> {
    refs("faces", faces)?;
    let mut seen = std::collections::HashSet::new();
    for g in surfaces {
        if g.faces.is_empty() {
            return Err("a surface group must name at least one face".into());
        }
        refs("surfaces.faces", &g.faces)?;
        if let Some(f) = g.faces.iter().find(|f| !seen.insert(f.as_str())) {
            return Err(format!("face `{f}` is in two surface groups"));
        }
        match &g.role {
            SurfaceRole::Cut { radial_stock_to_leave, axial_stock_to_leave } => {
                non_negative_length("surfaces.radial_stock_to_leave", *radial_stock_to_leave)?;
                non_negative_length("surfaces.axial_stock_to_leave", *axial_stock_to_leave)?;
            }
            SurfaceRole::Avoid { clearance } => non_negative_length("surfaces.clearance", *clearance)?,
            SurfaceRole::Ride { offset } => non_negative_length("surfaces.offset", *offset)?,
        }
    }
    check_passes(passes)?;
    if !(tolerance.is_finite() && tolerance > 0.0 && tolerance <= MAX_TOLERANCE_3D) {
        return Err(format!("`tolerance` must be above 0 and at most {MAX_TOLERANCE_3D} mm"));
    }
    check_boundary(boundary)
}

fn check_boundary(boundary: &Boundary3d) -> Result<(), Refusal> {
    match boundary {
        Boundary3d::Stock | Boundary3d::Part | Boundary3d::Around => Ok(()),
        Boundary3d::Faces { faces } => {
            if faces.is_empty() {
                return Err("a `faces` boundary must name at least one face".into());
            }
            refs("boundary.faces", faces)
        }
        Boundary3d::Region { loops } => {
            if loops.is_empty() || loops.iter().map(Vec::len).sum::<usize>() > MAX_BOUNDARY_POINTS {
                return Err(format!("a `region` boundary needs at least one loop and at most {MAX_BOUNDARY_POINTS} points"));
            }
            for lp in loops {
                if lp.len() < 3 {
                    return Err("each boundary loop needs at least 3 points".into());
                }
                for p in lp {
                    length("boundary point", p[0])?;
                    length("boundary point", p[1])?;
                }
            }
            Ok(())
        }
        Boundary3d::Box { around, offsets } => {
            for d in offsets {
                length("boundary offset", *d)?;
            }
            check_around("boundary.around", around)
        }
        Boundary3d::Circle { around, offset } => {
            length("boundary offset", *offset)?;
            check_around("boundary.around", around)
        }
        Boundary3d::Chain { edges, offset } => {
            length("boundary offset", *offset)?;
            if edges.is_empty() {
                return Err("a `chain` boundary must name at least one edge".into());
            }
            refs("boundary.edges", edges)
        }
        Boundary3d::Sketch { sketch_curves, offset } => {
            length("boundary offset", *offset)?;
            if sketch_curves.is_empty() || sketch_curves.len() > 10_000 {
                return Err("a `sketch` boundary must name a sketch, and at most 10000".into());
            }
            sketch_curves.iter().try_for_each(|s| refs("boundary.sketch_curves.curves", &s.curves))
        }
    }
}

/// What a box, a circle or a contour goes round is named; `key` is where.
fn check_around(key: &str, around: &BoundaryAround) -> Result<(), String> {
    match around {
        BoundaryAround::Part => Ok(()),
        BoundaryAround::Faces { faces } if faces.is_empty() => Err(format!("`{key}` round faces must name at least one")),
        BoundaryAround::Faces { faces } => refs(&format!("{key}.faces"), faces),
        BoundaryAround::Bodies { bodies } if bodies.is_empty() => Err(format!("`{key}` round bodies must name at least one")),
        BoundaryAround::Bodies { bodies } => refs(&format!("{key}.bodies"), bodies),
    }
}

/// Most roughing (or finishing) passes a 2D contour takes.
pub const MAX_CONTOUR_PASSES: u32 = 50;

/// Longest thread name (`1/2-13 UNC-2B`), characters.
pub const MAX_THREAD_NAME_CHARS: usize = 64;
/// Most starts a thread mill operation takes.
pub const MAX_THREAD_STARTS: u32 = 12;
/// Most radial passes a thread mill operation takes.
pub const MAX_RADIAL_PASSES: u32 = 100;
/// Most rows of teeth a thread mill has (and so the most a step can use).
pub const MAX_THREAD_TEETH: u32 = 200;

/// Longest engraved text, characters.
pub const MAX_ENGRAVE_CHARS: usize = 200;

fn check_engrave(e: &solidcraft_cam_model::Engrave) -> Result<(), Refusal> {
    use solidcraft_cam_model::EngraveContent;
    match &e.content {
        EngraveContent::Text { text } if text.trim().is_empty() || text.chars().count() > MAX_ENGRAVE_CHARS => {
            return Err(format!("the engraved text must not be empty and must be at most {MAX_ENGRAVE_CHARS} characters"));
        }
        EngraveContent::SerialNumber { digits } if !(1..=9).contains(digits) => return Err("a serial number has 1 to 9 digits".into()),
        _ => {}
    }
    e.start.iter().try_for_each(|&c| length("start", c))?;
    length("top", e.top)?;
    non_negative_length("height", e.height)?;
    non_negative_length("depth", e.depth)?;
    non_negative_length("clearance", e.clearance)?;
    if e.height <= 0.0 || e.depth <= 0.0 {
        return Err("an engraving needs a height and a depth above 0".into());
    }
    if e.face.as_ref().is_some_and(|f| f.trim().is_empty()) {
        return Err("`face` must name a face".into());
    }
    finite("angle", e.angle)
}

fn check_cycle(c: &solidcraft_cam_model::DrillCycle) -> Result<(), Refusal> {
    use solidcraft_cam_model::DrillCycle;
    match c {
        DrillCycle::Drill { dwell_s } | DrillCycle::Bore { dwell_s } => {
            if dwell_s.is_finite() && (0.0..=3600.0).contains(dwell_s) {
                Ok(())
            } else {
                Err("`dwell_s` must be between 0 and 3600 seconds".into())
            }
        }
        DrillCycle::Peck { peck } | DrillCycle::ChipBreak { peck } => non_negative_length("peck", *peck),
        DrillCycle::Tap { .. } => Ok(()),
    }
}

/// Checks what an operation asks for (not its tool, which the caller looks up) and makes its
/// directions unit length.
pub fn check_operation(op: &mut Operation) -> Result<(), Refusal> {
    // `feeds_source` follows `preset`: `Preset` exactly when a preset is named.
    op.feeds_source = match (op.preset, op.feeds_source) {
        (Some(_), _) => FeedsSource::Preset,
        (None, FeedsSource::Preset) => FeedsSource::Typed,
        (None, other) => other,
    };
    op.trim_formulas();
    op.trim_auto();
    op.same_size = op.same_size.take().and_then(solidcraft_cam_model::SameSize::usable);
    rate("spindle_rpm", op.spindle_rpm)?;
    rate("cutting_feed", op.cutting_feed)?;
    rate("plunge_feed", op.plunge_feed)?;
    if let Some(feed) = op.free_feed {
        rate("free_feed", feed)?;
    }
    if op.note.chars().count() > Operation::MAX_NOTE_CHARS {
        return Err(format!("`note` must be at most {} characters", Operation::MAX_NOTE_CHARS).into());
    }
    if is_manual_nc(op) {
        check_manual_op(op)?;
    }
    check_edits(&op.edits)?;
    check_fixture_avoid("fixture_avoid", op.fixture_avoid.as_ref())?;
    check_fixtures_ignored(&op.fixtures_ignored)?;
    check_own_model(op.model.as_ref())?;
    check_feeds_filled(op)?;
    if let Some(i) = &op.imported {
        check_imported(i)?;
    }
    if op.pasted.as_ref().is_some_and(|p| !p.is_sound()) {
        return Err("`pasted` holds what no paste leaves".to_string());
    }
    match &op.kind {
        OperationKind::ThreeAxis(Strategy::Locked(l))
        | OperationKind::Positional { strategy: Strategy::Locked(l), .. }
        | OperationKind::MultiAxis(solidcraft_cam_model::MultiAxisStrategy::Locked(l)) => check_locked_comp(l, op.compensation)?,
        _ => {}
    }
    match &mut op.kind {
        OperationKind::ThreeAxis(s) => check_strategy(s),
        OperationKind::Positional { origin, x_axis, z_axis, strategy } => {
            point("origin", origin)?;
            direction("x_axis", x_axis)?;
            direction("z_axis", z_axis)?;
            *x_axis = unit(*x_axis);
            *z_axis = unit(*z_axis);
            if dot(x_axis, z_axis).abs() > 1e-6 {
                return Err("`x_axis` and `z_axis` must be at right angles".into());
            }
            check_strategy(strategy)
        }
        OperationKind::MultiAxis(m) => {
            use solidcraft_cam_model::MultiAxisStrategy;
            match m {
                MultiAxisStrategy::Swarf { faces, passes } => {
                    refs("faces", faces)?;
                    check_passes(passes)
                }
                MultiAxisStrategy::MultiAxisContour { edges } => refs("edges", edges),
                MultiAxisStrategy::Flow { faces, stepover } => {
                    refs("faces", faces)?;
                    non_negative_length("stepover", *stepover)
                }
                MultiAxisStrategy::Locked(l) => check_locked(l),
            }
        }
    }
}

/// Hand edits on one operation at most.
pub const MAX_EDITS: usize = 200;
/// Segments of one drawn trim boundary, and passes one edit names, at most.
pub const MAX_EDIT_ITEMS: usize = 10_000;

fn pass_ref(name: &str, p: &solidcraft_cam_model::PassRef) -> Result<(), Refusal> {
    point(name, &p.start)?;
    point(name, &p.end)?;
    length(name, p.z)?;
    non_negative_length(name, p.length)
}

fn seg_start(s: &solidcraft_cam_model::BoundarySeg) -> [f64; 2] {
    match *s {
        solidcraft_cam_model::BoundarySeg::Line { a, .. } => a,
        solidcraft_cam_model::BoundarySeg::Arc { center, radius, start, .. } => [center[0] + radius * start.cos(), center[1] + radius * start.sin()],
    }
}

fn seg_end(s: &solidcraft_cam_model::BoundarySeg) -> [f64; 2] {
    match *s {
        solidcraft_cam_model::BoundarySeg::Line { b, .. } => b,
        solidcraft_cam_model::BoundarySeg::Arc { center, radius, start, sweep } => {
            [center[0] + radius * (start + sweep).cos(), center[1] + radius * (start + sweep).sin()]
        }
    }
}

/// Checks an operation's hand edits ([`solidcraft_cam_model::edit`]): ids unique and not blank,
/// every number finite and in range, lists capped. It cannot know whether an edit still fits
/// the toolpath; one that does not is skipped and named when the toolpath is made.
pub fn check_edits(edits: &[solidcraft_cam_model::ToolpathEdit]) -> Result<(), Refusal> {
    use solidcraft_cam_model::{Boundary, BoundarySeg, EditKind, Lead, LinkKind};
    if edits.len() > MAX_EDITS {
        return Err(format!("a toolpath can hold at most {MAX_EDITS} toolpath edits"));
    }
    for (i, e) in edits.iter().enumerate() {
        if !name_is_valid(&e.id) {
            return Err("every toolpath edit needs an `id`".into());
        }
        if edits[..i].iter().any(|o| o.id == e.id) {
            return Err(format!("two toolpath edits have the id {:?}", e.id));
        }
        match &e.kind {
            EditKind::Trim { boundary, z_min, z_max, .. } => {
                match boundary {
                    Boundary::Geometry { refs: r } => {
                        if r.is_empty() {
                            return Err("a trim boundary must name faces or a sketch profile".into());
                        }
                        refs("refs", r)?;
                    }
                    Boundary::Drawn { loops } => {
                        let count: usize = loops.iter().map(Vec::len).sum();
                        if loops.is_empty() || loops.iter().any(Vec::is_empty) || count > MAX_EDIT_ITEMS {
                            return Err(format!("a drawn trim boundary needs closed loops of at most {MAX_EDIT_ITEMS} pieces"));
                        }
                        for seg in loops.iter().flatten() {
                            match seg {
                                BoundarySeg::Line { a, b } => {
                                    a.iter().chain(b).try_for_each(|&c| length("boundary", c))?;
                                }
                                BoundarySeg::Arc { center, radius, start, sweep } => {
                                    center.iter().try_for_each(|&c| length("boundary", c))?;
                                    length("boundary radius", *radius)?;
                                    if *radius <= 0.0 {
                                        return Err("a boundary arc's radius must be above 0".into());
                                    }
                                    finite("boundary start", *start)?;
                                    finite("boundary sweep", *sweep)?;
                                    if sweep.abs() > std::f64::consts::TAU + 1e-9 || *sweep == 0.0 {
                                        return Err("a boundary arc's sweep must be more than 0 and at most a full turn".into());
                                    }
                                }
                            }
                        }
                    }
                }
                if let Boundary::Drawn { loops } = boundary {
                    for l in loops {
                        let closed = l.iter().zip(l.iter().cycle().skip(1)).all(|(a, b)| {
                            let (e, s) = (seg_end(a), seg_start(b));
                            // Plain values typed into the design, compared within a micron
                            // (no body's geometry): squared, so no square root is needed.
                            let (dx, dy) = (e[0] - s[0], e[1] - s[1]);
                            dx * dx + dy * dy <= 1e-12
                        });
                        if !closed {
                            return Err("each loop of a drawn trim boundary must be closed: every piece ends where the next starts, the last where the first starts".into());
                        }
                    }
                }
                if let Some(z) = z_min {
                    length("z_min", *z)?;
                }
                if let Some(z) = z_max {
                    length("z_max", *z)?;
                }
                if let (Some(lo), Some(hi)) = (z_min, z_max)
                    && lo > hi
                {
                    return Err("a trim's `z_min` must not be above its `z_max`".into());
                }
            }
            EditKind::DeletePasses { passes } => {
                if passes.is_empty() || passes.len() > MAX_EDIT_ITEMS {
                    return Err(format!("a delete must name 1 to {MAX_EDIT_ITEMS} passes"));
                }
                passes.iter().try_for_each(|p| pass_ref("passes", p))?;
            }
            EditKind::DeleteSpan { pass, from, to } => {
                pass_ref("pass", pass)?;
                point("from", from)?;
                point("to", to)?;
            }
            EditKind::Split { pass, at } => {
                pass_ref("pass", pass)?;
                point("at", at)?;
            }
            EditKind::Reverse { pass } => pass_ref("pass", pass)?,
            EditKind::MovePass { pass, before } => {
                pass_ref("pass", pass)?;
                if let Some(b) = before {
                    pass_ref("before", b)?;
                }
            }
            EditKind::Link { after, link } => {
                pass_ref("after", after)?;
                if let LinkKind::Height { z } = link {
                    length("z", *z)?;
                }
            }
            // A kind from a newer file: kept as it is, skipped when the toolpath is made.
            EditKind::Other => {}
            EditKind::Lead { pass, lead_in, lead_out } => {
                pass_ref("pass", pass)?;
                for lead in [lead_in, lead_out].into_iter().flatten() {
                    match lead {
                        Lead::Arc { radius, sweep } => {
                            length("lead radius", *radius)?;
                            finite("lead sweep", *sweep)?;
                            if *radius <= 0.0 || *sweep <= 0.0 || *sweep > std::f64::consts::PI + 1e-9 {
                                return Err("a lead arc needs a radius above 0 and a sweep above 0, at most half a turn".into());
                            }
                        }
                        Lead::Line { length: l } => {
                            length("lead length", *l)?;
                            if *l <= 0.0 {
                                return Err("a lead line's length must be above 0".into());
                            }
                        }
                        Lead::None => {}
                    }
                }
            }
        }
    }
    Ok(())
}

/// Longest library in a job tool's link (a shared library's name or a design file's path).
pub const MAX_TOOL_LIBRARY_LINK_CHARS: usize = 1024;

/// Checks a tool's sizes and presets, and its library link.
pub fn check_tool(t: &Tool) -> Result<(), Refusal> {
    if t.id.trim().is_empty() || t.id.chars().count() > MAX_NAME_CHARS {
        return Err("a tool needs an `id`".into());
    }
    let id = &t.id;
    let checks = [
        ("diameter", t.diameter),
        ("corner_radius", t.corner_radius),
        ("flute_length", t.flute_length),
        ("shoulder_length", t.shoulder_length),
        ("body_length", t.body_length),
        ("overall_length", t.overall_length),
        ("shaft_diameter", t.shaft_diameter),
    ];
    for (name, v) in checks {
        non_negative_length(name, v).map_err(|e| format!("tool {id}: {e}"))?;
    }
    if t.diameter <= 0.0 {
        return Err(format!("tool {id}: `diameter` must be above 0"));
    }
    if t.corner_radius > t.diameter / 2.0 + 1e-9 {
        return Err(format!("tool {id}: `corner_radius` must be at most half the diameter"));
    }
    if let Some(a) = t.tip_angle
        && !(a.is_finite() && a > 0.0 && a < std::f64::consts::PI)
    {
        return Err(format!("tool {id}: `tip_angle` must be between 0 and π radians"));
    }
    if let Some(p) = t.thread_pitch {
        non_negative_length("thread_pitch", p).map_err(|e| format!("tool {id}: {e}"))?;
    }
    if t.thread_teeth.is_some_and(|n| !(1..=MAX_THREAD_TEETH).contains(&n)) {
        return Err(format!("tool {id}: `thread_teeth` must be 1 to {MAX_THREAD_TEETH}"));
    }
    if let Some(a) = t.profile_angle
        && !(a.is_finite() && a > 0.0 && a < std::f64::consts::PI)
    {
        return Err(format!("tool {id}: `profile_angle` must be between 0 and π radians"));
    }
    if let Some(d) = t.tip_diameter
        && !(d.is_finite() && d >= 0.0 && d < t.diameter)
    {
        return Err(format!("tool {id}: `tip_diameter` must be at least 0 and less than the tool's diameter"));
    }
    if let Some(n) = t.neck_diameter {
        non_negative_length("neck_diameter", n).map_err(|e| format!("tool {id}: {e}"))?;
    }
    // Never negative: the tool's kind gives the taper's direction.
    if let Some(a) = t.taper_angle
        && !(a.is_finite() && (0.0..std::f64::consts::FRAC_PI_2).contains(&a))
    {
        return Err(format!("tool {id}: `taper_angle` must be at least 0 and below a right angle (radians)"));
    }
    if t.presets.len() > 1000 {
        return Err(format!("tool {id}: too many presets"));
    }
    for p in &t.presets {
        for (name, v) in [
            ("spindle_rpm", p.spindle_rpm),
            ("cutting_feed", p.cutting_feed),
            ("entry_feed", p.entry_feed),
            ("exit_feed", p.exit_feed),
            ("ramp_feed", p.ramp_feed),
            ("plunge_feed", p.plunge_feed),
        ] {
            rate(name, v).map_err(|e| format!("tool {id}, preset {}: {e}", p.name))?;
        }
    }
    if t.shaft.len() > 1000 {
        return Err(format!("tool {id}: too many shaft segments"));
    }
    for s in &t.shaft {
        for v in [s.height, s.lower_diameter, s.upper_diameter] {
            non_negative_length("shaft segment", v).map_err(|e| format!("tool {id}: {e}"))?;
        }
    }
    if let Some(h) = &t.holder {
        if h.segments.len() > 1000 {
            return Err(format!("tool {id}: too many holder segments"));
        }
        for s in &h.segments {
            for v in [s.height, s.lower_diameter, s.upper_diameter] {
                non_negative_length("holder segment", v).map_err(|e| format!("tool {id}: {e}"))?;
            }
        }
    }
    if let Some(src) = &t.source {
        if src.library.trim().is_empty() || src.library.chars().count() > MAX_TOOL_LIBRARY_LINK_CHARS || src.library.chars().any(char::is_control) {
            return Err(format!("tool {id}: its library link needs a library of at most {MAX_TOOL_LIBRARY_LINK_CHARS} characters"));
        }
        if src.tool.trim().is_empty() || src.tool.chars().count() > MAX_NAME_CHARS || src.tool.chars().any(char::is_control) {
            return Err(format!("tool {id}: its library link needs the library tool's id"));
        }
        // The snapshot of the master is never linked itself, so links can't nest.
        if src.synced.source.is_some() {
            return Err(format!("tool {id}: its library link's copy of the master is linked itself"));
        }
        check_tool(&src.synced).map_err(|e| format!("tool {id}, library copy: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_tool_library_name_is_never_a_windows_device_or_wildcard() {
        for bad in ["NUL", "nul.json", "COM1", "lpt9", "CON.txt", "AUX", "PRN", "a*", "a?", "a\"", "a<", "a>", "a|", "lib.", "lib ", "../x", "a:b"] {
            assert!(check_tool_library(Some(bad)).is_err(), "{bad:?}");
        }
        for good in ["_VF2ss", "UMC-750", "COM10", "Console", "500 In.Out", "LPT"] {
            assert!(check_tool_library(Some(good)).is_ok(), "{good:?}");
        }
    }

    /// A design saved before the program kept these has no key and gets none; an id that means nothing
    /// is only that.
    #[test]
    fn unused_pieces_are_never_the_part_and_an_older_design_has_none() {
        let old: Manufacture = serde_json::from_value(json!({})).unwrap();
        assert!(old.unused_pieces.is_empty() && old.workholding().is_empty() && old.is_empty());
        assert!(serde_json::to_value(&old).unwrap().get("unused_pieces").is_none());
        let kept: Manufacture = serde_json::from_value(json!({"unused_pieces": [7, 0]})).unwrap();
        assert!(!kept.is_empty() && kept.workholding_used().is_empty());
        assert_eq!(kept.workholding().into_iter().collect::<Vec<_>>(), [7]);
        assert_eq!(serde_json::from_value::<Manufacture>(serde_json::to_value(&kept).unwrap()).unwrap(), kept);
    }

    /// A renamed body keeps its place in every setup, and two bodies that swap names swap places. The
    /// bodies of a library fixture's model aren't the design's.
    #[test]
    fn setups_follow_a_renamed_body() {
        let zero = |on: &str| json!({"on": on, "fixture": "F1", "body": "A", "geometry": "x"});
        let mut saved = json!({
            "part_bodies": ["A", "B"],
            "stock": {"kind": "body", "body": "B", "also": ["A"]},
            "fixture_bodies": ["C"],
            "name": "A",
            "workholding": [{"swap": {"bodies": ["A"]}, "body": "A"}],
            "wcs": [zero("fixture"), {"on": "part", "body": "A"}],
            "operations": [{"faces": ["A::F1:top", "F2:side", "B::A|B"], "model": {"bodies": ["A"]}, "boundary": {"around": {"what": "bodies", "bodies": ["A"]}}, "silhouette": {"what": "bodies", "bodies": ["A"]}}],
        });
        let renames = std::collections::HashMap::from([("A", "B"), ("B", "A")]);
        assert!(follow_bodies(&mut saved, "", &renames));
        assert_eq!(
            saved,
            json!({
                "part_bodies": ["B", "A"],
                "stock": {"kind": "body", "body": "A", "also": ["B"]},
                "fixture_bodies": ["C"],
                "name": "A",
                "workholding": [{"swap": {"bodies": ["A"]}, "body": "A"}],
                "wcs": [zero("fixture"), {"on": "part", "body": "B"}],
                "operations": [{"faces": ["B::F1:top", "F2:side", "A::A|B"], "model": {"bodies": ["B"]}, "boundary": {"around": {"what": "bodies", "bodies": ["B"]}}, "silhouette": {"what": "bodies", "bodies": ["B"]}}],
            })
        );
        assert!(!follow_bodies(&mut saved, "", &std::collections::HashMap::from([("D", "E")])));
    }

    fn locked() -> solidcraft_cam_model::LockedToolpath {
        solidcraft_cam_model::LockedToolpath {
            moves: "locked/op1".into(),
            moves_hash: "0".repeat(64),
            move_count: 3,
            bounds: [[0.0; 3], [1.0, 2.0, 3.0]],
            model: None,
            comp_side: None,
            spindle_ccw: false,
            checked: None,
            source: String::new(),
            why: String::new(),
        }
    }

    #[test]
    fn a_locked_toolpath_is_checked_for_its_hashes_count_and_bounds() {
        assert!(check_locked(&locked()).is_ok());
        let bad = [
            solidcraft_cam_model::LockedToolpath { moves: " ".into(), ..locked() },
            solidcraft_cam_model::LockedToolpath { moves_hash: "A".repeat(64), ..locked() },
            solidcraft_cam_model::LockedToolpath { moves_hash: "0".repeat(63), ..locked() },
            solidcraft_cam_model::LockedToolpath { move_count: 0, ..locked() },
            solidcraft_cam_model::LockedToolpath { move_count: MAX_LOCKED_MOVES + 1, ..locked() },
            solidcraft_cam_model::LockedToolpath { bounds: [[2.0, 0.0, 0.0], [1.0, 2.0, 3.0]], ..locked() },
            solidcraft_cam_model::LockedToolpath { bounds: [[f64::NAN, 0.0, 0.0], [1.0, 2.0, 3.0]], ..locked() },
            solidcraft_cam_model::LockedToolpath {
                model: Some(solidcraft_cam_model::LockedModel { import: "i".into(), hash: "x".into() }),
                ..locked()
            },
            solidcraft_cam_model::LockedToolpath {
                checked: Some(solidcraft_cam_model::LockedCheckKey {
                    moves: "0".repeat(64),
                    model: "0".repeat(64),
                    tool: "0".repeat(64),
                    wcs: "0".repeat(64),
                    stock: "short".into(),
                    fixtures: "0".repeat(64),
                }),
                ..locked()
            },
            solidcraft_cam_model::LockedToolpath { source: "x".repeat(MAX_LOCKED_SOURCE_CHARS + 1), ..locked() },
            solidcraft_cam_model::LockedToolpath { why: "x".repeat(MAX_LOCKED_REASON_CHARS + 1), ..locked() },
        ];
        for l in &bad {
            assert!(check_locked(l).is_err(), "{l:?}");
        }
    }

    #[test]
    fn a_locked_toolpath_under_control_comp_needs_a_side() {
        use solidcraft_cam_model::{Compensation, Side};
        assert!(check_locked_comp(&locked(), Compensation::Computer).is_ok());
        let sided = |s| solidcraft_cam_model::LockedToolpath { comp_side: Some(s), ..locked() };
        assert!(check_locked_comp(&sided(Side::Outside), Compensation::Computer).is_err());
        for comp in [Compensation::Control, Compensation::Wear, Compensation::InverseWear] {
            assert!(check_locked_comp(&locked(), comp).is_err());
            assert!(check_locked_comp(&sided(Side::On), comp).is_err());
            assert!(check_locked_comp(&sided(Side::Outside), comp).is_ok());
            assert!(check_locked_comp(&sided(Side::Inside), comp).is_ok());
        }
    }

    fn wcs() -> Wcs {
        Wcs { origin: [0.0; 3], x_axis: [2.0, 0.0, 0.0], z_axis: [0.0, 0.0, 3.0], offset: solidcraft_cam_model::WorkOffset::G54 }
    }

    #[test]
    fn a_probe_operation_needs_a_probe_and_positive_settings() {
        use solidcraft_cam_model::{Probe, ProbeKind, Tool};
        let probe = |overtravel: f64, feed: f64, clearance: f64, target: &str| {
            Strategy::Probe(Probe {
                probe: ProbeKind::SurfaceZ,
                target: vec![target.into()],
                overtravel,
                feed,
                clearance,
                from_stock: false,
                picks: Vec::new(),
                stock_left: 0.0,
                update: Default::default(),
                angle: Default::default(),
                print: Default::default(),
                depth: None,
            })
        };
        assert!(check_strategy(&probe(10.16, 1016.0, 5.08, "part::top")).is_ok());
        for bad in [
            probe(0.0, 1016.0, 5.08, "part::top"),
            probe(10.16, 0.0, 5.08, "part::top"),
            probe(10.16, 1016.0, f64::NAN, "part::top"),
            probe(10.16, 1016.0, 5.08, " "),
        ] {
            assert!(check_strategy(&bad).is_err(), "{bad:?}");
        }
        // A pick on the stock or a fixture is a face or a round wall; the part's go in `target`.
        let picked = |pick: serde_json::Value| {
            let mut s = probe(10.16, 1016.0, 5.08, "part::top");
            if let Strategy::Probe(p) = &mut s {
                p.target.clear();
                p.picks = vec![serde_json::from_value(pick).unwrap()];
            }
            check_strategy(&s)
        };
        let face = json!({"kind": "face", "name": "+x"});
        assert!(picked(json!({"on": "stock", "geometry": face})).is_ok());
        assert!(picked(json!({"on": "fixture", "fixture": "vise", "body": "Jaw", "geometry": face})).is_ok());
        for bad in [
            json!({"on": "part", "body": "part", "geometry": face}),
            json!({"on": "stock", "geometry": {"kind": "edge", "name": "+x+y"}}),
            json!({"on": "stock", "geometry": {"kind": "face", "name": " "}}),
            json!({"on": "datum", "fixture": "vise", "datum": "bed"}),
        ] {
            assert!(picked(bad.clone()).is_err(), "{bad}");
        }
        // A tool offset is updated only from a bore or a boss, by a named tool, with a null band
        // that is a length not below 0.
        let updating = |probe: ProbeKind, tool: &str, null_band: f64| {
            Strategy::Probe(Probe {
                probe,
                target: vec!["part::hole".into()],
                overtravel: 10.16,
                feed: 1016.0,
                clearance: 5.08,
                from_stock: false,
                picks: Vec::new(),
                stock_left: 0.0,
                update: solidcraft_cam_model::ProbeUpdate::ToolOffset { tool: tool.into(), null_band, limit: 0.127 },
                angle: Default::default(),
                print: Default::default(),
                depth: None,
            })
        };
        assert!(check_strategy(&updating(ProbeKind::Bore, "t6", 0.0)).is_ok());
        assert!(check_strategy(&updating(ProbeKind::Boss, "t6", 0.0127)).is_ok());
        for bad in [
            updating(ProbeKind::SurfaceZ, "t6", 0.0),
            updating(ProbeKind::Bore, "", 0.0),
            updating(ProbeKind::Bore, "t6", -1.0),
            updating(ProbeKind::Bore, "t6", f64::INFINITY),
        ] {
            assert!(check_strategy(&bad).is_err(), "{bad:?}");
        }
        let tool = |kind: &str| -> Tool {
            serde_json::from_value(serde_json::json!({
                "id": "t", "number": 24, "length_offset": 24, "diameter_offset": 24, "kind": kind, "description": "",
                "vendor": null, "product_id": null, "diameter": 6.0, "corner_radius": 3.0, "tip_angle": null,
                "flute_length": 0.0, "shoulder_length": 50.0, "body_length": 50.0, "overall_length": 100.0,
                "shaft_diameter": 6.0, "flutes": 0, "thread_pitch": null, "material": null, "coolant": "off", "holder": null
            }))
            .unwrap()
        };
        let op = |s: Strategy| -> Operation {
            serde_json::from_value(serde_json::json!({
                "id": "o", "name": "o", "tool": "t", "preset": null, "spindle_rpm": 0.0, "cutting_feed": 1016.0,
                "plunge_feed": 1016.0, "coolant": "off", "kind": OperationKind::ThreeAxis(s), "suppressed": false
            }))
            .unwrap()
        };
        let probing = op(probe(10.16, 1016.0, 5.08, "part::top"));
        assert!(check_operation_tool(&probing, &tool("probe")).is_ok());
        assert!(check_operation_tool(&probing, &tool("flat_end_mill")).is_err());
        let facing = op(serde_json::from_value(serde_json::json!({
            "strategy": "pencil3d", "faces": ["part::top"],
            "passes": {"top": 0.0, "bottom": -1.0, "stepdown": 1.0, "stepover": 1.0, "radial_stock_to_leave": 0.0,
                "axial_stock_to_leave": 0.0, "clearance_height": 10.0, "retract_height": 2.0, "ramp_angle": null, "lead_radius": 0.0}
        }))
        .unwrap());
        assert!(check_operation_tool(&facing, &tool("probe")).is_err());
        assert!(check_operation_tool(&facing, &tool("flat_end_mill")).is_ok());
    }

    /// Plan "Manual NC": no tool, no speeds, feeds, coolant, comp, edits or work plane.
    #[test]
    fn a_manual_nc_entry_carries_no_tool_and_no_cutting_settings() {
        use solidcraft_cam_model::{ManualAction, ManualNc};
        let manual = |action: ManualAction| -> Operation {
            serde_json::from_value(serde_json::json!({
                "id": "m", "name": "Stop", "tool": "", "preset": null, "spindle_rpm": 0.0, "cutting_feed": 0.0,
                "plunge_feed": 0.0, "coolant": "off", "kind": OperationKind::ThreeAxis(Strategy::ManualNc(ManualNc { action })),
                "suppressed": false
            }))
            .unwrap()
        };
        let stop = || manual(ManualAction::Stop { text: "flip part".into() });
        assert!(check_operation(&mut stop()).is_ok());
        assert!(check_operation(&mut manual(ManualAction::Dwell { seconds: 2.0 })).is_ok());
        assert!(check_operation(&mut manual(ManualAction::Dwell { seconds: 0.0 })).is_err());
        assert!(check_operation(&mut manual(ManualAction::PassThrough { lines: vec!["M30".into()] })).is_err());
        let mut tooled = stop();
        tooled.tool = "t".into();
        assert!(check_operation(&mut tooled).is_err());
        let mut fast = stop();
        fast.spindle_rpm = 1000.0;
        assert!(check_operation(&mut fast).is_err());
        let mut wet = stop();
        wet.coolant = solidcraft_cam_model::Coolant::Flood;
        assert!(check_operation(&mut wet).is_err());
        let mut comp = stop();
        comp.compensation = solidcraft_cam_model::Compensation::Wear;
        assert!(check_operation(&mut comp).is_err());
        let mut tilted = stop();
        tilted.kind = OperationKind::Positional {
            origin: [0.0; 3],
            x_axis: [1.0, 0.0, 0.0],
            z_axis: [0.0, 0.0, 1.0],
            strategy: Strategy::ManualNc(ManualNc { action: ManualAction::OptionalStop }),
        };
        assert!(check_operation(&mut tilted).is_err());
        assert!(
            check_operation_tool(
                &stop(),
                &serde_json::from_value(serde_json::json!({
                    "id": "t", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill", "description": "",
                    "vendor": null, "product_id": null, "diameter": 6.0, "corner_radius": 0.0, "tip_angle": null,
                    "flute_length": 10.0, "shoulder_length": 20.0, "body_length": 30.0, "overall_length": 60.0,
                    "shaft_diameter": 6.0, "flutes": 3, "thread_pitch": null, "material": null, "coolant": "off", "holder": null
                }))
                .unwrap()
            )
            .is_err()
        );
    }

    #[test]
    fn a_feed_height_must_be_finite_and_not_negative() {
        let mut p = Passes {
            top: 0.0,
            bottom: -5.0,
            stepdown: 1.0,
            stepover: 1.0,
            radial_stock_to_leave: 0.0,
            axial_stock_to_leave: 0.0,
            clearance_height: 15.0,
            retract_height: 5.0,
            ramp_angle: None,
            lead_radius: 0.0,
            helix_diameter: None,
            feed_height: None,
            height_refs: None,
            leads: None,
            overlap: 0.0,
        };
        assert!(check_passes(&p).is_ok());
        for ok in [0.0, 5.08, 50.0] {
            p.feed_height = Some(ok);
            assert!(check_passes(&p).is_ok(), "{ok}");
        }
        for bad in [-0.1, f64::NAN, f64::INFINITY] {
            p.feed_height = Some(bad);
            assert!(check_passes(&p).unwrap_err().contains("passes.feed_height"), "{bad}");
        }
    }

    #[test]
    fn leads_must_be_finite_with_a_sweep_up_to_a_half_turn() {
        let mut p = Passes {
            top: 0.0,
            bottom: -5.0,
            stepdown: 1.0,
            stepover: 1.0,
            radial_stock_to_leave: 0.0,
            axial_stock_to_leave: 0.0,
            clearance_height: 15.0,
            retract_height: 5.0,
            ramp_angle: None,
            lead_radius: 0.0,
            helix_diameter: None,
            feed_height: None,
            height_refs: None,
            leads: Some(solidcraft_cam_model::Leads::for_tool(12.7)),
            overlap: 0.0,
        };
        assert!(check_passes(&p).is_ok());
        let good = solidcraft_cam_model::Leads::for_tool(12.7);
        // No arc but a straight run is a real choice.
        p.leads = Some(solidcraft_cam_model::Leads { radius: 0.0, ..good });
        assert!(check_passes(&p).is_ok());
        for (name, bad) in [
            ("radius", solidcraft_cam_model::Leads { radius: -1.0, ..good }),
            ("radius", solidcraft_cam_model::Leads { radius: f64::NAN, ..good }),
            ("straight", solidcraft_cam_model::Leads { straight: f64::INFINITY, ..good }),
            ("sweep", solidcraft_cam_model::Leads { sweep: 0.0, ..good }),
            ("sweep", solidcraft_cam_model::Leads { sweep: 4.0, ..good }),
            ("sweep", solidcraft_cam_model::Leads { sweep: f64::NAN, ..good }),
        ] {
            p.leads = Some(bad);
            assert!(check_passes(&p).unwrap_err().contains(&format!("passes.leads.{name}")), "{bad:?}");
        }
    }

    #[test]
    fn a_tools_tip_flat_must_be_at_least_0_and_less_than_its_diameter() {
        let mut t: Tool = serde_json::from_value(serde_json::json!({
            "id": "t1", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "chamfer_mill",
            "description": "1/2 90 chamfer", "vendor": null, "product_id": null, "diameter": 12.7,
            "corner_radius": 0.0, "tip_angle": std::f64::consts::FRAC_PI_2, "flute_length": 6.0,
            "shoulder_length": 6.0, "body_length": 30.0, "overall_length": 60.0, "shaft_diameter": 12.7,
            "flutes": 4, "thread_pitch": null, "material": null, "coolant": "flood", "holder": null
        }))
        .unwrap();
        assert_eq!(t.tip_diameter, None);
        assert_eq!(check_tool(&t), Ok(()));
        for good in [0.0, 1.0, 12.6] {
            t.tip_diameter = Some(good);
            assert_eq!(check_tool(&t), Ok(()), "{good}");
        }
        for bad in [-0.1, 12.7, 20.0, f64::NAN, f64::INFINITY] {
            t.tip_diameter = Some(bad);
            assert!(check_tool(&t).is_err(), "{bad}");
        }
    }

    #[test]
    fn contour_tabs_need_a_size_and_1_to_100_places() {
        use solidcraft_cam_model::{TabPlacement, Tabs};
        let good = Tabs { placement: TabPlacement::Even { count: 4 }, width: 6.35, height: 1.016, ramp: true };
        assert_eq!(check_tabs(&good), Ok(()));
        assert_eq!(check_tabs(&Tabs { placement: TabPlacement::At { points: vec![[1.0, 2.0, 0.0]] }, ..good.clone() }), Ok(()));
        for bad in [
            Tabs { width: 0.0, ..good.clone() },
            Tabs { height: -1.0, ..good.clone() },
            Tabs { width: f64::NAN, ..good.clone() },
            Tabs { placement: TabPlacement::Even { count: 0 }, ..good.clone() },
            Tabs { placement: TabPlacement::Even { count: 101 }, ..good.clone() },
            Tabs { placement: TabPlacement::At { points: vec![] }, ..good.clone() },
            Tabs { placement: TabPlacement::At { points: vec![[f64::INFINITY, 0.0, 0.0]] }, ..good.clone() },
        ] {
            assert!(check_tabs(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_contours_sides_name_edges_and_are_left_out_when_there_are_none() {
        use solidcraft_cam_model::{LoopSide, Side};
        let one = |edge: &str| LoopSide { edge: edge.into(), side: Side::Inside };
        let c = |given: Vec<LoopSide>| Strategy::Contour2d {
            edges: vec!["Part::e1".into(), "Part::e2".into()],
            passes: passes(),
            side: Side::Outside,
            stepovers: 1,
            finish_passes: 0,
            finish_stepover: 0.0,
            tabs: None,
            entry: None,
            open_chain: false,
            sides: given,
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        };
        assert_eq!(check_strategy(&c(vec![])), Ok(()));
        assert_eq!(check_strategy(&c(vec![one("Part::e2")])), Ok(()));
        for bad in [vec![one(" ")], vec![one("Part::e1"), one("Part::e2"), one("Part::e2")]] {
            assert!(check_strategy(&c(bad)).is_err());
        }
        let saved = serde_json::to_value(c(vec![])).unwrap();
        assert!(saved.get("sides").is_none(), "{saved}");
        assert_eq!(serde_json::from_value::<Strategy>(saved).unwrap(), c(vec![]));
        let saved = serde_json::to_value(c(vec![one("Part::e2")])).unwrap();
        assert_eq!(saved["sides"], serde_json::json!([{"edge": "Part::e2", "side": "inside"}]));
        assert_eq!(serde_json::from_value::<Strategy>(saved).unwrap(), c(vec![one("Part::e2")]));
    }

    #[test]
    fn a_contours_silhouette_stands_alone_and_is_left_out_when_there_is_none() {
        use solidcraft_cam_model::Side;
        let c = |edges: &[&str], side: Side, silhouette: Option<BoundaryAround>| Strategy::Contour2d {
            edges: edges.iter().map(|e| e.to_string()).collect(),
            passes: passes(),
            side,
            stepovers: 1,
            finish_passes: 0,
            finish_stepover: 0.0,
            tabs: None,
            entry: None,
            open_chain: false,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette,
        };
        let part = || Some(BoundaryAround::Part);
        assert_eq!(check_strategy(&c(&[], Side::Outside, part())), Ok(()));
        assert!(check_strategy(&c(&["Part::e1"], Side::Outside, part())).is_err());
        assert!(check_strategy(&c(&[], Side::Inside, part())).is_err());
        assert!(check_strategy(&c(&[], Side::Outside, Some(BoundaryAround::Bodies { bodies: vec![] }))).is_err());
        let saved = serde_json::to_value(c(&["Part::e1"], Side::Outside, None)).unwrap();
        assert!(saved.get("silhouette").is_none(), "{saved}");
        let round = c(&[], Side::Outside, Some(BoundaryAround::Bodies { bodies: vec!["Foot".into()] }));
        assert_eq!(serde_json::from_value::<Strategy>(serde_json::to_value(&round).unwrap()).unwrap(), round);
    }

    #[test]
    fn a_contour_entry_must_be_a_finite_point() {
        let c = |entry| Strategy::Contour2d {
            edges: vec!["Part::e1".into()],
            passes: passes(),
            side: solidcraft_cam_model::Side::Outside,
            stepovers: 1,
            finish_passes: 0,
            finish_stepover: 0.0,
            tabs: None,
            entry,
            open_chain: false,
            sides: vec![],
            spring_pass: false,
            full_passes: false,
            silhouette: None,
        };
        assert_eq!(check_strategy(&c(None)), Ok(()));
        assert_eq!(check_strategy(&c(Some([1.0, 2.0, 3.0]))), Ok(()));
        assert!(check_strategy(&c(Some([f64::NAN, 0.0, 0.0]))).is_err());
        assert!(check_strategy(&c(Some([0.0, f64::INFINITY, 0.0]))).is_err());
    }

    #[test]
    fn height_refs_need_finite_offsets_named_faces_and_a_top_not_from_itself() {
        use solidcraft_cam_model::HeightFrom as F;
        let r = |from: F, offset: f64| HeightRef { from, offset, follows: false, lost_over_top: None };
        let good = HeightRefs {
            top: r(F::ModelTop, 0.0),
            bottom: r(F::Face { face: "Part::f3".into() }, -0.5),
            clearance: r(F::Top, 10.0),
            retract: r(F::StockTop, 2.5),
        };
        assert_eq!(check_height_refs(&good), Ok(()));
        assert!(check_height_refs(&HeightRefs { top: r(F::Top, 1.0), ..good.clone() }).is_err(), "top from itself");
        assert!(check_height_refs(&HeightRefs { bottom: r(F::ModelBottom, f64::NAN), ..good.clone() }).is_err());
        assert!(check_height_refs(&HeightRefs { retract: r(F::Absolute, f64::INFINITY), ..good.clone() }).is_err());
        assert!(check_height_refs(&HeightRefs { bottom: r(F::Face { face: " ".into() }, 0.0), ..good.clone() }).is_err());
    }

    #[test]
    fn a_wcs_is_normalised_and_must_be_square() {
        let mut w = wcs();
        check_wcs(&mut w).unwrap();
        assert_eq!(w.x_axis, [1.0, 0.0, 0.0]);
        assert_eq!(w.z_axis, [0.0, 0.0, 1.0]);
        let mut skew = Wcs { x_axis: [1.0, 0.0, 1.0], ..wcs() };
        assert!(check_wcs(&mut skew).is_err());
        let mut zero = Wcs { z_axis: [0.0; 3], ..wcs() };
        assert!(check_wcs(&mut zero).is_err());
        let mut nan = Wcs { origin: [f64::NAN, 0.0, 0.0], ..wcs() };
        assert!(check_wcs(&mut nan).is_err());
        let mut no_offset = Wcs { offset: solidcraft_cam_model::WorkOffset::Standard { number: 60 }, ..wcs() };
        assert!(check_wcs(&mut no_offset).is_err());
    }

    #[test]
    fn a_scribe_needs_curves_and_a_depth_that_is_not_negative() {
        let passes = Passes {
            top: 0.0,
            bottom: 0.0,
            stepdown: 0.0,
            stepover: 0.0,
            radial_stock_to_leave: 0.0,
            axial_stock_to_leave: 0.0,
            clearance_height: 10.0,
            retract_height: 2.0,
            ramp_angle: None,
            lead_radius: 0.0,
            helix_diameter: None,
            feed_height: None,
            height_refs: None,
            leads: None,
            overlap: 0.0,
        };
        let scribe =
            |curves: &[&str], depth: f64| Strategy::Scribe { curves: curves.iter().map(|c| c.to_string()).collect(), depth, passes: passes.clone() };
        assert!(check_strategy(&scribe(&["3::SCRIBE-1"], 0.127)).is_ok());
        assert!(check_strategy(&scribe(&["3::SCRIBE-1"], 0.0)).is_ok());
        let none = check_strategy(&scribe(&[], 0.127)).unwrap_err();
        assert!(none.contains("at least one imported curve"), "{none}");
        assert!(check_strategy(&scribe(&[" "], 0.127)).is_err());
        let deep = check_strategy(&scribe(&["3::SCRIBE-1"], -0.1)).unwrap_err();
        assert!(deep.contains("depth"), "{deep}");
        assert!(check_strategy(&scribe(&["3::SCRIBE-1"], f64::NAN)).is_err());
    }

    #[test]
    fn a_dovetail_flanks_op_needs_a_tenon_one_direction_and_a_stepover_for_more_passes() {
        use solidcraft_cam_model::{StockAxis, Tenon};
        let passes = Passes {
            top: 0.0,
            bottom: 0.0,
            stepdown: 0.0,
            stepover: 0.0,
            radial_stock_to_leave: 0.0,
            axial_stock_to_leave: 0.0,
            clearance_height: 10.0,
            retract_height: 2.0,
            ramp_angle: None,
            lead_radius: 0.0,
            helix_diameter: None,
            feed_height: None,
            height_refs: None,
            leads: None,
            overlap: 0.0,
        };
        let tenon = Tenon { width: 25.4, height: 2.032, angle: std::f64::consts::FRAC_PI_4, along: StockAxis::Y };
        let flanks = |tenon: Tenon, radial_passes: u32, stepover: f64, direction: CutDirection| Strategy::DovetailFlanks {
            tenon,
            at: [0.0, 0.0, -2.032],
            radial_stock: 0.0,
            axial_stock: 0.0,
            radial_passes,
            stepover,
            direction,
            passes: passes.clone(),
        };
        assert!(check_strategy(&flanks(tenon, 1, 0.0, CutDirection::Climb)).is_ok());
        assert!(check_strategy(&flanks(tenon, 3, 0.5, CutDirection::Conventional)).is_ok());
        let both = check_strategy(&flanks(tenon, 1, 0.0, CutDirection::Both)).unwrap_err();
        assert!(both.contains("one way"), "{both}");
        assert!(check_strategy(&flanks(tenon, 0, 0.0, CutDirection::Climb)).is_err());
        assert!(check_strategy(&flanks(tenon, 2, 0.0, CutDirection::Climb)).is_err());
        for bad in [
            Tenon { width: 0.0, ..tenon },
            Tenon { height: -1.0, ..tenon },
            Tenon { angle: std::f64::consts::FRAC_PI_2, ..tenon },
            Tenon { width: f64::NAN, ..tenon },
        ] {
            assert!(check_strategy(&flanks(bad, 1, 0.0, CutDirection::Climb)).is_err(), "{bad:?}");
        }
        let mut lost = flanks(tenon, 1, 0.0, CutDirection::Climb);
        if let Strategy::DovetailFlanks { at, .. } = &mut lost {
            at[0] = f64::INFINITY;
        }
        assert!(check_strategy(&lost).is_err());
    }

    #[test]
    fn stock_must_have_volume() {
        assert!(check_stock(&Stock::Box { min: [0.0; 3], max: [10.0, 10.0, 10.0], tenon: None }).is_ok());
        assert!(check_stock(&Stock::Box { min: [0.0; 3], max: [10.0, 0.0, 10.0], tenon: None }).is_err());
        assert!(check_stock(&Stock::Box { min: [0.0; 3], max: [f64::INFINITY, 1.0, 1.0], tenon: None }).is_err());
        assert!(check_stock(&Stock::Cylinder { center: [0.0; 3], radius: 0.0, z_min: 0.0, z_max: 1.0 }).is_err());
        let bodies = |also: &[&str]| Stock::Body { body: "Blank".into(), also: also.iter().map(|b| (*b).to_string()).collect(), tenon: None };
        assert!(check_stock(&Stock::Body { body: " ".into(), also: Vec::new(), tenon: None }).is_err());
        assert!(check_stock(&bodies(&["Tab"])).is_ok());
        assert!(check_stock(&bodies(&[""])).is_err());
        assert!(check_stock(&bodies(&["Tab", "Blank"])).is_err(), "a body is named once");
        // Saw cuts between setups: a zero or non-finite direction, a point that is not, too many,
        // and a long note are refused; a plain cut is fine.
        let cut = |point: [f64; 3], normal: [f64; 3]| solidcraft_cam_model::SawCut { point, normal, note: String::new() };
        let from = |cuts| Stock::FromSetup { setup: "op10".into(), cuts, tenon: None };
        assert!(check_stock(&from(vec![cut([1.0, 2.0, 3.0], [0.0, 0.0, -1.0])])).is_ok());
        assert!(check_stock(&from(vec![cut([1.0, 2.0, 3.0], [0.0, 0.0, 0.0])])).is_err());
        assert!(check_stock(&from(vec![cut([1.0, 2.0, 3.0], [f64::NAN, 0.0, 1.0])])).is_err());
        assert!(check_stock(&from(vec![cut([f64::INFINITY, 2.0, 3.0], [1.0, 0.0, 0.0])])).is_err());
        assert!(check_stock(&from(vec![cut([0.0; 3], [1.0, 0.0, 0.0]); MAX_SAW_CUTS + 1])).is_err());
        let mut long = cut([0.0; 3], [1.0, 0.0, 0.0]);
        long.note = "x".repeat(501);
        assert!(check_stock(&from(vec![long])).is_err());
        let tube = |outer: f64, inner: f64| Stock::Tube { center: [0.0; 3], outer_radius: outer, inner_radius: inner, z_min: 0.0, z_max: 10.0 };
        assert!(check_stock(&tube(10.0, 6.0)).is_ok());
        for (outer, inner) in [(10.0, 0.0), (10.0, -1.0), (10.0, 10.0), (6.0, 10.0), (f64::NAN, 1.0), (10.0, f64::INFINITY)] {
            assert!(check_stock(&tube(outer, inner)).is_err(), "tube {outer} {inner}");
        }
        let rule = |side: f64, round_to: Option<f64>| StockRule::RelativeCylinder { side, top: 1.0, bottom: 0.0, round_to };
        assert!(check_stock_rule(&rule(2.0, Some(5.0))).is_ok());
        assert!(check_stock_rule(&StockRule::RelativeBox { side: 0.0, top: 0.0, bottom: 0.0, round_to: None, extra: None }).is_ok());
        for (side, round_to) in [(-1.0, None), (f64::NAN, None), (1e300, None), (1.0, Some(0.0)), (1.0, Some(-5.0)), (1.0, Some(f64::NAN))] {
            assert!(check_stock_rule(&rule(side, round_to)).is_err(), "rule {side} {round_to:?}");
        }
    }

    #[test]
    fn a_dovetail_tenon_must_fit_its_stock() {
        use solidcraft_cam_model::{StockAxis, Tenon};
        let boxed = |width: f64, height: f64, deg: f64, along| Stock::Box {
            min: [0.0, 0.0, -30.0],
            max: [80.0, 60.0, 0.0],
            tenon: Some(Tenon { width, height, angle: deg.to_radians(), along }),
        };
        assert!(check_stock(&boxed(12.7, 4.0, 20.0, StockAxis::X)).is_ok());
        // Foot: 50 + 2 * 4 * tan 45° = 58 fits 60 across Y; 54 + 8 = 62 does not.
        assert!(check_stock(&boxed(50.0, 4.0, 45.0, StockAxis::X)).is_ok());
        assert!(check_stock(&boxed(54.0, 4.0, 45.0, StockAxis::X)).is_err());
        // Along Y the width is across X, 80 mm.
        assert!(check_stock(&boxed(70.0, 4.0, 45.0, StockAxis::Y)).is_ok());
        for bad in [
            boxed(0.0, 4.0, 20.0, StockAxis::X),
            boxed(12.7, 0.0, 20.0, StockAxis::X),
            boxed(12.7, 31.0, 20.0, StockAxis::X),
            boxed(12.7, 4.0, 90.0, StockAxis::X),
            boxed(12.7, 4.0, -1.0, StockAxis::X),
            boxed(f64::NAN, 4.0, 20.0, StockAxis::X),
            boxed(12.7, f64::INFINITY, 20.0, StockAxis::X),
            boxed(12.7, 4.0, f64::NAN, StockAxis::X),
        ] {
            assert!(check_stock(&bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn fixture_avoid_and_ignored_fixtures_are_checked() {
        use solidcraft_cam_model::FixtureAvoid;
        assert!(check_fixture_avoid("fixture_avoid", None).is_ok());
        assert!(check_fixture_avoid("fixture_avoid", Some(&FixtureAvoid::DEFAULT)).is_ok());
        assert!(check_fixture_avoid("fixture_avoid", Some(&FixtureAvoid { radial: 0.0, axial: 0.0 })).is_ok());
        for bad in [(-1.0, 1.0), (1.0, f64::NAN), (MAX_LENGTH * 2.0, 1.0)] {
            assert!(check_fixture_avoid("fixture_avoid", Some(&FixtureAvoid { radial: bad.0, axial: bad.1 })).is_err(), "{bad:?}");
        }
        assert!(check_fixtures_ignored(&["vise-1".into(), "Clamp".into()]).is_ok());
        assert!(check_fixtures_ignored(&["vise-1".into(), "vise-1".into()]).is_err());
        assert!(check_fixtures_ignored(&[" ".into()]).is_err());
        assert!(check_fixtures_ignored(&vec!["x".to_string(); MAX_FIXTURES_IGNORED + 1]).is_err());
    }

    #[test]
    fn workholding_is_checked_against_its_stock() {
        use solidcraft_cam_model::{
            FixtureConfig, FixtureDef, FixtureGroup, FixtureKind, FixturePart, FixtureUse, Frame, ModelRef, Opening, PartRole, Seat, Slide, WorkOffset,
        };
        let vise = FixtureDef {
            proshop: None,
            id: "vise".into(),
            name: "Vise".into(),
            kind: FixtureKind::Vise,
            source: "test".into(),
            model: ModelRef { path: "vise.step".into(), sha256: "0".repeat(64) },
            parts: vec![
                FixturePart { name: "body".into(), bodies: vec!["Body".into()], role: PartRole::FixedJaw },
                FixturePart { name: "jaw".into(), bodies: vec!["Jaw".into()], role: PartRole::MovingJaw },
            ],
            slide: Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 200.0, centering: false }),
            jaw_sets: vec![],
            seat: Some(Seat { frame: Frame::IDENTITY, jaw_height: 40.0, jaw_width: None }),
            mounts: vec![],
            stations: vec![],
            min_grip: None,
            dovetail: None,
            configs: vec![],
            datums: vec![],
            nickname: None,
        };
        let plain = || FixtureConfig {
            name: String::new(),
            jaw_set: None,
            plain_jaws: false,
            gripper: false,
            opening: Opening::ToStock,
            grip: None,
            turn: Default::default(),
            on: None,
            parallels: None,
            cut: None,
            reversed: None,
        };
        let held = |config: FixtureConfig, at: Option<Frame>| vec![FixtureUse { id: String::new(), def: vise.clone(), config, at, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }];
        let stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [80.0, 60.0, 0.0], tenon: None };
        assert!(check_workholding(&[], &stock).is_ok());
        assert!(check_workholding(&held(plain(), None), &stock).is_ok());
        assert!(check_workholding(&[FixtureUse { id: "vise-2".into(), def: vise.clone(), config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }], &stock).is_ok());
        // A grip deeper than the jaws are high is held as deep as they go and said in red
        // (`SetupFinding::GripTooDeep`), not refused (George, 2026-12-23).
        assert!(check_workholding(&held(FixtureConfig { grip: Some(41.0), ..plain() }, None), &stock).is_ok());
        // Three vises, one per work offset (a VF-2SS table).
        let three: Vec<FixtureUse> = [(54, None), (55, Some([200.0, 0.0, 0.0])), (56, Some([400.0, 0.0, 0.0]))]
            .into_iter()
            .enumerate()
            .map(|(i, (number, at))| FixtureUse {
                id: if i == 0 { String::new() } else { format!("{}-{}", vise.id, i + 1) },
                offset: Some(WorkOffset::Standard { number }),
                ..held(plain(), at.map(|origin| Frame { origin, ..Frame::IDENTITY })).remove(0)
            })
            .collect();
        assert!(check_workholding(&three, &stock).is_ok());
        let group = |proshop: &str, name: &str| FixtureGroup {
            id: "fx-1".into(),
            assembly: "two-vises".into(),
            name: name.into(),
            proshop: Some(proshop.into()),
        };
        assert!(check_workholding(&[FixtureUse { group: Some(group("https://shop", "Two vises")), ..held(plain(), None).remove(0) }], &stock).is_ok());
        // The same setup cut again in the two other vises (several parts per run).
        let setup = |workholding: Vec<FixtureUse>, run_on: &[&str]| -> Setup {
            let mut s: Setup = match serde_json::from_value(serde_json::json!({"id": "s", "name": "OP50", "op_number": 50, "machine": null,
                "wcs": {"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0], "offset": {"kind": "standard", "number": 54}},
                "stock": {"kind": "box", "min": [0.0, 0.0, -30.0], "max": [80.0, 60.0, 0.0]},
                "fixture_bodies": [], "part_bodies": [], "operations": []}))
            {
                Ok(s) => s,
                Err(e) => panic!("{e}"),
            };
            s.workholding = workholding;
            s.run_on = run_on.iter().map(|id| solidcraft_cam_model::RunOn { use_id: (*id).into(), offset_place: None }).collect();
            s
        };
        // Nothing is ever refused (go-through): a vise that can't run is a named red finding and
        // drops out of the runs; the setup's own run is always first.
        let left_out = |mut s: Setup| -> (Vec<String>, Vec<String>) {
            refresh_run_findings(&mut s);
            let said: Vec<String> = s
                .run_findings()
                .into_iter()
                .chain(s.findings.clone())
                .filter_map(|f| match f {
                    solidcraft_cam_model::SetupFinding::RunLeftOut { why, .. } => Some(why),
                    _ => None,
                })
                .collect();
            (s.runs().into_iter().map(|r| r.use_id).collect(), said)
        };
        assert_eq!(left_out(setup(three.clone(), &[])), (vec!["vise".to_string()], vec![]));
        // What a form may tick: each vise that holds the part as the first once it is set up alike,
        // and why another can't.
        let ticks = |workholding: Vec<FixtureUse>| same_part(&setup(workholding, &[])).into_iter().map(|v| (v.use_id, v.why)).collect::<Vec<_>>();
        assert!(ticks(three[..1].to_vec()).is_empty(), "one vise: nothing to tick");
        let mut other_grip = three.clone();
        other_grip[1].config.grip = Some(12.0);
        assert_eq!(ticks(other_grip.clone()), [("vise".to_string(), None), ("vise-2".into(), None), ("vise-3".into(), None)]);
        let mut alike = setup(other_grip, &["vise-2"]);
        alike.hold_alike();
        assert_eq!(alike.workholding[1].config, alike.workholding[0].config);
        let mut wrong = three.clone();
        wrong[1].offset = None;
        wrong[2].at = Some(Frame { x_axis: [0.0, 1.0, 0.0], ..wrong[2].at.unwrap() });
        let said = ticks(wrong);
        assert_eq!(said[1].1.as_deref(), Some("it has no work offset"));
        assert!(said[2].1.as_deref().is_some_and(|w| w.starts_with("it faces another way than ")), "{said:?}");
        let both = setup(three.clone(), &["vise-2", "vise-3"]);
        assert_eq!(left_out(both.clone()), (vec!["vise".to_string(), "vise-2".into(), "vise-3".into()], vec![]));
        // The holding vise listed again is run 1 either way, and not a problem.
        assert_eq!(left_out(setup(three.clone(), &["vise-2", "vise"])).0, ["vise", "vise-2"]);
        let offsets: Vec<_> = both.runs().iter().map(|r| (r.use_id.clone(), r.offset)).collect();
        assert_eq!(
            offsets,
            [
                ("vise".to_string(), WorkOffset::G54),
                ("vise-2".into(), WorkOffset::Standard { number: 55 }),
                ("vise-3".into(), WorkOffset::Standard { number: 56 })
            ]
        );
        let turned = {
            let mut t = three.clone();
            t[2].at = Some(Frame { origin: [400.0, 0.0, 0.0], x_axis: [0.0, 1.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
            t
        };
        let turned_again = turned.clone();
        let other_grip = {
            let mut t = three.clone();
            t[1].config.grip = Some(10.0);
            t
        };
        let no_offset = {
            let mut t = three.clone();
            t[1].offset = None;
            t
        };
        let same_offset = {
            let mut t = three.clone();
            t[1].offset = Some(WorkOffset::G54);
            t[0].offset = None;
            t
        };
        for (bad, runs, why) in [
            (setup(three.clone(), &["vise-9", "vise-3"]), vec!["vise", "vise-3"], "no such vise"),
            (setup(three.clone(), &["vise-2", "vise-2"]), vec!["vise", "vise-2"], "listed twice"),
            (setup(no_offset, &["vise-2", "vise-3"]), vec!["vise", "vise-3"], "no work offset"),
            (setup(same_offset, &["vise-2"]), vec!["vise"], "already runs in G54"),
            (setup(other_grip, &["vise-2"]), vec!["vise"], "same vise, set up the same way"),
            (setup(turned, &["vise-2", "vise-3"]), vec!["vise", "vise-2"], "faces another way"),
            (setup(held(plain(), None), &["vise-2"]), vec!["vise"], "no such vise"),
        ] {
            let (got, said) = left_out(bad.clone());
            assert_eq!(got, runs, "{why}");
            assert!(matches!(&said[..], [w] if w.contains(why)), "{why}: {said:?}");
        }
        // Two vises on one offset: the later one is left out.
        let twice = {
            let mut t = three.clone();
            t[2].offset = Some(WorkOffset::Standard { number: 55 });
            t
        };
        let (got, said) = left_out(setup(twice, &["vise-2", "vise-3"]));
        assert_eq!((got, said.len()), (vec!["vise".to_string(), "vise-2".into()], 1));
        // What the sheet, Post and Simulate read names a copy whose holding vise was regripped
        // after the list was set, and one turned since, each once.
        let mut regripped = setup(three.clone(), &["vise-2", "vise-3"]);
        regripped.workholding[0].config.grip = Some(10.0);
        let read = setup_for_readers(std::slice::from_ref(&regripped), &regripped);
        let named = |s: &Setup, id: &str| {
            s.findings.iter().filter(|f| matches!(f, solidcraft_cam_model::SetupFinding::RunLeftOut { fixture, .. } if fixture == id)).count()
        };
        assert_eq!((named(&read, "vise-2"), named(&read, "vise-3"), read.runs().len()), (1, 1, 1));
        let mut turned_later = setup(three.clone(), &["vise-2"]);
        refresh_run_findings(&mut turned_later);
        turned_later.workholding[1].at = Some(Frame { origin: [200.0, 0.0, 0.0], x_axis: [0.0, 1.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
        let read = setup_for_readers(std::slice::from_ref(&turned_later), &turned_later);
        assert_eq!((named(&read, "vise-2"), read.runs().len()), (1, 1));
        // A stored file keeps its list: a bad offset place is cleared and said, a turned vise is
        // stored as a finding, and a list past the limit is cut to it.
        let far = solidcraft_cam_model::OffsetPlace { at: [0.0, 0.0, -1.0e5], from: solidcraft_cam_model::OffsetFrom::Typed };
        let mut bad_place = setup(three.clone(), &["vise-2"]);
        bad_place.run_on[0].offset_place = Some(far);
        let mut m = Manufacture {
            setups: vec![bad_place, setup(turned_again, &["vise-3"]), setup(three.clone(), &["vise-9", "vise-2", "vise-2", "vise"])],
            ..Manufacture::default()
        };
        // The bad place, then the unknown, repeated and holding vises, each named.
        assert_eq!(drop_bad_names(&mut m).len(), 4);
        assert_eq!(m.setups[2].run_on.iter().map(|r| r.use_id.as_str()).collect::<Vec<_>>(), ["vise-2"]);
        assert_eq!(m.setups[0].run_on.len(), 1);
        assert!(m.setups[0].run_on[0].offset_place.is_none());
        assert!(
            m.setups[1].findings.iter().any(|f| matches!(f, solidcraft_cam_model::SetupFinding::RunLeftOut { fixture, .. } if fixture == "vise-3"))
        );
        assert_eq!(m.setups[1].runs().len(), 1);
        // A body stock is placed against a stand-in box: the check is of the workholding alone.
        assert!(check_workholding(&held(plain(), None), &Stock::Body { body: "Part".into(), also: Vec::new(), tenon: None }).is_ok());
        // Parallels under what an earlier setup leaves: its width isn't known, so they are not
        // refused as too thick for it.
        let parallels = Some(solidcraft_cam_model::Parallels { height: 25.0, fixed_thickness: 3.0, moving_thickness: 6.0, length: None });
        let left = Stock::FromSetup { setup: "setup-1".into(), cuts: Vec::new(), tenon: None };
        assert!(check_workholding(&held(FixtureConfig { parallels, ..plain() }, None), &left).is_ok());
        assert!(check_workholding(&held(FixtureConfig { grip: Some(5.0), parallels, ..plain() }, None), &left).is_err());
        let bad_at = Frame { origin: [0.0; 3], x_axis: [1.0, 0.0, 0.0], z_axis: [1.0, 0.0, 0.0] };
        let far_at = Frame { origin: [f64::NAN, 0.0, 0.0], ..Frame::IDENTITY };
        for bad in [
            held(FixtureConfig { grip: Some(-1.0), ..plain() }, None),
            held(FixtureConfig { opening: Opening::Value { mm: f64::NAN }, ..plain() }, None),
            held(plain(), Some(bad_at)),
            held(plain(), Some(far_at)),
            vec![FixtureUse { id: String::new(), def: FixtureDef { seat: None, ..vise.clone() }, config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }],
            vec![FixtureUse { offset: Some(WorkOffset::Standard { number: 60 }), ..held(plain(), None).remove(0) }],
            vec![
                FixtureUse { offset: Some(WorkOffset::Standard { number: 55 }), ..held(plain(), None).remove(0) },
                FixtureUse {
                    id: "vise-2".into(),
                    offset: Some(WorkOffset::Standard { number: 55 }),
                    ..held(plain(), Some(Frame::IDENTITY)).remove(0)
                },
            ],
            vec![FixtureUse { id: String::new(), def: vise.clone(), config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }; MAX_WORKHOLDING + 1],
            vec![FixtureUse { id: "v".repeat(MAX_FIXTURE_USE_ID + 1), def: vise.clone(), config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }],
            vec![FixtureUse { id: "a\nb".into(), def: vise.clone(), config: plain(), at: None, offset: None, idle: false, group: None, joined: None, joint: None, piece: None, jaws: None }],
            vec![FixtureUse { idle: true, ..held(plain(), None).remove(0) }],
            vec![FixtureUse { group: Some(group("https://shop", "")), ..held(plain(), None).remove(0) }],
            vec![FixtureUse { group: Some(group("http://shop", "Two vises")), ..held(plain(), None).remove(0) }],
        ] {
            assert!(check_workholding(&bad, &stock).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn an_empty_program_is_not_saved() {
        let m = Manufacture::default();
        assert!(m.is_empty());
        let back: Manufacture = serde_json::from_str("{}").unwrap();
        assert_eq!(back.model_version, solidcraft_cam_model::MODEL_VERSION);
    }

    fn passes() -> Passes {
        Passes {
            top: 0.0,
            bottom: -20.0,
            stepdown: 1.0,
            stepover: 0.5,
            radial_stock_to_leave: 0.2,
            axial_stock_to_leave: 0.2,
            clearance_height: 25.0,
            retract_height: 5.0,
            ramp_angle: None,
            lead_radius: 1.0,
            helix_diameter: None,
            feed_height: None,
            height_refs: None,
            leads: None,
            overlap: 0.0,
        }
    }

    #[test]
    fn a_3d_strategy_needs_a_tolerance_a_closed_boundary_and_a_slope_it_can_use() {
        let steep = |slope: f64, tolerance: f64, boundary: Boundary3d| Strategy::SteepShallow3d {
            faces: vec![],
            passes: passes(),
            slope,
            tolerance,
            boundary,
            boundary_by: Default::default(),
            surfaces: vec![],
            direction: solidcraft_cam_model::CutDirection::Both,
            cusp: None,
            overlap: None,
            shallow_angle: None,
            edge_band: 0.0,
            cap_openings: None,
            cover_undrilled: false,
            spiral: false,
            past_part: None,
            slope_from: 0.0,
            slope_to: std::f64::consts::FRAC_PI_2,
            shallow_passes: Default::default(),
        };
        let square = Boundary3d::Region { loops: vec![vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]] };
        assert!(check_strategy(&steep(0.7, 0.01016, square.clone())).is_ok());
        assert!(check_strategy(&steep(0.7, 0.01016, Boundary3d::Stock)).is_ok());
        assert!(check_strategy(&steep(0.7, 0.01016, Boundary3d::Part)).is_ok());
        assert!(check_strategy(&steep(0.0, 0.01016, Boundary3d::Stock)).is_err(), "no slope");
        assert!(check_strategy(&steep(std::f64::consts::FRAC_PI_2, 0.01016, Boundary3d::Stock)).is_err(), "vertical");
        assert!(check_strategy(&steep(0.7, 0.0, Boundary3d::Stock)).is_err(), "no tolerance");
        assert!(check_strategy(&steep(0.7, f64::NAN, Boundary3d::Stock)).is_err());
        assert!(check_strategy(&steep(0.7, 0.01, Boundary3d::Region { loops: vec![vec![[0.0, 0.0], [1.0, 0.0]]] })).is_err(), "two points");
        assert!(check_strategy(&steep(0.7, 0.01, Boundary3d::Region { loops: vec![] })).is_err(), "no loops");
        assert!(check_strategy(&steep(0.7, 0.01, Boundary3d::Region { loops: vec![vec![[0.0, 0.0], [f64::INFINITY, 0.0], [1.0, 1.0]]] })).is_err());
        assert!(check_strategy(&steep(0.7, 0.01, Boundary3d::Faces { faces: vec![] })).is_err(), "no faces");
        let with = |height: Option<f64>, over: Option<f64>, turn: Option<f64>| {
            let mut made = steep(0.7, 0.01016, Boundary3d::Stock);
            if let Strategy::SteepShallow3d { cusp, overlap, shallow_angle, .. } = &mut made {
                (*cusp, *overlap, *shallow_angle) = (height, over, turn);
            }
            made
        };
        assert!(check_strategy(&with(Some(0.005), Some(0.0), Some(-0.5))).is_ok());
        assert!(check_strategy(&with(Some(0.0), None, None)).is_err(), "no cusp height");
        assert!(check_strategy(&with(Some(f64::NAN), None, None)).is_err());
        assert!(check_strategy(&with(None, Some(-0.1), None)).is_err(), "negative overlap");
        assert!(check_strategy(&with(None, None, Some(f64::INFINITY))).is_err());
        let edges = |band: f64| {
            let mut made = steep(0.7, 0.01016, Boundary3d::Stock);
            if let Strategy::SteepShallow3d { edge_band, .. } = &mut made {
                *edge_band = band;
            }
            made
        };
        assert!(check_strategy(&edges(0.3)).is_ok());
        assert!(check_strategy(&edges(solidcraft_cam_model::MAX_EDGE_BAND)).is_ok());
        assert!(check_strategy(&edges(-0.1)).is_err(), "negative band");
        assert!(check_strategy(&edges(solidcraft_cam_model::MAX_EDGE_BAND + 0.1)).is_err(), "band too wide");
        assert!(check_strategy(&edges(f64::NAN)).is_err());
        let between = |from: f64, to: f64| {
            let mut made = steep(0.7, 0.01016, Boundary3d::Stock);
            if let Strategy::SteepShallow3d { slope_from, slope_to, .. } = &mut made {
                (*slope_from, *slope_to) = (from.to_radians(), to.to_radians());
            }
            made
        };
        assert!(check_strategy(&between(85.0, 90.0)).is_ok());
        for (from, to) in [(30.0, 30.0), (60.0, 30.0), (-1.0, 30.0), (0.0, 91.0), (f64::NAN, 90.0)] {
            assert!(check_strategy(&between(from, to)).is_err(), "from {from} to {to}");
        }
        let rough = Strategy::Adaptive3d {
            faces: vec![],
            passes: Passes { bottom: 5.0, ..passes() },
            optimal_load: 1.0,
            tolerance: 0.1016,
            boundary: Boundary3d::Stock,
            surfaces: vec![],
            rest: true,
            fine_stepdown: None,
            flats: false,
            new_passes: false,
            between_passes: Default::default(),
            corner_to_leave: None,
            past_part: None,
            cap_openings: None,
            cover_undrilled: false,
        };
        assert!(check_strategy(&rough).is_err(), "bottom above top");
        let stepped = |f: f64| Strategy::Adaptive3d {
            faces: vec![],
            passes: passes(),
            optimal_load: 1.0,
            tolerance: 0.1016,
            boundary: Boundary3d::Stock,
            surfaces: vec![],
            rest: true,
            fine_stepdown: Some(f),
            flats: true,
            new_passes: false,
            between_passes: Default::default(),
            corner_to_leave: None,
            past_part: None,
            cap_openings: None,
            cover_undrilled: false,
        };
        assert!(check_strategy(&stepped(0.5)).is_ok());
        assert!(check_strategy(&stepped(0.0)).is_err(), "no fine stepdown");
        let over = |w: f64| {
            let mut made = stepped(0.5);
            if let Strategy::Adaptive3d { cap_openings, .. } = &mut made {
                *cap_openings = Some(w);
            }
            made
        };
        assert!(check_strategy(&over(25.4)).is_ok());
        assert!(check_strategy(&over(0.0)).is_err() && check_strategy(&over(f64::NAN)).is_err(), "no width to ride over");
        assert!(check_strategy(&stepped(f64::NAN)).is_err());
        let grouped = |surfaces: Vec<SurfaceGroup>| Strategy::Pencil3d {
            faces: vec![],
            passes: passes(),
            tolerance: 0.01,
            boundary: Boundary3d::Stock,
            surfaces,
        };
        let g = |faces: &[&str], role: SurfaceRole| SurfaceGroup { faces: faces.iter().map(|f| f.to_string()).collect(), role };
        let avoid = SurfaceRole::Avoid { clearance: 0.5 };
        let ride = SurfaceRole::Ride { offset: 0.0 };
        assert!(check_strategy(&grouped(vec![g(&["b::f1"], avoid.clone()), g(&["cap::f1"], ride.clone())])).is_ok());
        assert!(check_strategy(&grouped(vec![g(&["b::f1"], avoid.clone()), g(&["b::f1"], ride)])).is_err(), "one face, two groups");
        assert!(check_strategy(&grouped(vec![g(&[], avoid)])).is_err(), "no faces");
        assert!(check_strategy(&grouped(vec![g(&["b::f2"], SurfaceRole::Avoid { clearance: -1.0 })])).is_err(), "negative clearance");
        assert!(
            check_strategy(&grouped(vec![g(&["b::f2"], SurfaceRole::Cut { radial_stock_to_leave: f64::NAN, axial_stock_to_leave: 0.0 })])).is_err()
        );
    }

    #[test]
    fn a_bore_needs_depth_a_pitch_and_one_way_and_a_trace_a_real_chamfer() {
        let bore = |pitch: Option<f64>, finishing_passes: u32, direction: CutDirection, bottom: f64| Strategy::Bore {
            holes: vec!["part::f3".into()],
            internal: true,
            passes: Passes { bottom, ..passes() },
            pitch,
            radial_passes: None,
            finishing_passes,
            spring_pass: false,
            direction,
            break_through: None,
        };
        assert!(check_strategy(&bore(None, 1, CutDirection::Climb, -10.0)).is_ok());
        assert!(check_strategy(&bore(Some(1.0), 3, CutDirection::Conventional, -10.0)).is_ok());
        for bad in [
            bore(Some(0.0), 1, CutDirection::Climb, -10.0),
            bore(Some(f64::NAN), 1, CutDirection::Climb, -10.0),
            bore(Some(-1.0), 1, CutDirection::Climb, -10.0),
            bore(None, 0, CutDirection::Climb, -10.0),
            bore(None, MAX_BORE_PASSES + 1, CutDirection::Climb, -10.0),
            bore(None, 1, CutDirection::Both, -10.0),
            bore(None, 1, CutDirection::Climb, 0.0),
        ] {
            assert!(check_strategy(&bad).is_err(), "{bad:?}");
        }
        for (count, ok) in [(None, true), (Some(1), true), (Some(MAX_BORE_PASSES), true), (Some(0), false), (Some(MAX_BORE_PASSES + 1), false)] {
            let mut s = bore(None, 1, CutDirection::Climb, -10.0);
            if let Strategy::Bore { radial_passes, .. } = &mut s {
                *radial_passes = count;
            }
            assert_eq!(check_strategy(&s).is_ok(), ok, "{count:?}");
        }
        for (past, ok) in [(0.0, true), (9.5, true), (-0.1, false), (f64::NAN, false)] {
            let mut s = bore(None, 1, CutDirection::Climb, -10.0);
            if let Strategy::Bore { break_through, .. } = &mut s {
                *break_through = Some(past);
            }
            assert_eq!(check_strategy(&s).is_ok(), ok, "{past}");
        }
        let trace = |axial_offset: f64, chamfer: Option<solidcraft_cam_model::TraceChamfer>| Strategy::Trace {
            curves: vec!["sketch1::line2".into()],
            sketch_curves: vec![],
            passes: passes(),
            axial_offset,
            chamfer,
        };
        use solidcraft_cam_model::TraceChamfer;
        assert!(check_strategy(&trace(-0.2, Some(TraceChamfer { width: 0.5, tip_offset: 0.1 }))).is_ok());
        assert!(check_strategy(&trace(f64::INFINITY, None)).is_err());
        assert!(check_strategy(&trace(0.0, Some(TraceChamfer { width: 0.0, tip_offset: 0.1 }))).is_err());
        assert!(check_strategy(&trace(0.0, Some(TraceChamfer { width: 0.5, tip_offset: -0.1 }))).is_err());
        assert!(
            check_strategy(&Strategy::Trace { curves: vec![" ".into()], sketch_curves: vec![], passes: passes(), axial_offset: 0.0, chamfer: None })
                .is_err()
        );
    }

    #[test]
    fn toolpath_edits_are_checked() {
        use solidcraft_cam_model::{Boundary, BoundarySeg, EditKind, Keep, Lead, PassRef, ToolpathEdit};
        let pass = PassRef { index: 0, start: [0.0; 3], end: [1.0, 0.0, 0.0], z: 0.0, length: 1.0 };
        let edit = |id: &str, kind: EditKind| ToolpathEdit { id: id.into(), on: true, kind };
        let line = |a: [f64; 2], b: [f64; 2]| BoundarySeg::Line { a, b };
        let square = Boundary::Drawn {
            loops: vec![vec![line([0.0, 0.0], [1.0, 0.0]), line([1.0, 0.0], [1.0, 1.0]), line([1.0, 1.0], [0.0, 1.0]), line([0.0, 1.0], [0.0, 0.0])]],
        };
        let open = Boundary::Drawn { loops: vec![vec![line([0.0, 0.0], [1.0, 0.0])]] };
        assert!(check_edits(&[edit("o", EditKind::Trim { boundary: open, keep: Keep::Inside, z_min: None, z_max: None })]).is_err());
        let circle =
            Boundary::Drawn { loops: vec![vec![BoundarySeg::Arc { center: [0.0, 0.0], radius: 2.0, start: 0.5, sweep: std::f64::consts::TAU }]] };
        assert!(check_edits(&[edit("c", EditKind::Trim { boundary: circle, keep: Keep::Inside, z_min: None, z_max: None })]).is_ok());
        assert!(check_edits(&[edit("x", EditKind::Other)]).is_ok());
        let ok = vec![
            edit("a", EditKind::Trim { boundary: square.clone(), keep: Keep::Inside, z_min: Some(-1.0), z_max: Some(0.0) }),
            edit("b", EditKind::Reverse { pass: pass.clone() }),
        ];
        assert!(check_edits(&ok).is_ok());
        let twice = vec![edit("a", EditKind::Reverse { pass: pass.clone() }), edit("a", EditKind::Reverse { pass: pass.clone() })];
        assert!(check_edits(&twice).is_err());
        let blank = vec![edit(" ", EditKind::Reverse { pass: pass.clone() })];
        assert!(check_edits(&blank).is_err());
        let nan = PassRef { z: f64::NAN, ..pass.clone() };
        assert!(check_edits(&[edit("a", EditKind::Reverse { pass: nan })]).is_err());
        let upside = EditKind::Trim { boundary: square, keep: Keep::Inside, z_min: Some(1.0), z_max: Some(0.0) };
        assert!(check_edits(&[edit("a", upside)]).is_err());
        let no_refs = EditKind::Trim { boundary: Boundary::Geometry { refs: vec![] }, keep: Keep::Outside, z_min: None, z_max: None };
        assert!(check_edits(&[edit("a", no_refs)]).is_err());
        let flat_arc = Boundary::Drawn { loops: vec![vec![BoundarySeg::Arc { center: [0.0, 0.0], radius: 0.0, start: 0.0, sweep: 1.0 }]] };
        assert!(check_edits(&[edit("a", EditKind::Trim { boundary: flat_arc, keep: Keep::Inside, z_min: None, z_max: None })]).is_err());
        let bad_lead = EditKind::Lead { pass: pass.clone(), lead_in: Some(Lead::Arc { radius: 1.0, sweep: -1.0 }), lead_out: None };
        assert!(check_edits(&[edit("a", bad_lead)]).is_err());
        assert!(check_edits(&[edit("a", EditKind::DeletePasses { passes: vec![] })]).is_err());
        let many: Vec<_> = (0..=MAX_EDITS).map(|i| edit(&format!("e{i}"), EditKind::Reverse { pass: pass.clone() })).collect();
        assert!(check_edits(&many).is_err());
    }

    #[test]
    fn material_and_tool_library_names_are_checked() {
        assert!(check_material(None, None).is_ok());
        assert!(check_material(Some("al-6061"), Some("6061-T6")).is_ok());
        assert!(check_material(Some(" "), None).is_err());
        assert!(check_material(None, Some(&"x".repeat(MAX_NAME_CHARS + 1))).is_err());
        assert!(check_tool_library(None).is_ok());
        for good in ["_VF2ss", "500", "Super Mini Mill 2"] {
            assert!(check_tool_library(Some(good)).is_ok(), "{good}");
        }
        for bad in ["", " 500", "a/b", "a\\b", "K:x", "..", ".", "a\nb"] {
            assert!(check_tool_library(Some(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_machine_check_refuses_a_tool_library_name_that_leaves_the_folder() {
        let mut m: Machine = serde_json::from_value(serde_json::json!({
            "id": "m1", "name": "VF-2SS", "post": "haas-ngc", "head_axes": [], "table_axes": [],
            "max_spindle_rpm": 12000.0, "max_feed": 16510.0, "rapid_feed": 25400.0, "tool_change_position": null,
            "tcpc": false, "dynamic_work_offset": false, "models": []
        }))
        .unwrap();
        assert_eq!(check_machine(&m), Ok(()));
        m.tool_library = Some("_VF2ss".into());
        assert_eq!(check_machine(&m), Ok(()));
        m.tool_library = Some("../x".into());
        assert!(check_machine(&m).is_err());
    }

    #[test]
    fn a_library_file_name_never_leaves_the_folder() {
        assert_eq!(library_file_name("_VF2ss"), Ok("_VF2ss.json".to_string()));
        for bad in ["../x", "..", "a/b", "C:\\x", ""] {
            assert!(library_file_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_loaded_design_drops_bad_material_and_library_names_and_keeps_the_rest() {
        let json = serde_json::json!({
            "tools": [],
            "machines": [{"id": "m1", "name": "VF-2SS", "post": "haas-ngc", "head_axes": [], "table_axes": [],
                          "max_spindle_rpm": 12000.0, "max_feed": 16510.0, "rapid_feed": 25400.0, "tool_change_position": null,
                          "tcpc": false, "dynamic_work_offset": false, "models": [], "tool_library": "../x"}],
            "setups": [{"id": "s1", "name": "OP1", "op_number": 1, "machine": "m1",
                        "wcs": {"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0], "offset": {"kind": "standard", "number": 54}},
                        "stock": {"kind": "box", "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 1.0]},
                        "fixture_bodies": [], "part_bodies": [], "operations": [],
                        "material": " ", "material_text": "6061-T6"}]
        });
        let mut m: Manufacture = match serde_json::from_value(json) {
            Ok(m) => m,
            Err(e) => panic!("{e}"),
        };
        let dropped = drop_bad_names(&mut m);
        assert_eq!(dropped.len(), 2, "{dropped:?}");
        assert_eq!(m.setups[0].material, None);
        assert_eq!(m.setups[0].material_text.as_deref(), Some("6061-T6"));
        assert_eq!(m.machines[0].tool_library, None);
        assert!(drop_bad_names(&mut m).is_empty());
    }

    #[test]
    fn a_loaded_offset_place_past_the_limit_is_cleared_and_a_good_one_kept() {
        let setup = |at: f64| {
            serde_json::json!({"id": "s", "name": "OP50", "op_number": null, "machine": null,
                "wcs": {"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0], "offset": {"kind": "standard", "number": 54}},
                "offset_place": {"at": [at, -200.0, -450.0], "from": {"kind": "typed"}},
                "stock": {"kind": "box", "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 1.0]},
                "fixture_bodies": [], "part_bodies": [], "operations": []})
        };
        let mut m: Manufacture = match serde_json::from_value(serde_json::json!({"setups": [setup(-400.0), setup(1.0e9)]})) {
            Ok(m) => m,
            Err(e) => panic!("{e}"),
        };
        let dropped = drop_bad_names(&mut m);
        assert_eq!(dropped.len(), 1, "{dropped:?}");
        assert_eq!(m.setups[0].offset_place.as_ref().map(|p| p.at), Some([-400.0, -200.0, -450.0]));
        assert_eq!(m.setups[1].offset_place, None);
        assert_eq!(check_offset_place(m.setups[0].offset_place.as_ref()), Ok(()));
        let far = model::OffsetPlace { at: [0.0, 0.0, -1.0e5], from: model::OffsetFrom::Typed };
        assert!(check_offset_place(Some(&far)).is_err());
    }

    #[test]
    fn a_loaded_fixture_link_that_cannot_be_right_is_dropped_and_good_ones_kept() {
        let long = "v".repeat(MAX_FIXTURE_USE_ID + 1);
        let json = serde_json::json!({"setups": [{"id": "s", "name": "OP50", "op_number": null, "machine": null,
            "wcs": {"origin": [0.0, 0.0, 0.0], "x_axis": [1.0, 0.0, 0.0], "z_axis": [0.0, 0.0, 1.0], "offset": {"kind": "standard", "number": 54}},
            "stock": {"kind": "box", "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 1.0]},
            "fixture_bodies": [], "part_bodies": [], "operations": [],
            "fixture_links": [{"use": "", "component": 7}, {"use": "haas-2", "component": 8},
                              {"use": "haas-3", "component": 0}, {"use": "haas-2", "component": 9},
                              {"use": "haas-4", "component": 7}, {"use": " ", "component": 10},
                              {"use": long, "component": 11},
                              {"use": "haas-2", "component": 9, "jaw_set": "Gripper", "occurrences": [3, 4]},
                              {"use": "haas-5", "component": 12, "occurrences": [0]}]}]});
        let mut m: Manufacture = match serde_json::from_value(json) {
            Ok(m) => m,
            Err(e) => panic!("{e}"),
        };
        let dropped = drop_bad_names(&mut m);
        assert_eq!(dropped.len(), 6, "{dropped:?}");
        let kept: Vec<(&str, u64)> = m.setups[0].fixture_links.iter().map(|l| (l.use_id.as_str(), l.component)).collect();
        assert_eq!(kept, [("haas-2", 8), ("haas-4", 7), ("haas-2", 9)]);
        assert!(drop_bad_names(&mut m).is_empty());
        let saved = serde_json::to_value(&m.setups[0]).unwrap_or_default();
        assert_eq!(saved["fixture_links"][0], serde_json::json!({"use": "haas-2", "component": 8}));
        assert_eq!(saved["fixture_links"][2], serde_json::json!({"use": "haas-2", "component": 9, "jaw_set": "Gripper", "occurrences": [3, 4]}));
    }
}
