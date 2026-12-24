//! Typed contracts for the casting stock commands (`cam.stock.copy_part`, `cam.stock.fill_holes`,
//! `cam.stock.move_face`, `cam.stock.face_size`, `cam.stock.changes`, `cam.stock.undo_change`): a
//! copy of the part changed to match the casting or weldment as it was measured, for a setup's
//! stock. The part itself is never changed.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use solidcraft_doc::ids::ObjectId;

/// The part's bodies to copy.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct CopyPartParams {
    /// The part's bodies.
    pub bodies: Vec<String>,
}

/// The copies made.
#[derive(Debug, Serialize, JsonSchema)]
pub struct CopyPart {
    /// The copies' names, in the order of `bodies`.
    pub bodies: Vec<String>,
}

/// The holes to fill.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FillHolesParams {
    /// A face of each hole, slot, pocket or notch, `<copy>::<face name>`. The whole of it goes: a
    /// hole's other half, its chamfer, its bottom, and whatever is deeper than it on the same axis;
    /// a slot's walls, floor and rounds, and what lies in it. A face that is on no such feature is
    /// deleted as picked. The faces around close the gap.
    pub faces: Vec<String>,
    /// Delete the faces given and no others, together.
    #[serde(default)]
    pub just_these: bool,
    /// Fill every hole of the same diameter on the copy too.
    #[serde(default)]
    pub same_size: bool,
    /// The unit the change is named in ("in"); the design's when left out.
    #[serde(default)]
    pub units: Option<String>,
}

/// The face to move, and how far.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct MoveFaceParams {
    /// The faces, `<copy>::<face name>`: flat faces, or the wall of a hole or a boss.
    pub faces: Vec<String>,
    /// The material added on the faces, mm (negative: taken off). A hole gets smaller by it on
    /// the side.
    #[serde(default)]
    pub extra: Option<f64>,
    /// The size measured on the real part, mm, instead of `extra`: a hole's or a boss's
    /// diameter, or the distance from `from` to the one flat face.
    #[serde(default)]
    pub size: Option<f64>,
    /// What a flat face's `size` is measured from: a flat face parallel to it, or a hole or boss
    /// (its centerline) along it.
    #[serde(default)]
    pub from: Option<String>,
    /// The unit the change is named in ("in"); the design's when left out.
    #[serde(default)]
    pub units: Option<String>,
}

/// A change made to the copy.
#[derive(Debug, Serialize, JsonSchema)]
pub struct CastingChanged {
    /// The change's id, for `cam.stock.undo_change`.
    #[schemars(with = "u64")]
    pub change: ObjectId,
    /// The change in words, "Moved face, 0.140 in added".
    pub name: String,
    /// What did not come out quite as asked, in words.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

/// The face to measure on the model.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct FaceSizeParams {
    /// The face, `<copy>::<face name>`.
    pub face: String,
    /// What a flat face is measured from; the far side of the body when left out.
    #[serde(default)]
    pub from: Option<String>,
}

/// The face's size on the model as it is now.
#[derive(Debug, Serialize, JsonSchema)]
pub struct FaceSize {
    /// `flat`, `hole`, `boss` or `other`.
    pub kind: String,
    /// The diameter, or a flat face's distance from `from`, mm. `None` when nothing parallel to
    /// the face was found, or the face is neither flat nor round.
    pub size: Option<f64>,
    /// What a flat face is measured from.
    pub from: Option<String>,
    /// The material added on the face for each mm its size grows by: 1 or -1 for a flat face,
    /// 0.5 for a boss, -0.5 for a hole.
    pub extra_per_size: Option<f64>,
}

/// The copies whose changes are listed.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct CastingChangesParams {
    /// The copies' names.
    pub bodies: Vec<String>,
}

/// One change in the list.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct CastingChange {
    /// The change's id.
    #[schemars(with = "u64")]
    pub change: ObjectId,
    /// The change in words.
    pub name: String,
    /// Why the change no longer works, when it does not (the part changed under it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The copies' changes, first made first.
#[derive(Debug, Serialize, JsonSchema)]
pub struct CastingChanges {
    /// Every body asked about is a copy that these commands can change.
    pub copies: bool,
    /// The bodies the copies were made from.
    pub part: Vec<String>,
    pub changes: Vec<CastingChange>,
    /// Where the part stands out of the casting: there is no material there to machine.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub short: Vec<ShortFace>,
    /// The copies that could not be held against the part, so nothing is known of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unchecked: Vec<String>,
}

/// A face of the casting that is short of the finished part.
#[derive(Clone, Debug, PartialEq, Serialize, JsonSchema)]
pub struct ShortFace {
    /// The copy's face, `<body>::<face>`.
    pub face: String,
    /// `flat`, `hole` or `boss`.
    pub kind: String,
    /// The side a flat face looks to, `+X` to `-Z`; none when it is slanted.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    /// The diameter of the part's hole or boss, mm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diameter: Option<f64>,
    /// How far the part stands out there, mm; per side on a hole or boss.
    pub by: f64,
}

/// The changes to take back.
#[derive(Debug, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct UndoChangeParams {
    /// The changes' ids, from `cam.stock.changes`.
    #[schemars(with = "Vec<u64>")]
    pub changes: Vec<ObjectId>,
}

/// The changes taken back.
#[derive(Debug, Serialize, JsonSchema)]
pub struct UndoneChanges {
    #[schemars(with = "Vec<u64>")]
    pub removed: Vec<ObjectId>,
    /// Later changes that no longer work without them, by name.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub failing: Vec<String>,
}
