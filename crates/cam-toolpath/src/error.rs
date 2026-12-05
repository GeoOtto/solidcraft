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
    /// The operation has nothing to cut on.
    #[error("there is no geometry to cut")]
    NoGeometry,
    /// The tool does not fit anywhere in the region.
    #[error("the tool does not fit in the region")]
    ToolDoesNotFit,
    /// More depth levels, rings or rows than [`crate::MAX_LEVELS`].
    #[error("the operation would make too many passes")]
    TooManyPasses,
    /// Stopped on request ([`crate::Stop`]).
    #[error("stopped")]
    Cancelled,
    /// The kernel refused a region operation.
    #[error("the kernel refused a region operation: {0}")]
    Kernel(String),
}

impl ToolpathError {
    pub(crate) fn kernel(e: impl std::fmt::Display) -> ToolpathError {
        ToolpathError::Kernel(e.to_string())
    }
}
