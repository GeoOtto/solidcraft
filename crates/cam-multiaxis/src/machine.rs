//! What every multi-axis operation here needs of the machine before it can check travel.

use std::fmt;

use solidcraft_cam_kinematics::TableTable;

/// Why the kinematics cannot carry a held-rotary operation's travel check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unready {
    /// No tool length above 0: the machine's linear travel is measured at the gauge line, a whole
    /// tool length above the tip, so the caller sets the operation tool's gauge length with
    /// [`TableTable::with_tool_length`].
    NoToolLength,
    /// Not exactly two rotary axes (the count found): B is held as the first and C turns.
    Rotaries(usize),
}

impl fmt::Display for Unready {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unready::NoToolLength => write!(f, "the machine needs the tool's gauge length to check travel"),
            Unready::Rotaries(n) => write!(f, "a 4th-axis operation needs a machine with two rotary axes, this one has {n}"),
        }
    }
}

impl std::error::Error for Unready {}

/// The held rotary's address (the machine's first rotary, B on a trunnion), once the kinematics
/// carry a tool length above 0 and exactly two rotaries.
pub(crate) fn held_rotary(kinematics: &TableTable) -> Result<char, Unready> {
    let tool_length = kinematics.tool_length();
    if !(tool_length > 0.0 && tool_length.is_finite()) {
        return Err(Unready::NoToolLength);
    }
    match kinematics.rotary_addresses().as_slice() {
        [first, _] => Ok(*first),
        other => Err(Unready::Rotaries(other.len())),
    }
}
