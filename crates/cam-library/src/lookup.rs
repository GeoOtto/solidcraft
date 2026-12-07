//! Is a program's tool the one the machine's library has? Used by Post's "every tool is there"
//! check: each tool the program uses is looked up in the machine's library by T number, then by
//! description, and its shape compared within a small tolerance.
//!
//! Pure: no file access. Reading the machine's library from the shared folder (and falling back
//! to the last copy read) is the caller's.

use solidcraft_cam_model::{Holder, Tool, ToolLibrary};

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
    /// The flat at the point (chamfer mills, countersinks, engraving points).
    TipDiameter,
    FluteLength,
    /// Stick-out from the holder.
    BodyLength,
    /// Shank (shaft) diameter.
    ShankDiameter,
    NeckDiameter,
    ShoulderLength,
    TaperAngle,
    ThreadPitch,
    /// The holder: its description, product id or shape.
    Holder,
}

impl Field {
    /// The field's name in a tool library file (`diameter`, `holder`, ...).
    pub fn name(self) -> &'static str {
        match self {
            Field::Kind => "kind",
            Field::Diameter => "diameter",
            Field::CornerRadius => "corner_radius",
            Field::TipAngle => "tip_angle",
            Field::TipDiameter => "tip_diameter",
            Field::FluteLength => "flute_length",
            Field::BodyLength => "body_length",
            Field::OverallLength => "overall_length",
            Field::ShankDiameter => "shaft_diameter",
            Field::NeckDiameter => "neck_diameter",
            Field::ShoulderLength => "shoulder_length",
            Field::TaperAngle => "taper_angle",
            Field::ThreadPitch => "thread_pitch",
            Field::Holder => "holder",
        }
    }
}

/// How a program's tool compares with the machine's library.
#[derive(Clone, Debug, PartialEq)]
pub enum ToolCheck {
    /// Same T number, same shape.
    Same,
    /// Neither its T number nor its description is in the library.
    Missing,
    /// The library holds more than one tool at this T number (see
    /// [`crate::merge::Merged::number_clashes`]), so which one the machine has can't be told.
    Ambiguous { candidates: Vec<Tool> },
    /// The library has a tool at this T number with another shape.
    Differs { library: Box<Tool>, fields: Vec<Field> },
    /// The library has a tool with this description under another T number ("T7 in the program
    /// is T12 in the library"). `fields` lists any shape differences as well.
    Renumbered { library_number: u32, library: Box<Tool>, fields: Vec<Field> },
}

fn close(a: f64, b: f64, tolerance: f64) -> bool {
    (a - b).abs() <= tolerance || (a.is_nan() && b.is_nan())
}

/// A taper of 0 is no taper.
fn nonzero(v: Option<f64>) -> Option<f64> {
    v.filter(|a| *a != 0.0)
}

fn same_holder(a: Option<&Holder>, b: Option<&Holder>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            normalise(&a.description) == normalise(&b.description)
                && a.product_id.as_deref().map(normalise) == b.product_id.as_deref().map(normalise)
                && a.segments.len() == b.segments.len()
                && a.segments.iter().zip(&b.segments).all(|(x, y)| {
                    close(x.height, y.height, LENGTH_TOLERANCE)
                        && close(x.lower_diameter, y.lower_diameter, LENGTH_TOLERANCE)
                        && close(x.upper_diameter, y.upper_diameter, LENGTH_TOLERANCE)
                })
        }
        _ => false,
    }
}

/// The fields in which two tools' shapes differ: everything the gouge, holder and collision
/// checks use, so a program checked with one tool is not passed for another. Overall length is
/// not one: machining reads the stick-out (`body_length`), never the length in the holder.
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
        (Field::ShankDiameter, program.shaft_diameter, library.shaft_diameter),
        (Field::ShoulderLength, program.shoulder_length, library.shoulder_length),
    ];
    for (field, a, b) in lengths {
        if !close(a, b, LENGTH_TOLERANCE) {
            out.push(field);
        }
    }
    let options = [
        (Field::TipAngle, program.tip_angle, library.tip_angle, ANGLE_TOLERANCE),
        (Field::TipDiameter, nonzero(program.tip_diameter), nonzero(library.tip_diameter), LENGTH_TOLERANCE),
        (Field::NeckDiameter, program.neck_diameter, library.neck_diameter, LENGTH_TOLERANCE),
        (Field::TaperAngle, nonzero(program.taper_angle), nonzero(library.taper_angle), ANGLE_TOLERANCE),
        (Field::ThreadPitch, program.thread_pitch, library.thread_pitch, LENGTH_TOLERANCE),
    ];
    for (field, a, b, tolerance) in options {
        let same = match (a, b) {
            (Some(a), Some(b)) => close(a, b, tolerance),
            (None, None) => true,
            _ => false,
        };
        if !same {
            out.push(field);
        }
    }
    if !same_holder(program.holder.as_ref(), library.holder.as_ref()) {
        out.push(Field::Holder);
    }
    // Ordered as the form shows them.
    out.sort_by_key(|f| *f as u8);
    out
}

/// Look `tool` up in `library`: by T number first, then by description (exact after folding
/// case and spaces; a blank description never matches). A T number the library holds twice is
/// [`ToolCheck::Ambiguous`], never a guess by file order.
pub fn check_tool(library: &ToolLibrary, tool: &Tool) -> ToolCheck {
    let at_number: Vec<&Tool> = library.tools.iter().filter(|t| t.number == tool.number).collect();
    if at_number.len() > 1 {
        return ToolCheck::Ambiguous { candidates: at_number.into_iter().cloned().collect() };
    }
    if let Some(found) = at_number.first().copied() {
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
