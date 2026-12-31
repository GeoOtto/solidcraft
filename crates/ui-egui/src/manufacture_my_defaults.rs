//! A person's own starting values for new toolpaths and setups (George, 2026-12-23: "users should
//! be able to set their own defaults as well").
//!
//! A new form's box is filled from the built-in value, then the shop's (`shop-defaults.json` and
//! the speeds and feeds table), then the person's own, the last one winning. A right-click on a
//! box makes what it holds the person's default for that toolpath type, as it stands or as a
//! share of the tool's diameter, and puts the shop's back. They are kept with the preferences, so
//! they go with the person's sign-in on this PC, never with the design.
//!
//! Only an open form reads them. A saved toolpath holds its own numbers and is never changed by
//! them, and nothing that generates, simulates or posts looks here. A box typed in stays as typed.
//! Speeds and feeds have none: they go with the tool and the shop's table.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use solidcraft_cam_library::shop_defaults::ShopDefaults;
use solidcraft_engine::doc::Document;
use solidcraft_engine::doc::expr::Kind as ValueKind;

use crate::length_input;
use crate::manufacture_height_view::Height;
use crate::manufacture_operation_form::{OperationForm, StrategyChoice, trim_number};
use crate::manufacture_shop_feeds::ShopField;
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;

/// One default as it is kept: how it is measured, and the amount.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Amount {
    /// A length, mm.
    Mm(f64),
    /// A share of the tool's diameter (0.4 is 40%).
    OfDiameter(f64),
    /// An angle, degrees.
    Deg(f64),
    /// A count, a percentage or seconds.
    Number(f64),
    /// A tick box.
    On(bool),
    /// A list's choice, by its word.
    Choice(String),
}

/// Every default a person has set, by [`key`]: `pocket2d.radial_stock`, `all.clearance`,
/// `setup.tenon_height`.
pub type Saved = BTreeMap<String, Amount>;

/// The most rows read from the preferences.
const MAX_ROWS: usize = 2000;
/// The longest length taken as a default, mm (the shop file's own limit).
const MAX_LENGTH: f64 = 254.0;
/// The loosest tolerance taken, mm (the shop file's own limit).
const MAX_TOLERANCE: f64 = 1.016;
/// The most a probed size may be off by, as a default, mm (0.099 in): the correction limit must
/// stay under the toolpath's own `MAX_CORRECTION_LIMIT`.
const MAX_SIZE_ERROR: f64 = 2.5146;

/// The rows that read. A row this version can't read is left out on its own, never the others or
/// the rest of the preferences; one it can read but does not know the box of is kept, for the
/// newer version that wrote it.
pub(crate) fn that_read<'de, D: serde::Deserializer<'de>>(saved: D) -> Result<Saved, D::Error> {
    let serde_json::Value::Object(rows) = serde_json::Value::deserialize(saved)? else {
        log::warn!("preferences: the person's CAM defaults can't be read; leaving them out");
        return Ok(Saved::new());
    };
    Ok(rows
        .into_iter()
        .take(MAX_ROWS)
        .filter_map(|(key, row)| match serde_json::from_value::<Amount>(row) {
            Ok(amount) => Some((key, amount)),
            Err(error) => {
                log::warn!("preferences: the CAM default `{key}` can't be read ({error}); leaving it out");
                None
            }
        })
        .collect())
}

/// How a box is measured, and what it may start at.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Measure {
    /// A length: above 0 (`false`) or from 0 (`true`), at most this; and the most of the tool's
    /// diameter it can be kept as (0: never a share).
    Length {
        zero: bool,
        most: f64,
        share: f64,
    },
    /// An angle, degrees, between these.
    Angle(f64, f64),
    /// A whole number between these.
    Count(u32, u32),
    /// Any number from 0 to this.
    Number(f64),
    Tick,
    /// A list, its choices' words in the list's order.
    Choice(&'static [&'static str]),
}

/// A box of the toolpath or setup form a person can have their own default for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Field {
    WallStock,
    FloorStock,
    Stepdown,
    Stepover,
    OptimalLoad,
    FineStepdown,
    StepUp,
    Flats,
    RoughPasses,
    FinishPasses,
    FinishStepover,
    LightCuts,
    BothWays,
    Peck,
    DrillFeedHeight,
    TipThrough,
    BreakThrough,
    SpotEdge,
    FixtureClearance,
    FixtureFloor,
    Dwell,
    RigidTap,
    TipOffset,
    BelowLine,
    BorePitch,
    BoreFinish,
    BoreDirection,
    RadialPasses,
    ThreadDirection,
    SpringPass,
    HeavyBite,
    Ramp,
    RampAngle,
    LeadRadius,
    Overlap,
    ParallelAngle,
    Slope,
    BlendBand,
    BlendExtension,
    Tolerance,
    CutDirection,
    CoverUndrilled,
    CapHoles,
    CapWidth,
    Spiral,
    ProbeClearance,
    Overtravel,
    SizeTolerance,
    CorrectionLimit,
    LetterHeight,
    EngraveDepth,
    EngraveClearance,
    SharpCorners,
    Clearance,
    Retract,
    TenonHeight,
    StockRoundTo,
    ParallelsHeight,
}

use Field as F;
use StrategyChoice as S;

impl Field {
    pub(crate) const ALL: &[Field] = &[
        F::WallStock,
        F::FloorStock,
        F::Stepdown,
        F::Stepover,
        F::OptimalLoad,
        F::FineStepdown,
        F::StepUp,
        F::Flats,
        F::RoughPasses,
        F::FinishPasses,
        F::FinishStepover,
        F::LightCuts,
        F::BothWays,
        F::Peck,
        F::DrillFeedHeight,
        F::TipThrough,
        F::BreakThrough,
        F::SpotEdge,
        F::FixtureClearance,
        F::FixtureFloor,
        F::Dwell,
        F::RigidTap,
        F::TipOffset,
        F::BelowLine,
        F::BorePitch,
        F::BoreFinish,
        F::BoreDirection,
        F::RadialPasses,
        F::ThreadDirection,
        F::SpringPass,
        F::HeavyBite,
        F::Ramp,
        F::RampAngle,
        F::LeadRadius,
        F::Overlap,
        F::ParallelAngle,
        F::Slope,
        F::BlendBand,
        F::BlendExtension,
        F::Tolerance,
        F::CutDirection,
        F::CoverUndrilled,
        F::CapHoles,
        F::CapWidth,
        F::Spiral,
        F::ProbeClearance,
        F::Overtravel,
        F::SizeTolerance,
        F::CorrectionLimit,
        F::LetterHeight,
        F::EngraveDepth,
        F::EngraveClearance,
        F::SharpCorners,
        F::Clearance,
        F::Retract,
        F::TenonHeight,
        F::StockRoundTo,
        F::ParallelsHeight,
    ];

    /// The word it is kept under.
    pub(crate) fn word(self) -> &'static str {
        match self {
            F::WallStock => "radial_stock",
            F::FloorStock => "axial_stock",
            F::Stepdown => "stepdown",
            F::Stepover => "stepover",
            F::OptimalLoad => "optimal_load",
            F::FineStepdown => "fine_stepdown",
            F::StepUp => "step_up",
            F::Flats => "flats",
            F::RoughPasses => "rough_passes",
            F::FinishPasses => "finish_passes",
            F::FinishStepover => "finish_stepover",
            F::LightCuts => "speed_up_light_cuts",
            F::BothWays => "both_ways",
            F::Peck => "peck",
            F::DrillFeedHeight => "drill_feed_height",
            F::TipThrough => "tip_through",
            F::BreakThrough => "break_through",
            F::SpotEdge => "spot_edge",
            F::FixtureClearance => "fixture_clearance",
            F::FixtureFloor => "fixture_clearance_floor",
            F::Dwell => "dwell",
            F::RigidTap => "rigid_tap",
            F::TipOffset => "tip_offset",
            F::BelowLine => "below_line",
            F::BorePitch => "bore_pitch",
            F::BoreFinish => "bore_finish",
            F::BoreDirection => "bore_direction",
            F::RadialPasses => "radial_passes",
            F::ThreadDirection => "thread_direction",
            F::SpringPass => "spring_pass",
            F::HeavyBite => "heavy_bite",
            F::Ramp => "ramp",
            F::RampAngle => "ramp_angle",
            F::LeadRadius => "lead_radius",
            F::Overlap => "overlap",
            F::ParallelAngle => "parallel_angle",
            F::Slope => "slope",
            F::BlendBand => "blend_band",
            F::BlendExtension => "blend_extension",
            F::Tolerance => "tolerance",
            F::CutDirection => "cut_direction",
            F::CoverUndrilled => "cover_undrilled",
            F::CapHoles => "cap_holes",
            F::CapWidth => "cap_width",
            F::Spiral => "spiral",
            F::ProbeClearance => "probe_clearance",
            F::Overtravel => "overtravel",
            F::SizeTolerance => "size_tolerance",
            F::CorrectionLimit => "correction_limit",
            F::LetterHeight => "letter_height",
            F::EngraveDepth => "engrave_depth",
            F::EngraveClearance => "engrave_clearance",
            F::SharpCorners => "sharp_corners",
            F::Clearance => "clearance",
            F::Retract => "retract",
            F::TenonHeight => "tenon_height",
            F::StockRoundTo => "stock_round_to",
            F::ParallelsHeight => "parallels_height",
        }
    }

    /// Its label on the form.
    pub(crate) fn label(self) -> &'static str {
        match self {
            F::WallStock => tr!("ui.cam_op_radial_stock"),
            F::FloorStock => tr!("ui.cam_op_axial_stock"),
            F::Stepdown => tr!("ui.cam_op_stepdown"),
            F::Stepover => tr!("ui.cam_op_stepover"),
            F::OptimalLoad => tr!("ui.cam_op_optimal_load"),
            F::FineStepdown => tr!("ui.cam_op_fine_stepdown"),
            F::StepUp => tr!("ui.cam_op_step_up"),
            F::Flats => tr!("ui.cam_op_flats"),
            F::RoughPasses => tr!("ui.cam_op_rough_passes"),
            F::FinishPasses => tr!("ui.cam_op_finish_passes"),
            F::FinishStepover => tr!("ui.cam_op_finish_stepover"),
            F::LightCuts => tr!("ui.cam_my_light_cuts"),
            F::BothWays => tr!("ui.cam_op_both_ways"),
            F::Peck => tr!("ui.cam_op_peck"),
            F::DrillFeedHeight => tr!("ui.cam_op_drill_feed_height"),
            F::TipThrough => tr!("ui.cam_op_tip_through"),
            F::BreakThrough => tr!("ui.cam_op_break_through"),
            F::SpotEdge => tr!("ui.cam_op_spot_edge"),
            F::FixtureClearance => tr!("ui.cam_op_fixture_wall"),
            F::FixtureFloor => tr!("ui.cam_op_fixture_floor"),
            F::Dwell => tr!("ui.cam_op_dwell"),
            F::RigidTap => tr!("ui.cam_op_rigid"),
            F::TipOffset => tr!("ui.cam_op_tip_offset"),
            F::BelowLine => tr!("ui.cam_op_axial_offset"),
            F::BorePitch => tr!("ui.cam_op_bore_pitch"),
            F::BoreFinish => tr!("ui.cam_op_bore_finish"),
            F::BoreDirection | F::ThreadDirection | F::CutDirection => tr!("ui.cam_op_direction"),
            F::RadialPasses => tr!("ui.cam_op_radial_passes"),
            F::SpringPass => tr!("ui.cam_op_spring_pass"),
            F::HeavyBite => tr!("ui.cam_op_heavy_bite"),
            F::Ramp => tr!("ui.cam_op_ramp"),
            F::RampAngle => tr!("ui.cam_op_ramp_angle"),
            F::LeadRadius => tr!("ui.cam_op_lead_radius"),
            F::Overlap => tr!("ui.cam_op_overlap"),
            F::ParallelAngle => tr!("ui.cam_op_parallel_angle"),
            F::Slope => tr!("ui.cam_op_slope"),
            F::BlendBand => tr!("ui.cam_op_blend_band"),
            F::BlendExtension => tr!("ui.cam_op_blend_extension"),
            F::Tolerance => tr!("ui.cam_op_tolerance"),
            F::CoverUndrilled => tr!("ui.cam_op_cover_undrilled"),
            F::CapHoles => tr!("ui.cam_op_cap_holes"),
            F::CapWidth => tr!("ui.cam_op_cap_width"),
            F::Spiral => tr!("ui.cam_op_spiral"),
            F::ProbeClearance => tr!("ui.cam_op_probe_clearance"),
            F::Overtravel => tr!("ui.cam_op_overtravel"),
            F::SizeTolerance => tr!("ui.cam_op_probe_size_tolerance"),
            F::CorrectionLimit => tr!("ui.cam_op_probe_limit"),
            F::LetterHeight => tr!("ui.cam_op_letter_height"),
            F::EngraveDepth => tr!("ui.cam_op_depth"),
            F::EngraveClearance => tr!("ui.cam_op_engrave_clearance"),
            F::SharpCorners => tr!("ui.cam_op_sharp_corners"),
            F::Clearance => tr!("ui.cam_op_clearance"),
            F::Retract => tr!("ui.cam_op_retract"),
            F::TenonHeight => tr!("ui.cam.tenon_height"),
            F::StockRoundTo => tr!("ui.cam.stock_round_to"),
            F::ParallelsHeight => tr!("ui.cam.fix_parallel_height"),
        }
    }

    fn measure(self) -> Measure {
        // Above 0, and from 0, with a share of the tool's diameter up to `share`.
        let over = |share| Measure::Length { zero: false, most: MAX_LENGTH, share };
        let from = |share| Measure::Length { zero: true, most: MAX_LENGTH, share };
        match self {
            // Never below 0: less than nothing left cuts into the part on every new toolpath.
            F::WallStock | F::FloorStock => from(1.0),
            F::Stepdown => over(10.0),
            F::Stepover | F::OptimalLoad => over(1.0),
            F::FineStepdown | F::FinishStepover | F::Peck => over(5.0),
            F::BorePitch | F::CapWidth => over(20.0),
            F::LeadRadius | F::Overlap => from(1.0),
            F::TipOffset | F::BelowLine | F::BreakThrough | F::BlendExtension => from(1.0),
            F::DrillFeedHeight | F::SpotEdge | F::ProbeClearance | F::Overtravel | F::LetterHeight | F::EngraveDepth | F::EngraveClearance => {
                over(0.0)
            }
            F::Clearance | F::Retract | F::TenonHeight => over(0.0),
            F::StockRoundTo | F::ParallelsHeight | F::FixtureClearance | F::FixtureFloor => from(0.0),
            F::Tolerance => Measure::Length { zero: false, most: MAX_TOLERANCE, share: 0.0 },
            F::SizeTolerance | F::CorrectionLimit => Measure::Length { zero: false, most: MAX_SIZE_ERROR, share: 0.0 },
            F::RampAngle => Measure::Angle(0.1, 90.0),
            F::Slope => Measure::Angle(1.0, 89.0),
            F::ParallelAngle => Measure::Angle(-360.0, 360.0),
            F::RoughPasses | F::BoreFinish | F::RadialPasses => Measure::Count(1, 20),
            F::FinishPasses => Measure::Count(0, 20),
            F::Dwell => Measure::Number(60.0),
            F::BlendBand => Measure::Number(100.0),
            F::StepUp
            | F::Flats
            | F::LightCuts
            | F::BothWays
            | F::TipThrough
            | F::RigidTap
            | F::SpringPass
            | F::Ramp
            | F::CoverUndrilled
            | F::CapHoles
            | F::Spiral
            | F::SharpCorners => Measure::Tick,
            F::HeavyBite => Measure::Choice(&["slow_feed", "even_bite"]),
            F::BoreDirection | F::ThreadDirection => Measure::Choice(&["climb", "conventional"]),
            F::CutDirection => Measure::Choice(&["climb", "conventional", "both"]),
        }
    }

    /// A list's choices as the form shows them, in [`Measure::Choice`]'s order.
    pub(crate) fn choices(self) -> Vec<&'static str> {
        match self {
            F::HeavyBite => vec![tr!("ui.cam_op_heavy_bite_slow"), tr!("ui.cam_op_heavy_bite_even")],
            F::BoreDirection | F::ThreadDirection => vec![tr!("ui.cam_op_direction_climb"), tr!("ui.cam_op_direction_conventional")],
            F::CutDirection => vec![tr!("ui.cam_op_direction_climb"), tr!("ui.cam_op_direction_conventional"), tr!("ui.cam_op_direction_both")],
            _ => Vec::new(),
        }
    }

    /// Whether it is one of the setup form's boxes.
    fn on_setup(self) -> bool {
        matches!(self, F::TenonHeight | F::StockRoundTo | F::ParallelsHeight)
    }

    /// Whether one default serves every toolpath type: the heights above the part.
    fn every(self) -> bool {
        matches!(self, F::Clearance | F::Retract)
    }

    /// Whether a toolpath of type `s` has the box.
    pub(crate) fn applies(self, s: StrategyChoice) -> bool {
        match self {
            F::WallStock | F::FloorStock | F::Ramp | F::RampAngle | F::Clearance | F::Retract => s.has_passes(),
            F::LeadRadius => s.has_passes() || s == S::Chamfer,
            F::Overlap => s.closes_on_a_wall(),
            F::Stepdown => s.has_passes() && !matches!(s, S::Parallel | S::Flow | S::Blend | S::Bore),
            F::Stepover => s.has_passes() && !matches!(s, S::Slot | S::Contour3d | S::Adaptive | S::Adaptive3d),
            F::OptimalLoad => matches!(s, S::Adaptive | S::Adaptive3d),
            F::FineStepdown | F::StepUp | F::Flats => s == S::Adaptive3d,
            F::RoughPasses | F::FinishPasses | F::FinishStepover => s == S::Contour,
            F::LightCuts | F::BothWays => matches!(s, S::Adaptive | S::Adaptive3d),
            F::Peck | F::DrillFeedHeight | F::TipThrough | F::BreakThrough | F::SpotEdge | F::Dwell | F::RigidTap => s == S::Drill,
            F::FixtureClearance | F::FixtureFloor => !s.is_probe(),
            F::TipOffset => s == S::Chamfer,
            F::BelowLine => s == S::Trace,
            F::BorePitch | F::BoreFinish | F::BoreDirection => s == S::Bore,
            F::RadialPasses | F::ThreadDirection => s == S::ThreadMill,
            F::SpringPass => matches!(s, S::Bore | S::ThreadMill),
            F::HeavyBite => s == S::Adaptive,
            F::ParallelAngle => s == S::Parallel,
            F::Slope => matches!(s, S::SteepShallow | S::Contour3d),
            F::BlendBand => s == S::SteepShallow,
            F::BlendExtension => matches!(s, S::Flow | S::Blend),
            F::Tolerance => s.is_3d(),
            F::CutDirection => s.is_3d() && s != S::Adaptive3d,
            F::CoverUndrilled | F::CapHoles | F::CapWidth => matches!(s, S::Parallel | S::SteepShallow | S::Adaptive3d),
            F::Spiral => matches!(s, S::SteepShallow | S::Contour3d),
            F::ProbeClearance | F::Overtravel => s.is_probe(),
            F::SizeTolerance | F::CorrectionLimit => s == S::ProbeGeometry,
            F::LetterHeight | F::EngraveDepth | F::EngraveClearance | F::SharpCorners => s == S::Engrave,
            F::TenonHeight | F::StockRoundTo | F::ParallelsHeight => false,
        }
    }

    /// The form's box, for one that is typed in.
    fn text_mut(self, f: &mut OperationForm) -> Option<&mut String> {
        Some(match self {
            F::WallStock => &mut f.radial_stock,
            F::FloorStock => &mut f.axial_stock,
            F::Stepdown => &mut f.stepdown,
            F::Stepover => &mut f.stepover,
            F::OptimalLoad => &mut f.optimal_load,
            F::FineStepdown => &mut f.fine_stepdown,
            F::RoughPasses => &mut f.rough_passes,
            F::FinishPasses => &mut f.finish_passes,
            F::FinishStepover => &mut f.finish_stepover,
            F::Peck => &mut f.peck,
            F::DrillFeedHeight => &mut f.drill_feed_height,
            F::BreakThrough => &mut f.break_through,
            F::SpotEdge => &mut f.hole_chamfer_size,
            F::FixtureClearance => &mut f.fixture_clearance,
            F::FixtureFloor => &mut f.fixture_floor,
            F::Dwell => &mut f.dwell,
            F::TipOffset => &mut f.tip_offset,
            F::BelowLine => &mut f.axial_offset,
            F::BorePitch => &mut f.bore_pitch,
            F::BoreFinish => &mut f.bore_finish,
            F::RadialPasses => &mut f.radial_passes,
            F::RampAngle => &mut f.ramp_angle,
            F::LeadRadius => &mut f.lead_radius,
            F::Overlap => &mut f.overlap,
            F::ParallelAngle => &mut f.parallel_angle,
            F::Slope => &mut f.slope,
            F::BlendBand => &mut f.blend_band,
            F::BlendExtension => &mut f.blend_extension,
            F::Tolerance => &mut f.tolerance,
            F::CapWidth => &mut f.cap_width,
            F::ProbeClearance => &mut f.probe_clearance,
            F::Overtravel => &mut f.overtravel,
            F::SizeTolerance => &mut f.probe_size_tolerance,
            F::CorrectionLimit => &mut f.probe_limit,
            F::LetterHeight => &mut f.letter_height,
            F::EngraveDepth => &mut f.depth,
            F::EngraveClearance => &mut f.engrave_clearance,
            F::Clearance => &mut f.clearance,
            F::Retract => &mut f.retract,
            _ => return None,
        })
    }

    fn tick_mut(self, f: &mut OperationForm) -> Option<&mut bool> {
        Some(match self {
            F::StepUp => &mut f.step_up,
            F::Flats => &mut f.flats,
            F::LightCuts => &mut f.speed_up_light_cuts,
            F::BothWays => &mut f.both_ways,
            F::TipThrough => &mut f.tip_through,
            F::RigidTap => &mut f.rigid,
            F::SpringPass => &mut f.spring_pass,
            F::Ramp => &mut f.ramp,
            F::CoverUndrilled => &mut f.cover_undrilled,
            F::CapHoles => &mut f.cap_holes,
            F::Spiral => &mut f.spiral,
            F::SharpCorners => &mut f.sharp_corners,
            _ => return None,
        })
    }

    fn choice_mut(self, f: &mut OperationForm) -> Option<&mut usize> {
        Some(match self {
            F::HeavyBite => &mut f.heavy_bite,
            F::BoreDirection => &mut f.bore_direction,
            F::ThreadDirection => &mut f.direction,
            F::CutDirection => &mut f.cut_direction,
            _ => return None,
        })
    }

    /// What the form's box holds.
    fn get(self, f: &mut OperationForm) -> Held {
        if let Some(on) = self.tick_mut(f) {
            Held::On(*on)
        } else if let Some(at) = self.choice_mut(f) {
            Held::At(*at)
        } else {
            Held::Text(self.text_mut(f).cloned().unwrap_or_default())
        }
    }

    fn put(self, f: &mut OperationForm, held: Held) {
        match held {
            Held::Text(text) => {
                if let Some(to) = self.text_mut(f) {
                    *to = text;
                }
            }
            Held::On(on) => {
                if let Some(to) = self.tick_mut(f) {
                    *to = on;
                }
            }
            Held::At(at) => {
                if let Some(to) = self.choice_mut(f) {
                    *to = at;
                }
            }
        }
    }

    /// Why `amount` can't be this box's default, in shop words; `None` when it can.
    fn refuses(self, doc: &Document, amount: &Amount) -> Option<String> {
        let len = |mm: f64| length_input::shown(doc, mm);
        let between = |low: String, high: String| Some(tr!("ui.cam_my_between", low = &low, high = &high).to_string());
        match (self.measure(), amount) {
            (Measure::Length { zero, most, .. }, Amount::Mm(v)) => {
                let ok = v.is_finite() && *v <= most && if zero { *v >= 0.0 } else { *v > 0.0 };
                if ok { None } else { between(len(0.0), len(most)) }
            }
            (Measure::Length { zero, share, .. }, Amount::OfDiameter(v)) if share > 0.0 => {
                let ok = v.is_finite() && *v <= share && if zero { *v >= 0.0 } else { *v > 0.0 };
                if ok { None } else { between("0%".into(), percent(share)) }
            }
            (Measure::Angle(low, high), Amount::Deg(v)) => {
                if (low..=high).contains(v) {
                    None
                } else {
                    between(degrees(low), degrees(high))
                }
            }
            (Measure::Count(low, high), Amount::Number(v)) => {
                let ok = v.fract() == 0.0 && (f64::from(low)..=f64::from(high)).contains(v);
                if ok { None } else { between(low.to_string(), high.to_string()) }
            }
            (Measure::Number(high), Amount::Number(v)) => {
                if (0.0..=high).contains(v) {
                    None
                } else {
                    between("0".into(), trim_number(high))
                }
            }
            (Measure::Tick, Amount::On(_)) => None,
            (Measure::Choice(words), Amount::Choice(word)) if words.contains(&word.as_str()) => None,
            _ => Some(tr!("ui.cam_my_unread").to_string()),
        }
    }
}

/// What a form's box holds: the text typed, a tick, or a list's row.
#[derive(Clone, Debug, PartialEq)]
enum Held {
    Text(String),
    On(bool),
    At(usize),
}

fn percent(share: f64) -> String {
    format!("{}%", trim_number((share * 1000.0).round() / 10.0))
}

fn degrees(v: f64) -> String {
    format!("{} deg", trim_number(v))
}

/// The word a toolpath type is kept under.
fn word(s: StrategyChoice) -> &'static str {
    match s {
        S::Probe => "probe",
        S::ProbeGeometry => "probe_geometry",
        S::Engrave => "engrave",
        s => s.model_word().unwrap_or("other"),
    }
}

/// Where `field`'s default for a toolpath of type `s` is kept.
pub(crate) fn key(field: Field, s: StrategyChoice) -> String {
    let group = if field.on_setup() {
        "setup"
    } else if field.every() {
        "all"
    } else {
        word(s)
    };
    format!("{group}.{}", field.word())
}

/// Whose default a key holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Group {
    Type(StrategyChoice),
    Every,
    Setup,
}

/// The box a kept key is for; `None` for one this version does not know.
pub(crate) fn of_key(key: &str) -> Option<(Group, Field)> {
    let (group, name) = key.split_once('.')?;
    let field = Field::ALL.iter().copied().find(|f| f.word() == name)?;
    let group = match group {
        "setup" => Group::Setup,
        "all" => Group::Every,
        g => Group::Type(S::ALL.iter().copied().find(|s| word(*s) == g)?),
    };
    let fits = match group {
        Group::Setup => field.on_setup(),
        Group::Every => field.every(),
        Group::Type(s) => field.applies(s) && !field.every(),
    };
    fits.then_some((group, field))
}

/// A default the person set that can be used as it stands.
fn usable(doc: &Document, saved: &Saved, field: Field, s: StrategyChoice) -> Option<Amount> {
    let own = saved.get(&key(field, s)).filter(|a| field.refuses(doc, a).is_none()).cloned();
    // One number was both clearances before the floor had its own box.
    own.or_else(|| if field == F::FixtureFloor { usable(doc, saved, F::FixtureClearance, s) } else { None })
}

/// An amount as words, for a menu or the Preferences list.
pub(crate) fn words(doc: &Document, field: Field, amount: &Amount) -> String {
    match amount {
        Amount::Mm(v) if field.every() => tr!("ui.cam_my_over_top", value = &length_input::shown(doc, *v)).to_string(),
        Amount::Mm(v) => length_input::shown(doc, *v),
        Amount::OfDiameter(v) => tr!("ui.cam_my_of_diameter", value = &percent(*v)).to_string(),
        Amount::Deg(v) => degrees(*v),
        Amount::Number(v) => trim_number(*v),
        Amount::On(true) => tr!("ui.cam_op_shop_on").to_string(),
        Amount::On(false) => tr!("ui.cam_op_shop_off").to_string(),
        Amount::Choice(word) => match field.measure() {
            Measure::Choice(all) => {
                all.iter().position(|w| w == word).and_then(|i| field.choices().get(i).copied()).unwrap_or(word.as_str()).to_string()
            }
            _ => word.clone(),
        },
    }
}

/// What a person typed for `field` in the Preferences list: `45%` or `45% of diameter` is a share
/// of the tool's diameter, anything else reads as the form's box does. Why not when it can't be.
pub(crate) fn typed(doc: &Document, field: Field, text: &str) -> Result<Amount, String> {
    let unread = || tr!("ui.cam_my_unread").to_string();
    let eval = |kind| length_input::eval(doc, text, kind).map_err(|_| unread());
    let amount = match (field.measure(), text.split_once('%')) {
        (Measure::Length { share, .. }, Some((number, _))) if share > 0.0 => {
            Amount::OfDiameter(number.trim().parse::<f64>().map_err(|_| unread())? / 100.0)
        }
        (Measure::Length { .. }, _) => {
            // The heights are shown with "above the highest point" after them.
            let shown = tr!("ui.cam_my_over_top", value = "\u{1}").to_string();
            let (before, after) = shown.split_once('\u{1}').unwrap_or_default();
            let bare = text.trim().strip_prefix(before.trim()).unwrap_or(text.trim());
            let bare = bare.strip_suffix(after.trim()).unwrap_or(bare);
            Amount::Mm(length_input::eval(doc, bare.trim(), ValueKind::Length).map_err(|_| unread())?)
        }
        (Measure::Angle(..), _) => Amount::Deg(eval(ValueKind::Angle)?.to_degrees()),
        (Measure::Count(..) | Measure::Number(_), _) => {
            Amount::Number(text.trim().trim_end_matches('%').trim().parse::<f64>().map_err(|_| unread())?)
        }
        _ => return Err(unread()),
    };
    match field.refuses(doc, &amount) {
        Some(why) => Err(why),
        None => Ok(amount),
    }
}

/// What a right-click asked for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Ask {
    Make(Amount),
    Back,
    /// The box's default again, the person's own kept (`reset::buttons`).
    Reset,
    /// 0 typed in the box.
    Zero,
}

/// What an open form knows of the person's defaults.
#[derive(Clone, Debug, Default)]
pub(crate) struct Mine {
    /// The defaults as the preferences hold them.
    saved: Saved,
    /// The tool and type the boxes were last filled for.
    filled_for: Option<(String, StrategyChoice)>,
    /// The boxes the person changed: they keep what they hold.
    typed: BTreeSet<Field>,
    /// The boxes holding a default of the person's, and what was put there.
    filled: BTreeMap<Field, Held>,
    /// The person's own clearance and retract, mm above the top.
    above: [Option<f64>; 2],
    /// What right-clicks asked for while the form was drawn.
    asked: Vec<(Field, Ask)>,
    /// What the box the pointer is in goes back to.
    back: Option<reset::Back>,
    /// What a new toolpath like the one opened again starts with, by box ([`chosen`]).
    starts: BTreeMap<Field, Vec<Held>>,
}

impl Mine {
    /// Whether the person changed any box.
    pub(crate) fn any_typed(&self) -> bool {
        !self.typed.is_empty()
    }

    /// The person changed the box of `field`.
    #[cfg(test)]
    pub(crate) fn type_in(&mut self, field: Field) {
        self.typed.insert(field);
    }

    /// Whether the box holds a default of the person's: it is then no slip from the shop's.
    pub(crate) fn holds(&self, field: Field) -> bool {
        self.filled.contains_key(&field)
    }

    /// The clearance and retract above the top with the person's own over the shop's. The
    /// clearance is never under the retract: the higher one wins.
    pub(crate) fn above(&self, (clearance, retract): (f64, f64)) -> (f64, f64) {
        let [own_clearance, own_retract] = self.above;
        let retract = own_retract.unwrap_or(retract);
        (own_clearance.unwrap_or(clearance).max(retract), retract)
    }
}

/// The boxes a new tool fills again whatever they held (`OperationForm::take_tool`).
const TOOL_FILLS: [Field; 4] = [F::Stepdown, F::Stepover, F::OptimalLoad, F::LeadRadius];

fn read_length(doc: &Document, form: &OperationForm, text: &str) -> Option<f64> {
    form.eval(doc, text, ValueKind::Length).ok().filter(|v| v.is_finite())
}

/// Put the person's defaults in the form's boxes: when it opens, and again when its tool or type
/// changes, or the defaults themselves do (Reset all with a form open). A box the person changed keeps what it holds, and so does every box of a toolpath
/// opened as it was saved, until another tool is picked for it.
pub(crate) fn follow(doc: &Document, form: &mut OperationForm, saved: &Saved) {
    let changed = form.mine.saved != *saved;
    if changed {
        form.mine.saved.clone_from(saved);
    }
    if form.kept_kind.is_some() {
        return;
    }
    let now = (form.tool.clone(), form.strategy);
    // Stepover and optimal load share the shop table's slot: the one just come to has none yet.
    let mut spacing_swapped = false;
    match form.mine.filled_for.replace(now.clone()) {
        Some(was) if was == now && !changed => return,
        Some((tool, strategy)) => {
            if tool != now.0 {
                for f in TOOL_FILLS {
                    form.mine.typed.remove(&f);
                }
            }
            // `switch_strategy` fills a new toolpath's stepdown again into and out of a contour.
            if form.editing.is_none() && (strategy == S::Contour) != (now.1 == S::Contour) {
                form.mine.typed.remove(&F::Stepdown);
            }
            // And unticks Cut both ways, which an adaptive has and an open contour has its own of.
            if form.editing.is_none() && F::BothWays.applies(strategy) != F::BothWays.applies(now.1) {
                form.mine.typed.remove(&F::BothWays);
            }
            // It gives a 3D type its own tolerance again too.
            if form.editing.is_none() && now.1.is_3d() && (!strategy.is_3d() || strategy.tolerance() != now.1.tolerance()) {
                form.mine.typed.remove(&F::Tolerance);
            }
            spacing_swapped = F::OptimalLoad.applies(strategy) != F::OptimalLoad.applies(now.1);
        }
        None if form.editing.is_some() => {
            form.mine.typed = Field::ALL.iter().copied().collect();
            return;
        }
        None => {}
    }
    if form.editing.is_none() {
        let own = |f| match usable(doc, saved, f, now.1) {
            Some(Amount::Mm(v)) => Some(v),
            _ => None,
        };
        lift(doc, form, [own(F::Clearance), own(F::Retract)]);
    }
    for &field in Field::ALL {
        // The setup's own clearance to fixtures is typed for this job: a default never undoes it.
        if (matches!(field, F::FixtureClearance | F::FixtureFloor) && form.setup_clearance)
            || field.every()
            || !field.applies(now.1)
            || form.mine.typed.contains(&field)
            || follows_cusp(form, field)
            // Its box was a chamfer's width under another tool: a width typed there is the person's.
            || field == F::SpotEdge && (!form.breaks_edge() || form.hole_chamfer_size != form.chamfer_size_filled)
        {
            continue;
        }
        let own = usable(doc, saved, field, now.1).and_then(|a| held(doc, form, field, &a));
        if let Some(own) = own {
            fill(form, field, own);
        } else if form.mine.filled.remove(&field).is_some_and(|was| was == field.get(form))
            || (spacing_swapped
                && matches!(field, F::Stepover | F::OptimalLoad)
                && table_slot(field).and_then(|i| form.shop_filled.get(i)).is_some_and(Option::is_none))
        {
            // The last type had a default of the person's, this one has none.
            let shop = shop_held(doc, form, field);
            fill_shop(form, field, shop);
        }
    }
}

/// Whether a typed ridge height sets the box's spacing (`cusp_row`).
fn follows_cusp(form: &OperationForm, field: Field) -> bool {
    match field {
        F::Stepover => form.cusp_typed,
        F::Stepdown => form.wall_cusp_typed,
        _ => false,
    }
}

/// `amount` as the box holds it for the form's tool; `None` for a share with no tool to go by.
/// Never past what the tool can do: a stepover as wide as the tool, a stepdown as deep as its
/// flutes, less in 3D Adaptive ([`Tool::hold_stepdown`]).
fn held(doc: &Document, form: &OperationForm, field: Field, amount: &Amount) -> Option<Held> {
    let tool = doc.manufacture.tool(&form.tool);
    let diameter = tool.map(|t| t.diameter).filter(|d| *d > 0.0);
    let most = match field {
        F::Stepover | F::OptimalLoad => diameter,
        F::Stepdown => tool.map(|t| form.within_tool(t, f64::INFINITY)),
        _ => None,
    };
    let length = |mm: f64| Held::Text(length_input::shown(doc, most.map_or(mm, |most| mm.min(most))));
    Some(match amount {
        Amount::Mm(v) => length(*v),
        Amount::OfDiameter(v) => length(v * diameter?),
        Amount::Deg(v) => Held::Text(degrees(*v)),
        Amount::Number(v) => Held::Text(trim_number(*v)),
        Amount::On(on) => Held::On(*on),
        Amount::Choice(word) => match field.measure() {
            Measure::Choice(all) => Held::At(all.iter().position(|w| w == word)?),
            _ => return None,
        },
    })
}

/// Ticks Tip through the bottom on a new drilling with picked holes open below
/// ([`OperationForm::point_clears`]), and takes it off again when they are not, until a person
/// ticks the box or has a default of their own for it.
pub(crate) fn tip_by_holes(doc: &Document, form: &mut OperationForm) {
    if form.strategy == S::Drill && form.tip_by_hole && !(form.editing.is_some() && form.holes_unread()) && form.kept_kind.is_none() && !tip_owned(form) {
        form.tip_through = form.point_clears(doc);
    }
}

/// Whether a person ticked Tip through the bottom, or has a default of their own for it.
pub(crate) fn tip_owned(form: &OperationForm) -> bool {
    form.mine.typed.contains(&F::TipThrough) || form.mine.filled.contains_key(&F::TipThrough)
}

/// The table's slot a box has.
fn table_slot(field: Field) -> Option<usize> {
    let field = match field {
        F::Stepdown => ShopField::Stepdown,
        F::Stepover | F::OptimalLoad => ShopField::Stepover,
        _ => return None,
    };
    ShopField::ALL.iter().position(|f| *f == field)
}

/// Put `value` in the box as the person's own: nothing that fills boxes by itself (the tool, the
/// shop's table, the depth) takes it over.
fn fill(form: &mut OperationForm, field: Field, value: Held) {
    field.put(form, value.clone());
    form.mine.filled.insert(field, value);
    if let Some(slot) = table_slot(field).and_then(|i| form.shop_filled.get_mut(i)) {
        *slot = None;
    }
    match field {
        F::Stepdown => (form.filled.stepdown, form.wall_cusp_typed) = (None, false),
        F::Stepover => form.cusp_typed = false,
        F::BorePitch => form.filled.bore_pitch = None,
        F::BelowLine => form.filled.axial_offset = None,
        F::BreakThrough => form.filled.break_through = None,
        F::LeadRadius => form.filled.lead_radius = None,
        F::RoughPasses => form.filled.rough_passes = None,
        F::WallStock => form.filled.radial_stock = None,
        F::FloorStock => form.filled.axial_stock = None,
        F::SpotEdge => form.chamfer_size_filled.clone_from(&form.hole_chamfer_size),
        _ => {}
    }
}

/// Put the shop's `value` in the box, to follow what drives it again.
fn fill_shop(form: &mut OperationForm, field: Field, value: Held) {
    field.put(form, value.clone());
    let text = match value {
        Held::Text(text) => Some(text),
        _ => None,
    };
    if let Some(slot) = table_slot(field).and_then(|i| form.shop_filled.get_mut(i)) {
        slot.clone_from(&text);
    }
    match field {
        F::Stepdown => (form.filled.stepdown, form.wall_cusp_typed) = (text, false),
        F::Stepover => form.cusp_typed = false,
        F::BorePitch => form.filled.bore_pitch = text,
        F::BelowLine => form.filled.axial_offset = text,
        F::BreakThrough => form.filled.break_through = text,
        F::LeadRadius => form.filled.lead_radius = text,
        F::RoughPasses => form.filled.rough_passes = text,
        F::WallStock => form.filled.radial_stock = text,
        F::FloorStock => form.filled.axial_stock = text,
        F::SpotEdge => form.chamfer_size_filled.clone_from(&form.hole_chamfer_size),
        _ => {}
    }
}

/// Clearance and retract start at the person's own heights above what stands highest (`None`: the shop's):
/// the two boxes move by the difference, unless typed in.
fn lift(doc: &Document, form: &mut OperationForm, own: [Option<f64>; 2]) {
    let before = form.above(doc);
    form.mine.above = own;
    let after = form.above(doc);
    let moved = |text: &str, last: &Option<String>, by: f64| {
        (last.as_deref() == Some(text) && by != 0.0)
            .then(|| length_input::eval(doc, text, ValueKind::Length).ok())
            .flatten()
            .map(|at| length_input::shown(doc, at + by))
    };
    if let Some(text) = moved(&form.clearance, &form.filled.clearance, after.0 - before.0) {
        form.clearance.clone_from(&text);
        form.filled.clearance = Some(text);
    }
    if let Some(text) = moved(&form.retract, &form.filled.retract, after.1 - before.1) {
        form.retract.clone_from(&text);
        form.filled.retract = Some(text);
    }
}

/// What the box would hold with no default of the person's: the built-in value, the shop's, the
/// tool's own or the shop's table's, as a new toolpath with the form's tool and depths opens.
fn shop_held(doc: &Document, form: &OperationForm, field: Field) -> Held {
    started(doc, form, field, [None; 2])
}

/// [`shop_held`], a height with the person's own over what stands highest.
fn shop_or_own_height(doc: &Document, form: &OperationForm, field: Field) -> Held {
    started(doc, form, field, form.mine.above)
}

fn started(doc: &Document, form: &OperationForm, field: Field, above: [Option<f64>; 2]) -> Held {
    let mut plain = plain(doc, form.strategy, form.shop.clone());
    plain.mine.above = above;
    if field.every() {
        let (clearance, retract) = plain.above(doc);
        let above = if field == F::Clearance { clearance } else { retract };
        let at = match form.stands_highest(field == F::Clearance) {
            Some(over) => crate::manufacture_clear_heights::height(over, above),
            None => read_length(doc, form, &form.top).unwrap_or(0.0) + above,
        };
        return Held::Text(length_input::shown(doc, at));
    }
    plain.top.clone_from(&form.top);
    plain.bottom = form.bottom_text().to_string();
    if let Some(tool) = doc.manufacture.tool(&form.tool) {
        plain.take_tool(doc, tool);
    }
    if field == F::TipThrough {
        // The box's own start goes by the holes (`tip_by_holes`).
        return Held::On(form.point_clears(doc));
    }
    if field == F::BreakThrough {
        return Held::Text(form.goes_past(doc).map_or_else(|| form.break_through.clone(), |past| length_input::shown(doc, past)));
    }
    if table_slot(field).is_some() {
        plain.shop_feeds = form.shop_feeds.clone();
        plain.take_shop(doc);
    }
    plain.drive_defaults(doc);
    field.get(&mut plain)
}

/// A new toolpath's form with the shop's values and no tool.
fn plain(doc: &Document, strategy: StrategyChoice, shop: Option<ShopDefaults>) -> OperationForm {
    let none = serde_json::Value::Null;
    OperationForm::new(doc, &none, "", strategy).seeded(doc, &none, shop)
}

/// Whether somebody chose what the box holds: typed in a new toolpath or, in one opened again, other
/// than a new one would start with. A row that does nothing now is hidden, but never with a value
/// like that in it. What a new one starts with is read once, when the shop's table has answered.
pub(crate) fn chosen(doc: &Document, form: &mut OperationForm, field: Field) -> bool {
    if form.editing.is_none() {
        return form.mine.typed.contains(&field);
    }
    let holds = field.get(form);
    if let Some(starts) = form.mine.starts.get(&field) {
        return !starts.contains(&holds);
    }
    if table_slot(field).is_some() && form.shop_feeds.answer().is_none() {
        return false;
    }
    let mut starts = vec![shop_held(doc, form, field)];
    if let Some(own) = form.mine.saved.get(&key(field, form.strategy)).cloned() {
        starts.extend(held(doc, form, field, &own));
    }
    let chosen = !starts.contains(&holds);
    form.mine.starts.insert(field, starts);
    chosen
}

/// The box's value as a default, as it stands; `None` when it doesn't read.
fn as_it_stands(doc: &Document, form: &mut OperationForm, field: Field) -> Option<Amount> {
    let text = match field.get(form) {
        Held::On(on) => return Some(Amount::On(on)),
        Held::At(at) => {
            let Measure::Choice(all) = field.measure() else { return None };
            return all.get(at).map(|w| Amount::Choice((*w).to_string()));
        }
        Held::Text(text) => text,
    };
    Some(match field.measure() {
        Measure::Length { .. } => {
            let mm = read_length(doc, form, &text)?;
            if !field.every() {
                return Some(Amount::Mm(mm));
            }
            // Kept as a height over what it stands over.
            match form.stands_highest(field == F::Clearance) {
                Some(over) => Amount::Mm(mm - over.top),
                None => Amount::Mm(mm - read_length(doc, form, &form.top)?),
            }
        }
        Measure::Angle(..) => Amount::Deg(length_input::eval(doc, &text, ValueKind::Angle).ok()?.to_degrees()),
        _ => Amount::Number(text.trim().trim_end_matches('%').trim().parse().ok()?),
    })
}

/// The value as a share of the form's tool, rounded as the menu shows it.
fn as_a_share(doc: &Document, form: &OperationForm, field: Field, amount: &Amount) -> Option<Amount> {
    let Measure::Length { share, .. } = field.measure() else { return None };
    let Amount::Mm(mm) = amount else { return None };
    let d = doc.manufacture.tool(&form.tool).map(|t| t.diameter).filter(|d| *d > 0.0)?;
    let of = (mm / d * 1000.0).round() / 1000.0;
    // 0 is 0 however it is measured, and a sliver would round to it.
    (share > 0.0 && of > 0.0).then_some(Amount::OfDiameter(of))
}

/// Whether two amounts are the same as shown.
fn same(doc: &Document, field: Field, a: &Amount, b: &Amount) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b) && words(doc, field, a) == words(doc, field, b)
}

const MAKE: &str = "cam_my_make";
const MAKE_SHARE: &str = "cam_my_make_share";
const BACK: &str = "cam_my_back";

/// The menu of a box: its name, what it can make the default, and the way back to the shop's.
fn items(
    doc: &Document,
    heading: &str,
    field: Field,
    now: &[(&str, Option<Amount>)],
    saved: Option<&Amount>,
    shop: Option<&str>,
) -> Vec<ui_kit::Item> {
    let mut items = vec![ui_kit::Item::heading(heading)];
    for (id, amount) in now {
        let item = |label: &str| ui_kit::Item::action(id, label, "star");
        match amount {
            Some(a) => {
                let label = tr!("ui.cam_my_make", value = &words(doc, field, a));
                let why =
                    field.refuses(doc, a).or_else(|| saved.is_some_and(|s| same(doc, field, s, a)).then(|| tr!("ui.cam_my_already").to_string()));
                items.push(item(&label).off_because(why));
            }
            None if *id == MAKE => items.push(item(tr!("ui.cam_my_make_this")).off_because(Some(tr!("ui.cam_my_unread").to_string()))),
            None => {}
        }
    }
    items.push(ui_kit::Item::sep());
    let label = match shop {
        Some(shop) if !shop.trim().is_empty() => tr!("ui.cam_my_back", value = shop).to_string(),
        _ => tr!("ui.cam_my_back_plain").to_string(),
    };
    items.push(ui_kit::Item::action(BACK, &label, "restore"));
    items
}

/// One row of the toolpath form, with the person's defaults in its right-click menu and a dot in a
/// box that opened with one.
pub(crate) fn row<R>(
    doc: &Document,
    ui: &mut egui::Ui,
    form: &mut OperationForm,
    field: Field,
    add: impl FnOnce(&mut egui::Ui, &mut OperationForm) -> R,
) -> R {
    let mut amounts: [(&str, Option<Amount>); 2] = [(MAKE, None), (MAKE_SHARE, None)];
    let menu = if ui_kit::row_menu_wanted(ui.ctx()) {
        let now = as_it_stands(doc, form, field);
        let share = now.as_ref().and_then(|a| as_a_share(doc, form, field, a));
        amounts = [(MAKE, now), (MAKE_SHARE, share)];
        let shop = shop_held(doc, form, field);
        let was = field.get(form);
        let saved = form.mine.saved.get(&key(field, form.strategy)).cloned();
        let heading = if field.every() {
            tr!("ui.cam_my_heading_every", field = field.label()).to_string()
        } else {
            tr!("ui.cam_my_heading", field = field.label(), kind = form.strategy.label()).to_string()
        };
        let shown = match &shop {
            Held::Text(_) if field.every() => {
                let (clearance, retract) = plain(doc, form.strategy, form.shop.clone()).above(doc);
                words(doc, field, &Amount::Mm(if field == F::Clearance { clearance } else { retract }))
            }
            Held::Text(text) => text.clone(),
            Held::On(on) => words(doc, field, &Amount::On(*on)),
            Held::At(at) => field.choices().get(*at).copied().unwrap_or_default().to_string(),
        };
        let mut items = items(doc, &heading, field, &amounts, saved.as_ref(), Some(&shown));
        // The heights are kept as heights over the top: which of the two is out of order is said.
        if field.every()
            && let Some(why) = out_of_order(doc, form)
            && let Some(make) = items.iter_mut().find(|i| i.id == MAKE && i.enabled)
        {
            *make = make.clone().off_because(Some(why));
        }
        if let Some(back) = items.last_mut() {
            back.enabled = saved.is_some() || was != shop;
        }
        items
    } else {
        Vec::new()
    };
    let before = field.get(form);
    let id = ui.scope_id().with(("cam_my_default", field.word()));
    let goes_by = crate::manufacture_auto::goes_by(form, field);
    let drawn = ui_kit::with_row_menu(ui, id, menu, |ui| ui_kit::with_following(ui, goes_by, |ui| add(ui, form)));
    let after = field.get(form);
    if before != after {
        form.mine.typed.insert(field);
        form.mine.filled.remove(&field);
    }
    let own = match field {
        F::Clearance => form.mine.above[0].is_some() && form.filled.clearance.as_ref() == Some(&form.clearance),
        F::Retract => form.mine.above[1].is_some() && form.filled.retract.as_ref() == Some(&form.retract),
        _ => form.mine.filled.get(&field) == Some(&after),
    };
    if own {
        dot(ui, id, field, drawn.rect, drawn.text_box);
    }
    if let Some(ask) = reset::buttons(doc, ui, form, field, drawn.text_box) {
        form.mine.asked.push((field, ask));
    }
    if let Some(picked) = &drawn.picked {
        let ask = match amounts.into_iter().find(|(id, _)| *id == picked.id) {
            Some((_, Some(amount))) => Some(Ask::Make(amount)),
            _ => (picked.id == BACK).then_some(Ask::Back),
        };
        form.mine.asked.extend(ask.map(|a| (field, a)));
    }
    drawn.inner
}

/// Why the two heights can't be defaults together: a clearance under the retract.
fn out_of_order(doc: &Document, form: &OperationForm) -> Option<String> {
    let clearance = read_length(doc, form, &form.clearance)?;
    let retract = read_length(doc, form, &form.retract)?;
    (clearance < retract - 1e-9).then(|| tr!("ui.cam_my_heights_order").to_string())
}

/// The mark of a box that holds a default of the person's, with its explanation.
fn dot(ui: &egui::Ui, id: egui::Id, field: Field, row: egui::Rect, text_box: Option<egui::Rect>) {
    let t = solidcraft_theme::Tokens::get();
    // Clear of a list's arrow.
    let right = text_box.unwrap_or(row).right() - if matches!(field.measure(), Measure::Choice(_)) { t.space_24 } else { t.space_8 };
    let at = egui::pos2(right, text_box.unwrap_or(row).center().y);
    ui.painter().circle_filled(at, t.space_3, t.form_primary);
    let over = egui::Rect::from_center_size(at, egui::Vec2::splat(t.space_12));
    crate::scenario::publish_target(&format!("cam:my-default:{}", field.word()), over);
    ui.interact(over, id.with("dot"), egui::Sense::hover()).backing_on_hover_text(tr!("ui.cam_my_dot"));
}

/// A height put back in its box follows the part's top again.
fn follow_height(form: &mut OperationForm, field: Field) {
    match field {
        F::Clearance => form.filled.clearance = Some(form.clearance.clone()),
        F::Retract => form.filled.retract = Some(form.retract.clone()),
        _ => {}
    }
}

/// Do what the right-clicks asked for: keep or drop the default, and the box with it.
pub(crate) fn act(doc: &Document, form: &mut OperationForm, saved: &mut Saved) {
    for (field, ask) in std::mem::take(&mut form.mine.asked) {
        // Its own default or the shop's: over what stands highest again, not from the list.
        match field {
            F::Clearance => form.heights_from.forget(Height::Clearance),
            F::Retract => form.heights_from.forget(Height::Retract),
            _ => {}
        }
        let at = key(field, form.strategy);
        form.mine.typed.remove(&field);
        match ask {
            Ask::Make(amount) => {
                if field.refuses(doc, &amount).is_some() {
                    continue;
                }
                if field.every()
                    && let Amount::Mm(v) = amount
                {
                    let [clearance, retract] = &mut form.mine.above;
                    if field == F::Clearance {
                        *clearance = Some(v);
                        form.filled.clearance = Some(form.clearance.clone());
                    } else {
                        *retract = Some(v);
                        form.filled.retract = Some(form.retract.clone());
                    }
                } else {
                    let now = field.get(form);
                    fill(form, field, now);
                }
                saved.insert(at, amount);
            }
            Ask::Zero => {
                if let Some(zero) = reset::zero(doc, form, field) {
                    field.put(form, zero);
                    form.mine.filled.remove(&field);
                    form.mine.typed.insert(field);
                }
            }
            Ask::Reset => {
                let to = reset::default_held(doc, form, field);
                match usable(doc, saved, field, form.strategy) {
                    Some(_) if !field.every() => fill(form, field, to),
                    _ => {
                        form.mine.filled.remove(&field);
                        fill_shop(form, field, to);
                    }
                }
                follow_height(form, field);
            }
            Ask::Back => {
                saved.remove(&at);
                shops_own(doc, form, field);
            }
        }
        form.mine.saved.clone_from(saved);
    }
}

/// Puts back what the box holds with no default of the person's.
pub(crate) fn shops_own(doc: &Document, form: &mut OperationForm, field: Field) {
    let shop = shop_held(doc, form, field);
    form.mine.typed.remove(&field);
    form.mine.filled.remove(&field);
    let [clearance, retract] = &mut form.mine.above;
    match field {
        F::Clearance => *clearance = None,
        F::Retract => *retract = None,
        _ => {}
    }
    fill_shop(form, field, shop);
    follow_height(form, field);
}

/// The shop's starting values with the person's own over them, for a setup form.
pub(crate) fn over_shop(doc: &Document, shop: Option<ShopDefaults>, saved: &Saved) -> Option<ShopDefaults> {
    let own = |f| match usable(doc, saved, f, S::Face) {
        Some(Amount::Mm(v)) => Some(v),
        _ => None,
    };
    let (tenon, round, parallels) = (own(F::TenonHeight), own(F::StockRoundTo), own(F::ParallelsHeight));
    if tenon.is_none() && round.is_none() && parallels.is_none() {
        return shop;
    }
    let mut d = shop.unwrap_or_default();
    d.tenon_height = tenon.unwrap_or(d.tenon_height);
    d.stock_round_to = round.unwrap_or(d.stock_round_to);
    d.parallels_height = parallels.unwrap_or(d.parallels_height);
    Some(d)
}

/// The shop's value of a setup box, mm.
fn setup_shop(field: Field, shop: Option<&ShopDefaults>) -> f64 {
    let built_in = ShopDefaults::default();
    let d = shop.unwrap_or(&built_in);
    match field {
        F::TenonHeight => d.tenon_height,
        F::StockRoundTo => d.stock_round_to,
        F::ParallelsHeight => d.parallels_height,
        _ => 0.0,
    }
}

/// One row of the setup form, with the person's defaults in its right-click menu. What was asked,
/// for [`setup_act`]; "back" has put the shop's value in the box already.
pub(crate) fn setup_row(
    doc: &Document,
    saved: &Saved,
    shop: Option<&ShopDefaults>,
    ui: &mut egui::Ui,
    field: Field,
    text: &mut String,
    add: impl FnOnce(&mut egui::Ui, &mut String),
) -> Option<Ask> {
    let read = |text: &str| length_input::eval(doc, text, ValueKind::Length).ok().filter(|v| v.is_finite());
    let kept = saved.get(&key(field, S::Face)).cloned();
    // Blank is none.
    let shop = Some(setup_shop(field, shop)).filter(|mm| *mm > 0.0).map(|mm| length_input::shown(doc, mm)).unwrap_or_default();
    let now = if text.trim().is_empty() { Some(0.0) } else { read(text) }.map(Amount::Mm);
    let amounts = [(MAKE, now.clone())];
    let menu = if ui_kit::row_menu_wanted(ui.ctx()) {
        let heading = tr!("ui.cam_my_heading_setup", field = field.label());
        let mut items = items(doc, &heading, field, &amounts, kept.as_ref(), Some(&shop));
        if let Some(back) = items.last_mut() {
            back.enabled = kept.is_some() || text.trim() != shop;
        }
        items
    } else {
        Vec::new()
    };
    let id = ui.scope_id().with(("cam_my_default", field.word()));
    let drawn = ui_kit::with_row_menu(ui, id, menu, |ui| add(ui, text));
    if let (Some(kept), Some(now)) = (&kept, read(text).map(Amount::Mm))
        && same(doc, field, kept, &now)
    {
        dot(ui, id, field, drawn.rect, drawn.text_box);
    }
    let picked = drawn.picked?;
    if picked.id == BACK {
        *text = shop;
        return Some(Ask::Back);
    }
    now.filter(|_| picked.id == MAKE).map(Ask::Make)
}

/// Keep or drop a setup box's default.
pub(crate) fn setup_act(doc: &Document, saved: &mut Saved, field: Field, ask: Ask) {
    match ask {
        Ask::Make(amount) if field.refuses(doc, &amount).is_none() => {
            saved.insert(key(field, S::Face), amount);
        }
        Ask::Make(_) | Ask::Reset | Ask::Zero => {}
        Ask::Back => {
            saved.remove(&key(field, S::Face));
        }
    }
}

/// The shop's value of a kept default, in words, for the Preferences list: a length that grows
/// with the tool is said as a share of its diameter. Empty when it goes by something else (a
/// contour's one full-depth pass).
pub(crate) fn shop_words(doc: &Document, group: Group, field: Field, shop: Option<&ShopDefaults>) -> String {
    let strategy = match group {
        Group::Type(s) => s,
        Group::Every => S::Pocket,
        Group::Setup => return words(doc, field, &Amount::Mm(setup_shop(field, shop))),
    };
    // Roughing's stock to leave is rounded and capped: its rule is said, not one tool's amount.
    if matches!(field, F::WallStock | F::FloorStock) && strategy.roughs() {
        return words(doc, field, &Amount::OfDiameter(solidcraft_engine::doc::manufacture::model::ROUGH_LEAVES_OF_DIAMETER));
    }
    let mut form = plain(doc, strategy, shop.cloned());
    if field.every() {
        let (clearance, retract) = form.above(doc);
        return words(doc, field, &Amount::Mm(if field == F::Clearance { clearance } else { retract }));
    }
    if let (Measure::Length { share, .. }, Some(small), Some(big)) = (field.measure(), sample_tool(10.0), sample_tool(20.0))
        && share > 0.0
    {
        let mut at = |tool: &solidcraft_engine::doc::manufacture::model::Tool| {
            form.take_tool(doc, tool);
            match field.get(&mut form) {
                Held::Text(text) if text.trim().is_empty() => None,
                Held::Text(text) => length_input::eval(doc, &text, ValueKind::Length).ok(),
                _ => None,
            }
        };
        if let (Some(a), Some(b)) = (at(&small), at(&big))
            && (b - a).abs() > 1e-6
        {
            return words(doc, field, &Amount::OfDiameter(b / 20.0));
        }
        if field == F::BorePitch {
            return words(doc, field, &Amount::OfDiameter(crate::manufacture_operation_form::BORE_PITCH_SHARE));
        }
    }
    match field.get(&mut form) {
        Held::Text(text) => text,
        Held::On(on) => words(doc, field, &Amount::On(on)),
        Held::At(at) => field.choices().get(at).copied().unwrap_or_default().to_string(),
    }
}

/// A plain end mill `diameter` mm across, to see which starting values follow the tool.
fn sample_tool(diameter: f64) -> Option<solidcraft_engine::doc::manufacture::model::Tool> {
    serde_json::from_value(serde_json::json!({
        "id": "sample", "number": 1, "length_offset": 1, "diameter_offset": 1, "kind": "flat_end_mill",
        "description": "", "vendor": null, "product_id": null, "diameter": diameter, "corner_radius": 0.0,
        "tip_angle": null, "flute_length": diameter * 3.0, "shoulder_length": diameter * 3.0,
        "body_length": diameter * 4.0, "overall_length": diameter * 6.0, "shaft_diameter": diameter,
        "flutes": 3, "thread_pitch": null, "material": "carbide", "coolant": "flood", "holder": null, "presets": []
    }))
    .ok()
}

/// Whether a default is a tick, and whether it is a list: the Preferences list draws those as such.
pub(crate) fn tick_or_list(field: Field) -> (bool, bool) {
    (field.measure() == Measure::Tick, matches!(field.measure(), Measure::Choice(_)))
}

/// A list's row for a kept choice, and the choice for a row.
pub(crate) fn choice_at(field: Field, amount: &Amount) -> usize {
    match (field.measure(), amount) {
        (Measure::Choice(all), Amount::Choice(word)) => all.iter().position(|w| w == word).unwrap_or(0),
        _ => 0,
    }
}

pub(crate) fn choice_of(field: Field, at: usize) -> Option<Amount> {
    match field.measure() {
        Measure::Choice(all) => all.get(at).map(|w| Amount::Choice((*w).to_string())),
        _ => None,
    }
}

/// The kept defaults this version knows and can use, in the order the Preferences list shows
/// them: each toolpath type, every toolpath, new setups.
pub(crate) fn listed(doc: &Document, saved: &Saved) -> Vec<(Group, Vec<(Field, String)>)> {
    let mut groups: Vec<(Group, Vec<(Field, String)>)> = S::ALL.iter().map(|s| (Group::Type(*s), Vec::new())).collect();
    groups.push((Group::Every, Vec::new()));
    groups.push((Group::Setup, Vec::new()));
    for (key, amount) in saved {
        if let Some((group, field)) = of_key(key)
            && field.refuses(doc, amount).is_none()
            && let Some((_, rows)) = groups.iter_mut().find(|(g, _)| *g == group)
        {
            rows.push((field, key.clone()));
        }
    }
    for (_, rows) in &mut groups {
        rows.sort();
    }
    groups.retain(|(_, rows)| !rows.is_empty());
    groups
}

#[path = "manufacture_box_reset.rs"]
mod reset;
#[cfg(test)]
#[path = "manufacture_my_defaults_tests.rs"]
mod tests;
