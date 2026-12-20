//! The values an operation starts with where the programmer has typed nothing, worked out from the
//! tool or the pitch (George, 2026-12-17: "every parameter should have default values, driven by
//! something that makes sense. Nothing should default to be blank"). The operation form shows
//! these numbers and the strategies cut with the same ones, so what is shown is what is cut.

use crate::tool::Tool;

/// A bore's (helical) pitch: this share of the tool's diameter a turn.
pub const BORE_PITCH_SHARE: f64 = 0.1;

/// Thread depth for a 60° profile, per unit of pitch: internal 5/8 H, H = 0.866 p.
pub const INTERNAL_DEPTH_PER_PITCH: f64 = 0.5413;

/// Thread depth for a 60° profile, per unit of pitch: external 17/24 H, H = 0.866 p.
pub const EXTERNAL_DEPTH_PER_PITCH: f64 = 0.6134;

/// A peck's depth: this share of the drill's diameter (one diameter a peck, the common start).
pub const PECK_SHARE: f64 = 1.0;

/// A bore's pitch (mm a turn) for a tool of diameter `tool_diameter` (mm).
pub fn bore_pitch(tool_diameter: f64) -> f64 {
    BORE_PITCH_SHARE * tool_diameter
}

/// A thread's depth (mm, radial) for `pitch` (mm), inside a hole or on a boss.
pub fn thread_depth(pitch: f64, internal: bool) -> f64 {
    if internal { INTERNAL_DEPTH_PER_PITCH * pitch } else { EXTERNAL_DEPTH_PER_PITCH * pitch }
}

/// Teeth a thread mill steps by between orbits: every tooth it has (one when the tool doesn't say).
pub fn teeth_per_step(tool: &Tool) -> u32 {
    tool.thread_teeth.filter(|&n| n > 0).unwrap_or(1)
}

/// A thread mill's pitch (mm): the tool's own when it says, else `None` (the thread picked, or
/// the hole, gives it).
pub fn thread_pitch(tool: &Tool) -> Option<f64> {
    tool.thread_pitch.filter(|p| p.is_finite() && *p > 0.0)
}

/// A drilling peck (mm) for `tool`: [`PECK_SHARE`] of its diameter.
pub fn peck(tool: &Tool) -> f64 {
    PECK_SHARE * tool.diameter
}

/// A full-depth stepdown (mm): the whole cut from `top` to `bottom` in one pass, what a new 2D
/// contour takes when its tool's preset gives no stepdown (George, 2026-12-07).
pub fn full_depth(top: f64, bottom: f64) -> f64 {
    (top - bottom).max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_follow_the_tool_and_the_pitch() {
        assert!((bore_pitch(10.0) - 1.0).abs() < 1e-12);
        assert!((thread_depth(1.5, true) - 0.81195).abs() < 1e-9);
        assert!((thread_depth(1.5, false) - 0.9201).abs() < 1e-9);
        assert_eq!(full_depth(0.0, -12.5), 12.5);
        assert_eq!(full_depth(-3.0, 0.0), 0.0);
    }
}
