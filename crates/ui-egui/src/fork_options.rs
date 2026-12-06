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

/// Where the MANUFACTURE tab sits in the ribbon's tab row. George (2026-12-06) wants it near the
/// front, after SURFACE, rather than last with the specialty tabs; the tab row can't be dragged.
pub(crate) const MANUFACTURE_AFTER_SURFACE: bool = SHOP_BUILD;

/// Move MANUFACTURE to just after SURFACE in a row of tabs (left as it is when either is missing).
pub(crate) fn manufacture_after_surface(tabs: &mut Vec<&'static str>) {
    let Some(from) = tabs.iter().position(|t| *t == "MANUFACTURE") else { return };
    let tab = tabs.remove(from);
    match tabs.iter().position(|t| *t == "SURFACE") {
        Some(at) => tabs.insert(at + 1, tab),
        None => tabs.insert(from, tab),
    }
}

/// The units every opened or imported design is shown in. George (2026-12-06): "I'd like all files
/// to automatically open in inches"; the shop works in inches only. The geometry never changes:
/// `document.units` keeps every length, writing old bare numbers out in their own unit. The design
/// is not marked changed by it, and it is saved in inches the next time it is saved.
pub(crate) const OPEN_IN_UNITS: Option<&str> = if SHOP_BUILD { Some("in") } else { None };

/// Show a design just opened in `units`, as if it had been saved so: nothing to undo, and still
/// saved when it was. A design that can't take them is left as it is.
pub(crate) fn show_in_units(session: &mut solidcraft_engine::Session, units: &str) {
    if session.doc.units == units {
        return;
    }
    let saved = !session.is_dirty();
    if session.execute("document.units", &serde_json::json!({ "units": units })).is_ok() {
        session.undo.pop();
        if saved {
            session.mark_saved();
        }
    }
}

/// [`show_in_units`] in [`OPEN_IN_UNITS`], when this build has them.
pub(crate) fn opened(session: &mut solidcraft_engine::Session) {
    if let Some(units) = OPEN_IN_UNITS {
        show_in_units(session, units);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn manufacture_moves_to_just_after_surface() {
        let mut tabs = vec!["MODEL", "SURFACE", "ASSEMBLE", "INSERT", "SHEET METAL", "MANUFACTURE"];
        super::manufacture_after_surface(&mut tabs);
        assert_eq!(tabs, ["MODEL", "SURFACE", "MANUFACTURE", "ASSEMBLE", "INSERT", "SHEET METAL"]);
        let mut hidden = vec!["MODEL", "ASSEMBLE", "MANUFACTURE"];
        super::manufacture_after_surface(&mut hidden);
        assert_eq!(hidden, ["MODEL", "ASSEMBLE", "MANUFACTURE"], "no SURFACE: it stays where it was");
    }

    #[test]
    fn a_metric_design_shows_in_inches_unchanged_and_still_saved() {
        let mut s = solidcraft_engine::Session::default();
        s.execute("document.units", &serde_json::json!({"units": "mm"})).unwrap();
        s.execute("solid.box", &serde_json::json!({"length": 25.4, "width": 10, "height": 5, "body_name": "Part"})).unwrap();
        s.mark_saved();
        let undo = s.undo.len();
        let corners = |s: &solidcraft_engine::Session| {
            let st = s.world_state().unwrap();
            let b = &st.bodies[0].body;
            let mut far = [0.0f64; 3];
            for v in 0..8 {
                if let Some(p) = b.vertex_point(v) {
                    far = [far[0].max(p.x), far[1].max(p.y), far[2].max(p.z)];
                }
            }
            far
        };
        let before = corners(&s);
        super::show_in_units(&mut s, "in");
        assert_eq!(s.doc.units, "in");
        assert!(!s.is_dirty(), "opening never marks the design changed");
        assert_eq!(s.undo.len(), undo, "nothing to undo");
        let after = corners(&s);
        assert!(before.iter().zip(after).all(|(a, b)| (a - b).abs() < 1e-9), "the geometry is the same: {before:?} {after:?}");
        assert!((before[0] - 25.4).abs() < 1e-9, "{before:?}");
    }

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
