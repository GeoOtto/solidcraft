//! The tool as scribing lowers it: the 3D milling stack ([`Stack`]) with its cutter raised by the
//! scribe depth, so that where the raised cutter rests on the part the real one is that deep in
//! it, while the shank and holder stay where they are and never touch.

use solidcraft_cam_model::{Tool, ToolKind};
use solidcraft_cam_surface::{Part, Piece, Stack};

use crate::ScribeError;

/// Tools with a point, scribed with their tip angle.
fn pointed(kind: ToolKind) -> bool {
    matches!(kind, ToolKind::ChamferMill | ToolKind::SpotDrill | ToolKind::CenterDrill | ToolKind::CounterSink | ToolKind::Drill)
}

/// End mills lowered onto the surface as 3D milling lowers them.
fn rounded(kind: ToolKind) -> bool {
    matches!(kind, ToolKind::FlatEndMill | ToolKind::BallEndMill | ToolKind::BullNoseEndMill)
}

/// The stack of `tool` for a scribe `depth` deep (mm, zero or more): its cutter `depth` higher
/// than it is, its shank and holder as they are. A pointed tool (chamfer mill, spot drill, centre
/// drill, countersink, drill) is a cone of its tip angle out to its diameter, taken as sharp (the
/// record has no tip flat); a flat, ball or bull-nose end mill is its own shape. Any other tool
/// is refused by name.
pub fn scribe_stack(tool: &Tool, depth: f64) -> Result<Stack, ScribeError> {
    let refuse = |why| ScribeError::Tool { tool: tool.id.clone(), number: tool.number, why };
    if !(depth.is_finite() && depth >= 0.0) {
        return Err(ScribeError::Parameter { name: "scribe depth", value: depth });
    }
    if pointed(tool.kind) {
        let Some(angle) = tool.tip_angle.filter(|a| a.is_finite() && *a > 0.0 && *a < std::f64::consts::PI) else {
            return Err(refuse("a pointed tool needs its tip angle, above zero and under a half turn"));
        };
        let r = tool.diameter / 2.0;
        if !(r.is_finite() && r > 0.0) {
            return Err(ScribeError::Parameter { name: "tool diameter", value: tool.diameter });
        }
        let height = r / (angle / 2.0).tan();
        if !(height.is_finite() && height > 0.0) {
            return Err(refuse("its tip angle gives a point of no height"));
        }
        // The shank and holder as 3D milling reads them, from the same tool taken as a plain end
        // mill; its cutter is then replaced by the point.
        let body = Tool { kind: ToolKind::FlatEndMill, corner_radius: 0.0, taper_angle: None, ..tool.clone() };
        let mut stack = Stack::of(&body, 0.0)?;
        let point = Piece::cone(0.0, r, depth, height, Part::Flutes);
        match stack.pieces.first_mut() {
            Some(first) => *first = point,
            None => stack.pieces.push(point),
        }
        return Ok(stack);
    }
    if !rounded(tool.kind) {
        return Err(refuse("only a pointed tool with a tip angle, or a flat, ball or bull-nose end mill, can scribe"));
    }
    if tool.taper_angle.is_some_and(|a| a != 0.0) {
        return Err(refuse("tapered end mills are not modelled for scribing yet"));
    }
    let mut stack = Stack::of(tool, 0.0)?;
    if let Some(first) = stack.pieces.first_mut() {
        first.lift += depth;
    }
    Ok(stack)
}
