//! A posted NC program read back into motions (plan "Machine simulation from the posted
//! program", step 1): what the machine is told to do, block by block, so the simulation and the
//! playback can run on the program itself and not only on the toolpath it was posted from.
//!
//! The reader is the post's (`cam-post`, one per control); this is what it hands over. Plain
//! data, in the model's units: lengths in millimetres, angles in radians, feeds in mm/min,
//! whatever units the program was written in.

use serde::{Deserialize, Serialize};

use crate::{Vec3, WorkOffset};

/// A program read back: its motions in order, and everything the reader could not follow.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NcReadBack {
    pub motions: Vec<NcMotion>,
    /// Each block or cycle the reader could not read or follow, by line. Never empty when
    /// anything was skipped: nothing in a program passes without a word.
    pub findings: Vec<NcFinding>,
    /// The control's length step for the program's units, mm: 0.00254 for an inch program (4
    /// places), 0.001 for a metric one (3), the finer when it has both. A posted arc's ends sit
    /// on its circle only to within that rounding, so a check of an arc allows for it. 0 when
    /// not known.
    #[serde(default)]
    pub resolution: f64,
    /// Where each operation starts, in program order: once each time its comment comes up, so two
    /// operations of one name are two entries.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<NcSection>,
}

/// An operation's comment in the program.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NcSection {
    /// The program line it is on, counted from 1.
    pub line: usize,
    /// As [`NcMotion::section`] gives it.
    pub name: String,
}

/// One thing the machine does, from one block (a canned cycle gives several, all on its line).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NcMotion {
    /// The program line it comes from, counted from 1.
    pub line: usize,
    /// The operation it belongs to: the post's operation comment before it (`None` before the
    /// first one).
    pub section: Option<String>,
    pub kind: NcMotionKind,
    /// Every axis after the block, in the block's own coordinates ([`NcMode`]): X Y Z in mm, B C
    /// in radians. `None` where the program has not said where that axis is in these coordinates
    /// (never set, or last moved in machine coordinates, or left somewhere the reader cannot
    /// know): the machine keeps it where it is.
    pub target: NcAxes,
    pub mode: NcMode,
    /// The length offset in force (G43 or G234 H), `None` after G49.
    pub h: Option<u32>,
    /// The feed in force, mm/min (0 before the first F).
    pub feed: f64,
    /// The spindle speed in force, rpm, and whether it is turning (M03 until M05).
    pub spindle: f64,
    pub spindle_on: bool,
    /// The tool in the spindle (the last T with M06, or loaded by hand).
    pub tool: Option<u32>,
    /// Axes whose place the reader cannot know after this block (the end of engraved text, a
    /// probing cycle's touch), until the program writes them again. A check treats everything
    /// from here until then as not checked on those axes.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown: Vec<char>,
}

/// Where each axis is, as the program last wrote it (mm, radians).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NcAxes {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub z: Option<f64>,
    pub b: Option<f64>,
    pub c: Option<f64>,
}

impl NcAxes {
    /// X Y Z when all three are known.
    pub fn xyz(&self) -> Option<Vec3> {
        Some([self.x?, self.y?, self.z?])
    }

    /// The axis named by `letter` (`X Y Z B C`).
    pub fn get(&self, letter: char) -> Option<f64> {
        match letter {
            'X' => self.x,
            'Y' => self.y,
            'Z' => self.z,
            'B' => self.b,
            'C' => self.c,
            _ => None,
        }
    }

    /// Sets the axis named by `letter`; any other letter changes nothing.
    pub fn set(&mut self, letter: char, v: Option<f64>) {
        match letter {
            'X' => self.x = v,
            'Y' => self.y = v,
            'Z' => self.z = v,
            'B' => self.b = v,
            'C' => self.c = v,
            _ => {}
        }
    }
}

/// What the block does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NcMotionKind {
    /// G00, or a straight move at the machine's top feed under TCPC (the post's stand-in for a
    /// rapid there, which Haas does not allow).
    Rapid,
    /// G01, or a feed inside an expanded canned cycle.
    Linear,
    /// G02/G03 (helical when the third axis changes): `center` in the block's coordinates, about
    /// `normal` (G17 +Z, G18 +Y, G19 +X), counter-clockwise seen from the normal's tip for G03.
    Arc {
        center: Vec3,
        normal: Vec3,
        ccw: bool,
    },
    /// G04, or the dwell at the bottom of a G82/G89 hole.
    Dwell {
        seconds: f64,
    },
    /// G28 in G91: the named axes go home (a rotary the short way with Haas Setting 108 on).
    Home {
        axes: Vec<char>,
    },
    /// A tool change (`T M06`), or a tool loaded by hand at a program's start.
    ToolChange {
        tool: u32,
        by_hand: bool,
    },
    /// M00 (`optional` false) or M01.
    Stop {
        optional: bool,
    },
    SpindleStop,
    /// Engraved text (Haas G47): the letters are the control's own, so they are not followed.
    /// `start` is where the text starts, `depth` the bottom Z, `retract` the R plane.
    Engrave {
        start: Vec3,
        depth: f64,
        retract: f64,
    },
    /// A probing macro (`G65 P98xx`): a measuring cycle the reader does not follow move by move
    /// (its protected positioning move, P9810, is read as a [`NcMotionKind::Linear`]).
    Probe {
        program: u32,
    },
    ProgramEnd,
}

/// Which coordinates a block's axis words are in.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum NcMode {
    /// The work offset in force (G54 until another is called; Haas G110-G129 are G154 P1-P20).
    Work { offset: WorkOffset },
    /// G53: machine coordinates, the spindle's gauge line, for this block only.
    Machine,
    /// G254 Dynamic Work Offset over the work offset.
    Dwo { offset: WorkOffset },
    /// G234 Tool Center Point Control: the words are the tool tip in the part.
    Tcpc { offset: WorkOffset },
}

/// Something in the program the reader could not read or follow.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NcFinding {
    /// A block the reader does not know. The blocks after it are still read, with the modal
    /// state as it stood.
    Unread { line: usize, text: String, why: String },
    /// A block read but not followed move by move (engraved text, a probing cycle): checked, if
    /// at all, from the toolpath it was posted from.
    NotFollowed { line: usize, what: String },
}

impl NcFinding {
    /// The program line it is about.
    pub fn line(&self) -> usize {
        match self {
            NcFinding::Unread { line, .. } | NcFinding::NotFollowed { line, .. } => *line,
        }
    }
}
