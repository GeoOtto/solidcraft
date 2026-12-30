//! The order of the setup form's sections (George, 2026-12-29: "Position the Fixture section below
//! Orientation and Origin selections (allow modifying panel section order in Preferences)").

use crate::SolveApp;
use crate::ui_kit;

/// A section of the setup form that has its place in the order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SetupPart {
    Stock,
    Orientation,
    Origin,
    Fixture,
}

/// The order without one of a person's own.
const USUAL: [SetupPart; 4] = [SetupPart::Stock, SetupPart::Orientation, SetupPart::Origin, SetupPart::Fixture];

impl SetupPart {
    /// Its name in the saved preferences.
    fn key(self) -> &'static str {
        match self {
            Self::Stock => "stock",
            Self::Orientation => "orientation",
            Self::Origin => "origin",
            Self::Fixture => "fixture",
        }
    }

    pub(crate) fn heading(self) -> &'static str {
        match self {
            Self::Stock => tr!("ui.cam.section_part_stock"),
            Self::Orientation => tr!("ui.cam.section_orientation"),
            Self::Origin => tr!("ui.cam.section_zero"),
            Self::Fixture => tr!("ui.cam.fix_heading"),
        }
    }
}

/// Every section once, in the order `saved` names: a name it doesn't know or that comes twice is
/// passed over, and a section it leaves out comes last.
pub(crate) fn order(saved: &[String]) -> Vec<SetupPart> {
    let mut parts: Vec<SetupPart> = Vec::with_capacity(USUAL.len());
    let named = saved.iter().filter_map(|name| USUAL.into_iter().find(|p| p.key() == name));
    for part in named.chain(USUAL) {
        if !parts.contains(&part) {
            parts.push(part);
        }
    }
    parts
}

/// `order` with the section at `i` one place earlier, as it is saved: nothing for the usual order.
fn earlier(mut order: Vec<SetupPart>, i: usize) -> Vec<String> {
    if i > 0 && i < order.len() {
        order.swap(i - 1, i);
    }
    if order == USUAL { Vec::new() } else { order.iter().map(|p| p.key().to_string()).collect() }
}

/// The sections in order, each with a button to move it up, on Preferences' Manufacture page.
pub(crate) fn preference(app: &mut SolveApp, ui: &mut egui::Ui) {
    let now = order(&app.preferences.cam_setup_order);
    let mut up = None;
    for (i, part) in now.iter().enumerate() {
        ui_kit::settings_row_help(ui, part.heading(), tr!("prefs.manufacture.setup_order_help"), |ui| {
            let button = ui_kit::compact_button(ui, ui_kit::MOVE_UP, tr!("prefs.manufacture.setup_order_up"), i > 0, false);
            crate::scenario::publish_target(&format!("prefs:cam_setup_order:{}", part.key()), button.rect);
            if button.clicked() {
                up = Some(i);
            }
        });
    }
    if let Some(i) = up {
        app.preferences.cam_setup_order = earlier(now, i);
    }
}

#[cfg(test)]
#[path = "manufacture_setup_order_tests.rs"]
mod tests;
