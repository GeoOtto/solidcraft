//! Generated toolpaths drawn over the model, in the viewport's overlay pass (no camera of its
//! own: [`Proj`] is the one `navigation::handle` drives). Each kind of move is drawn in its own
//! colour (George, 2026-12-11: only cutting blue; `Tokens::toolpath_moves`, keyed under the
//! window's Toolpaths section by [`colour_key`]). Rapids are dashed, moves at feed solid; the
//! operation picked in the Manufacture window is drawn wider and the others faded. The engine gives the paths already placed in the design (`shown_toolpaths`): nothing
//! here measures or decides geometry.
//!
//! With "Colour by feed" on, each move at feed is drawn in the theme's sequential analysis scale
//! (`analysis.curvature`: dark blue to light yellow, its lightness rising the whole way, so it
//! reads without hue too) from the slowest feed of the shown toolpaths to the fastest, with the
//! key in the viewport's analysis legend corner. Rapids stay dashed.

use std::collections::HashMap;

use egui::{Color32, Pos2, Stroke};

use crate::SolveApp;
use crate::viewport::Proj;
use solidcraft_engine::cmd::manufacture_toolpath::{CutTime, DisplayPath, ShownFinding, ShownRole, ShownToolpath, shown_toolpaths};
use solidcraft_engine::doc::manufacture::model::{FindingKind, SkipReason};
use solidcraft_theme::Tokens;

/// Points drawn on the processor for all toolpaths in one frame at most; past it the rest waits
/// for a closer look.
const MAX_POINTS_PER_FRAME: usize = 400_000;

fn picked_id() -> egui::Id {
    egui::Id::unique("manufacture_toolpath_view.picked")
}

fn hidden_id() -> egui::Id {
    egui::Id::unique("manufacture_toolpath_view.hidden")
}

/// The operation to draw highlighted (the Manufacture window's pick), or none.
pub(crate) fn set_picked(ctx: &egui::Context, operation: Option<String>) {
    ctx.data_mut(|d| match operation {
        Some(op) => {
            d.insert_temp(picked_id(), op);
        }
        None => d.remove::<String>(picked_id()),
    });
}

pub(crate) fn picked(ctx: &egui::Context) -> Option<String> {
    ctx.data(|d| d.get_temp::<String>(picked_id()))
}

/// Shows or hides every toolpath (shown by default).
pub(crate) fn set_shown(ctx: &egui::Context, shown: bool) {
    ctx.data_mut(|d| {
        d.insert_temp(hidden_id(), !shown);
    });
}

pub(crate) fn shown(ctx: &egui::Context) -> bool {
    !ctx.data(|d| d.get_temp::<bool>(hidden_id()).unwrap_or(false))
}

/// Whether the toolpaths are drawn (and take clicks) this frame: shown, no form waiting for a
/// click on the model, and no playback drawing its own lines in their place.
pub(crate) fn drawn(app: &SolveApp, ctx: &egui::Context) -> bool {
    shown(ctx) && !picking_on_model(ctx) && !crate::manufacture_playback_view::in_place_of_toolpaths(app, ctx)
}

fn picking_id() -> egui::Id {
    egui::Id::unique("manufacture_toolpath_view.picking")
}

/// Hide every toolpath while an operation form waits for a click on the model (a height, George
/// 2026-12-09), so the paths neither hide the part nor take the click. Called each frame the
/// pick waits; the toolpaths come back on their own the frame after it stops, and the
/// Manufacture window's own show/hide choice is left as it was.
pub(crate) fn hide_while_picking(ctx: &egui::Context) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(picking_id(), frame));
}

fn picking_on_model(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<u64>(picking_id())).is_some_and(|f| f + 1 >= ctx.cumulative_frame_nr())
}

/// The toolpaths drawn now: the current ones, with an open operation form's toolpath drawn in
/// place of its saved one.
pub(crate) fn drawn_toolpaths(app: &SolveApp) -> Vec<ShownToolpath> {
    let draft = draft_shown(app);
    let mut drawn: Vec<ShownToolpath> = shown_toolpaths(&app.session)
        .into_iter()
        .filter(|tp| draft.as_ref().is_none_or(|(d, _)| d.operation != tp.operation) && !retyped(app, &tp.operation))
        .collect();
    drawn.extend(draft.map(|(d, _)| d));
    drawn
}

/// The saved operations' toolpaths that are out of date now, drawn faded until made again: not
/// the open form's operation, whose draft is drawn in its place.
pub(crate) fn out_of_date(app: &SolveApp) -> Vec<ShownToolpath> {
    let draft = draft_shown(app).map(|(d, _)| d.operation);
    solidcraft_engine::cmd::manufacture_toolpath::out_of_date_toolpaths(&app.session)
        .into_iter()
        .filter(|tp| draft.as_deref() != Some(tp.operation.as_str()) && !retyped(app, &tp.operation))
        .collect()
}

/// Whether the open form has changed `operation` to another type: its saved toolpath is no longer
/// what the form stands for.
fn retyped(app: &SolveApp, operation: &str) -> bool {
    app.manufacture.as_ref().is_some_and(|w| w.is_on(&app.session.document_id) && w.live.other_type() == Some(operation))
}

/// The open operation form's toolpath, and whether it matches the form as it is now.
fn draft_shown(app: &SolveApp) -> Option<(ShownToolpath, bool)> {
    let w = app.manufacture.as_ref().filter(|w| w.is_on(&app.session.document_id))?;
    w.live.shown().map(|(t, current)| (t.clone(), current))
}

/// Whether the open design's toolpaths are drawn coloured by feed: the Manufacture window's tick
/// box, on that design's window (off when the window is closed or on another design).
pub(crate) fn feed_colours(app: &SolveApp) -> bool {
    app.manufacture.as_ref().is_some_and(|w| w.feed_colours && w.is_on(&app.session.document_id))
}

/// The slowest and fastest feed of the moves at feed in `toolpaths` (mm/min), if any.
fn feed_range<'a>(toolpaths: impl IntoIterator<Item = &'a ShownToolpath>) -> Option<(f64, f64)> {
    let mut range: Option<(f64, f64)> = None;
    for path in toolpaths.into_iter().flat_map(|tp| tp.paths.iter()) {
        if path.rapid || !(path.feed.is_finite() && path.feed > 0.0) {
            continue;
        }
        range = Some(range.map_or((path.feed, path.feed), |(lo, hi)| (lo.min(path.feed), hi.max(path.feed))));
    }
    range
}

/// Where `feed` sits from the slowest (0) to the fastest (1); the middle when all are one feed.
fn feed_place(feed: f64, (lo, hi): (f64, f64)) -> f32 {
    if hi - lo > 1e-9 { ((feed - lo) / (hi - lo)).clamp(0.0, 1.0) as f32 } else { 0.5 }
}

/// The colour at `k` (0 slowest .. 1 fastest) of the theme's sequential scale.
fn feed_colour(t: &Tokens, k: f32) -> Color32 {
    let [a, b, c] = t.analysis.curvature;
    let (from, to, f) = if k < 0.5 { (a, b, k * 2.0) } else { (b, c, k * 2.0 - 1.0) };
    let mix = |i: usize| from[i] + (to[i] - from[i]) * f.clamp(0.0, 1.0);
    solidcraft_theme::srgb([mix(0), mix(1), mix(2)])
}

/// The feed key for the viewport's legend corner while toolpaths are shown coloured by feed:
/// the slowest, middle and fastest feed of the shown toolpaths, in the design's unit per minute.
pub(crate) fn feed_legend(app: &SolveApp) -> Option<crate::viewport::AnalysisLegend> {
    if !feed_colours(app) {
        return None;
    }
    let toolpaths = shown_toolpaths(&app.session);
    let range = feed_range(&toolpaths)?;
    let t = Tokens::get();
    let feed = |mm: f64| {
        tr!(
            "ui.cam.feed_per_minute",
            feed = &solidcraft_engine::doc::display_units::format_length(mm, crate::length_input::unit(&app.session.doc), 1)
        )
        .to_string()
    };
    Some((
        tr!("ui.cam.feed_legend"),
        None,
        vec![
            (feed_colour(&t, 1.0), feed(range.1), false),
            (feed_colour(&t, 0.5), feed(0.5 * (range.0 + range.1)), false),
            (feed_colour(&t, 0.0), feed(range.0), false),
        ],
    ))
}

fn failures_id() -> egui::Id {
    egui::Id::unique("manufacture_toolpath_view.failures")
}

/// Remembers which operations the last Generate could not make, and why, from its parameters
/// and its answer: a setup's answer lists them, a single operation's failure is the error.
pub(crate) fn note_generate(ctx: &egui::Context, params: &serde_json::Value, result: &Result<serde_json::Value, String>) {
    let mut failures: Vec<(String, String)> = ctx.data(|d| d.get_temp(failures_id())).unwrap_or_default();
    let forget = |op: &str, failures: &mut Vec<(String, String)>| failures.retain(|(o, _)| o != op);
    match result {
        Ok(v) => {
            for g in v["generated"].as_array().into_iter().flatten() {
                forget(g["operation"].as_str().unwrap_or_default(), &mut failures);
            }
            for f in v["failed"].as_array().into_iter().flatten() {
                let op = f["operation"].as_str().unwrap_or_default().to_string();
                forget(&op, &mut failures);
                failures.push((op, f["error"].as_str().unwrap_or_default().to_string()));
            }
        }
        Err(e) => {
            if let Some(op) = params["operation"].as_str() {
                forget(op, &mut failures);
                failures.push((op.to_string(), e.clone()));
            }
        }
    }
    ctx.data_mut(|d| {
        d.insert_temp(failures_id(), failures);
    });
}

/// Why the last Generate could not make `operation`'s toolpath, if it could not.
pub(crate) fn failure(ctx: &egui::Context, operation: &str) -> Option<String> {
    ctx.data(|d| d.get_temp::<Vec<(String, String)>>(failures_id())).and_then(|f| f.into_iter().find(|(o, _)| o == operation).map(|(_, e)| e))
}

/// How an operation's moves are drawn: each in its role's colour, at these widths; faded when
/// another operation is picked.
#[derive(Clone, Copy)]
struct Look {
    cut: f32,
    rapid: f32,
    faded: bool,
}

fn look(picked: Option<&str>, operation: &str) -> Look {
    match picked {
        // The picked one among others: wider, in full colour, on top.
        Some(p) if p == operation => Look { cut: 2.5, rapid: 1.5, faded: false },
        Some(_) => Look { cut: 1.0, rapid: 1.0, faded: true },
        None => Look { cut: 1.5, rapid: 1.0, faded: false },
    }
}

/// The colour a move of `role` is drawn in.
pub(crate) fn role_colour(t: &Tokens, role: ShownRole) -> Color32 {
    t.toolpath_moves.get(role.index()).copied().unwrap_or(t.accent)
}

/// The words for `role`, as the colour key names it.
pub(crate) fn role_name(role: ShownRole) -> &'static str {
    match role {
        ShownRole::Cut => tr!("ui.cam.move.cut"),
        ShownRole::Rapid => tr!("ui.cam.move.rapid"),
        ShownRole::Link => tr!("ui.cam.move.link"),
        ShownRole::LeadIn => tr!("ui.cam.move.lead_in"),
        ShownRole::LeadOut => tr!("ui.cam.move.lead_out"),
        ShownRole::Ramp => tr!("ui.cam.move.ramp"),
        ShownRole::Plunge => tr!("ui.cam.move.plunge"),
        ShownRole::Retract => tr!("ui.cam.move.retract"),
        ShownRole::Cycle => tr!("ui.cam.move.cycle"),
        ShownRole::Probe => tr!("ui.cam.move.probe"),
    }
}

/// The kinds of move in `toolpaths`, in the key's order.
pub(crate) fn roles_in(toolpaths: &[ShownToolpath]) -> Vec<ShownRole> {
    let mut seen = [false; ShownRole::ALL.len()];
    for p in toolpaths.iter().flat_map(|tp| tp.paths.iter()) {
        if let Some(s) = seen.get_mut(p.role.index()) {
            *s = true;
        }
    }
    ShownRole::ALL.iter().copied().filter(|r| seen.get(r.index()).copied().unwrap_or(false)).collect()
}

/// What `role` is, in shop words, on its row of the colour key.
fn role_hint(role: ShownRole) -> &'static str {
    match role {
        ShownRole::Cut => tr!("help.cam.move.cut"),
        ShownRole::Rapid => tr!("help.cam.move.rapid"),
        ShownRole::Link => tr!("help.cam.move.link"),
        ShownRole::LeadIn => tr!("help.cam.move.lead_in"),
        ShownRole::LeadOut => tr!("help.cam.move.lead_out"),
        ShownRole::Ramp => tr!("help.cam.move.ramp"),
        ShownRole::Plunge => tr!("help.cam.move.plunge"),
        ShownRole::Retract => tr!("help.cam.move.retract"),
        ShownRole::Cycle => tr!("help.cam.move.cycle"),
        ShownRole::Probe => tr!("help.cam.move.probe"),
    }
}

/// The length of a colour key's line and the room between it and its word, points.
const KEY_LINE: f32 = 34.0;
const KEY_GAP: f32 = 8.0;

/// The colour key under the window's Toolpaths section: a line in each colour with its name right
/// beside it, a row each, in two columns where the panel has room (George, 2026-12-24: "Can you
/// make this a little clearer?"). Only the kinds of move drawn now, the out-of-date ones too.
/// Nothing while no toolpath is drawn.
pub(crate) fn colour_key(app: &SolveApp, ui: &mut egui::Ui) {
    if !drawn(app, ui.ctx()) {
        return;
    }
    // The out-of-date ones too: they are still drawn, faded, while the new ones are made.
    let mut on_screen = drawn_toolpaths(app);
    on_screen.extend(out_of_date(app));
    let roles = roles_in(&on_screen);
    if roles.is_empty() {
        return;
    }
    let t = Tokens::get();
    let by_feed = feed_colours(app);
    let font = egui::FontId::proportional(t.font_label);
    let words: Vec<_> = roles.iter().map(|r| ui.painter().layout_no_wrap(role_name(*r).to_string(), font.clone(), t.text)).collect();
    let cell = KEY_LINE + KEY_GAP + words.iter().map(|w| w.size().x).fold(0.0, f32::max) + 2.0 * KEY_GAP;
    let columns = if roles.len() > 2 && ui.available_width() >= 2.0 * cell { 2 } else { 1 };
    let height = crate::ui_kit::row_height() * 0.8;
    let rows = roles.len().div_ceil(columns);
    let (all, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), rows as f32 * height), egui::Sense::hover());
    for (i, (role, word)) in roles.into_iter().zip(words).enumerate() {
        // Down the first column, then the second.
        let (column, row) = (i / rows.max(1), i % rows.max(1));
        let at = all.min + egui::vec2(column as f32 * cell, row as f32 * height);
        let spot = egui::Rect::from_min_size(at, egui::vec2(cell.min(all.right() - at.x), height));
        let ends = [spot.left_center(), spot.left_center() + egui::vec2(KEY_LINE, 0.0)];
        let stroke = Stroke::new(3.0, role_colour(&t, role));
        if role == ShownRole::Rapid {
            ui.painter().extend(egui::Shape::dashed_line(&ends, stroke, 7.0, 4.0));
        } else if role == ShownRole::Cut && by_feed {
            // Cuts take the feed scale: its key is in the viewport's legend corner.
            let middle = spot.left_center() + egui::vec2(KEY_LINE * 0.5, 0.0);
            ui.painter().line_segment([ends[0], middle], Stroke::new(3.0, feed_colour(&t, 0.0)));
            ui.painter().line_segment([middle, ends[1]], Stroke::new(3.0, feed_colour(&t, 1.0)));
        } else {
            ui.painter().line_segment(ends, stroke);
        }
        let place = egui::pos2(ends[1].x + KEY_GAP, spot.center().y - word.size().y * 0.5);
        crate::scenario::publish_target(&format!("cam:move-key:{}", role.index()), egui::Rect::from_min_size(place, word.size()));
        ui.painter().galley(place, word, t.text);
        ui.interact(spot, ui.scope_id().with(("cam_move_key", role.index())), egui::Sense::hover()).on_hover_text(role_hint(role));
    }
}

fn faded(c: Color32) -> Color32 {
    c.gamma_multiply(0.35)
}

/// How a saved operation's out-of-date toolpath is drawn.
const OUT_OF_DATE: Look = Look { cut: 1.0, rapid: 1.0, faded: true };

/// Points the model scene holds for all toolpaths' moves at most; past it the rest is left out
/// (64 MB of lines on the graphics card).
const MAX_SCENE_POINTS: usize = 2_000_000;

/// The slowest and fastest feed the cuts are coloured by.
type FeedRange = Option<(f64, f64)>;

/// What the model scene draws of the toolpaths: their moves, as lines on the graphics card, kept
/// while the camera moves. Projecting every point and making its line again on the processor in
/// every frame made an orbit, pan or zoom crawl with a 3D toolpath shown (George, 2026-12-17:
/// "this is really choppy ... when trying to move the part around and zoom in and out"). Finding
/// marks and the tool axis stay in [`paint`]: they are few.
#[derive(Clone, Default)]
struct ScenePlan {
    /// The design the plan was made for.
    document: String,
    /// Changes whenever anything drawn changes; part of the model scene's key.
    key: u64,
    /// Each drawn toolpath's paths and look, in drawing order (the picked one last, on top).
    drawn: Vec<(std::sync::Arc<Vec<DisplayPath>>, Look, FeedRange)>,
    /// Physical pixels per egui point (the card's line widths are in pixels).
    ppp: f32,
}

thread_local! {
    /// The window thread's plan: the frame that prepares it builds the model scene on it.
    static SCENE_PLAN: std::cell::RefCell<Option<ScenePlan>> = const { std::cell::RefCell::new(None) };
}

/// The colours the drawn moves have now, by role and feed: what [`add_to_scene`] gives them.
pub(crate) fn colours_now(app: &SolveApp) -> impl Fn(ShownRole, f64) -> Color32 {
    let by_feed = if feed_colours(app) { feed_range(&shown_toolpaths(&app.session)) } else { None };
    let t = Tokens::get();
    move |role, feed| match by_feed {
        Some(range) if role == ShownRole::Cut => feed_colour(&t, feed_place(feed, range)),
        _ => role_colour(&t, role),
    }
}

/// Works out what the toolpaths look like this frame for the model scene ([`add_to_scene`]);
/// call it before the model scene's key is taken. Cheap: the paths are shared, not copied.
pub(crate) fn prepare(app: &SolveApp, ctx: &egui::Context) {
    use std::hash::{Hash, Hasher};
    let on = drawn(app, ctx);
    let toolpaths = if on { drawn_toolpaths(app) } else { Vec::new() };
    // Out of date first, under the current ones.
    let mut plan: Vec<_> = if on { out_of_date(app) } else { Vec::new() }.into_iter().map(|tp| (tp.paths, OUT_OF_DATE, None)).collect();
    let picked = picked(ctx).filter(|p| toolpaths.iter().any(|tp| tp.operation != *p));
    let by_feed = if feed_colours(app) { feed_range(&toolpaths) } else { None };
    let stale = draft_shown(app).filter(|(_, current)| !current).map(|(d, _)| d.operation);
    let (on_top, rest): (Vec<_>, Vec<_>) = toolpaths.iter().partition(|tp| picked.as_deref() == Some(tp.operation.as_str()));
    for tp in rest.into_iter().chain(on_top) {
        let mut look = look(picked.as_deref(), &tp.operation);
        look.faded |= stale.as_deref() == Some(tp.operation.as_str());
        plan.push((tp.paths.clone(), look, by_feed));
    }
    let ppp = ctx.pixels_per_point();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ppp.to_bits().hash(&mut h);
    for (paths, look, by_feed) in &plan {
        let range = by_feed.map(|(a, b)| (a.to_bits(), b.to_bits()));
        (std::sync::Arc::as_ptr(paths) as usize, look.cut.to_bits(), look.rapid.to_bits(), look.faded, range).hash(&mut h);
    }
    let key = if plan.is_empty() { 0 } else { h.finish() };
    // The paths are kept, so that no others can take their address while the key is by it.
    SCENE_PLAN.set(Some(ScenePlan { document: app.session.document_id.clone(), key, drawn: plan, ppp }));
}

/// What [`add_to_scene`] draws, as one number, for the model scene's key.
pub(crate) fn scene_key(app: &SolveApp) -> u64 {
    SCENE_PLAN.with_borrow(|plan| plan.as_ref().filter(|p| p.document == app.session.document_id).map_or(0, |p| p.key))
}

/// The shown toolpaths' moves into the model scene, drawn over everything as they were when drawn
/// on the processor ([`prepare`] says which and how).
pub(crate) fn add_to_scene(app: &SolveApp, sc: &mut crate::gpu::GpuScene) {
    let Some(plan) = SCENE_PLAN.with_borrow(|plan| plan.clone()).filter(|p| p.document == app.session.document_id) else { return };
    let t = Tokens::get();
    let mut budget = MAX_SCENE_POINTS;
    for (paths, look, by_feed) in &plan.drawn {
        for path in paths.iter() {
            if budget < path.points.len() {
                return;
            }
            budget -= path.points.len();
            let c = sc.color(crate::viewport::c4(move_colour(&t, path, *look, *by_feed)));
            for w in path.points.windows(2) {
                let [a, b] = w else { continue };
                if path.rapid {
                    sc.dashed_line(a.to_f32(), b.to_f32(), c, look.rapid * plan.ppp, RAPID_DASH.map(|l| l * plan.ppp));
                } else {
                    sc.line(a.to_f32(), b.to_f32(), c, look.cut * plan.ppp, true);
                }
            }
        }
    }
}

/// The colour a path is drawn in. Coloured by feed, the cuts take the feed scale; every other kind
/// keeps its colour.
fn move_colour(t: &Tokens, path: &DisplayPath, look: Look, by_feed: FeedRange) -> Color32 {
    let colour = match by_feed {
        Some(range) if path.role == ShownRole::Cut => feed_colour(t, feed_place(path.feed, range)),
        _ => role_colour(t, path.role),
    };
    if look.faded { faded(colour) } else { colour }
}

/// Draws the current toolpaths of the open design: with a graphics card, only what the model scene
/// does not ([`add_to_scene`]).
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, proj: &Proj) {
    if !drawn(app, painter.ctx()) {
        return;
    }
    let toolpaths = drawn_toolpaths(app);
    let out_of_date = out_of_date(app);
    if toolpaths.is_empty() && out_of_date.is_empty() {
        return;
    }
    let t = Tokens::get();
    // The picked operation stands out only among others.
    let picked = picked(painter.ctx()).filter(|p| toolpaths.iter().any(|tp| tp.operation != *p));
    let on_card = app.viewport.gpu.is_some();
    let mut budget = MAX_POINTS_PER_FRAME;
    // Saved operations whose toolpaths something changed: the last one, faded, until the new one
    // is made (George, 2026-12-08: the old path marked out of date). Under the current ones.
    for path in out_of_date.iter().flat_map(|tp| tp.paths.iter()).filter(|_| !on_card) {
        if budget < path.points.len() {
            return;
        }
        budget -= path.points.len();
        draw(painter, proj, path, Stroke::new(OUT_OF_DATE.cut, move_colour(&t, path, OUT_OF_DATE, None)));
    }
    let by_feed = if feed_colours(app) { feed_range(&toolpaths) } else { None };
    // The picked operation last, so it is drawn on top of the others.
    let (on_top, rest): (Vec<_>, Vec<_>) = toolpaths.iter().partition(|tp| picked.as_deref() == Some(tp.operation.as_str()));
    // The open form's toolpath while a newer one is being made: faded, as out of date.
    let stale = draft_shown(app).filter(|(_, current)| !current).map(|(d, _)| d.operation);
    for tp in rest.into_iter().chain(on_top) {
        let mut look = look(picked.as_deref(), &tp.operation);
        look.faded |= stale.as_deref() == Some(tp.operation.as_str());
        let shade = |c: Color32| if look.faded { faded(c) } else { c };
        for path in tp.paths.iter().filter(|_| !on_card) {
            if budget < path.points.len() {
                return;
            }
            budget -= path.points.len();
            let width = if path.rapid { look.rapid } else { look.cut };
            draw(painter, proj, path, Stroke::new(width, move_colour(&t, path, look, by_feed)));
        }
        if let Some((at, axis)) = tp.axis {
            // In the text colour: blue is for cutting only.
            draw_axis(painter, proj, at, axis, Stroke::new(look.cut, shade(t.text)));
        }
        let mark = if picked.is_none() || picked.as_deref() == Some(tp.operation.as_str()) { t.warning } else { faded(t.warning) };
        for f in tp.findings.iter() {
            draw_finding(painter, proj, f, Stroke::new(2.0, mark));
        }
    }
    crate::manufacture_toolpath_pick::paint(painter, proj, &toolpaths);
}

/// Radius of a finding's mark on screen, points.
const FINDING_MARK: f32 = 7.0;

/// A finding's place: a ring with a dot, a fixed size on screen.
fn draw_finding(painter: &egui::Painter, proj: &Proj, f: &ShownFinding, stroke: Stroke) {
    if let Some(at) = proj.to_screen(f.at) {
        painter.circle_stroke(at, FINDING_MARK, stroke);
        painter.circle_filled(at, 1.5, stroke.color);
    }
}

/// The findings of `operation`'s current toolpath (none when it has none, or none is made).
fn findings_of(app: &SolveApp, operation: &str) -> Vec<ShownFinding> {
    shown_toolpaths(&app.session).into_iter().find(|tp| tp.operation == operation).map(|tp| tp.findings.to_vec()).unwrap_or_default()
}

/// How many findings `operation`'s current toolpath has: the count shown beside it in the tree.
pub(crate) fn findings_count(app: &SolveApp, operation: &str) -> usize {
    findings_of(app, operation).len()
}

/// Degrees, rounded, from radians, for the words of a finding.
fn degrees(radians: f64) -> String {
    format!("{:.0}", radians * (180.0 / std::f64::consts::PI))
}

fn millimetres(v: f64) -> String {
    format!("{v:.2}")
}

/// A length as `write` gives it (the design's units), the other of inches and mm after it.
fn both_units(mm: f64, write: &dyn Fn(f64) -> String) -> String {
    use solidcraft_engine::doc::display_units::format_length;
    let shown = write(mm);
    let other = if shown.ends_with("mm") { format_length(mm, "in", 4) } else { format_length(mm, "mm", 3) };
    format!("{shown} ({other})")
}

/// One finding in words, lengths in a note in mm.
#[cfg_attr(not(test), expect(dead_code, reason = "only the tests call it until the findings list (#137) does; remove this then"))]
pub(crate) fn finding_text(kind: &FindingKind) -> String {
    finding_text_with(kind, &|mm| format!("{} mm", millimetres(mm)))
}

/// One finding in words, a note's lengths written by `length` (mm in, the design's units out).
pub(crate) fn finding_text_with(kind: &FindingKind, length: &dyn Fn(f64) -> String) -> String {
    match kind {
        FindingKind::CornerEngagement { angle, .. } => tr!("ui.cam.finding.corner_engagement", angle = &degrees(*angle)).to_string(),
        FindingKind::EngagementOverLimit { angle, limit, length, spots, longest } if *spots > 1 => tr!(
            "ui.cam.finding.engagement_over_limit_spots",
            spots = &spots.to_string(),
            longest = &millimetres(*longest),
            length = &millimetres(*length),
            angle = &degrees(*angle),
            limit = &degrees(*limit)
        )
        .to_string(),
        FindingKind::EngagementOverLimit { angle, limit, length, .. } => {
            tr!("ui.cam.finding.engagement_over_limit", angle = &degrees(*angle), limit = &degrees(*limit), length = &millimetres(*length))
                .to_string()
        }
        FindingKind::NoEntry { helix_diameter } => tr!("ui.cam.finding.no_entry", diameter = &millimetres(*helix_diameter)).to_string(),
        FindingKind::Unreached => tr!("ui.cam.finding.unreached").to_string(),
        FindingKind::TooNarrow { needs } => tr!("ui.cam.finding.too_narrow", needs = &millimetres(*needs)).to_string(),
        FindingKind::CoreLeft { diameter, loose: true } => tr!("ui.cam.finding.core_loose", diameter = &both_units(*diameter, length)).to_string(),
        FindingKind::CoreLeft { diameter, loose: false } => tr!("ui.cam.finding.core_left", diameter = &both_units(*diameter, length)).to_string(),
        FindingKind::EditSkipped { edit, why } => tr!("ui.cam.finding.edit_skipped", edit = edit, why = &skip_reason_text(*why)).to_string(),
        FindingKind::HolderLimited { lift } => tr!("ui.cam.finding.holder_limited", lift = &millimetres(*lift)).to_string(),
        FindingKind::EditLeftUncut { edit, length } => tr!("ui.cam.finding.edit_left_uncut", edit = edit, length = &millimetres(*length)).to_string(),
        FindingKind::ProbeCycleLeftOut { feature, .. } => tr!("ui.cam.finding.probe_cycle_left_out", feature = feature).to_string(),
        FindingKind::ScribeLineLeftOut { line, why } if line.is_empty() => tr!("ui.cam.finding.scribe_nothing", why = why).to_string(),
        FindingKind::ScribeLineLeftOut { line, why } => tr!("ui.cam.finding.scribe_line_left_out", line = line, why = why).to_string(),
        // The strategy's own sentence (cam-model `FindingKind::Note`).
        FindingKind::Note { text, lengths } => solidcraft_engine::doc::manufacture::model::note_text(text, lengths, length),
        // The strategy's own sentence for an operation that cut nothing.
        FindingKind::NotMade { why, lengths } | FindingKind::LeftUncut { why, lengths } => {
            solidcraft_engine::doc::manufacture::model::note_text(why, lengths, length)
        }
        FindingKind::PickLeftOut { why, .. } => tr!("ui.cam.finding.pick_left_out", why = why).to_string(),
        FindingKind::DeeperThanFlutes { cut, flutes } => {
            tr!("ui.cam.finding.deeper_than_flutes", cut = &length(*cut), flutes = &length(*flutes)).to_string()
        }
        FindingKind::PartNotKept { why, .. } => tr!("ui.cam.finding.part_not_kept", why = why).to_string(),
        FindingKind::ChamferWidthUnconfirmed { width, modelled } => {
            tr!("ui.cam.finding.chamfer_width_unconfirmed", width = &length(*width), modelled = &length(*modelled)).to_string()
        }
        FindingKind::DrillsIntoFixture { fixture, depth } => {
            tr!("ui.cam.finding.drills_into_fixture", fixture = fixture, depth = &length(*depth)).to_string()
        }
        // No length: a hole or a piece of floor.
        FindingKind::FixtureBlocked { fixture, length } if *length <= 0.0 => tr!("ui.cam.finding.fixture_in_the_way", fixture = fixture).to_string(),
        FindingKind::FixtureBlocked { fixture, length } => {
            tr!("ui.cam.finding.fixture_blocked", fixture = fixture, length = &millimetres(*length)).to_string()
        }
        FindingKind::PartBlocked { body, length: by } => tr!("ui.cam.finding.part_blocked", body = body, length = &length(*by)).to_string(),
        FindingKind::FixtureUnchecked { fixture, reason } => tr!("ui.cam.finding.fixture_unchecked", fixture = fixture, reason = reason).to_string(),
        FindingKind::UnroughedStock { length } => tr!("ui.cam.finding.unroughed_stock", length = &millimetres(*length)).to_string(),
        FindingKind::HoleNotOpen { stands } => tr!("ui.cam.finding.hole_not_open", stands = &millimetres(*stands)).to_string(),
        FindingKind::HeightUnresolved { height, why } => tr!("ui.cam.finding.height_unresolved", height = height, why = why).to_string(),
        // One sentence quoting the text as cut, shared with the setup sheet (cam-model).
        FindingKind::EngraveCharsLeftOut { cut, left_out } => solidcraft_engine::doc::manufacture::model::engrave_left_out_text(cut, left_out),
        FindingKind::ZeroPicksMoved { by, why } if why.is_empty() => tr!("ui.cam.finding.zero_picks_moved", by = &length(*by)).to_string(),
        FindingKind::ZeroPicksMoved { why, .. } => tr!("ui.cam.finding.zero_picks_unread", why = why).to_string(),
        FindingKind::LockedNotChecked => tr!("ui.cam.finding.locked_not_checked").to_string(),
        FindingKind::LockedModelChanged { import } => tr!("ui.cam.finding.locked_model_changed", model = import).to_string(),
        FindingKind::LockedMovesMissing => tr!("ui.cam.finding.locked_moves_missing").to_string(),
        FindingKind::LockedHolderUnproved { reason } => tr!("ui.cam.finding.locked_holder_unproved", reason = reason).to_string(),
        FindingKind::ManualPassThrough { lines, moves: true } => {
            tr!("ui.cam.finding.manual_pass_through_moves", lines = &lines.to_string()).to_string()
        }
        FindingKind::ManualPassThrough { lines, moves: false } => tr!("ui.cam.finding.manual_pass_through", lines = &lines.to_string()).to_string(),
        FindingKind::ImportGap { text } => tr!("ui.cam.finding.import_gap", text = text).to_string(),
        FindingKind::ImportNotCompared => tr!("ui.cam.finding.import_not_compared").to_string(),
        FindingKind::ImportOriginalActive { original } => tr!("ui.cam.finding.import_original_active", original = original).to_string(),
        FindingKind::ImportCutsDeeper { by, cell, at_least: false } => {
            tr!("ui.cam.finding.import_cuts_deeper", by = &length(*by), cell = &length(*cell)).to_string()
        }
        FindingKind::ImportCutsDeeper { by, cell, at_least: true } => {
            tr!("ui.cam.finding.import_cuts_deeper_at_least", by = &length(*by), cell = &length(*cell)).to_string()
        }
        FindingKind::ImportLeavesMore { by, cell, at_least: false } => {
            tr!("ui.cam.finding.import_leaves_more", by = &length(*by), cell = &length(*cell)).to_string()
        }
        FindingKind::ImportLeavesMore { by, cell, at_least: true } => {
            tr!("ui.cam.finding.import_leaves_more_at_least", by = &length(*by), cell = &length(*cell)).to_string()
        }
        FindingKind::ImportCompareCoarse { cell } => tr!("ui.cam.finding.import_compare_coarse", cell = &length(*cell)).to_string(),
        FindingKind::AngleProbeNotFirst { before } => tr!("ui.cam.finding.angle_probe_not_first", before = before).to_string(),
        FindingKind::Other => tr!("ui.cam.finding.other").to_string(),
    }
}

/// Why an edit was skipped, in words that finish the sentence of `ui.cam.finding.edit_skipped`.
fn skip_reason_text(why: SkipReason) -> String {
    match why {
        SkipReason::PassNotFound => tr!("ui.cam.edit_skip.pass_not_found"),
        SkipReason::LeftNothing => tr!("ui.cam.edit_skip.left_nothing"),
        SkipReason::WouldGouge => tr!("ui.cam.edit_skip.would_gouge"),
        SkipReason::NotEditableHere => tr!("ui.cam.edit_skip.not_editable_here"),
        SkipReason::CutsUnclearedLevel => tr!("ui.cam.edit_skip.cuts_uncleared_level"),
        SkipReason::BoundaryUnreadable => tr!("ui.cam.edit_skip.boundary_unreadable"),
        SkipReason::Other => tr!("ui.cam.edit_skip.other"),
    }
    .to_string()
}

/// The command that makes toolpaths, for a Generate button or ribbon action: give it
/// `{"operation": id}` for one operation or `{"setup": id}` for every operation of a setup, and
/// pass its answer to [`note_generate`] so failures show on the operations' rows.
pub(crate) const GENERATE_COMMAND: &str = "cam.operation.generate";

/// Whether [`operation_badge`] has anything to draw for `operation` (so a tree can leave the
/// line out rather than draw an empty one).
pub(crate) fn has_badge(app: &SolveApp, ctx: &egui::Context, operation: &str) -> bool {
    failure(ctx, operation).is_some() || findings_count(app, operation) > 0
}

/// An operation's toolpath status for its row in a tree, drawn in `ui` as one line: why the last
/// Generate could not make it, else how many warnings its toolpath has, else nothing. True when
/// the line was clicked (pick the operation then: its warnings are listed under the tree).
pub(crate) fn operation_badge(app: &SolveApp, ui: &mut egui::Ui, operation: &str) -> bool {
    if let Some(error) = failure(ui.ctx(), operation) {
        let r = crate::ui_kit::text(
            ui,
            &tr!("ui.cam.toolpath_failed", error = crate::manufacture_window::shop_error(&error)),
            crate::ui_kit::Text::Error(&format!("cam_failed_{operation}")),
        );
        return r.interact(egui::Sense::click()).clicked();
    }
    let found = findings_count(app, operation);
    if found == 0 {
        return false;
    }
    let r = crate::ui_kit::text(
        ui,
        &tr!("ui.cam.findings_count", count = &found.to_string()),
        crate::ui_kit::Text::Report(&format!("cam_findings_{operation}"), true),
    );
    r.interact(egui::Sense::click()).clicked()
}

/// The picked operation's findings, one line each, under the tree. Nothing when it has none.
pub(crate) fn findings_list(app: &SolveApp, ui: &mut egui::Ui, operation: &str) {
    let findings = findings_of(app, operation);
    if findings.is_empty() {
        return;
    }
    crate::ui_kit::text(ui, &tr!("ui.cam.findings_heading", count = &findings.len().to_string()), crate::ui_kit::Text::Heading("cam_findings"));
    let units = crate::length_input::unit(&app.session.doc);
    let length = |mm: f64| solidcraft_engine::doc::display_units::format_length(mm, units, 3);
    for (i, f) in findings.iter().enumerate() {
        crate::ui_kit::text(ui, &finding_text_with(&f.kind, &length), crate::ui_kit::Text::Report(&format!("cam_finding_{i}"), false));
    }
}

/// Length of the tool axis arrow on screen, points.
const AXIS_ARROW: f32 = 36.0;

/// The tool axis at the toolpath's start: an arrow from the tool tip toward the shank, a fixed
/// length on screen whatever the zoom (a tilted 3+2 operation's arrow leans with its plane).
fn draw_axis(painter: &egui::Painter, proj: &Proj, at: solidcraft_kernel::api::Vec3, axis: solidcraft_kernel::api::Vec3, stroke: Stroke) {
    let (Some(a), Some(b)) = (proj.to_screen(at), proj.to_screen(at + axis)) else { return };
    let v = b - a;
    let l = v.length();
    if !(l.is_finite() && l > 0.5) {
        // Straight at the eye: a ring marks where the tool comes down.
        painter.circle_stroke(a, 5.0, stroke);
        return;
    }
    painter.arrow(a, v * (AXIS_ARROW / l), stroke);
}

/// A rapid's dash and the gap after it, points.
pub(crate) const RAPID_DASH: [f32; 2] = [6.0, 4.0];

fn draw(painter: &egui::Painter, proj: &Proj, path: &DisplayPath, stroke: Stroke) {
    // A point behind the eye breaks the line there.
    let mut run: Vec<Pos2> = Vec::with_capacity(path.points.len());
    let flush = |run: &mut Vec<Pos2>| {
        if run.len() >= 2 {
            if path.rapid {
                painter.extend(egui::Shape::dashed_line(run, stroke, RAPID_DASH[0], RAPID_DASH[1]));
            } else {
                painter.add(egui::Shape::line(std::mem::take(run), stroke));
            }
        }
        run.clear();
    };
    for p in &path.points {
        match proj.to_screen(*p) {
            Some(s) => run.push(s),
            None => flush(&mut run),
        }
    }
    flush(&mut run);
}

#[cfg(test)]
#[path = "manufacture_toolpath_view_tests.rs"]
pub(crate) mod tests;

/// How long the current toolpaths cut for, read once for all the rows of the tree. `None` for one
/// that cuts nothing.
pub(crate) struct CutTimes(HashMap<String, Option<CutTime>>);

/// What a row says of how long the current toolpaths of its operations cut for.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CutTimeLine {
    /// The time as the row shows it; a `+` after it while some toolpaths are not in it.
    pub short: String,
    /// The time with what is counted in it, for the hover.
    pub words: String,
}

/// `time` as a cycle time is read, and in words that say what is counted in it.
pub(crate) fn cut_time_words(time: &CutTime) -> (String, String) {
    let clock = crate::manufacture_actions::cut_clock(time.total());
    let words =
        if time.rapid_s.is_some() { tr!("ui.cam.cut_time_hint", time = &clock) } else { tr!("ui.cam.cut_time_hint_no_machine", time = &clock) };
    let vises = if time.vises > 1 { format!("\n{}", tr!("ui.cam.cut_time_vises", count = &time.vises.to_string())) } else { String::new() };
    // Short 3D moves never get up to their feed: the real time can be well over this one.
    (clock, format!("{words}{vises}\n{}", tr!("ui.cam.cut_time_longer")))
}

impl CutTimes {
    pub(crate) fn of(app: &SolveApp) -> Self {
        let made = shown_toolpaths(&app.session).into_iter().map(|tp| {
            let empty = tp.findings.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. }));
            (tp.operation, (!empty).then_some(tp.cut_time))
        });
        Self(made.collect())
    }

    /// How long the current toolpaths of `ops` cut for: one operation's time, or a setup's total.
    /// `None` while none of them has moves that take time.
    pub(crate) fn cut_time(&self, ops: &[&str]) -> Option<CutTimeLine> {
        let mut total = CutTime { feed_s: 0.0, rapid_s: Some(0.0), vises: 1 };
        for time in ops.iter().filter_map(|o| self.0.get(*o).copied().flatten()) {
            total.feed_s += time.feed_s;
            total.vises = total.vises.max(time.vises);
            total.rapid_s = total.rapid_s.zip(time.rapid_s).map(|(a, b)| a + b);
        }
        if !(total.total() > 0.0) {
            return None;
        }
        let (mut short, mut words) = cut_time_words(&total);
        let missing = ops.iter().filter(|o| !self.0.contains_key(**o)).count();
        if missing > 0 {
            short.push('+');
            words = format!("{words}\n{}", tr!("ui.cam.cut_time_missing", count = &missing.to_string()));
        }
        Some(CutTimeLine { short, words })
    }
}
