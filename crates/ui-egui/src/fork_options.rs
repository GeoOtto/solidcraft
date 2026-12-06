//! Switches for this fork's own builds (GeoOtto/solidcraft, the shop's CAM copy).
//!
//! Kept in one file of its own, with one-line checks at each place they act, so that merging
//! upstream SolidCraft changes keeps working: upstream never touches this file, and each check
//! sits beside code that rarely moves.

/// Whether the Render workspace can be opened. The shop never uses it (George, 2026-12-06), so our
/// builds leave it out of the workspace switcher and the view "+" menu, and refuse to open it from
/// commands. Its code and commands stay in place; set this to `true` to bring it back.
///
/// Tests keep it on so upstream's Render tests still run against the real workspace.
pub(crate) const RENDER_WORKSPACE: bool = cfg!(test);

/// The message shown when something asks for the Render workspace while it is turned off.
pub(crate) const RENDER_OFF: &str = "The Render workspace is turned off in this build";

/// Whether this workspace switcher or view menu entry should be left out.
pub(crate) fn hides(id: &str) -> bool {
    !RENDER_WORKSPACE && matches!(id, "ui.workspace.render" | "plus.render")
}

#[cfg(test)]
mod tests {
    #[test]
    fn hides_only_the_render_entries_when_off() {
        // RENDER_WORKSPACE is on under test, so nothing is hidden here; the names below are the
        // ids the switcher and the "+" menu use, checked so a rename upstream is noticed.
        assert!(!super::hides("ui.workspace.render"));
        let ws = crate::context_menu::act("ui.workspace.render", "Render", "ws_render");
        assert_eq!(ws.id, "ui.workspace.render");
        assert!(crate::design_view_ui::plus_menu(false).iter().any(|item| item.id == "plus.render"));
    }
}
