//! The shop's starting values for new CAM operations (`shop-defaults.json`), kept beside the tool
//! libraries so every programming PC starts new operations the same way (plan "Lean forms and
//! shop defaults", 2026-12-10). Only the operation forms read it, to seed a new operation with
//! concrete numbers; Generate, Post and Simulate never do, so a saved job never changes when the
//! file does. Lengths mm, angles degrees, feeds mm/min, dwell seconds.
//!
//! The file is hostile input: a value that is missing, of the wrong kind or outside its field's
//! limits reads as the built-in value and is named, and is never seeded (Vera's rule 3).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The file's name in the tool library folder.
pub const FILE: &str = "shop-defaults.json";
/// The format this build writes; a higher number is a newer build's file.
pub const FORMAT: &str = "solidcraft-shop-defaults";
pub const VERSION: u32 = 1;
/// A larger file is refused unread.
pub const MAX_FILE_BYTES: usize = 64 * 1024;
/// The largest length any default may be, mm (10 in).
const MAX_LENGTH: f64 = 254.0;
/// The fastest feed any default may be, mm/min.
const MAX_FEED: f64 = 100_000.0;
/// The loosest 3D tolerance any default may be, mm (0.040 in): past it a surface is no longer
/// followed.
const MAX_TOLERANCE: f64 = 1.016;

/// The highest op number a design's first setup may start with.
pub const MAX_FIRST_OP: u32 = 990;

/// What a new operation starts with. A field left out of a record reads as its built-in value,
/// as the file read does, so a script written before a field was added is not refused (Verify
/// Vera, on #569).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShopDefaults {
    /// Clearance height above the top of the cut (0.4 in, George 2026-12-07).
    pub clearance_above: f64,
    /// Retract height above the top of the cut (0.2 in); never above the clearance.
    pub retract_above: f64,
    /// Lead-in and lead-out arc radius, mm. Read and kept, but seeds nothing: a new operation's
    /// lead follows its tool ([`Self::lead_radius_of_diameter`], Verify Vera on #462).
    pub lead_radius: f64,
    /// The ramp angle when Ramp is ticked (ramping stays off by default, George 2026-12-08).
    pub ramp_angle: f64,
    /// A contour's finishing stepover (0.010 in).
    pub finish_stepover: f64,
    /// How far past the chamfer a chamfer runs the tool's point.
    pub chamfer_tip_offset: f64,
    /// The largest ridge a stepped 2D chamfer or edge radius leaves between steps (0.001 in,
    /// George 2026-12-21).
    pub chamfer_cusp: f64,
    /// A drilling cycle's feed height (its R plane) above each hole's top (0.3 in).
    pub drill_feed_above: f64,
    /// Seconds a plain drilling cycle waits at the bottom.
    pub drill_dwell: f64,
    /// Tapping cycles tap rigid.
    pub rigid_tap: bool,
    /// 2D adaptive where a cut would bite past its load: 0 slows the feed, 1 keeps the bite even.
    pub heavy_bite: u8,
    /// A bore's turns at full size.
    pub bore_finish_turns: u32,
    /// Bores and thread mills end with a spring pass.
    pub spring_pass: bool,
    /// Steep and shallow's steep angle from flat (George 2026-12-06).
    pub steep_angle: f64,
    /// A probing operation's clearance around the feature.
    pub probe_clearance: f64,
    /// Engraving letter height (0.125 in, George's G47 add-in).
    pub engrave_height: f64,
    /// Engraving depth (0.005 in).
    pub engrave_depth: f64,
    /// Engraving R plane above the face (0.1 in).
    pub engrave_clearance: f64,
    /// Engraving cutting feed (15 in/min).
    pub engrave_feed: f64,
    /// Engraving plunge feed (10 in/min).
    pub engrave_plunge: f64,
    /// An Adaptive's feed when not cutting, mm/min; 0 works it out from the cutting feed.
    pub free_feed: f64,
    /// A new setup's relative stock sizes are rounded up to a whole this; 0: not rounded.
    pub stock_round_to: f64,
    /// A new dovetail stock's tenon height (0.080 in, George 2026-12-06).
    pub tenon_height: f64,
    /// Parallels' height when they are ticked on a vise; 0: left for the person to type.
    pub parallels_height: f64,
    /// A new operation's lead-in and lead-out arc radius as a share of its tool's diameter (a
    /// quarter, as the forms always did).
    pub lead_radius_of_diameter: f64,
    /// A new 3D roughing (3D adaptive) operation's tolerance (0.004 in, George's).
    pub rough_tolerance: f64,
    /// A new 3D finishing operation's tolerance (0.0004 in, George's).
    pub finish_tolerance: f64,
    /// A new thread mill's radial passes (1).
    pub thread_radial_passes: u32,
    /// The op number a design's first setup starts with; the next ones go on in tens (50, the main
    /// machining op).
    pub first_op: u32,
    /// The names the shop's own system has for each machine: a machine's id, and the work cells
    /// (the part of a resource's name before its first `_`) that are that machine. Make Setups
    /// finds an op's planned machine by them. Empty: none is found.
    #[serde(default, skip_serializing_if = "MachineResources::is_empty")]
    pub machine_resources: MachineResources,
    /// The tool library that is the shop's drill cart, by its name in the tool library folder;
    /// empty: no cart. A drilling takes a tool from it after the job's and before the machine's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub drill_cart: String,
}

/// Each machine's work cells, by the machine's id.
pub type MachineResources = std::collections::BTreeMap<String, Vec<String>>;

/// The most machines, and work cells for one machine, the file may name.
const MAX_MACHINE_RESOURCES: usize = 200;
/// The longest machine id or work cell, in characters.
const MAX_RESOURCE_CHARS: usize = 100;

fn machine_resources_problem(m: &MachineResources) -> Option<String> {
    let bad = |s: &String| s.trim().is_empty() || s.chars().count() > MAX_RESOURCE_CHARS || s.chars().any(char::is_control);
    if m.len() > MAX_MACHINE_RESOURCES || m.values().any(|v| v.len() > MAX_MACHINE_RESOURCES) {
        return Some(format!("names more than {MAX_MACHINE_RESOURCES}"));
    }
    let named = m.iter().flat_map(|(id, cells)| std::iter::once(id).chain(cells)).find(|s| bad(s))?;
    Some(format!("{named:?} is not a machine's name of at most {MAX_RESOURCE_CHARS} characters"))
}

impl Default for ShopDefaults {
    /// The built-in values: what the forms used before the defaults moved to the shop's file.
    fn default() -> Self {
        ShopDefaults {
            clearance_above: 0.4 * 25.4,
            retract_above: 0.2 * 25.4,
            lead_radius: 1.0,
            ramp_angle: 3.0,
            finish_stepover: 0.254,
            chamfer_tip_offset: 0.5,
            chamfer_cusp: solidcraft_cam_model::DEFAULT_CHAMFER_CUSP,
            drill_feed_above: 0.3 * 25.4,
            drill_dwell: 0.0,
            rigid_tap: true,
            heavy_bite: 0,
            bore_finish_turns: 1,
            spring_pass: false,
            steep_angle: 30.0,
            probe_clearance: solidcraft_cam_model::probe::DEFAULT_PROBE_CLEARANCE,
            engrave_height: 3.175,
            engrave_depth: 0.127,
            engrave_clearance: 2.54,
            engrave_feed: 381.0,
            engrave_plunge: 254.0,
            free_feed: 0.0,
            stock_round_to: 0.0,
            tenon_height: 0.080 * 25.4,
            parallels_height: 0.0,
            lead_radius_of_diameter: 0.25,
            rough_tolerance: solidcraft_cam_model::operation::rough_tolerance(),
            finish_tolerance: solidcraft_cam_model::operation::finish_tolerance(),
            thread_radial_passes: 1,
            first_op: 50,
            machine_resources: MachineResources::new(),
            drill_cart: String::new(),
        }
    }
}

/// A value the file holds that can't be used, and why; the built-in value stands in for it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Bad {
    pub field: &'static str,
    pub why: String,
}

/// The file as read: the values to seed (bad ones replaced by the built-ins), the bad ones, and
/// whether a newer build wrote it (then saving here is refused).
#[derive(Clone, Debug, PartialEq)]
pub struct Read {
    pub defaults: ShopDefaults,
    pub bad: Vec<Bad>,
    pub newer: bool,
}

/// `v` as a number inside `range`, else why not.
fn number(v: &Value, low: f64, low_open: bool, high: f64) -> Result<f64, String> {
    let x = v.as_f64().ok_or("not a number")?;
    let above = if low_open { x > low } else { x >= low };
    if !x.is_finite() || !above || x > high {
        let open = if low_open { "more than" } else { "at least" };
        return Err(format!("{x} is outside {open} {low} and at most {high}"));
    }
    Ok(x)
}

impl ShopDefaults {
    /// Every value that breaks its field's limits (Vera's rule 3): finite; clearance, R plane,
    /// probe clearance, depth, height, feeds and finish stepover above 0; retract above 0 and no
    /// higher than the clearance; ramp in (0, 90]; steep angle in (0, 90).
    pub fn problems(&self) -> Vec<Bad> {
        let mut bad = Vec::new();
        let mut check = |field: &'static str, x: f64, low: f64, low_open: bool, high: f64| {
            if let Err(why) = number(&Value::from(x), low, low_open, high) {
                bad.push(Bad { field, why });
            }
        };
        check("clearance_above", self.clearance_above, 0.0, true, MAX_LENGTH);
        check("retract_above", self.retract_above, 0.0, true, MAX_LENGTH);
        check("lead_radius", self.lead_radius, 0.0, false, MAX_LENGTH);
        check("ramp_angle", self.ramp_angle, 0.0, true, 90.0);
        check("finish_stepover", self.finish_stepover, 0.0, true, MAX_LENGTH);
        check("chamfer_tip_offset", self.chamfer_tip_offset, 0.0, false, MAX_LENGTH);
        check("chamfer_cusp", self.chamfer_cusp, 0.0, true, MAX_LENGTH);
        check("drill_feed_above", self.drill_feed_above, 0.0, true, MAX_LENGTH);
        check("drill_dwell", self.drill_dwell, 0.0, false, 60.0);
        check("steep_angle", self.steep_angle, 0.0, true, 89.999);
        check("probe_clearance", self.probe_clearance, 0.0, true, MAX_LENGTH);
        check("engrave_height", self.engrave_height, 0.0, true, MAX_LENGTH);
        check("engrave_depth", self.engrave_depth, 0.0, true, MAX_LENGTH);
        check("engrave_clearance", self.engrave_clearance, 0.0, true, MAX_LENGTH);
        check("engrave_feed", self.engrave_feed, 0.0, true, MAX_FEED);
        check("engrave_plunge", self.engrave_plunge, 0.0, true, MAX_FEED);
        check("free_feed", self.free_feed, 0.0, false, MAX_FEED);
        check("stock_round_to", self.stock_round_to, 0.0, false, MAX_LENGTH);
        check("tenon_height", self.tenon_height, 0.0, true, MAX_LENGTH);
        check("parallels_height", self.parallels_height, 0.0, false, MAX_LENGTH);
        check("lead_radius_of_diameter", self.lead_radius_of_diameter, 0.05, false, 1.0);
        check("rough_tolerance", self.rough_tolerance, 0.0, true, MAX_TOLERANCE);
        check("finish_tolerance", self.finish_tolerance, 0.0, true, MAX_TOLERANCE);
        if !(1..=20).contains(&self.thread_radial_passes) {
            bad.push(Bad { field: "thread_radial_passes", why: format!("{} is outside 1 to 20", self.thread_radial_passes) });
        }
        if let Some(why) = machine_resources_problem(&self.machine_resources) {
            bad.push(Bad { field: "machine_resources", why });
        }
        if !self.drill_cart.is_empty()
            && let Some(why) = solidcraft_cam_model::library_name_problem(&self.drill_cart)
        {
            bad.push(Bad { field: "drill_cart", why });
        }
        if self.heavy_bite > 1 {
            bad.push(Bad { field: "heavy_bite", why: format!("{} is not 0 (slow the feed) or 1 (keep the bite even)", self.heavy_bite) });
        }
        if !(1..=MAX_FIRST_OP).contains(&self.first_op) {
            bad.push(Bad { field: "first_op", why: format!("{} is outside 1 to {MAX_FIRST_OP}", self.first_op) });
        }
        if !(1..=20).contains(&self.bore_finish_turns) {
            bad.push(Bad { field: "bore_finish_turns", why: format!("{} is outside 1 to 20", self.bore_finish_turns) });
        }
        if self.retract_above > self.clearance_above && !bad.iter().any(|b| b.field == "retract_above" || b.field == "clearance_above") {
            bad.push(Bad { field: "retract_above", why: "is above the clearance".into() });
        }
        bad
    }
}

/// Read the file's bytes. Refused only when it isn't a JSON object of this format; anything
/// else bad stands back to its built-in value and is named in [`Read::bad`].
pub fn read(bytes: &[u8]) -> Result<Read, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(format!("{FILE} is over {} KB", MAX_FILE_BYTES >> 10));
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|e| format!("{FILE} is not JSON: {e}"))?;
    let Value::Object(map) = value else { return Err(format!("{FILE} is not a JSON object")) };
    let format = map.get("format").and_then(Value::as_str).unwrap_or_default();
    let version = format.strip_prefix(FORMAT).and_then(|v| v.strip_prefix('/')).and_then(|v| v.parse::<u32>().ok());
    let Some(version) = version else { return Err(format!("{FILE} is not a shop defaults file (format {format:?})")) };
    let built_in = ShopDefaults::default();
    let mut d = built_in.clone();
    let mut bad = Vec::new();
    let mut take = |field: &'static str, write: &mut dyn FnMut(&Value) -> bool| {
        if let Some(v) = map.get(field)
            && !write(v)
        {
            bad.push(Bad { field, why: format!("{v} is not the right kind of value") });
        }
    };
    macro_rules! num {
        ($($f:ident),*) => {$(
            take(stringify!($f), &mut |v| v.as_f64().map(|x| d.$f = x).is_some());
        )*};
    }
    num!(
        clearance_above,
        retract_above,
        lead_radius,
        ramp_angle,
        finish_stepover,
        chamfer_tip_offset,
        chamfer_cusp,
        drill_feed_above,
        drill_dwell,
        steep_angle,
        probe_clearance,
        engrave_height,
        engrave_depth,
        engrave_clearance,
        engrave_feed,
        engrave_plunge,
        free_feed,
        stock_round_to,
        tenon_height,
        parallels_height,
        lead_radius_of_diameter,
        rough_tolerance,
        finish_tolerance
    );
    take("rigid_tap", &mut |v| v.as_bool().map(|x| d.rigid_tap = x).is_some());
    take("spring_pass", &mut |v| v.as_bool().map(|x| d.spring_pass = x).is_some());
    take("heavy_bite", &mut |v| v.as_u64().and_then(|x| u8::try_from(x).ok()).map(|x| d.heavy_bite = x).is_some());
    take("first_op", &mut |v| v.as_u64().and_then(|x| u32::try_from(x).ok()).map(|x| d.first_op = x).is_some());
    take("machine_resources", &mut |v| serde_json::from_value(v.clone()).map(|x| d.machine_resources = x).is_ok());
    take("drill_cart", &mut |v| v.as_str().map(|x| d.drill_cart = x.to_owned()).is_some());
    take("bore_finish_turns", &mut |v| v.as_u64().and_then(|x| u32::try_from(x).ok()).map(|x| d.bore_finish_turns = x).is_some());
    take("thread_radial_passes", &mut |v| v.as_u64().and_then(|x| u32::try_from(x).ok()).map(|x| d.thread_radial_passes = x).is_some());
    for b in d.problems() {
        stand_back(&mut d, &built_in, b.field);
        bad.push(b);
    }
    // The built-in retract can still sit above a low clearance the file holds: then both heights
    // stand back together, so the pair always agrees.
    if !d.problems().is_empty() {
        d.clearance_above = built_in.clearance_above;
        d.retract_above = built_in.retract_above;
        bad.push(Bad { field: "clearance_above", why: "stands back with the retract, which was above it".into() });
    }
    Ok(Read { defaults: d, bad, newer: version > VERSION })
}

/// Put `field` back to its built-in value.
fn stand_back(d: &mut ShopDefaults, built_in: &ShopDefaults, field: &str) {
    macro_rules! back {
        ($($f:ident),*) => {
            match field {
                $(stringify!($f) => d.$f = built_in.$f.clone(),)*
                _ => {}
            }
        };
    }
    back!(
        clearance_above,
        retract_above,
        lead_radius,
        ramp_angle,
        finish_stepover,
        chamfer_tip_offset,
        chamfer_cusp,
        drill_feed_above,
        drill_dwell,
        rigid_tap,
        heavy_bite,
        bore_finish_turns,
        first_op,
        machine_resources,
        drill_cart,
        spring_pass,
        steep_angle,
        probe_clearance,
        engrave_height,
        engrave_depth,
        engrave_clearance,
        engrave_feed,
        engrave_plunge,
        free_feed,
        stock_round_to,
        tenon_height,
        parallels_height,
        lead_radius_of_diameter,
        rough_tolerance,
        finish_tolerance,
        thread_radial_passes
    );
}

/// The file's text for `d`; refused when a value breaks its limits, so a bad value never reaches
/// the shared file.
pub fn write(d: &ShopDefaults) -> Result<String, String> {
    if let Some(b) = d.problems().first() {
        return Err(format!("{}: {}", b.field, b.why));
    }
    let Value::Object(fields) = serde_json::to_value(d).map_err(|e| e.to_string())? else {
        return Err("the defaults are not an object".into());
    };
    let mut map = Map::new();
    map.insert("format".into(), Value::from(format!("{FORMAT}/{VERSION}")));
    map.extend(fields);
    serde_json::to_string_pretty(&Value::Object(map)).map_err(|e| e.to_string())
}

/// [`write`], keeping every value the file `current` holds that this build does not know: a
/// later build may have added values to the same format, and a save from this one must not drop
/// them for the whole shop (Verify Vera, #459). A `current` that is not a JSON object keeps
/// nothing.
pub fn write_keeping(d: &ShopDefaults, current: Option<&[u8]>) -> Result<String, String> {
    let text = write(d)?;
    let kept = current.and_then(|b| serde_json::from_slice::<Value>(b).ok()).and_then(|v| match v {
        Value::Object(m) => Some(m),
        _ => None,
    });
    let Some(kept) = kept else { return Ok(text) };
    let Value::Object(mut map) = serde_json::from_str::<Value>(&text).map_err(|e| e.to_string())? else {
        return Err("the defaults are not an object".into());
    };
    for (k, v) in kept {
        map.entry(k).or_insert(v);
    }
    serde_json::to_string_pretty(&Value::Object(map)).map_err(|e| e.to_string())
}

#[cfg(test)]
#[path = "shop_defaults_tests.rs"]
mod tests;
