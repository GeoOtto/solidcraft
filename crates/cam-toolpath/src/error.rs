//! Why a toolpath was not made. Every failure is a value; no strategy panics on hostile input.

/// A strategy's refusal.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum ToolpathError {
    /// A parameter that is not finite or out of its range.
    #[error("the {name} {value} is not usable")]
    Parameter { name: &'static str, value: f64 },
    /// The operation names a tool preset the tool does not have.
    #[error("tool {tool} has no preset {preset}")]
    NoPreset { tool: String, preset: usize },
    /// The strategy is not built yet.
    #[error("{0} is not supported yet")]
    Unsupported(&'static str),
    /// The geometry has a free-form segment (a spline or conic); 2.5D strategies take lines and
    /// circular arcs.
    #[error("the geometry has a free-form curve; 2.5D toolpaths take lines and arcs")]
    FreeForm,
    /// A tapered tool: the 2.5D strategies model straight tools only.
    #[error("tool {number} ({tool}) is tapered; 2.5D toolpaths take straight tools only")]
    TaperedTool { tool: String, number: u32 },
    /// The operation has nothing to cut on.
    #[error("there is no geometry to cut")]
    NoGeometry,
    /// The tool does not fit anywhere in the region.
    #[error("the tool does not fit in the region")]
    ToolDoesNotFit,
    /// A hole or notch near `(x, y)` is narrower than `needs` (mm), the room the tool centre needs
    /// there; its edge would be left uncut.
    #[error("a hole or notch near ({x:.3}, {y:.3}) is narrower than the {needs:.3} mm the tool needs; its edge would be left uncut")]
    TooNarrow { x: f64, y: f64, needs: f64 },
    /// No room near `(x, y)` (a point of that piece of the tool-centre region) for an entry
    /// helix: the piece would need a helix of `helix_diameter` (mm, the hole the helix cuts) to fit.
    #[error("no room near ({x:.3}, {y:.3}) for an entry helix; the piece needs room for a {helix_diameter:.3} mm helix")]
    NoEntry { x: f64, y: f64, helix_diameter: f64 },
    /// The 2D adaptive fronts stopped short of the wall near `(x, y)`: floor there would be left
    /// uncut, so the toolpath is refused rather than made.
    #[error("the clearing fronts stopped short of the wall near ({x:.3}, {y:.3}); floor there would be left uncut")]
    Unreached { x: f64, y: f64 },
    /// Thread milling with a tool that is not a thread mill.
    #[error("tool {number} ({tool}) is not a thread mill")]
    NotAThreadMill { tool: String, number: u32 },
    /// A multi-tooth thread mill whose tooth spacing is not the thread's pitch (0 when the tool
    /// gives none): it would cut a wrong thread.
    #[error("tool {number} ({tool}) has teeth {tooth_pitch} mm apart; the thread's pitch is {pitch} mm")]
    ToothPitch { tool: String, number: u32, tooth_pitch: f64, pitch: f64 },
    /// A thread mill whose profile angle is not 60° when the thread depth is left to the 60°
    /// default: it would cut a wrong thread. Give the depth to use it anyway.
    #[error("tool {number} ({tool}) has a {degrees}° profile; the default thread depth is for 60°: give the depth")]
    ProfileAngle { tool: String, number: u32, degrees: f64 },
    /// More depth levels, rings or rows than [`crate::MAX_LEVELS`].
    #[error("the toolpath would make too many passes")]
    TooManyPasses,
    /// Stopped on request ([`crate::Stop`]).
    #[error("stopped")]
    Cancelled,
    /// The kernel refused a region operation.
    #[error("the kernel refused a region operation: {0}")]
    Kernel(String),
    /// A probing operation's picks do not make the cycle it asks for, or a cycle could not be
    /// laid out ([`crate::probe`]).
    #[error("probing: {0}")]
    Probe(String),
    /// The material left by the operations before could not be read ([`crate::remaining`]).
    #[error("the material left by the toolpaths before could not be read: {0}")]
    Remaining(String),
    /// The setup's fixtures could not be read ([`crate::fixtures`]).
    #[error("the setup's fixtures could not be read: {0}")]
    Fixtures(String),
}

impl ToolpathError {
    pub(crate) fn kernel(e: impl std::fmt::Display) -> ToolpathError {
        ToolpathError::Kernel(e.to_string())
    }

    /// Whether it comes from one place of the work rather than from a setting: the rest can still be
    /// cut.
    pub(crate) fn at_one_spot(&self) -> bool {
        match self {
            ToolpathError::Kernel(_) => true,
            ToolpathError::Parameter { name, .. } => {
                matches!(
                    *name,
                    "direction of travel" | "tool centre" | "radius looked round" | "line coordinate" | "arc" | "offset distance" | "band radius"
                )
            }
            _ => false,
        }
    }
}
