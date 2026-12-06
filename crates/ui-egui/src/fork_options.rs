//! Switches for this fork's own builds (GeoOtto/solidcraft, the shop's CAM copy).
//!
//! Kept in one file of its own, with one-line checks at each place they act, so that merging
//! upstream SolidCraft changes keeps working: upstream never touches this file, and each check
//! sits beside code that rarely moves.
//!
//! Every switch follows one cargo feature, `shop-build`, which the shop's PC build turns on
//! (`cargo build -p solidcraft --features shop-build`). Without it, as in upstream's own tests
//! (unit, integration and UI scenarios alike), the program is plain SolidCraft.

/// Whether this is the shop's own build.
pub const SHOP_BUILD: bool = cfg!(feature = "shop-build");

/// Whether the Render workspace can be opened. The shop never uses it (George, 2026-12-06), so our
/// builds leave it out of the workspace switcher and the view "+" menu, and refuse to open it from
/// commands. Its code and commands stay in place; set this to `true` to bring it back.
///
/// Off only in the shop's build, so upstream's Render tests still run against the real workspace.
pub(crate) const RENDER_WORKSPACE: bool = !SHOP_BUILD;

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
/// its own name. Without `shop-build` the name is SolidCraft's, so upstream's tests pass unchanged.
pub const APP_NAME: &str = if SHOP_BUILD { "Millmold" } else { "SolidCraft" };

/// Whether this build shows a name other than SolidCraft's.
pub const RENAMED: bool = SHOP_BUILD;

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
        // The names below are the ids the switcher and the "+" menu use, checked so a rename
        // upstream is noticed.
        assert_eq!(super::hides("ui.workspace.render"), super::SHOP_BUILD);
        let ws = crate::context_menu::act("ui.workspace.render", "Render", "ws_render");
        assert_eq!(ws.id, "ui.workspace.render");
        assert!(crate::design_view_ui::plus_menu(false).iter().any(|item| item.id == "plus.render"));
    }

    #[test]
    fn the_name_follows_the_shop_build() {
        // Upstream's tests look for "SolidCraft" in titles and menus; only the shop's build renames.
        if super::SHOP_BUILD {
            assert_eq!((super::APP_NAME, super::about_label().as_str()), ("Millmold", "About Millmold"));
        } else {
            assert_eq!((super::APP_NAME, super::about_label().as_str()), ("SolidCraft", "About SolidCraft"));
        }
    }
}
