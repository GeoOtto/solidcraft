//! Choices a programmer makes when posting a program (the post's options), and the defaults a
//! machine carries for them ([`crate::Machine::post_defaults`]). None changes what a toolpath cuts.
//! The posts that read them live in `solidcraft-cam-post`.

use serde::{Deserialize, Serialize};

/// Output units. The model is millimetres; the program may be either.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Units {
    /// G20; the shop's default.
    #[default]
    Inch,
    /// G21.
    Millimetre,
}

/// The control's contour smoothing (Haas G187): a level for roughing and one for finishing,
/// chosen per toolpath section by `MoveKind::Section { finishing }`. Not the same as
/// [`crate::Smoothing`] where that exists, which smooths the toolpath itself.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ControlSmoothing {
    /// G187 P level (1 rough, 2 medium, 3 finish on Haas) for sections not marked finishing.
    pub rough: u8,
    /// G187 P level for finishing sections.
    pub finish: u8,
    /// Optional corner tolerance (G187 E), mm.
    #[serde(default)]
    pub tolerance: Option<f64>,
}

/// Choices a programmer makes per program; none changes what the toolpath cuts. A field missing
/// from a saved file takes its default, which posts what the post wrote before the field existed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PostOptions {
    pub units: Units,
    /// Block numbers: `Some(step)` writes `N` words counting up by `step`.
    pub sequence_numbers: Option<u32>,
    /// Contour smoothing; `None` leaves the control's setting alone.
    pub smoothing: Option<ControlSmoothing>,
    /// After a tool change, call the next tool to the ready position (`T<n>` on its own).
    pub prestage_next_tool: bool,
    /// At the end, bring the table to the front (`G53 Y0.`) for unloading.
    pub park_table_forward: bool,
    /// Split arcs so no block turns through more than this many radians; `None` posts a whole
    /// arc (a full circle included) in one block, which the Haas control takes.
    pub max_arc_sweep: Option<f64>,
    /// Chord tolerance, mm, for arcs the control cannot take as G02/G03 (not in the XY, ZX or
    /// YZ plane, or in a simultaneous 5-axis toolpath), which are posted as short lines.
    pub chord_tolerance: f64,
    /// An optional stop (Haas `M01`: stops only while the operator has Optional Stop on) before
    /// every tool change but the first, so each tool can be checked before it cuts.
    pub optional_stop: bool,
    /// Before a tool change, and before the table turns to or from a tilted plane, move X to the
    /// machine's `tool_change_position` (machine coordinates) so the spindle is clear of the
    /// table, where the machine gives one. On by default; off saves the travel when the
    /// programmer knows the part and fixture clear without it. Read by the Mazak post
    /// (`G00 G53 X..`, after Z is home); the Haas post does not make this move and ignores it.
    pub clearance_park: bool,
}

impl Default for PostOptions {
    fn default() -> Self {
        Self {
            units: Units::Inch,
            sequence_numbers: None,
            smoothing: None,
            prestage_next_tool: true,
            park_table_forward: false,
            max_arc_sweep: None,
            chord_tolerance: 0.002,
            optional_stop: false,
            clearance_park: true,
        }
    }
}

/// The largest block number step: `N` words stay within five digits from the first block.
pub const MAX_SEQUENCE_STEP: u32 = 1000;
/// The loosest chord tolerance a post takes for arcs it writes as lines, mm.
pub const MAX_CHORD_TOLERANCE: f64 = 1.0;

impl PostOptions {
    /// Refuses options no post can honour, naming the field: a post never replaces or drops a bad
    /// value quietly. Options come from saved files and machine definitions, so this runs before
    /// every post and wherever a machine is taken in.
    /// - `sequence_numbers`: a step of 1 to [`MAX_SEQUENCE_STEP`] (0 would number every block N0).
    /// - `smoothing`: Haas G187 has levels P1 (rough) to P3 (finish) only; a corner tolerance
    ///   (G187 E) above 0 and finite.
    /// - `max_arc_sweep`: above 0 and at most a full turn (2 pi radians).
    /// - `chord_tolerance`: above 0 and at most [`MAX_CHORD_TOLERANCE`] mm.
    pub fn check(&self) -> Result<(), String> {
        if let Some(step) = self.sequence_numbers
            && !(1..=MAX_SEQUENCE_STEP).contains(&step)
        {
            return Err(format!("`sequence_numbers` step must be 1 to {MAX_SEQUENCE_STEP}, not {step}"));
        }
        if let Some(s) = &self.smoothing {
            for (name, level) in [("smoothing.rough", s.rough), ("smoothing.finish", s.finish)] {
                if !(1..=3).contains(&level) {
                    return Err(format!("`{name}` must be a G187 level 1 to 3, not {level}"));
                }
            }
            if let Some(t) = s.tolerance
                && !(t.is_finite() && t > 0.0)
            {
                return Err(format!("`smoothing.tolerance` must be a length above 0, not {t}"));
            }
        }
        if let Some(a) = self.max_arc_sweep
            && !(a.is_finite() && a > 0.0 && a <= std::f64::consts::TAU)
        {
            return Err(format!("`max_arc_sweep` must be above 0 and at most one turn (2 pi radians), not {a}"));
        }
        let c = self.chord_tolerance;
        if !(c.is_finite() && c > 0.0 && c <= MAX_CHORD_TOLERANCE) {
            return Err(format!("`chord_tolerance` must be above 0 and at most {MAX_CHORD_TOLERANCE} mm, not {c}"));
        }
        Ok(())
    }
}
