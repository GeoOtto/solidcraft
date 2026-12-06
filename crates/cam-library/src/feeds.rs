//! Starting feeds and speeds for a tool in a material: the numbers a new programmer gets when an
//! operation's tool is picked, and the numbers the post check compares an operation against.
//!
//! In order, the numbers come from:
//! 1. the tool's own preset for the material (the shop's numbers),
//! 2. otherwise worked out from the materials file, at the middle of the material's ranges
//!    (George's pick, 2026-12-06),
//! 3. otherwise the tool's first preset.
//!
//! Every result carries its working ([`Step`]) so a screen can explain each number in shop units
//! and the post check's warning says the same thing. All values here are SI: mm, m/min, mm/min,
//! rpm.

use solidcraft_cam_model::{Preset, Tool, ToolKind};

use crate::materials::{Band, ByDiameter, LONG_REACH_RATIO, Material, Materials, ToolMaterial, at_diameter, below_table};

/// The slot factor used when a material gives none.
pub const DEFAULT_SLOT_FACTOR: f64 = 0.7;

/// How the cut engages the tool. Unknown values leave their adjustment out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cut {
    /// Radial width of cut (stepover), mm. For adaptive clearing, the operation's set width,
    /// not the varying engagement.
    pub width: Option<f64>,
    /// Axial depth of cut, mm.
    pub depth: Option<f64>,
}

/// The highest spindle speed and feed allowed: the machine's, the tool's and the holder's,
/// whichever are known.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Limits {
    pub max_rpm: Option<f64>,
    /// mm/min.
    pub max_feed: Option<f64>,
}

impl Limits {
    /// Limits with a further rpm cap (the tool's or holder's) folded in.
    pub fn with_rpm(self, cap: Option<f64>) -> Limits {
        let max_rpm = match (self.max_rpm, cap) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Limits { max_rpm, ..self }
    }
}

/// Where the numbers came from.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// The tool's preset for this material.
    Preset { name: String },
    /// Worked out from the materials file.
    Calculated { material: String },
    /// The tool's first preset; the material is unknown or has no data for this tool.
    General { name: String },
}

/// One step of the working, in the order it was applied. Values are SI.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// The material's surface speed band and the value used (its middle), m/min.
    SurfaceSpeed {
        band: Band,
        used: f64,
    },
    /// A ball mill cutting shallower than its radius cuts on a smaller diameter.
    EffectiveDiameter {
        diameter: f64,
        depth: f64,
        effective: f64,
    },
    /// rpm = surface speed x 1000 / (pi x diameter).
    Rpm {
        surface_speed: f64,
        diameter: f64,
        rpm: f64,
    },
    /// The material's chip load band at this diameter and the value used, mm per tooth.
    ChipLoad {
        band: Band,
        used: f64,
    },
    /// Feed per revolution for drills, mm.
    FeedPerRev {
        band: Band,
        used: f64,
    },
    /// A narrow side cut makes a thinner chip than the chip load, so the chip load is raised.
    Thinning {
        width: f64,
        diameter: f64,
        factor: f64,
        capped: bool,
    },
    /// A full-width cut takes less chip load.
    Slot {
        factor: f64,
    },
    /// Long stick-out takes less feed.
    Reach {
        ratio: f64,
        factor: f64,
    },
    /// feed = rpm x teeth x chip load.
    Feed {
        rpm: f64,
        teeth: u32,
        chip_load: f64,
        feed: f64,
    },
    /// Tap feed = rpm x pitch, exact.
    TapFeed {
        rpm: f64,
        pitch: f64,
        feed: f64,
    },
    /// rpm held to the limit; the feed follows so the chip load stays right.
    RpmCapped {
        wanted: f64,
        limit: f64,
    },
    FeedCapped {
        wanted: f64,
        limit: f64,
    },
}

/// Something the programmer should look at; never a refusal.
#[derive(Clone, Debug, PartialEq)]
pub enum Finding {
    /// The tool sticks out more than six diameters: check for chatter.
    LongReach { ratio: f64 },
    /// The numbers were worked out, not the shop's own preset for this material.
    NoShopPreset,
    /// The tool is smaller than the material table's smallest diameter: its band was scaled down
    /// in proportion from that diameter (mm).
    BelowTable { diameter: f64, smallest: f64 },
}

/// The expected numbers for a tool in a cut.
#[derive(Clone, Debug, PartialEq)]
pub struct Expected {
    pub rpm: f64,
    /// Cutting feed, mm/min.
    pub feed: f64,
    pub plunge: f64,
    pub ramp: f64,
    /// The material's chip load band at this tool's diameter, mm per tooth (calculated only).
    pub chip_load: Option<Band>,
    /// The material's surface speed band, m/min (calculated only).
    pub surface_speed: Option<Band>,
    pub source: Source,
    pub steps: Vec<Step>,
    pub findings: Vec<Finding>,
}

fn positive(v: f64) -> Option<f64> {
    (v.is_finite() && v > 0.0).then_some(v)
}

/// The chip thinning factor for a side cut `width` wide with a tool `diameter` across: 1 at or
/// above half the diameter, else D / (2 sqrt(D w - w^2)), held to `cap`.
pub fn thinning(diameter: f64, width: f64, cap: f64) -> (f64, bool) {
    if !(diameter.is_finite() && width.is_finite()) || diameter <= 0.0 || width <= 0.0 || width >= diameter / 2.0 {
        return (1.0, false);
    }
    let chord = (diameter * width - width * width).sqrt();
    let factor = diameter / (2.0 * chord);
    if !factor.is_finite() || factor > cap { (cap, true) } else { (factor, false) }
}

/// The diameter a ball end mill cuts on at `depth`: 2 sqrt(D d - d^2) when shallower than the
/// radius, else the whole diameter.
pub fn ball_effective_diameter(diameter: f64, depth: f64) -> f64 {
    if !(depth.is_finite() && depth > 0.0) || depth >= diameter / 2.0 {
        return diameter;
    }
    2.0 * (diameter * depth - depth * depth).sqrt()
}

/// rpm for a surface speed (m/min) on a diameter (mm).
pub fn rpm_for(surface_speed: f64, diameter: f64) -> f64 {
    surface_speed * 1000.0 / (std::f64::consts::PI * diameter)
}

fn is_drilling(kind: ToolKind) -> bool {
    matches!(kind, ToolKind::Drill | ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::Reamer | ToolKind::CounterSink | ToolKind::CounterBore)
}

/// The tool's preset for this material: one whose `material` names the material's id or name.
pub fn preset_for<'a>(tool: &'a Tool, material: &Material) -> Option<&'a Preset> {
    let id = crate::materials::normalise(&material.id);
    let name = crate::materials::normalise(&material.name);
    tool.presets.iter().find(|p| p.material.as_deref().map(crate::materials::normalise).is_some_and(|m| m == id || m == name))
}

/// The expected numbers for `tool` in `material` (when known) cutting `cut`, within `limits`.
/// `None` when there is nothing to go on: no material data for it and no preset.
pub fn expected(tool: &Tool, material: Option<&Material>, materials: &Materials, cut: Cut, limits: Limits) -> Option<Expected> {
    let diameter = positive(tool.diameter)?;
    let mut steps = Vec::new();
    let mut findings = Vec::new();
    let reach_ratio = positive(tool.body_length).map(|l| l / diameter);
    if let Some(ratio) = reach_ratio
        && ratio > LONG_REACH_RATIO
    {
        findings.push(Finding::LongReach { ratio });
    }

    if let Some(m) = material
        && let Some(p) = preset_for(tool, m)
    {
        return Some(from_preset(tool, p, Source::Preset { name: p.name.clone() }, limits, steps, findings));
    }
    if let Some(m) = material
        && let Some(c) = m.cutting_for(tool.material.as_deref().and_then(ToolMaterial::from_text))
    {
        let speed = c.speed;
        let mut cut_diameter = diameter;
        if tool.kind == ToolKind::BallEndMill
            && let Some(depth) = cut.depth
        {
            let effective = ball_effective_diameter(diameter, depth);
            if effective < diameter {
                steps.push(Step::EffectiveDiameter { diameter, depth, effective });
                cut_diameter = effective.max(diameter * 0.05);
            }
        }
        let sfm = speed.middle();
        steps.push(Step::SurfaceSpeed { band: speed, used: sfm });
        let rpm = rpm_for(sfm, cut_diameter);
        steps.push(Step::Rpm { surface_speed: sfm, diameter: cut_diameter, rpm });

        let (rpm, feed, chip_band, plunge, ramp) = if tool.kind == ToolKind::Tap {
            let pitch = tool.thread_pitch.and_then(positive)?;
            let rpm = cap_rpm(rpm, tap_limits(limits, pitch), &mut steps);
            let feed = rpm * pitch;
            steps.push(Step::TapFeed { rpm, pitch, feed });
            (rpm, feed, None, feed, feed)
        } else if is_drilling(tool.kind) {
            let band = at_diameter(&c.drill_feed, diameter)?;
            note_below(&c.drill_feed, diameter, &mut findings);
            let fpr = band.middle();
            steps.push(Step::FeedPerRev { band, used: fpr });
            let rpm = cap_rpm(rpm, limits, &mut steps);
            let feed = rpm * fpr;
            (rpm, feed, Some(band), feed, feed)
        } else {
            let band = at_diameter(&c.chip_load, diameter)?;
            note_below(&c.chip_load, diameter, &mut findings);
            let teeth = tool.flutes.max(1);
            let base = band.middle();
            steps.push(Step::ChipLoad { band, used: base });
            let mut chip = base;
            if let Some(width) = cut.width.and_then(positive) {
                if width >= diameter * 0.999 {
                    let factor = c.slot_factor.unwrap_or(DEFAULT_SLOT_FACTOR);
                    steps.push(Step::Slot { factor });
                    chip *= factor;
                } else {
                    let (factor, capped) = thinning(diameter, width, materials.thinning_cap());
                    if factor > 1.0 {
                        steps.push(Step::Thinning { width, diameter, factor, capped });
                        chip *= factor;
                    }
                }
            }
            if let Some(ratio) = reach_ratio {
                let factor = materials.reach_factor(ratio);
                if factor < 1.0 {
                    steps.push(Step::Reach { ratio, factor });
                    chip *= factor;
                }
            }
            let rpm = cap_rpm(rpm, limits, &mut steps);
            let feed = rpm * f64::from(teeth) * chip;
            steps.push(Step::Feed { rpm, teeth, chip_load: chip, feed });
            // Plunge and ramp stay inside the material's chip range: unthinned, low end for a
            // plunge, middle for a ramp.
            let plunge = rpm * f64::from(teeth) * band.low;
            let ramp = rpm * f64::from(teeth) * base;
            (rpm, feed, Some(band), plunge, ramp)
        };
        // A tap's feed is never held on its own: its rpm was already held so rpm x pitch fits.
        let feed = if tool.kind == ToolKind::Tap { feed } else { cap_feed(feed, limits, &mut steps) };
        findings.push(Finding::NoShopPreset);
        return Some(Expected {
            rpm,
            feed,
            plunge: plunge.min(feed),
            ramp: ramp.min(feed),
            chip_load: chip_band,
            surface_speed: Some(speed),
            source: Source::Calculated { material: m.name.clone() },
            steps,
            findings,
        });
    }
    let p = tool.presets.first()?;
    Some(from_preset(tool, p, Source::General { name: p.name.clone() }, limits, steps, findings))
}

fn note_below(points: &[ByDiameter], diameter: f64, findings: &mut Vec<Finding>) {
    if below_table(points, diameter)
        && let Some(first) = points.first()
    {
        findings.push(Finding::BelowTable { diameter, smallest: first.diameter });
    }
}

/// A tap's limits: its rpm is held so that rpm x pitch stays within the feed limit too, because
/// a tap's feed must be exactly rpm x pitch (G84).
fn tap_limits(limits: Limits, pitch: f64) -> Limits {
    limits.with_rpm(limits.max_feed.and_then(positive).map(|f| f / pitch))
}

fn cap_rpm(rpm: f64, limits: Limits, steps: &mut Vec<Step>) -> f64 {
    match limits.max_rpm.and_then(positive) {
        Some(limit) if rpm > limit => {
            steps.push(Step::RpmCapped { wanted: rpm, limit });
            limit
        }
        _ => rpm,
    }
}

fn cap_feed(feed: f64, limits: Limits, steps: &mut Vec<Step>) -> f64 {
    match limits.max_feed.and_then(positive) {
        Some(limit) if feed > limit => {
            steps.push(Step::FeedCapped { wanted: feed, limit });
            limit
        }
        _ => feed,
    }
}

/// A preset's numbers within the limits. When the rpm is held down, the feeds follow it so the
/// chip load stays what the preset gives. A tap with a pitch feeds exactly rpm x pitch, with its
/// rpm held so that feed fits; a tap with no pitch has rpm and feed held together.
fn from_preset(tool: &Tool, p: &Preset, source: Source, limits: Limits, mut steps: Vec<Step>, findings: Vec<Finding>) -> Expected {
    if tool.kind == ToolKind::Tap {
        if let Some(pitch) = tool.thread_pitch.and_then(positive) {
            let rpm = cap_rpm(p.spindle_rpm, tap_limits(limits, pitch), &mut steps);
            let feed = rpm * pitch;
            steps.push(Step::TapFeed { rpm, pitch, feed });
            return Expected { rpm, feed, plunge: feed, ramp: feed, chip_load: None, surface_speed: None, source, steps, findings };
        }
        let mut scale: f64 = 1.0;
        if let Some(limit) = limits.max_rpm.and_then(positive).filter(|l| p.spindle_rpm > *l) {
            steps.push(Step::RpmCapped { wanted: p.spindle_rpm, limit });
            scale = scale.min(limit / p.spindle_rpm);
        }
        if let Some(limit) = limits.max_feed.and_then(positive).filter(|l| p.cutting_feed > *l) {
            steps.push(Step::FeedCapped { wanted: p.cutting_feed, limit });
            scale = scale.min(limit / p.cutting_feed);
        }
        let feed = p.cutting_feed * scale;
        return Expected {
            rpm: p.spindle_rpm * scale,
            feed,
            plunge: feed,
            ramp: feed,
            chip_load: None,
            surface_speed: None,
            source,
            steps,
            findings,
        };
    }
    let rpm = cap_rpm(p.spindle_rpm, limits, &mut steps);
    let scale = if p.spindle_rpm > 0.0 && rpm < p.spindle_rpm { rpm / p.spindle_rpm } else { 1.0 };
    let feed = cap_feed(p.cutting_feed * scale, limits, &mut steps);
    Expected {
        rpm,
        feed,
        plunge: (p.plunge_feed * scale).min(feed),
        ramp: (p.ramp_feed * scale).min(feed),
        chip_load: None,
        surface_speed: None,
        source,
        steps,
        findings,
    }
}

#[cfg(test)]
#[path = "feeds_tests.rs"]
mod tests;
