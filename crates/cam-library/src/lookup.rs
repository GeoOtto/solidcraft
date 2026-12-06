//! Is a program's tool the one the machine's library has? Used by Post's "every tool is there"
//! check: each tool the program uses is looked up in the machine's library by T number, then by
//! description, and its shape compared within a small tolerance.
//!
//! Pure: no file access. Reading the machine's library from the shared folder (and falling back
//! to the last copy read) is the caller's.

use solidcraft_cam_model::{Tool, ToolLibrary};

use crate::materials::normalise;

/// Lengths closer than this are the same, mm.
pub const LENGTH_TOLERANCE: f64 = 0.01;
/// Angles closer than this are the same, radians (0.1 degree).
pub const ANGLE_TOLERANCE: f64 = 0.1 * std::f64::consts::PI / 180.0;

/// A tool field compared with the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Kind,
    Diameter,
    CornerRadius,
    TipAngle,
    FluteLength,
    /// Stick-out from the holder.
    BodyLength,
    OverallLength,
}

/// How a program's tool compares with the machine's library.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolCheck {
    /// Same T number, same shape.
    Same,
    /// Neither its T number nor its description is in the library.
    Missing,
    /// The library has a tool at this T number with another shape.
    Differs { library: Box<Tool>, fields: Vec<Field> },
    /// The library has a tool with this description under another T number ("T7 in the program
    /// is T12 in the library"). `fields` lists any shape differences as well.
    Renumbered { library_number: u32, library: Box<Tool>, fields: Vec<Field> },
}

fn close(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance || (a.is_nan() && b.is_nan())
}

/// The fields in which two tools' shapes differ.
pub fn shape_differences(program: &Tool, library: &Tool) -> Vec<Field> {
    let mut out = Vec::new();
    if program.kind != library.kind {
        out.push(Field::Kind);
    }
    let lengths = [
        (Field::Diameter, program.diameter, library.diameter),
        (Field::CornerRadius, program.corner_radius, library.corner_radius),
        (Field::FluteLength, program.flute_length, library.flute_length),
        (Field::BodyLength, program.body_length, library.body_length),
        (Field::OverallLength, program.overall_length, library.overall_length),
    ];
    for (field, a, b) in lengths {
        if !close(a, b, LENGTH_TOLERANCE) {
            out.push(field);
        }
    }
    let tip_same = match (program.tip_angle, library.tip_angle) {
        (Some(a), Some(b)) => close(a, b, ANGLE_TOLERANCE),
        (None, None) => true,
        _ => false,
    };
    if !tip_same {
        out.push(Field::TipAngle);
    }
    // Ordered as the form shows them.
    out.sort_by_key(|f| *f as u8);
    out
}

/// Look `tool` up in `library`: by T number first, then by description (exact after folding
/// case and spaces; a blank description never matches).
pub fn check_tool(library: &ToolLibrary, tool: &Tool) -> ToolCheck {
    if let Some(found) = library.tools.iter().find(|t| t.number == tool.number) {
        let fields = shape_differences(tool, found);
        return if fields.is_empty() { ToolCheck::Same } else { ToolCheck::Differs { library: Box::new(found.clone()), fields } };
    }
    let wanted = normalise(&tool.description);
    if !wanted.is_empty()
        && let Some(found) = library.tools.iter().find(|t| normalise(&t.description) == wanted)
    {
        return ToolCheck::Renumbered { library_number: found.number, library: Box::new(found.clone()), fields: shape_differences(tool, found) };
    }
    ToolCheck::Missing
}

#[cfg(test)]
#[path = "lookup_tests.rs"]
mod tests;
