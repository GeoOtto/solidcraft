//! A gripper step cut in a vise's own jaws, for a vise whose library lists no gripper jaws
//! (George, 2026-12-31: "i want the automatic gripper and softjaw options for all vises").
//!
//! The setup's pick says where the step is ([`pair::gripper_step`]); here it comes out of the
//! jaws, by the kernel's exact boolean, where every reader of a fixture's metal gets its bodies
//! from: the picture, the checks and the keep-out all see the one jaw.

use std::sync::Mutex;

use solidcraft_cam_fixture::pair::{self, StepCut};
use solidcraft_doc::manufacture::model::{FixtureDef, JawSet, PartRole};
use solidcraft_kernel::{Body, BoolOp};
use solidcraft_kernel_api::record::{Loop2, Plane, Region2, Vec2};

/// How far past the jaw the cut is open: over its top, and before and beside it, mm.
const CLEAR: f64 = 1.0;

/// Said of a vise whose jaws, as its model draws them, have no metal where the step goes.
pub(super) const MISSES: &str = "its own jaws have no metal where the gripper step is cut";

/// Which own jaw of `def` body `name` is on, with a step cut in it by `set`: `Some(true)` for the
/// moving one.
pub(super) fn jaw_with_step(def: &FixtureDef, set: Option<&JawSet>, name: &str) -> Option<bool> {
    set.and_then(pair::step_of)?;
    let on = |role: PartRole| def.parts.iter().any(|p| p.role == role && p.bodies.iter().any(|b| b == name));
    [(PartRole::FixedJaw, false), (PartRole::MovingJaw, true)].into_iter().find(|(role, _)| on(*role)).map(|(_, moving)| moving)
}

/// A jaw's body less the step.
#[derive(Clone)]
pub(super) struct Stepped {
    /// `None` when the step takes all of it (a screw in the corner).
    pub body: Option<Body>,
    /// Something came out of it.
    pub cut: bool,
}

/// One answer kept: the model by its hash, the body in it, the cut, and what is left.
type Kept = (String, String, StepCut, Stepped);
static CUT: Mutex<Vec<Kept>> = Mutex::new(Vec::new());
const KEPT: usize = 64;

/// `body`, named `name` in the model with hash `sha256`, less the step `set` cuts in the fixed or
/// the `moving` jaw of `def`: in the model's own frame.
///
/// # Errors
/// The kernel's refusal, in words.
pub(super) fn cut_in(def: &FixtureDef, set: &JawSet, moving: bool, (sha256, name): (&str, &str), body: &Body) -> Result<Stepped, String> {
    let refused = |e: &dyn std::fmt::Display| format!("the gripper step can't be cut in {name:?}: {e}");
    let cut = pair::step_cut(def, set, moving, CLEAR).ok_or_else(|| refused(&"its seat or its slide can't be used"))?;
    let same = |k: &&Kept| k.0 == sha256 && k.1 == name && k.2 == cut;
    if let Some(kept) = CUT.lock().ok().and_then(|k| k.iter().find(same).map(|k| k.3.clone())) {
        return Ok(kept);
    }
    let made = cut_out(&cut, body).map_err(|e| refused(&e))?;
    if let Ok(mut kept) = CUT.lock() {
        kept.push((sha256.to_string(), name.to_string(), cut, made.clone()));
        let over = kept.len().saturating_sub(KEPT);
        kept.drain(..over);
    }
    Ok(made)
}

fn cut_out(cut: &StepCut, body: &Body) -> Result<Stepped, String> {
    let whole = || Stepped { body: Some(body.clone()), cut: false };
    let b = body.exact_bounds().map_err(|e| e.to_string())?;
    let Some([from, to]) = cut.reaches(b.min, b.max) else { return Ok(whole()) };
    let plane = Plane { origin: cut.at, x: cut.into, y: cut.up };
    let outer = Loop2::polygon(&cut.corners.map(|[a, b]| Vec2::new(a, b)));
    let tool = solidcraft_kernel::extrude_planar_regions(&plane, &[Region2 { outer, holes: Vec::new() }], from - CLEAR, to + CLEAR);
    let tool = tool.map_err(|e| e.to_string())?;
    let left = solidcraft_kernel::boolean(body, &tool, BoolOp::Cut).map_err(|e| e.to_string())?;
    let Some(left) = left else { return Ok(Stepped { body: None, cut: true }) };
    // Its box reached into the step, but no metal did.
    let same = left
        .volume_at(0.0)
        .zip(body.volume_at(0.0))
        .is_some_and(|(now, was)| was - now <= super::manufacture_fixture_solids::PART_IN_WORKHOLDING_VOLUME);
    Ok(if same { whole() } else { Stepped { body: Some(left), cut: true } })
}
