//! The levels an operation's heights can be measured from, as they are now (George, 2026-12-25:
//! "stock top model top stock bottom model bottom fixture top and so on"), for a form to list and
//! show: the same readings a height reference is resolved against before every generate
//! (`manufacture_heights`).

use std::path::Path;

use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{HeightFrom, Operation, Setup};
use solidcraft_kernel::Body;

use super::manufacture_clear_top::WorkPlane;
use super::manufacture_fixture_keepout::{Library, SAME_FRAME, fixture_keepout, wcs_to_operation, wcs_to_work_plane};
use super::manufacture_height_pick::begin_height_look;
use super::manufacture_heights::{measurable, passes_of, plane_of, span_of, stock_span};
use super::manufacture_toolpath::{Frame, fixture_stock_box, measure_one};
use crate::Session;

/// Each level along the tool axis, mm, in the operation's work plane; `None` where there is none
/// or it can't be measured.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HeightLevelsNow {
    pub stock_top: Option<f64>,
    pub model_top: Option<f64>,
    pub stock_bottom: Option<f64>,
    pub model_bottom: Option<f64>,
    pub fixture_top: Option<f64>,
}

impl HeightLevelsNow {
    /// The level `from` names; `None` for the ones that are no level of the setup.
    #[must_use]
    pub fn of(&self, from: &HeightFrom) -> Option<f64> {
        match from {
            HeightFrom::StockTop => self.stock_top,
            HeightFrom::ModelTop => self.model_top,
            HeightFrom::StockBottom => self.stock_bottom,
            HeightFrom::ModelBottom => self.model_bottom,
            HeightFrom::FixtureTop => self.fixture_top,
            HeightFrom::Absolute | HeightFrom::Top | HeightFrom::Face { .. } | HeightFrom::FixtureFace { .. } => None,
        }
    }
}

/// The levels of setup `setup_id` for an operation cut in `plane`, or the WCS; `editing`: that operation,
/// where it is saved, for the bodies it machines. Reads the fixture
/// library, so a window asks it on a thread of its own; once `cancel` says so there is no answer.
pub(super) fn height_levels(
    s: &Session,
    setup_id: &str,
    editing: Option<&str>,
    plane: Option<&WorkPlane>,
    cancel: &dyn Fn() -> bool,
) -> Option<HeightLevelsNow> {
    let setup = s.doc.manufacture.setup(setup_id)?;
    let st = s.world_state().ok()?;
    let frame = frame_in(setup, plane)?;
    let to_frame = match plane {
        Some((origin, x, z)) => wcs_to_work_plane(*origin, *x, *z)?,
        None => SAME_FRAME,
    };
    let model = span_of(&st, &super::manufacture_own_model::machined_by(&st, setup, editing), &frame);
    let stock = stock_span(&st, &measurable(s, setup), plane, &frame);
    let fixture_top = fixture_top(s, &st, setup, &to_frame, cancel);
    (!cancel()).then_some(HeightLevelsNow {
        stock_top: stock.map(|(_, hi)| hi),
        model_top: model.map(|(_, hi)| hi),
        stock_bottom: stock.map(|(lo, _)| lo),
        model_bottom: model.map(|(lo, _)| lo),
        fixture_top,
    })
}

/// The level of the picked face `face` for a height measured from it, as it is now.
#[must_use]
pub fn face_level(s: &Session, setup_id: &str, plane: Option<&WorkPlane>, face: &str) -> Option<f64> {
    let setup = s.doc.manufacture.setup(setup_id)?;
    let st = s.world_state().ok()?;
    measure_one(&st, setup, &frame_in(setup, plane)?, face).ok().map(|m| m.z_max)
}

/// The frame of an operation of `setup` cut in `plane`, or the WCS.
pub(super) fn frame_in(setup: &Setup, plane: Option<&WorkPlane>) -> Option<Frame> {
    let wcs = Frame::of_wcs(&setup.wcs).ok()?;
    match plane {
        Some((origin, x, z)) => Frame::new(wcs.point_out(*origin), wcs.dir_out(*x), wcs.dir_out(*z)).ok(),
        None => Some(wcs),
    }
}

/// Whether one of `op`'s heights is measured from what holds the part.
pub(super) fn from_fixtures(op: &Operation) -> bool {
    let refs = passes_of(&op.kind).and_then(|p| p.height_refs.as_deref());
    refs.is_some_and(|r| {
        [&r.top, &r.bottom, &r.clearance, &r.retract].iter().any(|h| matches!(h.from, HeightFrom::FixtureTop | HeightFrom::FixtureFace { .. }))
    })
}

/// The level along `op`'s tool of `from`, the top of what holds the part or a face picked on it,
/// with every model read as it is on disk now; `None` once `cancel` says so.
pub(super) fn fixture_level(
    s: &Session,
    st: &ModelState,
    setup: &Setup,
    op: &Operation,
    from: &HeightFrom,
    cancel: &dyn Fn() -> bool,
) -> Option<f64> {
    match from {
        HeightFrom::FixtureTop => fixture_top(s, st, setup, &wcs_to_operation(op)?, cancel),
        from => begin_height_look(s, setup, plane_of(op)).ok()?.level(from, false, cancel),
    }
}

/// The highest point of everything that holds the part, placed as the toolpath places it. `None`
/// with nothing there, and where any of it can't be read: that one may be the highest.
fn fixture_top(s: &Session, st: &ModelState, setup: &Setup, to_frame: &[[f64; 4]; 4], cancel: &dyn Fn() -> bool) -> Option<f64> {
    let setup = &*super::manufacture_stock_joint::follow(s, setup);
    let design: Option<Vec<(String, Body)>> = setup.fixture_bodies.iter().map(|n| st.body(n).map(|b| (n.clone(), b.body.clone()))).collect();
    let folder = s.cam_fixture_folder.as_deref().map(Path::new);
    let files = super::manufacture_fixture_files::stamps_now(s);
    let all = fixture_keepout(setup, &design?, Library::read(folder, files.as_deref()), fixture_stock_box(s, setup), to_frame, cancel);
    if cancel() || !all.unchecked.is_empty() {
        return None;
    }
    all.boxes.iter().map(|b| b.max[2]).reduce(f64::max)
}

#[cfg(test)]
#[path = "manufacture_height_levels_tests.rs"]
mod tests;
