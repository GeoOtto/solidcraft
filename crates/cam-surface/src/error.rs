//! Why nothing was made. Every failure is a value; nothing here panics on hostile input.

/// A refusal from this crate.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum SurfaceError {
    /// A value that is not finite or is out of its range.
    #[error("{}", unusable(name, *value))]
    Parameter { name: &'static str, value: f64 },
    /// A tool this crate cannot model for 3D milling, with the reason.
    #[error("tool {number} ({tool}) can't be used for 3D milling: {why}")]
    Tool { tool: String, number: u32, why: &'static str },
    /// A face of the part that can be neither read nor bounded (index over the bodies read, in
    /// order): the tool could not be kept out of it, so nothing is made.
    #[error("face {face} of the part can't be read or bounded for 3D milling")]
    Face { face: usize },
    /// The last check on a finished toolpath found a move it could not prove: into a surface (an
    /// avoided one included, with its clearance) or a cutting move outside the boundary. Nothing
    /// is handed on; this is a fault in the strategy, never a toolpath to run.
    #[error("the toolpath failed its last check at ({x:.3}, {y:.3}, {z:.3}): {why}")]
    Unsafe { x: f64, y: f64, z: f64, why: &'static str },
    /// Blend's start or end curve runs along no edge of the picked faces.
    #[error("Blend's {which} curve is not on the picked faces: pick edges of those faces")]
    Curve { which: &'static str },
    /// An edge is picked for both of Blend's curves, so there is nothing between them there.
    #[error("the same edge is picked for Blend's start and end curves: pick a different edge for one of them")]
    SameCurve,
    /// Stopped on request ([`crate::Stop`]).
    #[error("stopped")]
    Cancelled,
}

/// A value that can't be used, in words: a length in inches (George reads these in the panel).
fn unusable(name: &str, value: f64) -> String {
    let length = !["slope", "frame", "facet count", "region"].iter().any(|n| name.starts_with(n));
    if length && value.is_finite() {
        format!("the {name} of {:.4} in can't be used", value / 25.4)
    } else {
        format!("the {name} can't be used ({value})")
    }
}

#[cfg(test)]
mod tests {
    use super::unusable;

    #[test]
    fn only_a_length_is_told_in_inches() {
        assert_eq!(unusable("stepdown", 25.4), "the stepdown of 1.0000 in can't be used");
        assert_eq!(unusable("frame Z axis", 0.5), "the frame Z axis can't be used (0.5)");
        assert_eq!(unusable("frame axes (not square)", 0.5), "the frame axes (not square) can't be used (0.5)");
    }
}
