//! Pass spacing from a scallop (cusp) height: how far apart passes may run over a surface so the
//! ridge a round-ended tool leaves between them is no taller than asked.
//!
//! Two neighbouring placements of a tool whose end is a ball (or a bull nose's corner) of radius
//! `rho`, a distance `s` apart along a flat surface, leave a ridge of height `h` where
//! `(s/2)² = rho² - (rho - h)²`, so `s = 2 sqrt(2 rho h - h²)`. On a surface sloped `theta` from
//! flat, contours `dz` apart in height lie `dz / sin(theta)` apart along it, and passes `dx` apart
//! measured flat lie `dx / cos(theta)` apart. A steep part is steeper than the split slope and a
//! shallow part less steep, so `dz = s sin(slope)` and `dx = s cos(slope)` keep every pass on its
//! own part at most `s` apart along the surface (steep-and-shallow plan, Vera's plan check).
//! A flat end mill has no round end, so no spacing gives a scallop height: none is given.

use solidcraft_cam_model::{Tool, ToolKind};

/// The surface spacing that leaves a ridge `cusp` high under a round end of radius `rho` (mm);
/// `None` for no round end or values that are not usable. A cusp at least `rho` takes the
/// spacing of the whole end, `2 rho`.
pub fn spacing(rho: f64, cusp: f64) -> Option<f64> {
    if !(rho.is_finite() && rho > 0.0 && cusp.is_finite() && cusp > 0.0) {
        return None;
    }
    let h = cusp.min(rho);
    let s = 2.0 * (2.0 * rho * h - h * h).max(0.0).sqrt();
    (s.is_finite() && s > 0.0).then_some(s)
}

/// The ridge height that passes `s` apart along a surface leave under a round end of radius
/// `rho` (mm), the inverse of [`spacing`]: `h = rho - sqrt(rho² - (s/2)²)`. Passes at least the
/// end's width apart leave the whole radius. `None` for values that are not usable. Forms show
/// it beside a 3D finishing stepover and turn a typed height back into a stepover with
/// [`spacing`].
pub fn height(rho: f64, s: f64) -> Option<f64> {
    if !(rho.is_finite() && rho > 0.0 && s.is_finite() && s > 0.0) {
        return None;
    }
    let half = (s / 2.0).min(rho);
    let h = rho - (rho * rho - half * half).max(0.0).sqrt();
    h.is_finite().then_some(h)
}

/// The radius of `tool`'s round end, grown by `stock` (the stock to leave moves the surface the
/// end rides on, as a ball of that radius would): the ball's radius for a ball end mill, the
/// corner's for a bull nose. `None` for a flat end mill, a square corner, or an end that the
/// stock shrinks to nothing.
pub fn round_end(tool: &Tool, stock: f64) -> Option<f64> {
    let corner = match tool.kind {
        ToolKind::BallEndMill => tool.diameter / 2.0,
        ToolKind::BullNoseEndMill => tool.corner_radius,
        _ => return None,
    };
    let rho = corner + if stock.is_finite() { stock } else { 0.0 };
    (corner.is_finite() && corner > 0.0 && rho.is_finite() && rho > 0.0).then_some(rho)
}

/// Passes spaced for a scallop height (mm).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Steps {
    /// The steep part's stepdown.
    pub stepdown: f64,
    /// The shallow part's stepover, measured flat.
    pub stepover: f64,
    /// The asked height was at least the round end's radius, where no spacing leaves exactly
    /// that ridge: the spacing is capped at the end's width, `2 rho` (Verify Vera on #141), and
    /// the toolpath should say so.
    pub capped: bool,
}

/// The steep part's stepdown and the shallow part's stepover that leave at most `cusp` between
/// passes, split at `slope` (radians from flat); `None` when the tool has no round end.
pub fn steep_shallow_steps(tool: &Tool, stock: f64, cusp: f64, slope: f64) -> Option<Steps> {
    let rho = round_end(tool, stock)?;
    let s = spacing(rho, cusp)?;
    if !(slope.is_finite() && slope > 0.0 && slope < std::f64::consts::FRAC_PI_2) {
        return None;
    }
    let (sin, cos) = slope.sin_cos();
    Some(Steps { stepdown: s * sin, stepover: s * cos, capped: cusp >= rho })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_height_from_a_spacing_turns_back_into_that_spacing() {
        for (rho, h) in [(3.175, 0.0025), (1.5875, 0.01), (6.35, 0.1)] {
            let s = spacing(rho, h).unwrap_or(0.0);
            let back = height(rho, s).unwrap_or(-1.0);
            assert!((back - h).abs() < 1e-9, "{rho} {h} -> {s} -> {back}");
        }
        assert_eq!(height(2.0, 10.0), Some(2.0));
        assert_eq!(height(0.0, 1.0), None);
    }

    #[test]
    fn a_ball_leaves_the_asked_ridge_at_the_spacing() {
        // rho 5, h 0.01: s = 2 sqrt(0.1 - 0.0001) = 0.63213...
        let s = spacing(5.0, 0.01).unwrap();
        assert!((s - 2.0 * (0.0999f64).sqrt()).abs() < 1e-12);
        // Back: the ridge between two circles of radius 5, s apart, is 5 - sqrt(25 - (s/2)²).
        assert!((5.0 - (25.0 - (s / 2.0).powi(2)).sqrt() - 0.01).abs() < 1e-12);
        assert_eq!(spacing(5.0, 9.0), Some(10.0), "a ridge taller than the end: the whole end");
        assert_eq!(spacing(0.0, 0.01), None);
        assert_eq!(spacing(5.0, f64::NAN), None);
    }

    fn tool(kind: &str, diameter: f64, corner: f64) -> Tool {
        let json = format!(
            r#"{{"id":"T1","number":1,"length_offset":1,"diameter_offset":1,"kind":"{kind}","description":"",
            "vendor":null,"product_id":null,"diameter":{diameter},"corner_radius":{corner},"tip_angle":null,
            "flute_length":20.0,"shoulder_length":20.0,"body_length":30.0,"overall_length":60.0,"shaft_diameter":{diameter},
            "flutes":2,"thread_pitch":null,"material":"carbide","coolant":"flood","holder":null,"presets":[]}}"#
        );
        serde_json::from_str(&json).unwrap()
    }

    #[test]
    fn steep_steps_are_the_spacing_times_the_split_slopes_sine_and_cosine() {
        // A 10 mm ball with 0.1 mm stock rides as a ball of 5.1.
        let s = spacing(5.1, 0.005).unwrap();
        let got = steep_shallow_steps(&tool("ball_end_mill", 10.0, 5.0), 0.1, 0.005, 0.5).unwrap();
        assert!((got.stepdown - s * 0.5f64.sin()).abs() < 1e-12 && (got.stepover - s * 0.5f64.cos()).abs() < 1e-12);
        assert!(!got.capped);
        // A bull nose's corner sets the ridge, not its diameter.
        let got = steep_shallow_steps(&tool("bull_nose_end_mill", 10.0, 1.0), 0.0, 0.005, 0.5).unwrap();
        assert!((got.stepdown - spacing(1.0, 0.005).unwrap() * 0.5f64.sin()).abs() < 1e-12);
        // A ridge as tall as the corner: capped at the corner's width, and said.
        let tall = steep_shallow_steps(&tool("bull_nose_end_mill", 10.0, 1.0), 0.0, 1.0, 0.5).unwrap();
        assert!(tall.capped && (tall.stepover - 2.0 * 0.5f64.cos()).abs() < 1e-12);
        // No round end, no spacing.
        assert_eq!(steep_shallow_steps(&tool("flat_end_mill", 10.0, 0.0), 0.0, 0.005, 0.5), None);
        assert_eq!(steep_shallow_steps(&tool("bull_nose_end_mill", 10.0, 0.0), 0.0, 0.005, 0.5), None);
        // Negative stock that eats the whole round end leaves none to space by (Vera): like a
        // flat end, the caller keeps the typed spacing and says so.
        assert_eq!(steep_shallow_steps(&tool("ball_end_mill", 2.0, 1.0), -1.0, 0.005, 0.5), None);
        assert_eq!(steep_shallow_steps(&tool("bull_nose_end_mill", 10.0, 0.5), -0.6, 0.005, 0.5), None);
        assert!(steep_shallow_steps(&tool("ball_end_mill", 2.0, 1.0), -0.0762, 0.005, 0.5).is_some(), "the shop's -0.003 in");
    }
}
