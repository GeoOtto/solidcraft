//! "Same part in", at the end of New Setup's vises: ticks for the vises that get the same part,
//! each in its own work offset, and the order they are cut in. There only with two vises or more.
//! The engine says which can hold the part as the holding one does, and sets each ticked one up
//! alike (`cam.setup.update`'s `run_on`); the tool is programmed in the holding vise only.

use serde_json::{Value, json};
use solidcraft_engine::doc::manufacture::SamePart;

use crate::manufacture_workholding::{WorkholdingFields, holder_of};
use crate::ui_kit;
use crate::ui_kit::BackingTooltipExt as _;

/// What is ticked, and what the setup as last drawn says of each vise.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SamePartFields {
    /// The other vises ticked, by id, and whether one part is finished before the next.
    on: Vec<String>,
    by_part: bool,
    /// As the form opened: an edit sends them only when changed.
    was: (Vec<String>, bool),
    /// The holding vise when the ticks were last looked at: the stock moved into a ticked vise
    /// leaves the tick on the one it came out of.
    holder: Option<String>,
    /// The setup's vises, the holding one first; empty with fewer than two.
    vises: Vec<SamePart>,
}

impl SamePartFields {
    /// The fields of setup `s` (the program's JSON) as it was made.
    pub(crate) fn opened(s: &Value) -> Self {
        let on: Vec<String> = s["run_on"].as_array().into_iter().flatten().filter_map(|r| r["use_id"].as_str().map(str::to_owned)).collect();
        let by_part = s["run_order"].as_str() == Some("by_part");
        Self { was: (on.clone(), by_part), on, by_part, ..Self::default() }
    }

    /// The ticks a template starts a new setup with: all of them are sent.
    pub(crate) fn started(s: &Value) -> Self {
        Self { was: Default::default(), ..Self::opened(s) }
    }

    /// Takes what the setup as drawn says of its vises.
    pub(crate) fn drawn(&mut self, setup: &solidcraft_engine::doc::manufacture::model::Setup) {
        self.vises = solidcraft_engine::cmd::manufacture_runs::same_part(setup);
    }
}

/// Keeps the ticks on vises the form has: one taken out loses its tick, and the stock moved into a
/// ticked vise ticks the one it was in.
pub(crate) fn settle(f: &mut WorkholdingFields) {
    let holder = holder_of(f).map(|(id, _)| id);
    if let (Some(now), Some(was)) = (&holder, &f.same_part.holder)
        && now != was
        && let Some(tick) = f.same_part.on.iter_mut().find(|id| *id == now)
    {
        tick.clone_from(was);
    }
    f.same_part.on.retain(|id| Some(id) != holder.as_ref() && f.uses.iter().any(|u| u.use_id() == id));
    f.same_part.holder = holder;
}

/// The `run_on` and `run_order` parameters, each `None` while it is as it opened.
pub(crate) fn params(f: &WorkholdingFields) -> (Option<Value>, Option<Value>) {
    let s = &f.same_part;
    // Sent again with the vises, which the engine then sets up as the holding one now is.
    ((s.on != s.was.0).then(|| json!(s.on)), (s.by_part != s.was.1).then(|| json!(if s.by_part { "by_part" } else { "by_tool" })))
}

/// The two rows.
pub(crate) fn show(ui: &mut egui::Ui, f: &mut WorkholdingFields) {
    settle(f);
    if f.same_part.vises.len() < 2 {
        return;
    }
    let vises = f.same_part.vises.clone();
    // A vise is known by its offset, as on the machine; one with none, or whose offset another has
    // too, by its name.
    let named: Vec<String> = vises
        .iter()
        .map(|v| {
            let of = |id: &str| f.uses.iter().find(|u| u.use_id() == id);
            let offset = of(&v.use_id).map(|u| u.offset.trim().to_uppercase()).unwrap_or_default();
            let twice = vises.iter().filter(|o| of(&o.use_id).is_some_and(|u| u.offset.trim().eq_ignore_ascii_case(&offset))).count() > 1;
            match of(&v.use_id) {
                Some(u) if offset.is_empty() || twice => f.called(u).to_string(),
                _ => offset,
            }
        })
        .collect();
    ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.fix_same_part_tip"), |ui| {
        ui_kit::row(ui, tr!("ui.cam.fix_same_part"), |_| ());
    });
    ui.horizontal_wrapped(|ui| {
        for (i, (v, name)) in vises.iter().zip(&named).enumerate() {
            let holds = i == 0;
            let ticked = f.same_part.on.contains(&v.use_id);
            let mut on = holds || ticked;
            // One that can't take the part any more can still be unticked.
            let free = !holds && (ticked || v.why.is_none());
            let tip = match &v.why {
                Some(why) => why.as_str(),
                None if holds => tr!("ui.cam.fix_same_part_holder"),
                None => tr!("ui.cam.fix_same_part_tip"),
            };
            let pressed =
                ui.push_id(("cam_same_part", v.use_id.as_str()), |ui| ui.add_enabled_ui(free, |ui| ui_kit::checkbox(ui, name, &mut on)).inner);
            if pressed.inner.backing_on_hover_text(tip).on_disabled_hover_text(tip).changed() {
                f.same_part.on.retain(|id| *id != v.use_id);
                if on {
                    f.same_part.on.push(v.use_id.clone());
                }
            }
        }
    });
    // In the setup's order, whichever was ticked first.
    f.same_part.on.sort_by_key(|id| vises.iter().position(|v| v.use_id == *id));
    for (v, name) in vises.iter().zip(&named).filter(|(v, _)| f.same_part.on.contains(&v.use_id)) {
        if let Some(why) = &v.why {
            ui_kit::text(ui, &format!("{name}: {why}"), ui_kit::Text::Error("cam_same_part_left_out"));
        }
    }
    if !f.same_part.on.is_empty() {
        ui_kit::with_row_label_tooltip(ui, tr!("ui.cam.fix_run_order_tip"), |ui| {
            ui_kit::row(ui, tr!("ui.cam.fix_run_order"), |ui| {
                let mut at = usize::from(f.same_part.by_part);
                ui_kit::segmented(ui, &mut at, &[tr!("ui.cam.fix_by_tool"), tr!("ui.cam.fix_by_part")], ui_kit::Segments::default());
                f.same_part.by_part = at == 1;
            });
        });
    }
}

#[cfg(test)]
#[path = "manufacture_same_part_tests.rs"]
mod tests;
