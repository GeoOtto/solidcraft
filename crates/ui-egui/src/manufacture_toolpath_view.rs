//! Generated toolpaths drawn over the model, in the viewport's overlay pass (no camera of its
//! own: [`Proj`] is the one `navigation::handle` drives). Each kind of move is drawn in its own
//! colour (George, 2026-12-11: only cutting blue; `Tokens::toolpath_moves`, keyed under the
//! window's Toolpaths section by [`colour_key`]). Rapids are dashed, moves at feed solid;
//! a toolpath is hidden until its operation is selected in the Manufacture window or its eye is
//! opened there; among several, the picked operation's is drawn in the selection colour and the
//! others dimmed. The engine gives the paths already placed in the design (`shown_toolpaths`): nothing
//! here measures or decides geometry.
//!
//! With "Colour by feed" on, each move at feed is drawn in the theme's sequential analysis scale
//! (`analysis.curvature`: dark blue to light yellow, its lightness rising the whole way, so it
//! reads without hue too) from the slowest feed of the shown toolpaths to the fastest, with the
//! key in the viewport's analysis legend corner. Rapids stay dashed.

use std::collections::HashMap;

use cad_geom::det::DetMath;
use egui::{Color32, Pos2, Stroke};

use crate::SolveApp;
use crate::ui_kit::BackingTooltipExt as _;
use crate::viewport::Proj;
use solidcraft_engine::cmd::manufacture_toolpath::{CutTime, DisplayPath, ShownFinding, ShownRole, ShownToolpath, shown_toolpaths};
use solidcraft_engine::doc::manufacture::model::{FindingKind, Level, PasteCheck, SkipReason};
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

fn selected_id() -> egui::Id {
    egui::Id::unique("manufacture_toolpath_view.selected")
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

type Ops = std::collections::BTreeSet<String>;

/// The operations whose toolpaths show because they are selected in the Manufacture tree: the
/// picked operations, or every operation of the picked setup. A toolpath is hidden until its
/// operation is selected, and stays hidden while its eye is off.
pub(crate) fn set_selected(ctx: &egui::Context, operations: &[String]) {
    ctx.data_mut(|d| d.insert_temp(selected_id(), operations.iter().cloned().collect::<Ops>()));
}

fn selected(ctx: &egui::Context) -> Ops {
    ctx.data(|d| d.get_temp::<Ops>(selected_id()).unwrap_or_default())
}

#[cfg(test)]
pub(crate) fn selected_operations(ctx: &egui::Context) -> Vec<String> {
    selected(ctx).into_iter().collect()
}

fn hidden(ctx: &egui::Context) -> Ops {
    ctx.data(|d| d.get_temp::<Ops>(hidden_id()).unwrap_or_default())
}

/// Operation `op`'s eye in the Manufacture tree. On (as every eye starts): its toolpath shows
/// while the operation (or its setup) is selected. Off: hidden, selected or not (George,
/// 2026-12-10: "when i have the eyeball off it should hide everything"). Kept for the session,
/// not saved in the design.
pub(crate) fn op_shown(ctx: &egui::Context, op: &str) -> bool {
    !hidden(ctx).contains(op)
}

/// Turns the eyes of `ops` on or off (one operation's eye, or every operation of a setup).
pub(crate) fn set_ops_shown(ctx: &egui::Context, ops: &[&str], shown: bool) {
    let mut h = hidden(ctx);
    for op in ops {
        if shown {
            h.remove(*op);
        } else {
            h.insert((*op).to_string());
        }
    }
    ctx.data_mut(|d| d.insert_temp(hidden_id(), h));
}

/// A setup's eye: on while any of its operations' eyes is on, so a click on it turns them all
/// off and hides everything under it; off once all are off, and a click turns them all on.
pub(crate) fn setup_shown(ctx: &egui::Context, ops: &[&str]) -> bool {
    let h = hidden(ctx);
    ops.is_empty() || ops.iter().any(|op| !h.contains(*op))
}

/// The toolpaths drawn now: the current ones whose operations are selected, eyes off left out. Anything that picks or measures toolpaths in the view uses this set, so a hidden one
/// can't be clicked.
pub(crate) fn drawn_toolpaths(app: &SolveApp, ctx: &egui::Context) -> Vec<ShownToolpath> {
    if picking_on_model(ctx) || crate::manufacture_playback_view::in_place_of_toolpaths(app, ctx) {
        return Vec::new();
    }
    let (h, s) = (hidden(ctx), selected(ctx));
    // An open operation form's toolpath is drawn in place of the saved one.
    let draft = draft_shown(app);
    let mut drawn: Vec<ShownToolpath> = shown_toolpaths(&app.session)
        .into_iter()
        .filter(|tp| draft.as_ref().is_none_or(|(d, _)| d.operation != tp.operation) && !retyped(app, &tp.operation))
        .filter(|tp| s.contains(&tp.operation) && !h.contains(&tp.operation))
        .collect();
    drawn.extend(draft.filter(|(d, _)| !h.contains(&d.operation)).map(|(d, _)| d));
    drawn
}

fn picking_id() -> egui::Id {
    egui::Id::unique("manufacture_toolpath_view.picking")
}

/// Hide every toolpath while an operation form waits for a click on the model (a height, George
/// 2026-12-09), so the paths neither hide the part nor take the click. Called each frame the
/// pick waits; the toolpaths come back on their own the frame after it stops, and the eyes and
/// tree selection are left as they were.
pub(crate) fn hide_while_picking(ctx: &egui::Context) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(picking_id(), frame));
}

/// Whether a form is waiting for a click on the model (this frame or the last).
pub(crate) fn picking_on_model(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<u64>(picking_id())).is_some_and(|f| f + 1 >= ctx.cumulative_frame_nr())
}

/// The saved operations' toolpaths that are out of date now, of the operations drawn (selected,
/// eye on), drawn faded until made again (George, 2026-12-08: the old path marked out of date):
/// not the open form's operation, whose draft is drawn in its place. Never picked or measured.
fn out_of_date_drawn(app: &SolveApp, ctx: &egui::Context) -> Vec<ShownToolpath> {
    if picking_on_model(ctx) || crate::manufacture_playback_view::in_place_of_toolpaths(app, ctx) {
        return Vec::new();
    }
    let (h, s) = (hidden(ctx), selected(ctx));
    let draft = draft_shown(app).map(|(d, _)| d.operation);
    solidcraft_engine::cmd::manufacture_toolpath::out_of_date_toolpaths(&app.session)
        .into_iter()
        .filter(|tp| draft.as_deref() != Some(tp.operation.as_str()) && !retyped(app, &tp.operation))
        .filter(|tp| s.contains(&tp.operation) && !h.contains(&tp.operation))
        .collect()
}

/// How an out-of-date toolpath is drawn: thin and faded.
const OUT_OF_DATE: Look = Look { cut: 1.0, rapid: 1.0, faded: true };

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

/// Where the tool starts and its axis (tip to shank) in the toolpath of `operation`: the open
/// form's as made while it is typed, else the one drawn or kept for the operation.
pub(crate) fn start_of(
    app: &SolveApp,
    ctx: &egui::Context,
    operation: Option<&str>,
) -> Option<(solidcraft_kernel::api::Vec3, solidcraft_kernel::api::Vec3)> {
    if let Some((live, _)) = draft_shown(app) {
        return live.axis;
    }
    let operation = operation?;
    drawn_toolpaths(app, ctx).iter().find(|tp| tp.operation == operation)?.axis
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

/// An operation of one design ([`solidcraft_engine::Session::uid`]): two open designs can have
/// operations of the same id.
type OfDesign = (u64, String);

/// Which of `operation`'s picks `reference` is: the pick list it is in ("edges", "holes", ...)
/// and its place there, from 1.
fn pick_of(app: &SolveApp, operation: &str, reference: &str) -> Option<(String, usize)> {
    fn find(v: &serde_json::Value, reference: &str) -> Option<(String, usize)> {
        match v {
            serde_json::Value::Object(m) => m.iter().find_map(|(k, v)| match v {
                serde_json::Value::Array(items) => items
                    .iter()
                    .position(|i| i.as_str() == Some(reference))
                    .map(|n| (k.clone(), n + 1))
                    .or_else(|| items.iter().find_map(|i| find(i, reference))),
                other => find(other, reference),
            }),
            serde_json::Value::Array(items) => items.iter().find_map(|i| find(i, reference)),
            _ => None,
        }
    }
    let mfg = &app.session.doc.manufacture;
    let (si, oi) = mfg.find_operation(operation)?;
    let op = mfg.setups.get(si)?.operations.get(oi)?;
    find(&serde_json::to_value(&op.kind).ok()?, reference)
}

/// A Generate error said in the shop's words, for an operation's row: [`shop_words_with`] with
/// the operation's own picks.
pub(crate) fn shop_words(app: &SolveApp, operation: &str, error: &str) -> String {
    shop_words_with(error, |r| pick_of(app, operation, r))
}

/// `error` without the command's name, the operation's stored name or a `(cam....)` hint, and
/// with each picked face or edge's stored name (`body::name`) said as which pick it is ("picked
/// edge 2"), from `pick` (the pick list's name and the place in it, from 1).
pub(crate) fn shop_words_with(error: &str, pick: impl Fn(&str) -> Option<(String, usize)>) -> String {
    let mut e = error.trim();
    if let Some(rest) = e.strip_prefix("invalid parameters for `")
        && let Some(i) = rest.find("`: ")
    {
        e = &rest[i + 3..];
    }
    if let Some(rest) = e.strip_prefix("operation \"")
        && let Some(i) = rest.find("\": ")
    {
        e = &rest[i + 3..];
    }
    let mut out = String::new();
    let mut rest = e;
    while let Some(open) = rest.find('`') {
        let Some(len) = rest[open + 1..].find('`') else { break };
        let quoted = &rest[open + 1..open + 1 + len];
        out.push_str(&rest[..open]);
        if quoted.contains("::") {
            let words = match pick(quoted) {
                Some((list, n)) => match list.as_str() {
                    "edges" | "curves" => tr!("ui.cam.picked_edge", n = &n.to_string()),
                    "holes" => tr!("ui.cam.picked_hole", n = &n.to_string()),
                    _ => tr!("ui.cam.picked_face", n = &n.to_string()),
                },
                None => tr!("ui.cam.picked_item").to_string(),
            };
            out.push_str(&words);
        } else {
            out.push_str(quoted);
        }
        rest = &rest[open + len + 2..];
    }
    out.push_str(rest);
    // A hint naming a command, such as "(cam.operation.generate)", is for scripts, not the shop.
    while let Some(i) = out.find("(cam.") {
        let Some(j) = out[i..].find(')') else { break };
        let from = if out[..i].ends_with(' ') { i - 1 } else { i };
        out.replace_range(from..i + j + 1, "");
    }
    out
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

/// How an operation's moves are drawn: each in its role's colour, at these widths; faded when
/// another operation is picked or a newer toolpath is being made.
#[derive(Clone, Copy, Debug)]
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

/// The kinds of moves drawn now, for [`colour_key`].
fn key_roles(app: &SolveApp, ctx: &egui::Context) -> Vec<ShownRole> {
    let mut drawn = drawn_toolpaths(app, ctx);
    drawn.extend(out_of_date_drawn(app, ctx));
    if let Some(played) = crate::manufacture_playback_view::tail_of(app, ctx) {
        drawn.extend(shown_toolpaths(&app.session).into_iter().filter(|tp| played.contains(&tp.operation)));
    }
    roles_in(&drawn)
}

/// Whether any line is drawn for [`colour_key`] to name.
pub(crate) fn has_colour_key(app: &SolveApp, ctx: &egui::Context) -> bool {
    !key_roles(app, ctx).is_empty()
}

/// The length of a colour key's line and the room between it and its word, points.
const KEY_LINE: f32 = 34.0;
const KEY_GAP: f32 = 8.0;

/// The colour key under the window's Toolpaths section: a line in each colour with its name right
/// beside it, a row each, in two columns where the panel has room (George, 2026-12-24: "Can you
/// make this a little clearer?"). Only the kinds of move drawn now, the out-of-date ones too; while
/// a playback draws only its tail, those of every toolpath it plays. Nothing while no toolpath is
/// drawn.
pub(crate) fn colour_key(app: &SolveApp, ui: &mut egui::Ui) {
    let roles = key_roles(app, ui.ctx());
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
        ui.interact(spot, ui.scope_id().with(("cam_move_key", role.index())), egui::Sense::hover()).backing_on_hover_text(role_hint(role));
    }
}

fn faded(c: Color32) -> Color32 {
    c.gamma_multiply(0.35)
}

/// Points the model scene holds for all toolpaths' moves at most; past it the rest is
/// left out (64 MB of lines on the graphics card).
const MAX_SCENE_POINTS: usize = 2_000_000;

/// What the model scene draws of the toolpaths: their moves, as lines on the graphics
/// card, kept while the camera moves. Before 2026-12-17 every point of every shown toolpath was
/// projected and its line re-made on the processor on every frame, so a 3D toolpath of a few
/// hundred thousand points made each frame of an orbit, pan or zoom crawl (George, on
/// the big plate: "this is really choppy ... when trying to move the part around and zoom in
/// and out"). Rapids, dashed, went the same way on
/// 2026-12-23: a finishing toolpath has thousands. Finding marks and the tool axis stay in
/// [`paint`]: they are few.
#[derive(Clone, Default)]
struct ScenePlan {
    /// The design the plan was made for.
    document: String,
    /// Changes whenever anything drawn changes; part of the model scene's key.
    key: u64,
    /// Each drawn toolpath's paths and look, in drawing order (the picked one last, on top).
    drawn: Vec<(std::sync::Arc<Vec<DisplayPath>>, Look)>,
    by_feed: Option<(f64, f64)>,
    /// Physical pixels per egui point (the card's line widths are in pixels).
    ppp: f32,
    behind: crate::gpu::Behind,
}

/// How lines with something solid in front of them are drawn (George, 2026-12-29: the toolpath and
/// the stock's lines showed through the part): the choice in the Manufacture panel's View menu.
pub(crate) fn lines_behind(app: &SolveApp) -> crate::gpu::Behind {
    match app.preferences.cam_lines_behind {
        1 => crate::gpu::Behind::Faint,
        2 => crate::gpu::Behind::Hidden,
        _ => crate::gpu::Behind::Shown,
    }
}

thread_local! {
    /// The window thread's plan: the frame that prepares it builds the model scene on it.
    static SCENE_PLAN: std::cell::RefCell<Option<ScenePlan>> = const { std::cell::RefCell::new(None) };
}

/// Whether the model scene on the graphics card draws the toolpaths' moves (without a
/// card, as in tests, [`paint`] draws them all).
fn drawn_on_card(app: &SolveApp) -> bool {
    app.viewport.gpu.is_some()
}

/// Works out what the toolpaths look like this frame for the model scene ([`add_to_scene`]);
/// call it before the model scene's key is taken. Cheap: the paths are shared, not copied.
pub(crate) fn prepare(app: &SolveApp, ctx: &egui::Context) {
    use std::hash::{Hash, Hasher};
    let toolpaths = drawn_toolpaths(app, ctx);
    let picked = picked(ctx).filter(|p| toolpaths.iter().any(|tp| tp.operation != *p));
    let by_feed = if feed_colours(app) { feed_range(&shown_toolpaths(&app.session)) } else { None };
    let stale = draft_shown(app).filter(|(_, current)| !current).map(|(d, _)| d.operation);
    let (on_top, rest): (Vec<_>, Vec<_>) = toolpaths.iter().partition(|tp| picked.as_deref() == Some(tp.operation.as_str()));
    let ppp = ctx.pixels_per_point();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    app.session.document_id.hash(&mut h);
    by_feed.map(|(a, b)| (a.to_bits(), b.to_bits())).hash(&mut h);
    ppp.to_bits().hash(&mut h);
    app.preferences.cam_lines_behind.hash(&mut h);
    let mut drawn = Vec::with_capacity(toolpaths.len());
    // Out of date first, under the current ones.
    for tp in out_of_date_drawn(app, ctx) {
        (std::sync::Arc::as_ptr(&tp.paths) as usize, OUT_OF_DATE.cut.to_bits(), true).hash(&mut h);
        drawn.push((tp.paths.clone(), OUT_OF_DATE));
    }
    for tp in rest.into_iter().chain(on_top) {
        let mut l = look(picked.as_deref(), &tp.operation);
        l.faded |= stale.as_deref() == Some(tp.operation.as_str());
        (std::sync::Arc::as_ptr(&tp.paths) as usize, l.cut.to_bits(), l.faded).hash(&mut h);
        drawn.push((tp.paths.clone(), l));
    }
    let key = h.finish();
    SCENE_PLAN.with_borrow_mut(|plan| {
        if plan.as_ref().is_none_or(|p| p.key != key) {
            *plan = Some(ScenePlan { document: app.session.document_id.clone(), key, drawn, by_feed, ppp, behind: lines_behind(app) });
        }
    });
}

/// What [`add_to_scene`] draws, as one number, for the model scene's key.
pub(crate) fn scene_key(app: &SolveApp) -> u64 {
    SCENE_PLAN.with_borrow(|plan| plan.as_ref().filter(|p| p.document == app.session.document_id).map_or(0, |p| p.key))
}

/// The shown toolpaths' moves into the model scene, drawn over everything as they were
/// when drawn on the processor ([`prepare`] says which and how).
pub(crate) fn add_to_scene(app: &SolveApp, sc: &mut crate::gpu::GpuScene) {
    let Some(plan) = SCENE_PLAN.with_borrow(|plan| plan.clone()).filter(|p| p.document == app.session.document_id) else { return };
    sc.behind = plan.behind;
    let t = Tokens::get();
    let mut budget = MAX_SCENE_POINTS;
    for (paths, look) in &plan.drawn {
        let shade = |c: Color32| if look.faded { faded(c) } else { c };
        let width = look.cut * plan.ppp;
        for path in paths.iter() {
            if budget < path.points.len() {
                return;
            }
            budget -= path.points.len();
            let colour = match plan.by_feed {
                Some(range) if path.role == ShownRole::Cut => feed_colour(&t, feed_place(path.feed, range)),
                _ => role_colour(&t, path.role),
            };
            let c = sc.color(crate::viewport::c4(shade(colour)));
            for w in path.points.windows(2) {
                if let [a, b] = w {
                    if path.rapid {
                        sc.dashed_line(a.to_f32(), b.to_f32(), c, look.rapid * plan.ppp, RAPID_DASH.map(|l| l * plan.ppp));
                    } else {
                        sc.line(a.to_f32(), b.to_f32(), c, width, true);
                    }
                }
            }
        }
    }
}

/// Draws the current toolpaths of the open design: with a graphics card, only what the model
/// scene does not ([`add_to_scene`]).
pub(crate) fn paint(app: &SolveApp, painter: &egui::Painter, proj: &Proj) {
    let toolpaths = drawn_toolpaths(app, painter.ctx());
    let out_of_date = out_of_date_drawn(app, painter.ctx());
    if toolpaths.is_empty() && out_of_date.is_empty() {
        return;
    }
    let on_card = drawn_on_card(app);
    let t = Tokens::get();
    // The picked operation stands out only among others.
    let picked = picked(painter.ctx()).filter(|p| toolpaths.iter().any(|tp| tp.operation != *p));
    let mut budget = MAX_POINTS_PER_FRAME;
    // The feed scale over every current toolpath, as the legend gives it, so hiding one never
    // repaints the others in other colours.
    let by_feed = if feed_colours(app) { feed_range(&shown_toolpaths(&app.session)) } else { None };
    // The picked operation last, so it is drawn on top of the others.
    let (on_top, rest): (Vec<_>, Vec<_>) = toolpaths.iter().partition(|tp| picked.as_deref() == Some(tp.operation.as_str()));
    // The open form's toolpath while a newer one is being made: faded, as out of date.
    let stale = draft_shown(app).filter(|(_, current)| !current).map(|(d, _)| d.operation);
    // Saved operations' out-of-date toolpaths: faded, under the current ones, until made again.
    for path in out_of_date.iter().flat_map(|tp| tp.paths.iter()).filter(|_| !on_card) {
        if budget < path.points.len() {
            return;
        }
        budget -= path.points.len();
        let width = if path.rapid { OUT_OF_DATE.rapid } else { OUT_OF_DATE.cut };
        draw(painter, proj, path, Stroke::new(width, faded(role_colour(&t, path.role))));
    }
    for tp in rest.into_iter().chain(on_top) {
        let mut look = look(picked.as_deref(), &tp.operation);
        look.faded |= stale.as_deref() == Some(tp.operation.as_str());
        let shade = |c: Color32| if look.faded { faded(c) } else { c };
        for path in tp.paths.iter().filter(|_| !on_card) {
            if budget < path.points.len() {
                return;
            }
            budget -= path.points.len();
            // Coloured by feed, the cuts take the feed scale; every other kind keeps its colour.
            let colour = match by_feed {
                Some(range) if path.role == ShownRole::Cut => feed_colour(&t, feed_place(path.feed, range)),
                _ => role_colour(&t, path.role),
            };
            let width = if path.rapid { look.rapid } else { look.cut };
            draw(painter, proj, path, Stroke::new(width, shade(colour)));
        }
        if let Some((at, axis)) = tp.axis {
            // In the text colour: blue is for cutting only.
            draw_axis(painter, proj, at, axis, Stroke::new(look.cut, shade(t.text)));
        }
        let mark = if picked.is_none() || picked.as_deref() == Some(tp.operation.as_str()) { t.warning } else { faded(t.warning) };
        for f in marked(tp) {
            draw_finding(painter, proj, f, Stroke::new(2.0, mark));
        }
    }
    // A mark is there to be clicked: the pointer on one says so.
    if app.tool.is_none()
        && app.dialog.is_none()
        && let Some(p) = painter.ctx().pointer_hover_pos().filter(|p| painter.clip_rect().contains(*p) && !crate::shell::covered(app, *p))
        && mark_at(&toolpaths, picked.as_deref(), proj, p).is_some()
    {
        painter.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    // The place picked in the warnings list: a second, wider ring round it.
    if let Some([x, y, z]) = crate::manufacture_warnings::spot(painter.ctx())
        && let Some(at) = proj.to_screen(solidcraft_kernel::api::Vec3::new(x, y, z))
    {
        painter.circle_stroke(at, FINDING_MARK * 2.0, Stroke::new(3.0, t.error));
    }
    crate::manufacture_toolpath_pick::paint(painter, proj, &toolpaths);
}

/// The findings of `tp` with a mark in the view: not those that are normal for it, which are only
/// in its list.
fn marked(tp: &ShownToolpath) -> impl Iterator<Item = &ShownFinding> {
    tp.findings.iter().filter(|f| f.kind.level() != Level::Quiet)
}

/// Radius of a finding's mark on screen, points.
const FINDING_MARK: f32 = 7.0;

/// How near a finding's mark a click must be to be on it, points: its ring and the line's width.
const FINDING_REACH: f32 = FINDING_MARK + 2.0;

/// The finding's mark at `p` among those drawn: the operation it is of, and its place. The nearest;
/// of marks on one spot the picked operation's.
fn mark_at(toolpaths: &[ShownToolpath], picked: Option<&str>, proj: &Proj, p: Pos2) -> Option<(String, [f64; 3])> {
    let near = |tp: &ShownToolpath, f: &ShownFinding| {
        let away = proj.to_screen(f.at)?.distance(p);
        (away <= FINDING_REACH).then(|| (away.round(), picked != Some(tp.operation.as_str())))
    };
    let marks = toolpaths.iter().flat_map(|tp| marked(tp).filter_map(move |f| Some((near(tp, f)?, tp, f))));
    let (_, tp, f) = marks.min_by(|((a, x), ..), ((b, y), ..)| a.total_cmp(b).then(x.cmp(y)))?;
    Some((tp.operation.clone(), [f.at.x, f.at.y, f.at.z]))
}

/// Opens the list of warnings at the one whose mark is at `p`; false when no mark is there. With a
/// form open, a second click on the same mark is for the part under it: a hole can be as small.
pub(crate) fn open_mark_at(app: &SolveApp, ctx: &egui::Context, proj: &Proj, p: Pos2) -> bool {
    use crate::manufacture_warnings::{Of, open_at};
    let Some((operation, at)) = mark_at(&drawn_toolpaths(app, ctx), picked(ctx).as_deref(), proj, p) else { return false };
    // An open form's own toolpath has its list beside the form.
    let of = if draft_shown(app).is_some_and(|(d, _)| d.operation == operation) { Of::Draft } else { Of::Operation(operation) };
    if crate::manufacture_window::form_open(app) && crate::manufacture_warnings::shows(ctx, &of, at) {
        return false;
    }
    open_at(app, ctx, of, at);
    true
}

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

/// One finding in words, lengths in mm.
#[cfg_attr(not(test), expect(dead_code, reason = "only the tests call it until the findings list (#137) does; remove this then"))]
pub(crate) fn finding_text(kind: &FindingKind) -> String {
    finding_text_with(kind, &|mm| format!("{} mm", millimetres(mm)))
}

/// One finding in words, every length written by `write` (mm in, the design's units out, with
/// the unit): an inch job reads inches (George, 2026-12-07).
pub(crate) fn finding_text_with(kind: &FindingKind, write: &dyn Fn(f64) -> String) -> String {
    match kind {
        FindingKind::CornerEngagement { angle, limit: Some(_), .. } => {
            let angle = &degrees(*angle);
            match kind.level() {
                Level::Quiet => tr!("ui.cam.finding.corner_slowed", angle = angle).to_string(),
                _ => tr!("ui.cam.finding.corner_slowest", angle = angle).to_string(),
            }
        }
        FindingKind::CornerEngagement { angle, .. } => tr!("ui.cam.finding.corner_engagement", angle = &degrees(*angle)).to_string(),
        // How wide, beside the load typed, not angles: 136° for 120° says nothing in the shop, and
        // "630% wider" left it open whether that was 6 or 7 times the load (2026-12-23).
        FindingKind::EngagementOverLimit { angle, limit, length, mean: Some(mean), load: Some(load), spots, longest } if *limit > 0.0 => {
            let wide = |a: f64| write(load * (1.0 - a.det_cos()) / (1.0 - limit.det_cos()));
            if *spots > 1 {
                return tr!(
                    "ui.cam.finding.engagement_wide_spots",
                    wide = &wide(*mean),
                    spots = &spots.to_string(),
                    longest = &write(*longest),
                    length = &write(*length),
                    worst = &wide(*angle),
                    load = &write(*load)
                )
                .to_string();
            }
            tr!("ui.cam.finding.engagement_wide_along", wide = &wide(*mean), length = &write(*length), worst = &wide(*angle), load = &write(*load))
                .to_string()
        }
        FindingKind::EngagementOverLimit { angle, limit, length, .. } => {
            tr!("ui.cam.finding.engagement_over_limit", angle = &degrees(*angle), limit = &degrees(*limit), length = &write(*length)).to_string()
        }
        FindingKind::NoEntry { helix_diameter } => tr!("ui.cam.finding.no_entry", diameter = &write(*helix_diameter)).to_string(),
        FindingKind::Unreached => tr!("ui.cam.finding.unreached").to_string(),
        FindingKind::TooNarrow { needs } => tr!("ui.cam.finding.too_narrow", needs = &write(*needs)).to_string(),
        FindingKind::CoreLeft { diameter, loose: true } => tr!("ui.cam.finding.core_loose", diameter = &both_units(*diameter, write)).to_string(),
        FindingKind::CoreLeft { diameter, loose: false } => tr!("ui.cam.finding.core_left", diameter = &both_units(*diameter, write)).to_string(),
        FindingKind::EditSkipped { why, .. } => tr!("ui.cam.finding.edit_skipped", why = &skip_reason_text(*why)).to_string(),
        FindingKind::HolderLimited { lift } => tr!("ui.cam.finding.holder_limited", lift = &write(*lift)).to_string(),
        FindingKind::EditLeftUncut { length, .. } => tr!("ui.cam.finding.edit_left_uncut", length = &write(*length)).to_string(),
        FindingKind::ProbeCycleLeftOut { feature, .. } => tr!("ui.cam.finding.probe_cycle_left_out", feature = feature).to_string(),
        FindingKind::ScribeLineLeftOut { line, why } if line.is_empty() => tr!("ui.cam.finding.scribe_nothing", why = why).to_string(),
        FindingKind::ScribeLineLeftOut { line, why } => tr!("ui.cam.finding.scribe_line_left_out", line = line, why = why).to_string(),
        // The strategy's own sentence (cam-model `FindingKind::Note`).
        FindingKind::Note { text, lengths } => solidcraft_engine::doc::manufacture::model::note_text(text, lengths, write),
        // The strategy's own sentence for an operation that cut nothing, or not all of it.
        FindingKind::NotMade { why, lengths } | FindingKind::LeftUncut { why, lengths } | FindingKind::ProbeWarning { why, lengths } => {
            solidcraft_engine::doc::manufacture::model::note_text(why, lengths, write)
        }
        FindingKind::ProbeEmptyFixture => tr!("ui.cam.finding.probe_empty_fixture").to_string(),
        FindingKind::ProbeTurnedJaw { jaw } => tr!("ui.cam.finding.probe_turned_jaw", jaw = jaw).to_string(),
        FindingKind::ProbeNearFixture { fixture, gap } => tr!("ui.cam.finding.probe_near_fixture", fixture = fixture, gap = &write(*gap)).to_string(),
        FindingKind::PickLeftOut { why, .. } => tr!("ui.cam.finding.pick_left_out", why = why).to_string(),
        FindingKind::ChamferWidthUnconfirmed { width, modelled } => {
            tr!("ui.cam.finding.chamfer_width_unconfirmed", width = &write(*width), model_width = &write(*modelled)).to_string()
        }
        FindingKind::HoleNotOpen { stands } => tr!("ui.cam.finding.hole_not_open", stands = &write(*stands)).to_string(),
        FindingKind::DeeperThanFlutes { cut, flutes } => {
            tr!("ui.cam.finding.deeper_than_flutes", cut = &write(*cut), flutes = &write(*flutes)).to_string()
        }
        FindingKind::StockNotRoughed { depth, length } => {
            tr!("ui.cam.finding.stock_not_roughed", depth = &write(*depth), length = &write(*length)).to_string()
        }
        FindingKind::RapidsIntoStock { into } => tr!("ui.cam.finding.rapids_into_stock", into = &write(*into)).to_string(),
        FindingKind::StraightIntoStock { depth, no_ramp: true } => {
            tr!("ui.cam.finding.straight_into_stock_no_ramp", depth = &write(*depth)).to_string()
        }
        FindingKind::StraightIntoStock { depth, no_ramp: false } => tr!("ui.cam.finding.straight_into_stock", depth = &write(*depth)).to_string(),
        FindingKind::ModelBodyLeftOut { why, .. } => tr!("ui.cam.finding.model_body_left_out", why = why).to_string(),
        FindingKind::PartNotKept { why, .. } => tr!("ui.cam.finding.part_not_kept", why = why).to_string(),
        FindingKind::DrillsIntoFixture { fixture, depth } => {
            tr!("ui.cam.finding.drills_into_fixture", fixture = fixture, depth = &write(*depth)).to_string()
        }
        FindingKind::DrillsIntoPart { body, depth } => tr!("ui.cam.finding.drills_into_part", body = body, depth = &write(*depth)).to_string(),
        FindingKind::WiderThanHole { tool, hole, drill, cut } => {
            let (tool, hole) = (&write(*tool), &write(*hole));
            match (cut, drill) {
                (true, true) => tr!("ui.cam.finding.drill_over_hole", tool = tool, hole = hole),
                (true, false) => tr!("ui.cam.finding.mill_over_hole", tool = tool, hole = hole),
                (false, true) => tr!("ui.cam.finding.drill_over_hole_uncut", tool = tool, hole = hole),
                (false, false) => tr!("ui.cam.finding.mill_over_hole_uncut", tool = tool, hole = hole),
            }
            .to_string()
        }
        // No length: a hole or a piece of floor.
        FindingKind::PartBlocked { body, length } if *length <= 0.0 => tr!("ui.cam.finding.part_in_the_way", body = body).to_string(),
        FindingKind::FixtureBlocked { fixture, length } if *length <= 0.0 => tr!("ui.cam.finding.fixture_in_the_way", fixture = fixture).to_string(),
        FindingKind::FixtureBlocked { fixture, length } => {
            tr!("ui.cam.finding.fixture_blocked", fixture = fixture, length = &write(*length)).to_string()
        }
        FindingKind::PartBlocked { body, length } => tr!("ui.cam.finding.part_blocked", body = body, length = &write(*length)).to_string(),
        FindingKind::FixtureUnchecked { fixture, reason } if solidcraft_engine::doc::manufacture::model::kept_off_as_drawn(reason) => {
            tr!("ui.cam.finding.fixture_doubted", fixture = fixture, reason = reason).to_string()
        }
        FindingKind::FixtureUnchecked { fixture, reason } => tr!("ui.cam.finding.fixture_unchecked", fixture = fixture, reason = reason).to_string(),
        FindingKind::RestSkipped { operation, .. } => tr!("ui.cam.finding.rest_skipped", operation = operation).to_string(),
        FindingKind::HeightUnresolved { height, why } => tr!("ui.cam.finding.height_unresolved", height = height, why = why).to_string(),
        // One sentence quoting the text as cut, shared with the setup sheet (cam-model).
        FindingKind::EngraveCharsLeftOut { cut, left_out } => solidcraft_engine::doc::manufacture::model::engrave_left_out_text(cut, left_out),
        FindingKind::ZeroPicksMoved { by, why } if why.is_empty() => tr!("ui.cam.finding.zero_picks_moved", by = &write(*by)).to_string(),
        FindingKind::ZeroPicksMoved { why, .. } => tr!("ui.cam.finding.zero_picks_unread", why = why).to_string(),
        FindingKind::StockChangeBroken { setup, change } => tr!("ui.cam.finding.stock_change_broken", setup = setup, change = change).to_string(),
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
        FindingKind::Pasted { check } => match check {
            PasteCheck::Picks { missing, of } if missing == of => tr!("ui.cam.finding.pasted_picks_all").to_string(),
            PasteCheck::Picks { missing, of } => tr!("ui.cam.finding.pasted_picks", missing = &missing.to_string(), of = &of.to_string()).to_string(),
            PasteCheck::Heights { typed, stands } => {
                let heights = PasteCheck::heights(typed, &|mm| write(mm));
                match stands {
                    Some(z) => tr!("ui.cam.finding.pasted_heights_low", heights = &heights, top = &write(*z)).to_string(),
                    None => tr!("ui.cam.finding.pasted_heights", heights = &heights).to_string(),
                }
            }
            PasteCheck::Places => tr!("ui.cam.finding.pasted_places").to_string(),
            PasteCheck::TypedLines => tr!("ui.cam.finding.pasted_lines").to_string(),
        },
        FindingKind::ImportOriginalActive { original } => tr!("ui.cam.finding.import_original_active", original = original).to_string(),
        FindingKind::DeepFirstCut { over, depth } => tr!("ui.cam.finding.deep_first_cut", depth = &write(*depth), over = &write(*over)).to_string(),
        FindingKind::ImportCutsDeeper { by, cell, at_least: false } => {
            tr!("ui.cam.finding.import_cuts_deeper", by = &write(*by), cell = &write(*cell)).to_string()
        }
        FindingKind::ImportCutsDeeper { by, cell, at_least: true } => {
            tr!("ui.cam.finding.import_cuts_deeper_at_least", by = &write(*by), cell = &write(*cell)).to_string()
        }
        FindingKind::ImportLeavesMore { by, cell, at_least: false } => {
            tr!("ui.cam.finding.import_leaves_more", by = &write(*by), cell = &write(*cell)).to_string()
        }
        FindingKind::ImportLeavesMore { by, cell, at_least: true } => {
            tr!("ui.cam.finding.import_leaves_more_at_least", by = &write(*by), cell = &write(*cell)).to_string()
        }
        FindingKind::ImportCompareCoarse { cell } => tr!("ui.cam.finding.import_compare_coarse", cell = &write(*cell)).to_string(),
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
/// `{"operation": id}` for one operation or `{"setup": id}` for every operation of a setup.
pub(crate) const GENERATE_COMMAND: &str = "cam.operation.generate";

/// Why an operation has no toolpath, for the line under its row in a tree.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum NoToolpath {
    /// It could not be made of its values as they are.
    Failed(String),
    /// It was made with nothing in it.
    Empty(String),
    /// It was last made with nothing in it, or could not be, and is not made again yet: the line
    /// keeps its place, so the rows under it stay where they are on every try.
    Before(String),
}

fn none_before_id() -> egui::Id {
    egui::Id::unique("manufacture_toolpath_view.none_before")
}

/// Why `operation` has no toolpath, `made` the current ones; `None` where it has one, or nothing
/// is known of it.
pub(crate) fn no_toolpath(app: &SolveApp, ctx: &egui::Context, made: &Made, operation: &str) -> Option<NoToolpath> {
    type Reasons = HashMap<OfDesign, String>;
    let before = ctx.data(|d| d.get_temp::<Reasons>(none_before_id())).unwrap_or_default();
    let key = (app.session.uid, operation.to_string());
    let was = before.get(&key).cloned();
    let found = made.findings(operation);
    let failed = crate::manufacture_making::failed(app, operation).filter(|_| found.is_none());
    // The words of its line, and whether it could not be made.
    let (why, failed) = match (found, failed) {
        (Some(findings), _) => (crate::manufacture_warnings::why_empty(findings, crate::length_input::unit(&app.session.doc)), false),
        (None, Some(error)) => (Some(failed_words(app, operation, error)), true),
        (None, None) => return was.map(NoToolpath::Before),
    };
    if why != was {
        ctx.data_mut(|d| {
            let kept = d.get_temp_mut_or_default::<Reasons>(none_before_id());
            match &why {
                Some(why) => kept.insert(key, why.clone()),
                None => kept.remove(&key),
            }
        });
    }
    why.map(if failed { NoToolpath::Failed } else { NoToolpath::Empty })
}

/// That `operation`'s toolpath could not be made, and why, in shop words.
fn failed_words(app: &SolveApp, operation: &str, error: &str) -> String {
    tr!("ui.cam.toolpath_failed", error = crate::manufacture_window::shop_error(&shop_words(app, operation, error))).to_string()
}

/// Draws the line of [`no_toolpath`] in `ui`. True when it was clicked (pick the operation then);
/// where the toolpath cuts nothing, a click also opens its list.
pub(crate) fn no_toolpath_line(app: &SolveApp, ui: &mut egui::Ui, operation: &str, why: &NoToolpath) -> bool {
    let of = crate::manufacture_warnings::Of::Operation(operation.to_string());
    match why {
        NoToolpath::Failed(words) => {
            let r = crate::ui_kit::text(ui, words, crate::ui_kit::Text::Error(&format!("cam_failed_{operation}")));
            r.interact(egui::Sense::click()).clicked()
        }
        NoToolpath::Empty(why) => crate::manufacture_warnings::summary_words(app, ui, of, why, true),
        NoToolpath::Before(why) => {
            ui.multiply_opacity(crate::manufacture_window::FADED);
            crate::ui_kit::status_line(ui, why, crate::ui_kit::StatusTone::Error);
            false
        }
    }
}

/// The findings of `operation`'s current toolpath as the lines of their list, in the design's
/// units, after the numbers its math no longer makes.
pub(crate) fn warning_lines(app: &SolveApp, operation: &str) -> Vec<crate::manufacture_warnings::Line> {
    let doc = &app.session.doc;
    let op = doc.manufacture.find_operation(operation).and_then(|(si, oi)| doc.manufacture.setups.get(si)?.operations.get(oi));
    let math = op.map(|op| crate::manufacture_formula_boxes::wrong_lines(doc, op)).unwrap_or_default();
    let mut lines: Vec<_> = math.iter().map(|words| crate::manufacture_warnings::Line::words(words, true)).collect();
    lines.extend(crate::manufacture_warnings::finding_lines(&findings_of(app, operation), crate::length_input::unit(doc)));
    lines
}

/// How long operation `operation`'s current toolpath took to make, s; none while it has none.
#[cfg(test)]
pub(crate) fn generate_time(app: &SolveApp, operation: &str) -> Option<f64> {
    shown_toolpaths(&app.session).into_iter().find(|tp| tp.operation == operation).map(|tp| tp.generate_time_s)
}

/// A time to make toolpaths as a person reads it: "0.04 s", "4.2 s", "1 min 12 s".
pub(crate) fn time_text(seconds: f64) -> String {
    let s = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
    if s < 0.995 {
        format!("{s:.2} s")
    } else if s < 59.95 {
        format!("{s:.1} s")
    } else {
        let whole = s.round();
        format!("{} min {} s", (whole / 60.0).floor(), whole % 60.0)
    }
}

/// What a tree's rows say of the current toolpaths, read once for all of them: how long each cuts
/// and took to make, or that it cuts nothing.
pub(crate) struct Made(HashMap<String, MadeOne>);

struct MadeOne {
    /// How long it took to make, s, and how long it cuts for; `None` for one that cuts nothing.
    times: Option<(f64, CutTime)>,
    findings: std::sync::Arc<Vec<ShownFinding>>,
}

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

impl Made {
    pub(crate) fn of(app: &SolveApp) -> Self {
        let made = shown_toolpaths(&app.session).into_iter().map(|tp| {
            let empty = tp.findings.iter().any(|f| matches!(f.kind, FindingKind::NotMade { .. }));
            (tp.operation, MadeOne { times: (!empty).then_some((tp.generate_time_s, tp.cut_time)), findings: tp.findings })
        });
        Self(made.collect())
    }

    /// Whether `operation` has a current toolpath.
    pub(crate) fn has(&self, operation: &str) -> bool {
        self.0.contains_key(operation)
    }

    /// How long the current toolpaths of `ops` cut for: one operation's time, or a setup's total.
    /// `None` while none of them has moves that take time.
    pub(crate) fn cut_time(&self, ops: &[&str]) -> Option<CutTimeLine> {
        let mut total = CutTime { feed_s: 0.0, rapid_s: Some(0.0), vises: 1 };
        for (_, time) in ops.iter().filter_map(|o| self.0.get(*o).and_then(|m| m.times)) {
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

    /// Whether `operation`'s current toolpath was made with nothing in it.
    pub(crate) fn cuts_nothing(&self, operation: &str) -> bool {
        self.0.get(operation).is_some_and(|m| m.times.is_none())
    }

    /// What `operation`'s current toolpath reported; `None` without one.
    fn findings(&self, operation: &str) -> Option<&[ShownFinding]> {
        self.0.get(operation).map(|m| &m.findings[..])
    }

    /// How many warnings `operation`'s current toolpath has, for its row; none where it cuts
    /// nothing, whose line under the row says why ([`no_toolpath`]).
    pub(crate) fn warnings(&self, operation: &str) -> crate::manufacture_warnings::Counts {
        self.findings(operation).filter(|_| !self.cuts_nothing(operation)).map(crate::manufacture_warnings::finding_counts).unwrap_or_default()
    }

    /// Whether `operation`'s current toolpath goes further than its machine travels.
    pub(crate) fn too_long(&self, operation: &str) -> bool {
        self.findings(operation).is_some_and(|f| f.iter().any(|f| solidcraft_engine::doc::manufacture::model::says_too_long(&f.kind)))
    }

    /// "Generated in 4.2 s" for the operations of `ops` that have a current toolpath: one
    /// operation's time, or a setup's total. None while none of them is generated, and for one
    /// that cuts nothing: its row says why instead.
    pub(crate) fn generated_in(&self, ops: &[&str]) -> Option<String> {
        let times: Vec<f64> = ops.iter().filter_map(|o| self.0.get(*o).and_then(|m| m.times)).map(|(made, _)| made).collect();
        (!times.is_empty()).then(|| tr!("ui.cam.generated_in", time = &time_text(times.iter().sum())).to_string())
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
