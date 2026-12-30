//! The tool drawn in the view while a toolpath is picked or its form is open (George, 2026-12-29):
//! where the toolpath starts, or over the middle of the stock for a picked one not made yet.
//! Simulate draws its own. Both go to the graphics card in the playback's layer, where the tool
//! covers the toolpath's lines behind it: in the model's scene every line on top was drawn over it
//! (George, 2026-12-30: "The tool is rendering behind the toolpath").

use solidcraft_engine::cmd::manufacture_playback::{ToolOutline, over_the_work, tool_outline};
use solidcraft_engine::doc::manufacture::model::Tool;
use solidcraft_kernel::api::Vec3;

use crate::SolveApp;
use crate::manufacture_playback_view::scene::Tool as Placed;

/// How far over the stock the tool is shown while it has no toolpath, as a share of its diameter.
const GAP: f64 = 1.0;

/// The tool to show, the setup it is in, and its toolpath's id where it has one: the open form's
/// as picked there, else the one toolpath picked in the list.
fn asked(app: &SolveApp, ctx: &egui::Context) -> Option<(Tool, String, Option<String>)> {
    let w = app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id))?;
    let mfg = &app.session.doc.manufacture;
    let tool = |id: &str| mfg.tools.iter().find(|t| t.id == id).cloned();
    if let Some(form) = w.operation_form() {
        return Some((tool(&form.tool)?, form.setup.clone(), form.editing.clone()));
    }
    let id = crate::manufacture_toolpath_view::picked(ctx)?;
    let setup = mfg.setups.iter().find(|s| s.operations.iter().any(|o| o.id == id))?;
    let op = setup.operations.iter().find(|o| o.id == id)?;
    Some((tool(&op.tool)?, setup.id.clone(), Some(id)))
}

/// [`over_the_work`], kept while the design is the same: a stock that is a body is measured.
fn over(app: &SolveApp, setup: &str, gap: f64) -> Option<([f64; 3], [f64; 3])> {
    type Kept = ((String, u64, String, u64), Option<([f64; 3], [f64; 3])>);
    thread_local! {
        static KEPT: std::cell::RefCell<Option<Kept>> = const { std::cell::RefCell::new(None) };
    }
    let of = (app.session.document_id.clone(), app.session.work_revision(), setup.to_string(), gap.to_bits());
    KEPT.with_borrow_mut(|kept| match kept {
        Some((was, at)) if *was == of => *at,
        _ => {
            let at = over_the_work(&app.session, setup, gap);
            *kept = Some((of, at));
            at
        }
    })
}

fn placed(app: &SolveApp, ctx: &egui::Context) -> Option<Placed> {
    // Simulate has the tool itself, and a click the form waits for must reach the model.
    if crate::manufacture_playback_view::at(ctx).is_some() || crate::manufacture_toolpath_view::picking_on_model(ctx) {
        return None;
    }
    let (tool, setup, operation) = asked(app, ctx)?;
    // A toolpath hidden by its eye takes its tool along, but not from an open form.
    let form = app.manufacture.as_ref().is_some_and(|w| w.operation_form().is_some());
    if !form && operation.as_deref().is_some_and(|op| !crate::manufacture_toolpath_view::op_shown(ctx, op)) {
        return None;
    }
    let outline: ToolOutline = tool_outline(&tool)?;
    let start = crate::manufacture_toolpath_view::start_of(app, ctx, operation.as_deref());
    let (tip, axis) = match start {
        Some(at) => at,
        // A form with no toolpath yet has faces and edges to pick under where the tool would be.
        None if form => return None,
        None => {
            let (tip, axis) = over(app, &setup, tool.diameter * GAP)?;
            (Vec3::new(tip[0], tip[1], tip[2]), Vec3::new(axis[0], axis[1], axis[2]))
        }
    };
    Some(Placed { tip, axis, outline })
}

/// The tool this frame shows; none beside two revisions side by side, which are the parts alone.
pub(crate) fn shown(app: &SolveApp, ctx: &egui::Context) -> Option<Placed> {
    placed(app, ctx).filter(|_| crate::manufacture_rev_compare::side(app).is_none())
}

#[cfg(test)]
#[path = "manufacture_tool_shown_tests.rs"]
mod tests;
