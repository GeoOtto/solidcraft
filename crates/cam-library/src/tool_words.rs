//! The words an operation's typed values may use for the tool's own sizes (George, 2026-12-09:
//! "I use the parameter flute length a lot when programming"): a bottom height typed `-flute`, or
//! `-flute + .02`, follows the tool on the operation. Each word is a length in mm; a size the tool
//! does not have (a corner radius of 0) still reads, as 0.
//!
//! Short shop words first, then the longer `tool_...` spellings programmers bring from other CAM
//! systems, which mean the same.

use solidcraft_cam_model::Tool;

/// The short words, in the order a form lists them.
pub const WORDS: [&str; 6] = ["flute", "dia", "radius", "stickout", "shoulder", "shank"];

/// The longer spelling of each short word, in the same order.
pub const LONG_WORDS: [&str; 6] =
    ["tool_fluteLength", "tool_diameter", "tool_cornerRadius", "tool_bodyLength", "tool_shoulderLength", "tool_shaftDiameter"];

/// Each word (and its longer spelling) with `tool`'s value for it, mm.
pub fn values(tool: &Tool) -> Vec<(&'static str, f64)> {
    let sizes = [tool.flute_length, tool.diameter, tool.corner_radius, tool.body_length, tool.shoulder_length, tool.shaft_diameter];
    WORDS
        .into_iter()
        .zip(LONG_WORDS)
        .zip(sizes)
        .flat_map(|((short, long), v)| {
            let v = if v.is_finite() { v } else { 0.0 };
            [(short, v), (long, v)]
        })
        .collect()
}

/// Whether `text` names one of the tool words (as a whole word, not inside another name).
pub fn names_tool(text: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|w| WORDS.contains(&w) || LONG_WORDS.contains(&w))
}

#[cfg(test)]
#[path = "tool_words_tests.rs"]
mod tests;
