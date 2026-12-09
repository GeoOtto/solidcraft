//! Cutting tools, holders and feeds-and-speeds presets. A shop's existing libraries reach
//! SolidCraft as files in this model's own JSON, written by the shop's own export tooling outside
//! this repository; SolidCraft reads no other CAM product's format.

use serde::{Deserialize, Serialize};

/// A named library of tools.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolLibrary {
    pub name: String,
    /// Where it came from (free text from the exporter), so a re-import can match it.
    pub source: Option<String>,
    pub tools: Vec<Tool>,
}

/// One cutting tool with its holder and presets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    /// Stable id across re-imports, chosen by the exporter.
    pub id: String,
    /// The pocket / T number posted to the machine.
    pub number: u32,
    /// Length (H) and diameter (D) offset registers; usually equal to `number`.
    pub length_offset: u32,
    pub diameter_offset: u32,
    pub kind: ToolKind,
    pub description: String,
    pub vendor: Option<String>,
    pub product_id: Option<String>,
    /// Cutting diameter, mm.
    pub diameter: f64,
    /// Corner radius, mm (0 for a flat end mill, diameter / 2 for a ball).
    pub corner_radius: f64,
    /// Included tip angle, radians (drills, chamfer mills, spot drills); None when not relevant.
    pub tip_angle: Option<f64>,
    pub flute_length: f64,
    /// Shoulder length (reach before the neck), mm.
    pub shoulder_length: f64,
    /// Stick-out from the holder face, mm.
    pub body_length: f64,
    pub overall_length: f64,
    pub shaft_diameter: f64,
    /// Diameter of a reduced neck between the flutes and the shank (mm); `None` when the tool has
    /// no neck.
    #[serde(default)]
    pub neck_diameter: Option<f64>,
    /// The body above the neck where it is not a plain cylinder (a flare up to the shank, a
    /// step, a second neck): revolved segments from `shoulder_length` up, bottom segment first,
    /// each (height, lower diameter, upper diameter) in mm like a holder's. The shank at
    /// `shaft_diameter` carries on above the last one up to the holder. Empty: the body is the
    /// neck (when given) up to `shoulder_length`, then the shank. A drawing or a collision check
    /// that follows the tool's shape reads these. Decided 2026-12-09 (forms thread, for the
    /// integrator and Verify Vera).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shaft: Vec<HolderSegment>,
    /// Side taper, half angle from the tool axis (radians, 0 up to a quarter turn); `None` or 0
    /// when straight. The sign carries no direction: `kind` does. On a `DovetailMill` the side
    /// narrows from `diameter` at the tip toward the shank; on every other kind it widens from
    /// `diameter` at the tip toward the shank. Decided 2026-12-05 (integrator, from Verify Vera).
    #[serde(default)]
    pub taper_angle: Option<f64>,
    pub flutes: u32,
    /// The end cuts to the centre, so the tool can plunge or ramp straight down into solid
    /// material. `None`: not known (the library did not say). Decided 2026-12-06 (integrator).
    #[serde(default)]
    pub centre_cutting: Option<bool>,
    /// Thread pitch, mm, for taps and thread mills. On a multi-tooth thread mill it is the
    /// spacing of the tooth rows; `None` on a single-profile mill, which cuts any pitch its profile
    /// allows.
    pub thread_pitch: Option<f64>,
    /// Rows of teeth on a thread mill (1 for single-profile); read only for `ToolKind::ThreadMill`.
    /// Decided 2026-12-06 (integrator).
    #[serde(default)]
    pub thread_teeth: Option<u32>,
    /// Included angle of a thread mill's tooth profile, radians (60° for metric and UN, 55° for
    /// Whitworth); read only for `ToolKind::ThreadMill`.
    #[serde(default)]
    pub profile_angle: Option<f64>,
    /// Diameter of the flat at the point, mm, for chamfer mills, countersinks and engraving
    /// points (0 or `None` when the point is sharp). `None` means sharp on a spot drill or drill
    /// and not known on other kinds. Decided 2026-12-06 (integrator).
    #[serde(default)]
    pub tip_diameter: Option<f64>,
    pub material: Option<String>,
    pub coolant: crate::toolpath::Coolant,
    /// The operator loads this tool by hand (too big or heavy for the changer): the post stops
    /// the program with a message before it. Decided 2026-12-05 (integrator).
    #[serde(default)]
    pub manual_tool_change: bool,
    pub holder: Option<Holder>,
    #[serde(default)]
    pub presets: Vec<Preset>,
    /// Fields we read but do not model yet, kept so an export can round-trip them.
    #[serde(default)]
    pub extra: std::collections::BTreeMap<String, String>,
}

/// Tool types, in general machining terms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    FlatEndMill,
    BallEndMill,
    BullNoseEndMill,
    ChamferMill,
    FaceMill,
    SlotMill,
    LollipopMill,
    TaperedMill,
    DovetailMill,
    ThreadMill,
    Drill,
    SpotDrill,
    CenterDrill,
    CounterSink,
    CounterBore,
    Reamer,
    BoringBar,
    Tap,
    Probe,
    /// Anything else, kept so an import never drops a tool.
    Other,
}

/// A tool holder as a stack of revolved segments from the gauge line down.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Holder {
    pub description: String,
    pub product_id: Option<String>,
    /// (height, lower diameter, upper diameter) per segment, mm, bottom segment first.
    pub segments: Vec<HolderSegment>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct HolderSegment {
    pub height: f64,
    pub lower_diameter: f64,
    pub upper_diameter: f64,
}

/// A feeds-and-speeds preset; a tool may carry several, for example one per material.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Preset {
    pub name: String,
    pub material: Option<String>,
    pub spindle_rpm: f64,
    pub ramp_spindle_rpm: Option<f64>,
    pub cutting_feed: f64,
    pub entry_feed: f64,
    pub exit_feed: f64,
    pub ramp_feed: f64,
    pub plunge_feed: f64,
    pub feed_per_tooth: Option<f64>,
    pub stepdown: Option<f64>,
    pub stepover: Option<f64>,
    pub coolant: crate::toolpath::Coolant,
}
