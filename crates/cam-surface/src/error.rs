//! Why nothing was made. Every failure is a value; nothing here panics on hostile input.

/// A refusal from this crate.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SurfaceError {
    /// A value that is not finite or is out of its range.
    #[error("the {name} {value} is not usable")]
    Parameter { name: &'static str, value: f64 },
    /// A tool this crate cannot model for 3D milling, with the reason.
    #[error("tool {number} ({tool}) can't be used for 3D milling: {why}")]
    Tool { tool: String, number: u32, why: &'static str },
    /// A face of the part that can be neither read nor bounded (index over the bodies read, in
    /// order): the tool could not be kept out of it, so nothing is made.
    #[error("face {face} of the part can't be read or bounded for 3D milling")]
    Face { face: usize },
    /// Stopped on request ([`crate::Stop`]).
    #[error("stopped")]
    Cancelled,
}
