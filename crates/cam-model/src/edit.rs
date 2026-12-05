//! Toolpath edits: changes a programmer makes by hand to an operation's toolpath after it is
//! generated (trim, delete, split, reverse, reorder, links, leads). They are kept on the
//! [`Operation`](crate::Operation) as an ordered list and run again, in order, on every newly
//! generated toolpath, so a regeneration keeps them. An edit whose target is no longer there is
//! skipped and named by a [`FindingKind::EditSkipped`](crate::FindingKind::EditSkipped); it is
//! never applied to another pass. Decided 2026-12-05 (integrator, stream K, plan
//! `cam-plan/Plan - Toolpath editing (2026-12-05).md`).
//!
//! Lengths in millimetres, angles in radians, points in the toolpath's frame (the setup's WCS, or
//! the operation's work plane for 3+2), as everywhere in the model.

use serde::{Deserialize, Serialize};

use crate::Vec3;

/// One edit in an operation's edit list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolpathEdit {
    /// Unique within the operation; findings name the edit by it.
    pub id: String,
    /// An edit turned off is kept in the list and not applied.
    #[serde(default = "on")]
    pub on: bool,
    #[serde(flatten)]
    pub kind: EditKind,
}

fn on() -> bool {
    true
}

/// What an edit does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "edit", rename_all = "snake_case")]
pub enum EditKind {
    /// Keeps only the moves inside (or outside) `boundary`, seen along the tool axis. `z_min` and
    /// `z_max`, when set, limit the moves the trim touches to that band of heights; moves outside
    /// it are kept as they are.
    Trim {
        boundary: Boundary,
        keep: Keep,
        #[serde(default)]
        z_min: Option<f64>,
        #[serde(default)]
        z_max: Option<f64>,
    },
    /// Deletes whole passes.
    DeletePasses { passes: Vec<PassRef> },
    /// Deletes the stretch of one pass between two points on it.
    DeleteSpan { pass: PassRef, from: Vec3, to: Vec3 },
    /// Splits one pass in two at a point on it; the two are linked like any other passes.
    Split { pass: PassRef, at: Vec3 },
    /// Runs one pass the other way (climb becomes conventional milling, and back).
    Reverse { pass: PassRef },
    /// Moves one pass to just before another, or to the end when `before` is `None`.
    MovePass { pass: PassRef, before: Option<PassRef> },
    /// How the tool goes from the pass `after` to the next one.
    Link { after: PassRef, link: LinkKind },
    /// The lead into and out of one pass (`None` keeps that end as it is).
    Lead {
        pass: PassRef,
        #[serde(default)]
        lead_in: Option<Lead>,
        #[serde(default)]
        lead_out: Option<Lead>,
    },
    /// An edit of a kind this build does not know, read from a newer file: kept in the list so
    /// the program still reads and saves, and skipped (named) when the toolpath is made.
    #[serde(other)]
    Other,
}

/// Which side of a trim boundary is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keep {
    Inside,
    Outside,
}

/// A trim boundary.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "boundary", rename_all = "snake_case")]
pub enum Boundary {
    /// Design faces or a sketch profile, by geometry reference (`<body>::<persistent name>`, as
    /// the operation forms write them), read again at every generation so the boundary follows the
    /// model: the outline of the faces seen along the tool axis.
    Geometry { refs: Vec<String> },
    /// Closed loops drawn by hand in the toolpath frame's XY plane, each end to end.
    Drawn { loops: Vec<Vec<BoundarySeg>> },
}

/// One piece of a drawn boundary loop, in the XY plane.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "seg", rename_all = "snake_case")]
pub enum BoundarySeg {
    Line {
        a: [f64; 2],
        b: [f64; 2],
    },
    /// From `start` (radians from +X) through `sweep` (radians, counter-clockwise positive).
    Arc {
        center: [f64; 2],
        radius: f64,
        start: f64,
        sweep: f64,
    },
}

/// Names one pass of a toolpath so a regenerated toolpath can find the same pass again. A pass
/// is a run of moves at feed between two rapids (a drill cycle or an engraving is a pass of its
/// own). `index` is its place in the toolpath when the edit was made; `start`, `end`, `z` (its
/// lowest height) and `length` (its length at feed) are its anchor. A reader takes the pass at
/// `index` only when its anchor matches, else the one pass anywhere whose anchor matches; when
/// none or more than one match, the edit is skipped and named.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PassRef {
    pub index: u32,
    pub start: Vec3,
    pub end: Vec3,
    pub z: f64,
    pub length: f64,
}

/// How the tool goes from one pass to the next.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "link", rename_all = "snake_case")]
pub enum LinkKind {
    /// Up to the operation's clearance height, across, down.
    Clearance,
    /// Up to the operation's retract height, across, down.
    Retract,
    /// Up to this absolute height, across, down.
    Height { z: f64 },
    /// Straight across at feed without lifting.
    StayDown,
}

/// A lead into or out of a pass.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "lead", rename_all = "snake_case")]
pub enum Lead {
    /// A tangent arc of this radius and sweep (radians, positive).
    Arc { radius: f64, sweep: f64 },
    /// A tangent straight line of this length.
    Line { length: f64 },
    /// No lead: the pass starts or ends where its cut does.
    None,
}

/// Why an edit was skipped (see [`FindingKind::EditSkipped`](crate::FindingKind::EditSkipped)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// The pass it names is not in the toolpath any more (or more than one pass matches).
    PassNotFound,
    /// A trim would leave no moves at all.
    LeftNothing,
    /// The motion it adds would gouge the part or crash into the stock or a fixture.
    WouldGouge,
    /// This edit cannot be made on this toolpath (for example a trim of a simultaneous 5-axis
    /// toolpath, or splitting an engraving).
    NotEditableHere,
    /// Moving the pass there would cut a level before the level above it is cleared there.
    CutsUnclearedLevel,
    /// Its boundary's geometry could not be read from the design.
    BoundaryUnreadable,
    /// A reason this build does not know, read from a newer file.
    #[serde(other)]
    Other,
}
