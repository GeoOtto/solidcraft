//! The shop's materials file: what each work material is called, the names ProShop uses for it,
//! and the cutting data that starting feeds and speeds are worked out from ([`crate::feeds`]).
//!
//! The file sits beside the tool libraries (one per shop) and the shop edits it. Like a tool
//! library it is hostile input: a damaged material is left out and named, the rest load.
//!
//! Units in the file are always SI: surface speed in m/min, chip load in mm per tooth, drill feed
//! in mm per revolution, diameters in mm. The screens show shop units.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use solidcraft_format::{Family, Formats};

use crate::LibraryError;

/// The largest materials file read, in bytes.
pub const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;
/// The most materials one file may hold.
pub const MAX_MATERIALS: usize = 2_000;

/// The materials file family: its format tag and versions.
pub const FAMILY: Family<'static, LibraryError> = Family {
    app: "SolidCraft",
    noun: "materials file",
    prefix: "solidcraft-materials/",
    legacy_prefix: None,
    untagged: Some(1),
    aliases: &[],
    formats: Formats { hand: &[], folded: &[], pending: &[] },
};

/// What a cutting tool is made of, as far as cutting data goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolMaterial {
    Carbide,
    Hss,
    Cobalt,
    Insert,
}

impl ToolMaterial {
    /// The tool material a tool record's free-text `material` names; `None` when it names none
    /// of these (the caller then uses the material's first cutting data).
    pub fn from_text(text: &str) -> Option<ToolMaterial> {
        let t = normalise(text);
        if t.contains("carbide") {
            Some(ToolMaterial::Carbide)
        } else if t.contains("cobalt") || t == "hssco" || t.contains("hss-co") || t.contains("hss co") {
            Some(ToolMaterial::Cobalt)
        } else if t.contains("hss") || t.contains("high speed") {
            Some(ToolMaterial::Hss)
        } else if t.contains("insert") || t.contains("ceramic") || t.contains("cermet") || t.contains("cbn") {
            Some(ToolMaterial::Insert)
        } else {
            None
        }
    }
}

/// A low-to-high band. The calculated start is its middle (George's pick, 2026-12-06).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Band {
    pub low: f64,
    pub high: f64,
}

impl Band {
    /// The middle of the band: where calculated numbers start.
    pub fn middle(&self) -> f64 {
        (self.low + self.high) / 2.0
    }

    fn valid(&self) -> bool {
        self.low.is_finite() && self.high.is_finite() && self.low > 0.0 && self.high >= self.low
    }
}

/// A band at one tool diameter; values between two points follow a straight line. Above the
/// largest diameter they stay at its value; below the smallest they shrink in proportion to the
/// diameter, so a tool smaller than the table never gets a bigger tool's chip.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ByDiameter {
    /// Tool diameter, mm.
    pub diameter: f64,
    pub low: f64,
    pub high: f64,
}

/// The band at a tool diameter from a list of points sorted by diameter; `None` for no points.
pub fn at_diameter(points: &[ByDiameter], diameter: f64) -> Option<Band> {
    let first = points.first()?;
    if diameter < first.diameter {
        let scale = if diameter.is_finite() && diameter > 0.0 { diameter / first.diameter } else { 0.0 };
        return Some(Band { low: first.low * scale, high: first.high * scale });
    }
    if diameter == first.diameter {
        return Some(Band { low: first.low, high: first.high });
    }
    for pair in points.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        if diameter <= b.diameter {
            let span = b.diameter - a.diameter;
            let t = if span > 0.0 { (diameter - a.diameter) / span } else { 1.0 };
            return Some(Band { low: a.low + t * (b.low - a.low), high: a.high + t * (b.high - a.high) });
        }
    }
    points.last().map(|p| Band { low: p.low, high: p.high })
}

/// True when `diameter` is below the smallest diameter the points give: the band is then scaled
/// down from it, not read from the table.
pub fn below_table(points: &[ByDiameter], diameter: f64) -> bool {
    points.first().is_some_and(|first| diameter < first.diameter)
}

/// The cutting data for one work material with one tool material.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cutting {
    pub tool_material: ToolMaterial,
    /// Surface speed, m/min.
    pub speed: Band,
    /// Chip load per tooth, mm, by tool diameter (milling).
    #[serde(default)]
    pub chip_load: Vec<ByDiameter>,
    /// Feed per revolution, mm, by drill diameter (drills, spot drills, reamers).
    #[serde(default)]
    pub drill_feed: Vec<ByDiameter>,
    /// Chip load factor for a full-width cut (slotting); 0.7 when not given.
    #[serde(default)]
    pub slot_factor: Option<f64>,
}

/// One work material.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Material {
    /// Stable id a setup stores.
    pub id: String,
    /// The shop's name for it ("6061 Aluminum").
    pub name: String,
    /// The group it belongs to ("Aluminum", "Prehardened steel").
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub hardness: Option<String>,
    /// Other names for it, as ProShop's Material and Grade fields write it ("6061-T6").
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Where its numbers came from ("from T7 preset", "general start").
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub cutting: Vec<Cutting>,
}

impl Material {
    /// The cutting data for a tool material, else the first given.
    pub fn cutting_for(&self, tool_material: Option<ToolMaterial>) -> Option<&Cutting> {
        tool_material.and_then(|m| self.cutting.iter().find(|c| c.tool_material == m)).or_else(|| self.cutting.first())
    }
}

/// One step of the stick-out table: from this stick-out-to-diameter ratio up, feed is scaled by
/// `factor`.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReachStep {
    pub ratio: f64,
    pub factor: f64,
}

/// The stick-out table used when the file gives none.
pub fn default_reach() -> Vec<ReachStep> {
    vec![
        ReachStep { ratio: 3.0, factor: 1.0 },
        ReachStep { ratio: 4.0, factor: 0.85 },
        ReachStep { ratio: 5.0, factor: 0.7 },
        ReachStep { ratio: 6.0, factor: 0.55 },
        ReachStep { ratio: 6.000_001, factor: 0.45 },
    ]
}

/// The ratio past which a tool is reported as a long reach.
pub const LONG_REACH_RATIO: f64 = 6.0;

/// The most chip thinning may raise the chip load when the file gives no cap.
pub const DEFAULT_THINNING_CAP: f64 = 2.5;

/// A shop's materials.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Materials {
    pub materials: Vec<Material>,
    /// Stick-out derating, sorted by ratio.
    #[serde(default = "default_reach")]
    pub reach: Vec<ReachStep>,
    #[serde(default)]
    pub thinning_cap: Option<f64>,
}

impl Default for Materials {
    fn default() -> Self {
        Materials { materials: Vec::new(), reach: default_reach(), thinning_cap: None }
    }
}

/// Case and runs of spaces folded, for matching names.
pub fn normalise(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

impl Materials {
    /// The material with this id.
    pub fn by_id(&self, id: &str) -> Option<&Material> {
        self.materials.iter().find(|m| m.id == id)
    }

    /// The material whose name or an alias is exactly this text, after folding case and spaces.
    /// No near match: a grade the file doesn't name stays unmatched.
    pub fn matching(&self, text: &str) -> Option<&Material> {
        let wanted = normalise(text);
        if wanted.is_empty() {
            return None;
        }
        self.materials.iter().find(|m| normalise(&m.name) == wanted || m.aliases.iter().any(|a| normalise(a) == wanted))
    }

    /// The most chip thinning may raise the chip load.
    pub fn thinning_cap(&self) -> f64 {
        self.thinning_cap.filter(|c| c.is_finite() && *c >= 1.0).unwrap_or(DEFAULT_THINNING_CAP)
    }

    /// The feed factor for a stick-out-to-diameter ratio.
    pub fn reach_factor(&self, ratio: f64) -> f64 {
        let mut factor = 1.0;
        for step in &self.reach {
            if ratio >= step.ratio {
                factor = step.factor;
            }
        }
        factor
    }
}

/// A problem with one material (or with the file's tables).
#[derive(Clone, Debug, PartialEq)]
pub struct MaterialProblem {
    /// The material's place in the file and its id or name, when it is about one.
    pub material: Option<(usize, String)>,
    pub message: String,
}

impl std::fmt::Display for MaterialProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.material {
            Some((index, name)) => write!(f, "material {} ({name}): {}", index + 1, self.message),
            None => f.write_str(&self.message),
        }
    }
}

/// A materials file as read, with what was left out.
#[derive(Clone, Debug, PartialEq)]
pub struct ReadMaterials {
    pub materials: Materials,
    pub problems: Vec<MaterialProblem>,
}

fn check_points(points: &[ByDiameter], what: &str) -> Result<(), String> {
    let mut last = 0.0;
    for p in points {
        if !(p.diameter.is_finite() && p.diameter > 0.0) {
            return Err(format!("{what}: a diameter is not above 0"));
        }
        if p.diameter < last {
            return Err(format!("{what}: diameters are not in order"));
        }
        if !(p.low.is_finite() && p.high.is_finite() && p.low > 0.0 && p.high >= p.low) {
            return Err(format!("{what}: at {} mm the low and high are not a range above 0", p.diameter));
        }
        last = p.diameter;
    }
    Ok(())
}

/// Why one material can't be used, or `None`.
pub fn check_material(m: &Material) -> Option<String> {
    if m.id.trim().is_empty() {
        return Some("no id".into());
    }
    if m.name.trim().is_empty() {
        return Some("no name".into());
    }
    for c in &m.cutting {
        if !c.speed.valid() {
            return Some("surface speed is not a range above 0".into());
        }
        if let Some(f) = c.slot_factor
            && !(f.is_finite() && f > 0.0 && f <= 1.0)
        {
            return Some("slot factor is not between 0 and 1".into());
        }
        if let Err(e) = check_points(&c.chip_load, "chip load") {
            return Some(e);
        }
        if let Err(e) = check_points(&c.drill_feed, "drill feed") {
            return Some(e);
        }
    }
    None
}

/// Read a materials file. Refused as a whole only when it is not a materials file or is too
/// large; a material that does not read, fails [`check_material`], repeats an id, or claims a
/// name or alias another material already has, is left out and named.
pub fn read(bytes: &[u8]) -> Result<ReadMaterials, LibraryError> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(LibraryError::TooLarge(format!("{} bytes, the limit is {MAX_FILE_BYTES}", bytes.len())));
    }
    let mut json: Value = serde_json::from_slice(bytes).map_err(|e| LibraryError::NotJson(e.to_string()))?;
    let (version, applied) = FAMILY.take_version(&mut json)?;
    FAMILY.upgrade(&mut json, version, applied.as_deref())?;
    let Value::Object(mut obj) = json else {
        return Err(LibraryError::Damaged("expected a JSON object".into()));
    };
    let entries = match obj.remove("materials") {
        Some(Value::Array(list)) => list,
        Some(_) => return Err(LibraryError::Damaged("`materials` is not a list".into())),
        None => return Err(LibraryError::Damaged("no `materials`".into())),
    };
    if entries.len() > MAX_MATERIALS {
        return Err(LibraryError::TooLarge(format!("{} materials, the limit is {MAX_MATERIALS}", entries.len())));
    }
    let mut problems = Vec::new();
    let reach = match obj.remove("reach") {
        None | Some(Value::Null) => default_reach(),
        Some(v) => match serde_json::from_value::<Vec<ReachStep>>(v) {
            Ok(steps) if reach_valid(&steps) => steps,
            _ => {
                problems.push(MaterialProblem { material: None, message: "the stick-out table is damaged; the standard one is used".into() });
                default_reach()
            }
        },
    };
    let thinning_cap = match obj.remove("thinning_cap") {
        None | Some(Value::Null) => None,
        Some(v) => match v.as_f64() {
            Some(c) if c.is_finite() && c >= 1.0 => Some(c),
            _ => {
                problems.push(MaterialProblem {
                    material: None,
                    message: format!("the chip thinning cap is not 1 or more; {DEFAULT_THINNING_CAP} is used"),
                });
                None
            }
        },
    };
    let mut materials: Vec<Material> = Vec::with_capacity(entries.len());
    // Each name and alias (folded) to the material that claimed it first.
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    for (index, entry) in entries.into_iter().enumerate() {
        let label = label_of(&entry);
        let fail = |message: String| MaterialProblem { material: Some((index, label.clone())), message };
        let material = match serde_json::from_value::<Material>(entry) {
            Ok(m) => m,
            Err(e) => {
                problems.push(fail(format!("does not read: {e}")));
                continue;
            }
        };
        if let Some(why) = check_material(&material) {
            problems.push(fail(why));
            continue;
        }
        if materials.iter().any(|m| m.id == material.id) {
            problems.push(fail(format!("the id {} is used by an earlier material", material.id)));
            continue;
        }
        let mut own: Vec<String> =
            std::iter::once(&material.name).chain(material.aliases.iter()).map(|n| normalise(n)).filter(|n| !n.is_empty()).collect();
        own.sort();
        own.dedup();
        if let Some((name, other)) = own.iter().find_map(|n| names.get(n).map(|o| (n.clone(), o.clone()))) {
            problems.push(fail(format!("the name \"{name}\" is already {other}'s")));
            continue;
        }
        for n in own {
            names.insert(n, material.name.clone());
        }
        materials.push(material);
    }
    Ok(ReadMaterials { materials: Materials { materials, reach, thinning_cap }, problems })
}

fn reach_valid(steps: &[ReachStep]) -> bool {
    let mut last = f64::NEG_INFINITY;
    steps.iter().all(|s| {
        let ok = s.ratio.is_finite() && s.ratio >= last && s.factor.is_finite() && s.factor > 0.0 && s.factor <= 1.0;
        last = s.ratio;
        ok
    })
}

fn label_of(entry: &Value) -> String {
    let field = |k: &str| entry.get(k).and_then(Value::as_str).map(str::to_owned);
    field("name").or_else(|| field("id")).unwrap_or_else(|| "unnamed".into())
}

/// Write a materials file: pretty JSON with its format tag.
pub fn write(materials: &Materials) -> Result<String, LibraryError> {
    let body = serde_json::to_value(materials).map_err(|e| LibraryError::Damaged(e.to_string()))?;
    let mut out = Map::new();
    out.insert("format".into(), Value::String(FAMILY.format_string(FAMILY.current())));
    if let Value::Object(fields) = body {
        out.extend(fields);
    }
    serde_json::to_string_pretty(&Value::Object(out)).map_err(|e| LibraryError::Damaged(e.to_string()))
}

#[cfg(test)]
#[path = "materials_tests.rs"]
mod tests;
