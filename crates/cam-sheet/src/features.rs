//! The print's feature list as a file: one row per balloon on the customer's print (a dimension,
//! a GD&T frame, a thread, a finish or a note), in our own neutral format, so the ProShop side can
//! turn it into inspection rows. Format `solidcraft-feature-list`, version 1; the contract is in
//! `cam-plan/INTERFACES.md` (2026-12-06) and `SCHEMA.md` beside this crate.
//!
//! This module writes and reads the file and keeps it safe to read: numbers that are not finite
//! are left out with a warning, picture names are plain, and a row read from a scan that no
//! person has accepted is never written as confirmed. Rows are never dropped. Reading the print
//! and matching callouts to faces is the print-reading work's (plan piece E), not this module's.

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::Setup;

use crate::{JobContext, is_plain_file_name, op_number_in, windows_reserved};

/// The file's `format`.
pub const FEATURE_LIST_FORMAT: &str = "solidcraft-feature-list";
/// The newest version this build writes and reads. Within a version, only fields are added.
pub const FEATURE_LIST_VERSION: u32 = 1;
/// Every feature list's file name ends in this.
pub const FEATURE_LIST_SUFFIX: &str = ".features.json";

/// The units the print is in: every number in the file is in them, as printed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrintUnits {
    #[serde(rename = "in")]
    Inches,
    #[serde(rename = "mm")]
    Millimetres,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FeatureList {
    pub format: String,
    pub version: u32,
    pub generator: String,
    /// When it was written, UTC (RFC 3339), if the writer knows.
    #[serde(default)]
    pub created: Option<String>,
    /// The Work Order and part SolidCraft was opened for, as the setup sheet carries it.
    #[serde(default)]
    pub job: Option<JobContext>,
    pub units: PrintUnits,
    pub part: PartId,
    pub print: PrintFile,
    pub features: Vec<Feature>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartId {
    pub number: String,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrintFile {
    /// The print's file name as it was read.
    pub file: String,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub pages: Option<u32>,
}

/// What a balloon is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeatureKind {
    Diameter,
    Linear,
    Radius,
    Angle,
    Thread,
    Gdt,
    Finish,
    Note,
    /// A chamfer: `nominal` is its leg, `angle` its angle (added 2026-12-10 within version 1; an
    /// older reader reads it as other and keeps the row).
    Chamfer,
    /// A kind this build does not know; read so the row is kept.
    #[serde(other)]
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeatureStatus {
    /// Matched to the model and seen by a person, or read exactly from the file's text or PMI.
    Confirmed,
    /// Waiting for a person: a weak match, or a number read from a scan.
    NeedsReview,
    /// Not matched to any face of the model; still listed with its place on the print.
    Unmatched,
    #[serde(other)]
    Other,
}

/// Where the row's numbers came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeatureSource {
    /// The print's text layer.
    Text,
    /// Read from a picture of the print: never a dimension until a person accepts it.
    Scan,
    /// The model's own PMI (a STEP AP242 file).
    StepPmi,
    /// Typed by a person.
    Typed,
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Feature {
    /// The balloon number.
    pub number: u32,
    pub kind: FeatureKind,
    /// How many places it applies to (4 for "4X"). 0 when the print says TYP with no number and
    /// nobody has said how many: left out of the file then, never written as 1.
    #[serde(default = "one", skip_serializing_if = "is_zero")]
    pub count: u32,
    /// Each place of a callout that covers several, when the model has exactly `count` of them.
    /// Added within version 1: ProShop keeps one reading a dim, so each is a row of its own there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places_list: Vec<FeaturePlace>,
    /// The callout as printed, verbatim.
    pub nominal_text: String,
    /// The tolerance as printed, verbatim, when it has its own.
    #[serde(default)]
    pub tolerance_text: Option<String>,
    /// Another tolerance the print gives it, which the limits here don't hold (a frame, a second
    /// ±), as printed: a person checks it. Added within version 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tolerance_left: Option<String>,
    #[serde(default)]
    pub nominal: Option<f64>,
    /// Decimal places as printed (.500 is 3), so a reader writes the number as the print does.
    #[serde(default)]
    pub places: Option<u32>,
    /// Signed deviations from the nominal (lower is usually negative); null when the title block
    /// default applies (then `default_applied`) or when not known.
    #[serde(default)]
    pub upper: Option<f64>,
    #[serde(default)]
    pub lower: Option<f64>,
    #[serde(default)]
    pub default_applied: bool,
    /// The title block's default limits that apply, as signed deviations from the nominal in
    /// the print's units, when `default_applied` (`upper`/`lower` stay null then). Added within
    /// version 1: a reader uses `upper`/`lower` when set, else these when `default_applied`,
    /// else writes no tolerance (never zero).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_upper: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_lower: Option<f64>,
    /// A chamfer's angle in degrees as printed (45 for "1/8 X 45°"), never guessed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<f64>,
    /// The angle's own printed tolerance, signed degrees, when the print gives one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle_upper: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle_lower: Option<f64>,
    #[serde(default)]
    pub gdt: Option<Gdt>,
    /// The thread's designation (`1/4-20 UNC-2B`), from the thread service.
    #[serde(default)]
    pub thread: Option<String>,
    /// The whole callout text, for the inspection row's spec.
    #[serde(default)]
    pub drawing_spec: String,
    #[serde(default)]
    pub print: Option<PrintPlace>,
    /// The model's measured value, in the print's units.
    #[serde(default)]
    pub model_value: Option<f64>,
    #[serde(default)]
    pub in_tolerance: Option<bool>,
    pub status: FeatureStatus,
    pub source: FeatureSource,
    /// A person has seen and accepted the row (Vera's rule: a scan-read number is not used until
    /// this is true).
    #[serde(default)]
    pub accepted_by_person: bool,
    /// The setup (a ProShop op) that checks it, when one is assigned.
    #[serde(default)]
    pub operation: Option<FeatureOp>,
    /// Checked at final inspection, not on a machining op (`operation` is null then). Added
    /// within version 1: a reader that does not know it sees a row with no op.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub final_inspection: bool,
    /// The callout cropped from the print: a plain file name beside this file.
    #[serde(default)]
    pub picture: Option<String>,
}

/// One place of a [`Feature`] that covers several.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FeaturePlace {
    /// Its sub-number, from 1.
    pub sub: u32,
    /// The balloon number and the sub-number: `24.1`.
    pub label: String,
    /// A point on it in the model's coordinates, in the print's units.
    pub at: [f64; 3],
    /// What the model measures there, in the print's units.
    #[serde(default)]
    pub model_value: Option<f64>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn one() -> u32 {
    1
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Gdt {
    /// The characteristic in words (`position`, `flatness`, ...).
    pub characteristic: String,
    #[serde(default)]
    pub tolerance: Option<f64>,
    /// The material condition (`MMC`, `LMC`), if any.
    #[serde(default)]
    pub modifier: Option<String>,
    #[serde(default)]
    pub datums: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintPlace {
    /// 1 for the first page.
    pub page: u32,
    /// The drawing zone (`C4`), when the print has a zone grid.
    #[serde(default)]
    pub zone: Option<String>,
    /// The callout's box on the page: left, top, right, bottom, as parts of the page (0 to 1).
    #[serde(default, rename = "box")]
    pub area: Option<[f64; 4]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureOp {
    pub setup_id: String,
    /// The ProShop op number, taken exactly as the setup sheet takes it: the setup's own op
    /// number, else the `OP<n>` in its name.
    #[serde(default)]
    pub op_number: Option<u32>,
}

impl FeatureOp {
    /// The op that is this setup.
    pub fn of(setup: &Setup) -> FeatureOp {
        FeatureOp { setup_id: setup.id.clone(), op_number: setup.op_number.or_else(|| op_number_in(&setup.name)) }
    }
}

impl FeatureList {
    /// An empty list in this format and version.
    pub fn new(generator: &str, units: PrintUnits, part: PartId, print: PrintFile) -> FeatureList {
        FeatureList {
            format: FEATURE_LIST_FORMAT.to_string(),
            version: FEATURE_LIST_VERSION,
            generator: generator.to_string(),
            created: None,
            job: None,
            units,
            part,
            print,
            features: Vec::new(),
            warnings: Vec::new(),
        }
    }
}

/// The list made safe to write: every non-finite number left out, every picture name that is not
/// plain left out, final inspection left out on a row that names a machining op, and a row read
/// from a scan that no person accepted kept as `needs_review` however it was marked, each with a
/// warning. A repeated balloon number is warned about, never
/// dropped.
pub fn checked(mut list: FeatureList) -> FeatureList {
    list.format = FEATURE_LIST_FORMAT.to_string();
    list.version = FEATURE_LIST_VERSION;
    let mut warnings = std::mem::take(&mut list.warnings);
    let mut seen = std::collections::BTreeSet::new();
    for f in &mut list.features {
        let n = format!("F{}", f.number);
        if !seen.insert(f.number) {
            warnings.push(format!("{n}: the balloon number is used more than once"));
        }
        for (name, v) in [
            ("nominal", &mut f.nominal),
            ("upper", &mut f.upper),
            ("lower", &mut f.lower),
            ("default upper", &mut f.default_upper),
            ("default lower", &mut f.default_lower),
            ("angle", &mut f.angle),
            ("angle upper", &mut f.angle_upper),
            ("angle lower", &mut f.angle_lower),
            ("model value", &mut f.model_value),
        ] {
            if v.is_some_and(|x| !x.is_finite()) {
                *v = None;
                warnings.push(format!("{n}: the {name} is not a number, so it was left out"));
            }
        }
        if f.places_list.iter().any(|p| p.at.iter().chain(&p.model_value).any(|x| !x.is_finite())) {
            f.places_list.clear();
            warnings.push(format!("{n}: a place or its value is not a number, so its places were left out"));
        }
        if f.kind != FeatureKind::Chamfer && (f.angle.is_some() || f.angle_upper.is_some() || f.angle_lower.is_some()) {
            warnings.push(format!("{n}: an angle on a row that is not a chamfer, so it was left out"));
            (f.angle, f.angle_upper, f.angle_lower) = (None, None, None);
        }
        if let Some(a) = f.angle
            && !(a > 0.0 && a <= 90.0)
        {
            warnings.push(format!("{n}: the chamfer angle {a} is not between 0 and 90 degrees, so it was left out"));
            (f.angle, f.angle_upper, f.angle_lower) = (None, None, None);
        }
        // An angle's tolerance is two-sided, low below high, and only beside an angle: a missing
        // side is never read as 0.
        if f.angle_upper.is_some() || f.angle_lower.is_some() {
            let why = match (f.angle, f.angle_upper, f.angle_lower) {
                (None, _, _) => Some("an angle tolerance with no angle"),
                (_, None, _) | (_, _, None) => Some("only one side of the angle tolerance was given"),
                (_, Some(u), Some(l)) if l > u => Some("the angle tolerance's lower side is above the upper"),
                _ => None,
            };
            if let Some(why) = why {
                warnings.push(format!("{n}: {why}, so it was left out"));
                (f.angle_upper, f.angle_lower) = (None, None);
            }
        }
        // The default limits stand only for a row the default applies to, low below high.
        if f.default_upper.is_some() || f.default_lower.is_some() {
            if !f.default_applied {
                warnings.push(format!("{n}: default limits on a row the title block default does not apply to, so they were left out"));
                (f.default_upper, f.default_lower) = (None, None);
            } else if f.default_upper.is_none() || f.default_lower.is_none() {
                // A title block's default is two-sided: a lone side is never read as the other at 0.
                warnings.push(format!("{n}: only one default limit was given, so it was left out"));
                (f.default_upper, f.default_lower) = (None, None);
            } else if let (Some(u), Some(l)) = (f.default_upper, f.default_lower)
                && l > u
            {
                warnings.push(format!("{n}: the default lower limit is above the upper, so both were left out"));
                (f.default_upper, f.default_lower) = (None, None);
            }
        }
        if let Some(g) = &mut f.gdt
            && g.tolerance.is_some_and(|x| !x.is_finite())
        {
            g.tolerance = None;
            warnings.push(format!("{n}: the GD&T tolerance is not a number, so it was left out"));
        }
        if let Some(p) = &mut f.print
            && p.area.is_some_and(|a| a.iter().any(|x| !x.is_finite()))
        {
            p.area = None;
            warnings.push(format!("{n}: its place on the print is not known, so it was left out"));
        }
        if let Some(pic) = &f.picture
            && !is_plain_file_name(pic)
        {
            warnings.push(format!("{n}: picture {pic:?} is not a plain file name, so it was left out"));
            f.picture = None;
        }
        if f.final_inspection && f.operation.is_some() {
            warnings.push(format!("{n}: both a machining op and final inspection were given, so final inspection was left out"));
            f.final_inspection = false;
        }
        if f.source == FeatureSource::Scan && !f.accepted_by_person {
            if f.status == FeatureStatus::Confirmed {
                f.status = FeatureStatus::NeedsReview;
                warnings.push(format!("{n}: read from a scan and not accepted by a person, so it waits for review"));
            }
            if f.in_tolerance.is_some() {
                f.in_tolerance = None;
                warnings.push(format!("{n}: read from a scan and not accepted by a person, so it is not judged in or out of tolerance"));
            }
        }
    }
    list.warnings = warnings;
    list
}

/// The list as the file's text, after [`checked`].
pub fn to_json(list: FeatureList) -> Result<String, String> {
    serde_json::to_string_pretty(&checked(list)).map_err(|e| format!("could not write the feature list: {e}"))
}

/// Reads a feature list, refusing anything that is not one or is newer than this reader. What is
/// read goes through [`checked`], so a file from anywhere obeys the same rules as one written
/// here (no picture path outside the folder, no unaccepted scan row marked confirmed).
pub fn from_json(text: &str) -> Result<FeatureList, String> {
    #[derive(Deserialize)]
    struct Head {
        format: Option<String>,
        version: Option<u32>,
    }
    let head: Head = serde_json::from_str(text).map_err(|e| format!("not a feature list: {e}"))?;
    if head.format.as_deref() != Some(FEATURE_LIST_FORMAT) {
        return Err(format!("not a feature list (format is not {FEATURE_LIST_FORMAT:?})"));
    }
    match head.version {
        Some(v) if v <= FEATURE_LIST_VERSION => {}
        Some(v) => return Err(format!("this feature list is version {v}; this SolidCraft reads up to {FEATURE_LIST_VERSION}")),
        None => return Err("not a feature list (no version)".to_string()),
    }
    let list: FeatureList = serde_json::from_str(text).map_err(|e| format!("the feature list is damaged: {e}"))?;
    Ok(checked(list))
}

/// The file name: `<part #>_REV<rev>.features.json` (`<part #>.features.json` with no revision).
/// Characters Windows refuses in a name become `-`.
pub fn file_name(part: &PartId) -> String {
    let rev = part.revision.as_deref().map(str::trim).filter(|r| !r.is_empty());
    let raw = match rev {
        Some(r) => format!("{}_REV{r}", part.number.trim()),
        None => part.number.trim().to_string(),
    };
    let stem: String = raw.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '-' } else { c }).collect();
    let stem = stem.trim().trim_end_matches('.').chars().take(120).collect::<String>();
    let stem = if stem.is_empty() || windows_reserved(&stem) { format!("part {stem}").trim().to_string() } else { stem };
    format!("{stem}{FEATURE_LIST_SUFFIX}")
}

/// A callout picture's name: `<stem> F12.png`, where `<stem>` is the list's file name without
/// its suffix; `None` when that would not be a plain file name.
pub fn picture_name(part: &PartId, number: u32) -> Option<String> {
    let name = file_name(part);
    let stem = name.strip_suffix(FEATURE_LIST_SUFFIX).unwrap_or(&name);
    let pic = format!("{stem} F{number}.png");
    is_plain_file_name(&pic).then_some(pic)
}
