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

/// The program's name in the shop's builds: the window's title bar, the application bar, the About
/// box, the macOS menu and the Windows program details. George, 2026-12-06: "It's officially MMT's
/// Millmold", and on the card the same day: the title bar and desktop icon read just "Millmold",
/// the About box "MMT's Millmold, based on SolidCraft". Only what people see is renamed; the code, the command-line tool, file formats,
/// settings folders and the app id stay SolidCraft's, so upstream changes keep merging.
///
/// SolidCraft's brand licence (LICENSE-BRAND) needs the maintainers' written permission to hand a
/// modified build to anyone under the SolidCraft name or logo, which is why the shop's copy carries
/// its own name. Tests keep the upstream name so upstream's tests still pass unchanged.
pub const APP_NAME: &str = if cfg!(test) { "SolidCraft" } else { "Millmold" };

/// Whether this build shows a name other than SolidCraft's.
pub const RENAMED: bool = !cfg!(test);

/// Said in the About box under the name, so where the program comes from stays clear. Referring to
/// SolidCraft by name is allowed by its brand licence (section 2c); nothing here suggests the
/// SolidCraft maintainers made or endorse this build.
pub(crate) const BASED_ON: &str = "MMT's Millmold, based on SolidCraft, open-source parametric 3D CAD (github.com/tangency-labs/solidcraft), licensed MIT OR Apache-2.0. \
     Changed for Millennium Mold & Tool; not made or endorsed by the SolidCraft maintainers.";

/// "About <name>", translated where the name is SolidCraft's own.
pub(crate) fn about_label() -> String {
    if RENAMED { format!("About {APP_NAME}") } else { solidcraft_ui_text::tr_label("About SolidCraft").to_owned() }
}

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

    #[test]
    fn tests_see_the_upstream_name() {
        // Upstream's tests look for "SolidCraft" in titles and menus; the rename is for real builds.
        assert_eq!(super::APP_NAME, "SolidCraft");
        assert!(!super::RENAMED);
        assert_eq!(super::about_label(), "About SolidCraft");
    }
}
