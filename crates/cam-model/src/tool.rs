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
    /// Overall length, mm; 0 when not known. Nothing in machining reads it (the stick-out,
    /// `body_length`, is what reaches past the holder); it is kept for the setup sheet and for
    /// libraries brought in from elsewhere.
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
    /// The library tool a job's tool was taken from, so a change on either side can be shown
    /// (George, 2026-12-09). `None`: not linked (a tool typed in the job, or an older file).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<ToolSource>,
}

/// Where a job's tool came from, and the master's settings when it was taken or last matched.
/// Nothing flows between the two by itself: a difference is shown, and the programmer takes the
/// master's or sends the job's (George's card, 2026-12-09).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolSource {
    /// The library: its name in the shared library folder, or a design file's path (relative to
    /// the job's file where it can be, so a moved job folder still links).
    pub library: String,
    /// The tool's stable id in that library: never its name or T number.
    pub tool: String,
    /// The master as it was when taken or last matched; its own `source` is `None`. Against it,
    /// a setting that differs in the job was changed in the job, one that differs in the master
    /// was changed in the master.
    pub synced: Box<Tool>,
}

/// What differs between a linked job tool and its master, by setting name (the file's field
/// names, `diameter`, `presets`, `body_length` for stick-out...).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ToolDrift {
    /// Changed in the job since it was taken or last matched.
    pub job: Vec<String>,
    /// Changed in the master since then.
    pub master: Vec<String>,
    /// The master library no longer has the tool (or can't be read).
    pub master_gone: bool,
}

impl ToolDrift {
    /// Nothing to show.
    pub fn is_empty(&self) -> bool {
        self.job.is_empty() && self.master.is_empty() && !self.master_gone
    }

    /// Settings changed on both sides: sending the job's would overwrite a master change, so it
    /// is refused by name.
    pub fn both(&self) -> Vec<String> {
        self.job.iter().filter(|k| self.master.contains(k)).cloned().collect()
    }
}

/// How far past a through hole's end a bore goes beside the tool's corner radius: .020 in, in mm.
const BORE_PAST: f64 = 0.508;

impl Tool {
    /// How far past the end of a through hole a bore goes when nobody typed it, mm: the round end, so
    /// the wall is cut to size all the way down, and [`BORE_PAST`] more.
    #[must_use]
    pub fn bore_break_through(&self) -> f64 {
        let round = self.round_end();
        BORE_PAST + if round.is_finite() { round.clamp(0.0, self.diameter.max(0.0) / 2.0) } else { 0.0 }
    }

    /// The radius of the tool's end where it meets its side, mm: all of it on a ball end mill, whose
    /// record may leave the corner radius at 0.
    #[must_use]
    pub fn round_end(&self) -> f64 {
        if self.kind == ToolKind::BallEndMill { self.diameter / 2.0 } else { self.corner_radius }
    }

    /// The deepest stepdown, mm, whose next level cuts away the foot of stock the round end leaves
    /// along each wall over a floor: the flutes less the round end. Past it the foot stands for good,
    /// and the tool meets it wherever it goes down or up beside that wall. `None` for a sharp end.
    #[must_use]
    pub fn stepdown_cutting_foot(&self) -> Option<f64> {
        let (r, c) = (self.diameter / 2.0, self.round_end());
        (c > 0.0 && c <= r && self.flute_length > 0.0).then(|| (self.flute_length - c).max(0.0))
    }

    /// [`Tool::stepdown_cutting_foot`] where the tool's body over the flutes is wide enough to meet a
    /// foot left standing. (A shank a little slimmer than the cutter clears it on paper from a deeper
    /// stepdown on, by nothing: .272 for a paper .274 still rubbed .020 in 27 places, Bill, 2026-12-25.)
    /// `None` where the tool leaves no foot, its body is slim enough to miss it, or the flutes are no
    /// longer than the foot is high. Over a slim neck it counts from the neck's top.
    #[must_use]
    pub fn stepdown_over_foot(&self) -> Option<f64> {
        let (r, c) = (self.diameter / 2.0, self.round_end());
        let mut from = self.flute_length;
        // Where the lowest of the body that meets a foot starts.
        let mut most = f64::INFINITY;
        let mut body = |to: f64, across: f64| {
            if to > from {
                if across / 2.0 > r - c {
                    most = most.min(from);
                }
                from = to;
            }
        };
        if let Some(neck) = self.neck_diameter {
            body(self.shoulder_length, neck);
        }
        let mut top = self.shoulder_length.max(self.flute_length);
        for s in &self.shaft {
            top += s.height;
            body(top, s.lower_diameter.max(s.upper_diameter));
        }
        body(f64::INFINITY, self.shaft_diameter);
        let most = most - c;
        (c > 0.0 && c <= r && most > 0.0 && most.is_finite()).then_some(most)
    }

    /// `stepdown` (mm) held to what the tool can cut level under level: its flutes, and with `foot` (a
    /// roughing that goes down along walls it leaves standing) [`Tool::stepdown_over_foot`] too. Where that
    /// leaves under a quarter of the flutes (a ball insert whose flutes are just over its radius), the
    /// flutes alone: hundreds of levels would keep the shank off, and the toolpath says that it rubs.
    #[must_use]
    pub fn hold_stepdown(&self, stepdown: f64, foot: bool) -> f64 {
        let flutes = if self.flute_length > 0.0 { stepdown.min(self.flute_length) } else { stepdown };
        self.stepdown_over_foot().filter(|most| foot && *most >= self.flute_length * 0.25).map_or(flutes, |most| flutes.min(most))
    }

    /// The settings that differ from `other`, by field name in the record's order. The T number,
    /// offsets, id and link are where the tool sits in a job, never a setting. Every field is
    /// named here, so a new one is a compile error until it is sorted into one or the other.
    pub fn settings_differing(&self, other: &Tool) -> Vec<String> {
        let Tool {
            id: _,
            number: _,
            length_offset: _,
            diameter_offset: _,
            source: _,
            kind,
            description,
            vendor,
            product_id,
            diameter,
            corner_radius,
            tip_angle,
            flute_length,
            shoulder_length,
            body_length,
            overall_length,
            shaft_diameter,
            neck_diameter,
            shaft,
            taper_angle,
            flutes,
            centre_cutting,
            thread_pitch,
            thread_teeth,
            profile_angle,
            tip_diameter,
            material,
            coolant,
            manual_tool_change,
            holder,
            presets,
            extra,
        } = self;
        let mut out = Vec::new();
        if *kind != other.kind {
            out.push("kind".to_string());
        }
        if *description != other.description {
            out.push("description".to_string());
        }
        if *vendor != other.vendor {
            out.push("vendor".to_string());
        }
        if *product_id != other.product_id {
            out.push("product_id".to_string());
        }
        if *diameter != other.diameter {
            out.push("diameter".to_string());
        }
        if *corner_radius != other.corner_radius {
            out.push("corner_radius".to_string());
        }
        if *tip_angle != other.tip_angle {
            out.push("tip_angle".to_string());
        }
        if *flute_length != other.flute_length {
            out.push("flute_length".to_string());
        }
        if *shoulder_length != other.shoulder_length {
            out.push("shoulder_length".to_string());
        }
        if *body_length != other.body_length {
            out.push("body_length".to_string());
        }
        if *overall_length != other.overall_length {
            out.push("overall_length".to_string());
        }
        if *shaft_diameter != other.shaft_diameter {
            out.push("shaft_diameter".to_string());
        }
        if *neck_diameter != other.neck_diameter {
            out.push("neck_diameter".to_string());
        }
        if *shaft != other.shaft {
            out.push("shaft".to_string());
        }
        if *taper_angle != other.taper_angle {
            out.push("taper_angle".to_string());
        }
        if *flutes != other.flutes {
            out.push("flutes".to_string());
        }
        if *centre_cutting != other.centre_cutting {
            out.push("centre_cutting".to_string());
        }
        if *thread_pitch != other.thread_pitch {
            out.push("thread_pitch".to_string());
        }
        if *thread_teeth != other.thread_teeth {
            out.push("thread_teeth".to_string());
        }
        if *profile_angle != other.profile_angle {
            out.push("profile_angle".to_string());
        }
        if *tip_diameter != other.tip_diameter {
            out.push("tip_diameter".to_string());
        }
        if *material != other.material {
            out.push("material".to_string());
        }
        if *coolant != other.coolant {
            out.push("coolant".to_string());
        }
        if *manual_tool_change != other.manual_tool_change {
            out.push("manual_tool_change".to_string());
        }
        if *holder != other.holder {
            out.push("holder".to_string());
        }
        if *presets != other.presets {
            out.push("presets".to_string());
        }
        if *extra != other.extra {
            out.push("extra".to_string());
        }
        out
    }

    /// A job copy of library tool `master` from `library`, linked to it.
    pub fn linked_copy(master: &Tool, library: &str) -> Tool {
        let mut synced = master.clone();
        synced.source = None;
        let mut t = synced.clone();
        t.source = Some(ToolSource { library: library.to_string(), tool: master.id.clone(), synced: Box::new(synced) });
        t
    }

    /// How this linked tool stands against its master as read now (`None`: gone or unreadable).
    /// An unlinked tool has no drift.
    pub fn drift(&self, master: Option<&Tool>) -> ToolDrift {
        let Some(src) = &self.source else { return ToolDrift::default() };
        let job = self.settings_differing(&src.synced);
        match master {
            Some(m) => ToolDrift { job, master: m.settings_differing(&src.synced), master_gone: false },
            None => ToolDrift { job, master: Vec::new(), master_gone: true },
        }
    }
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

/// The longest library name kept, in characters (the design's name limit).
pub const LIBRARY_NAME_MAX: usize = 200;

/// Why `name` can't name a tool library file in the shared library folder, if it can't: blank,
/// longer than [`LIBRARY_NAME_MAX`], padded, a path or a wildcard, `.`/`..`, ending in a dot, a
/// control character, or a Windows device name (a write on a shared Windows folder would reach
/// the device). The one rule for every field that names a library: a machine's library, the
/// shop's drill cart.
pub fn library_name_problem(name: &str) -> Option<String> {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let numbered = |kind: &str| {
        stem.len() == 4 && stem.get(..3).is_some_and(|p| p.eq_ignore_ascii_case(kind)) && stem.as_bytes().get(3).is_some_and(|d| d.is_ascii_digit())
    };
    let device = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].iter().any(|d| stem.eq_ignore_ascii_case(d)) || numbered("COM") || numbered("LPT");
    let bad = name.trim().is_empty()
        || name.chars().count() > LIBRARY_NAME_MAX
        || name.trim() != name
        || name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        || name == "."
        || name.contains("..")
        || name.ends_with('.')
        || name.chars().any(char::is_control)
        || device;
    bad.then(|| format!("{name:?} is not a plain library file name, not a path"))
}
