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
pub const APP_NAME: &str = if PREVIEW {
    "Millmold Preview"
} else if SHOP_BUILD {
    "Millmold"
} else {
    "SolidCraft"
};

/// Our own numbers, set here and nowhere else, with each version that goes out: the normal
/// install's, then the Preview's, so anyone can tell which one they are on. SolidCraft's own number
/// (`help::VERSION`) stays in About and in a report's details.
macro_rules! release {
    (normal) => {
        "1.0"
    };
    (preview) => {
        "74"
    };
}

/// This build's own number.
pub const RELEASE: &str = if PREVIEW { release!(preview) } else { release!(normal) };

/// The program's name with its number, for the title bar, the application bar, About and the title
/// of a bug report: "Millmold 1.0", "Millmold Preview 74". Without `shop-build` it is the name alone.
pub const APP_TITLE: &str = if PREVIEW {
    concat!("Millmold Preview ", release!(preview))
} else if SHOP_BUILD {
    concat!("Millmold ", release!(normal))
} else {
    APP_NAME
};

/// Whether this is the shop's Preview build (`preview`, which turns `shop-build` on too): new
/// features to try before review. Its settings and data live in folders of their own
/// (`solidcraft_engine::fork_folders`), and its name says "Preview".
pub const PREVIEW: bool = cfg!(feature = "preview");

/// Whether this build shows a name other than SolidCraft's.
pub const RENAMED: bool = SHOP_BUILD;

/// Said in the About box under the name, so where the program comes from stays clear. Referring to
/// SolidCraft by name is allowed by its brand licence (section 2c); nothing here suggests the
/// SolidCraft maintainers made or endorse this build.
pub(crate) const BASED_ON: &str = "MMT's Millmold, based on SolidCraft, open-source parametric 3D CAD (github.com/tangency-labs/solidcraft), licensed MIT OR Apache-2.0. \
     Changed for Millennium Mold & Tool; not made or endorsed by the SolidCraft maintainers.";

/// Said in Report a bug in the shop's build, where reports go to the shop's own bug-report box
/// (`issue_report::shop_box`) instead of SolidCraft's GitHub or ticket server.
pub(crate) const REPORT_GOES_TO: &str = "Send report puts this in the shop's bug-report box on this PC (the same box as the flag in ProShop). \
     No account is needed, and it stays inside the shop.";

/// "About <name>", translated where the name is SolidCraft's own.
pub(crate) fn about_label() -> String {
    if RENAMED { format!("About {APP_TITLE}") } else { solidcraft_ui_text::tr_label("About SolidCraft").to_owned() }
}

/// The shop's mark, Millennium Mold & Tool's blue "M" with the spindle (George's pick, 2026-12-06),
/// drawn from `assets/fork/millmold-mark.svg` (the shop's own Illustrator logo, through the ProShop
/// branding script) and kept here as a 512-pixel picture. SolidCraft's app icon and logo are its
/// brand (LICENSE-BRAND §3d), so the Millmold build carries the shop's own.
#[cfg(feature = "shop-build")]
const SHOP_MARK_PNG: &[u8] = include_bytes!("../../../assets/fork/millmold-mark-512.png");

/// The program's icon, `size` pixels square, as row-major straight-alpha RGBA: the shop's mark in
/// the shop's build, SolidCraft's own mark otherwise. An error unless `size` is in `1..=2048`.
pub fn app_icon_rgba(size: usize) -> Result<Vec<u8>, String> {
    #[cfg(feature = "shop-build")]
    {
        if !(1..=2048).contains(&size) {
            return Err("icon size must be 1..=2048".into());
        }
        let side = u32::try_from(size).map_err(|e| e.to_string())?;
        let mark = image::load_from_memory_with_format(SHOP_MARK_PNG, image::ImageFormat::Png).map_err(|e| format!("the shop's mark: {e}"))?;
        Ok(mark.resize_exact(side, side, image::imageops::FilterType::Lanczos3).to_rgba8().into_raw())
    }
    #[cfg(not(feature = "shop-build"))]
    solidcraft_viewport::app_icon::rgba(size)
}

/// The mark at the left of the application bar, centred on `at`: the shop's mark in the shop's
/// build (20 points square, like SolidCraft's), SolidCraft's own otherwise.
pub(crate) fn brand_mark(painter: &egui::Painter, at: egui::Pos2) {
    if !SHOP_BUILD {
        return solidcraft_look::glyphs::brand_mark(painter, at);
    }
    let ctx = painter.ctx();
    let id = egui::Id::unique("fork_options.shop_mark");
    let texture = match ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        Some(texture) => texture,
        None => match app_icon_rgba(128) {
            Ok(rgba) => {
                let picture = egui::ColorImage::from_rgba_unmultiplied([128, 128], &rgba);
                let texture = ctx.load_texture("fork_options.shop_mark", picture, egui::TextureOptions::LINEAR);
                ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
                texture
            }
            // Never without a mark: fall back to the one drawn in code.
            Err(_) => return solidcraft_look::glyphs::brand_mark(painter, at),
        },
    };
    let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    painter.image(texture.id(), egui::Rect::from_center_size(at, egui::vec2(20.0, 20.0)), uv, egui::Color32::WHITE);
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

/// Whether Measure's Dual units box starts ticked (George, 2026-12-23: "can we have the dual units
/// check box on by default in inspect?"). Unticking it is kept on that PC
/// (`Prefs::measure_dual_units`). Off in a plain build, so upstream's Measure tests run unchanged.
pub(crate) const MEASURE_DUAL_UNITS: bool = SHOP_BUILD;

/// The units every opened or imported design is shown in. George (2026-12-06): "I'd like all files
/// to automatically open in inches"; the shop works in inches only. The geometry never changes:
/// `document.units` keeps every length, writing old bare numbers out in their own unit. The design
/// is not marked changed by it, and it is saved in inches the next time it is saved. New designs
/// start in them too until Preferences says otherwise (`default_units`), which is also the unit the
/// Manufacture panels read and show. Preferences saved before this get them once
/// (`prefs::migrate`); another unit chosen from then on stays.
pub(crate) const OPEN_IN_UNITS: Option<&str> = if SHOP_BUILD { Some("in") } else { None };

/// The unit masses are shown in on a new install; the shop weighs in pounds.
pub(crate) const MASS_UNIT: Option<&str> = if SHOP_BUILD { Some("lb") } else { None };

/// Whether the selection's size shows in the view's bottom right corner without being turned on
/// first (Preferences > Graphics > Quick measurement). George, 2026-12-23: "something that fusion
/// has that solidcraft does not is showing the measurement of the slelected geometry in the bottom
/// right. i would like that in millmold". Preferences saved before this get it on once
/// (`prefs::migrate`); turned off from then on, it stays off.
pub(crate) const QUICK_MEASURE: bool = SHOP_BUILD;

/// Show a design just opened in `units`, as if it had been saved so: nothing to undo, and still
/// saved when it was. A design that can't take them is left as it is.
pub(crate) fn show_in_units(session: &mut solidcraft_engine::Session, units: &str) {
    if session.doc.units == units {
        return;
    }
    let saved = !session.is_dirty();
    let import = session.unchanged_import();
    if session.execute("document.units", &serde_json::json!({ "units": units })).is_ok() {
        session.undo.pop();
        if import {
            // Still the file as it was read: closing it asks nothing.
            session.opened_from_import();
        }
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

    /// George (2026-12-22): STEP files open in inches "no matter what". A file opened from the blank
    /// starting design takes that design's tab instead of a new one, and used to stay in millimetres.
    #[test]
    fn a_step_file_shows_in_this_builds_units_however_it_comes_in() {
        use crate::file_load::{Kind, Request};
        let dir = std::env::temp_dir().join(format!("solidcraft-step-inches-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shown = super::OPEN_IN_UNITS.unwrap_or("mm");
        let size = |s: &solidcraft_engine::Session| {
            let world = s.world_state().unwrap();
            assert_eq!(world.bodies.len(), 1);
            let body = &world.bodies[0].body;
            (0..8).filter_map(|v| body.vertex_point(v)).fold([0.0f64; 3], |far, p| [far[0].max(p.x), far[1].max(p.y), far[2].max(p.z)])
        };
        let check = |app: &crate::SolveApp, how: &str| {
            assert_eq!(app.session.doc.units, shown, "{how}");
            let far = size(&app.session);
            assert!(far.iter().zip([50.8, 25.4, 12.7]).all(|(a, b)| (a - b).abs() < 1e-6), "{how}: {far:?}");
        };
        for (written_in, box_size) in [("mm", [50.8, 25.4, 12.7]), ("in", [2.0, 1.0, 0.5])] {
            let path = dir.join(format!("part-{written_in}.step")).to_string_lossy().into_owned();
            let mut part = solidcraft_engine_app::session();
            part.execute("document.units", &serde_json::json!({"units": written_in})).unwrap();
            part.execute("solid.box", &serde_json::json!({"length": box_size[0], "width": box_size[1], "height": box_size[2]})).unwrap();
            part.execute("file.export", &serde_json::json!({"path": path})).unwrap();

            // File > Open and Insert STEP, each from the blank design a launch shows.
            for kind in [Kind::Open, Kind::Insert] {
                let how = format!("{kind:?} of a file in {written_in}");
                let ctx = crate::fonts::test_context();
                let mut app = crate::SolveApp::new(solidcraft_engine_app::session(), Default::default());
                crate::file_load::begin_request(&mut app, Request::new(&path, kind.clone())).unwrap();
                let start = std::time::Instant::now();
                while app.file_load.busy() && start.elapsed().as_secs() < 60 {
                    crate::file_load::tick(&mut app, &ctx);
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                check(&app, &how);
                assert_eq!(app.session.unchanged_import(), kind == Kind::Open, "{how}: only looked at, it closes without asking");
            }

            // The commands a script or the Assistant runs.
            for command in ["doc.open", "file.insert_step"] {
                let mut app = crate::SolveApp::new(solidcraft_engine_app::session(), Default::default());
                app.run(command, serde_json::json!({"path": path})).unwrap();
                check(&app, &format!("{command} of a file in {written_in}"));
            }

            // Undoing an insert takes the part out again, in one step.
            let mut app = crate::SolveApp::new(solidcraft_engine_app::session(), Default::default());
            app.run("file.insert_step", serde_json::json!({"path": path})).unwrap();
            app.run("edit.undo", serde_json::json!({})).unwrap();
            assert!(app.session.world_state().unwrap().bodies.is_empty(), "one undo removes the inserted part");
        }
        let _ = std::fs::remove_dir_all(&dir);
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
    fn the_icon_follows_the_shop_build() {
        let icon = super::app_icon_rgba(64).expect("a 64-pixel icon");
        assert_eq!(icon.len(), 64 * 64 * 4);
        if !super::SHOP_BUILD {
            assert_eq!(icon, solidcraft_viewport::app_icon::rgba(64).expect("SolidCraft's mark"));
        }
        assert!(super::app_icon_rgba(0).is_err() && super::app_icon_rgba(4096).is_err());
    }

    #[test]
    fn the_name_follows_the_shop_build() {
        // Upstream's tests look for "SolidCraft" in titles and menus; only the shop's build renames.
        if super::SHOP_BUILD {
            let name = if super::PREVIEW { "Millmold Preview" } else { "Millmold" };
            // The shop's report box knows ours by "Millmold " with a digit right after it.
            let title = format!("{name} {}", super::RELEASE);
            assert_eq!((super::APP_NAME, super::APP_TITLE, super::about_label()), (name, title.as_str(), format!("About {title}")));
            assert!(super::RELEASE.starts_with(|c: char| c.is_ascii_digit()));
        } else {
            assert_eq!(super::APP_TITLE, super::APP_NAME);
            assert_eq!((super::APP_NAME, super::about_label().as_str()), ("SolidCraft", "About SolidCraft"));
        }
    }
}
