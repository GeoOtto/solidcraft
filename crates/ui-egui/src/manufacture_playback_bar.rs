//! The simulation's controls along the bottom of the view, as under a video,
//! with what Simulate found behind one press, and the program's lines at the
//! view's top right while the G-code is played.

use egui::{Rect, Response, Sense, pos2, vec2};
use solidcraft_engine::cmd::manufacture_playback::{Player, PlayerOp};
use solidcraft_theme::Tokens;

use super::{
    Lines, MARKS_LISTED, PlayMark, SPEEDS, State, clock, close, found_lines, lanes, lines_round, mark_places, marks_for, marks_of, open,
    play_program, press, shade, state, tick, waits_for_stock,
};
use crate::ui_kit::BackingTooltipExt as _;
use crate::{SolveApp, manufacture_rows as rows, ui_kit};

/// The bar's least and most width, points: a wide screen does not pull the controls apart.
const WIDTH: [f32; 2] = [300.0, 900.0];
/// Under this the words side by side go on a row of their own.
const ONE_ROW: f32 = 640.0;
/// After how long the wait for the first cut stock is said, seconds since Simulate was pressed.
const WAIT_SAID: f64 = 1.0;
/// How high the blocks of the toolpaths are.
const STRIP: f32 = 14.0;
/// How wide the program's lines are shown, characters.
const LINE_WIDE: usize = 44;
/// The most of the list of what was found that shows at once, rows.
const LIST_ROWS: f32 = 10.0;

fn rect_id() -> egui::Id {
    egui::Id::unique("manufacture_playback_bar.rect")
}

/// Where the bar stands while it shows, for what keeps clear of it.
pub(crate) fn card_rect(ctx: &egui::Context) -> Option<Rect> {
    ctx.data(|d| d.get_temp::<Option<Rect>>(rect_id())).flatten()
}

/// Moves the open playback on and draws its bar. Called once per frame.
pub(crate) fn show(app: &mut SolveApp, ctx: &egui::Context) {
    let drawn = if app.manufacture.is_none() {
        // The panel closed: its Exit goes with it, so the simulation ends too.
        if super::active(ctx) {
            super::exit(ctx);
        }
        None
    } else if crate::manufacture_window::panel_available(app) {
        crate::manufacture_window::in_shop_unit(app, |app| bar(app, ctx))
    } else {
        None
    };
    ctx.data_mut(|d| d.insert_temp(rect_id(), drawn));
}

/// The part of the view no panel or toolbar covers.
fn room(app: &SolveApp, ctx: &egui::Context) -> Rect {
    let view = app.viewport.rect.unwrap_or_else(|| ctx.content_rect());
    let mut covered = crate::shell::covered_rects(app);
    if let Some(layout) = &app.viewport.layout {
        covered.push(layout.navigation);
    }
    let free = crate::viewport_layout::free_rect(crate::viewport::window_message_rect(app, view), &covered);
    if free.width() < WIDTH[0] || !free.is_positive() { view } else { free }
}

fn bar(app: &mut SolveApp, ctx: &egui::Context) -> Option<Rect> {
    let shared = state(ctx);
    let Ok(mut st) = shared.lock() else { return None };
    if !st.on {
        return None;
    }
    let generating = st.waiting.as_deref().is_some_and(|setup| crate::manufacture_making::making_setup(app, setup));
    if !generating && let Some(setup) = st.waiting.take() {
        // `open` starts afresh: keep the operation Simulate was pressed on.
        let (start_at, only) = (st.start_at.take(), st.only.take());
        open(app, ctx, &mut st, &setup, None);
        (st.start_at, st.only) = (start_at, only);
    }
    tick(app, ctx, &mut st);
    if !st.on {
        return None;
    }
    let t = Tokens::get();
    let free = room(app, ctx);
    let width = (free.width() - 2.0 * t.space_16).clamp(WIDTH[0], WIDTH[1]);
    let anchor = pos2(free.center().x, free.bottom() - t.space_8);
    let mut other = None;
    let card = ui_kit::Container::navigation_card(ctx, egui::Id::unique("cam_playback_bar"), anchor, egui::Align2::CENTER_BOTTOM, |ui| {
        ui.set_width(width);
        let side = egui::Margin::symmetric(t.space_8 as i8, t.space_4 as i8);
        egui::Frame::NONE.inner_margin(side).show(ui, |ui| {
            if let Some(why) = st.failed.clone() {
                ui_kit::text(ui, &tr!("ui.cam.playback_failed", why = &why), ui_kit::Text::Report("cam_playback_failed", true));
            } else if let Some((key, player)) = st.player.clone() {
                let revision = crate::manufacture_actions::revision(app, &key.2);
                let only = st.only.clone().filter(|id| player.operations().iter().any(|o| o.id == *id));
                let found = marks_for(&mut st, &key.2, revision).map(|m| (marks_of(&m.list, only.as_deref()), m.left.clone()));
                st.others = found.as_ref().and_then(|((_, others), _)| *others);
                let icon = st.operation(&player).map(|o| o.id.clone()).and_then(|id| icon_of(app, &id));
                let machine = crate::manufacture_versions::machine_among(&app.session.doc.manufacture, &key.2);
                let made_up =
                    st.machine.is_some() && !st.hide_machine && app.session.doc.manufacture.setup(&key.2).is_some_and(|s| s.offset_place.is_none());
                // What is drawn otherwise than the job.
                let mut drawn_so = Vec::new();
                if made_up {
                    drawn_so.push(tr!("ui.cam.playback_machine_made_up").to_string());
                }
                // Not once it stands still and is drawn finer.
                let finer = |mm: f64| st.stock.as_ref().is_some_and(|(_, s)| s.cell < mm);
                if let Some(mm) = player.drawn_coarser().filter(|mm| !finer(*mm)) {
                    let size = crate::length_input::shown(&app.session.doc, mm);
                    drawn_so.push(tr!("ui.cam.playback_stock_coarse", size = &size).to_string());
                }
                // Only a wait worth a word: most first stocks are there at once.
                if waits_for_stock(&st) && ui.input(|i| i.time) - st.opened > WAIT_SAID {
                    ui_kit::text(ui, tr!("ui.cam.stock_working"), ui_kit::Text::Note("cam_playback_stock_first"));
                }
                in_the_open(ui, &st, &player);
                let found = found.as_ref().map(|((list, _), left)| (list.as_slice(), left.as_slice()));
                other = controls(
                    ui,
                    &mut st,
                    &player,
                    &mut app.preferences.cam_play_lines,
                    (icon.unwrap_or("cam"), machine.as_deref()),
                    found,
                    &drawn_so,
                );
            } else {
                // Until it plays, the time since Simulate was pressed counts up, so a long first read
                // (toolpaths still generating, the stock being cut) is seen to be working.
                let words = if st.waiting.is_some() { tr!("ui.cam.playback_waiting_generate") } else { tr!("ui.cam.playback_getting_ready") };
                let waited = clock((ui.input(|i| i.time) - st.opened).max(0.0));
                ui_kit::text(ui, &format!("{words} {waited}"), ui_kit::Text::Note("cam_playback_getting_ready"));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
            }
        });
    });
    crate::scenario::publish_target("cam:playback-bar", card.response.rect);
    program_lines(app, ctx, &mut st, free);
    if let Some(program) = other {
        play_program(app, ctx, &mut st, program);
    }
    // The button out of it is the Simulate button itself, at the top of the panel
    // ([`crate::manufacture_actions::buttons`]). Esc closes an open menu or list first.
    if !egui::Popup::is_any_open(ctx) && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close(&mut st);
    }
    Some(card.response.rect)
}

/// The picture of toolpath `id`, as in the panel's list.
fn icon_of(app: &SolveApp, id: &str) -> Option<&'static str> {
    let op = app.session.doc.manufacture.setups.iter().flat_map(|s| &s.operations).find(|o| o.id == id)?;
    Some(crate::manufacture_window::operation_icon(&serde_json::json!({ "kind": op.kind })))
}

/// What makes the picture itself wrong stands over the controls, in no list: the stock that no
/// longer follows, the machine that is held or can't be placed, the toolpaths left out.
fn in_the_open(ui: &mut egui::Ui, st: &State, player: &Player) {
    let red = |ui: &mut egui::Ui, key: &str, line: &str| {
        ui_kit::text(ui, line, ui_kit::Text::Report(key, true));
    };
    if let Some((_, why)) = &st.stuck {
        red(ui, "cam_playback_stock_stuck", &tr!("ui.cam.playback_stock_stuck", why = why));
    }
    if let Some((_, why)) = st.machine_refused.as_ref().filter(|_| !st.hide_machine) {
        // Held only if it was ever placed; a refused first pose has nothing to hold (Ben, #488).
        if st.machine.is_some() {
            red(ui, "cam_playback_machine_held", &tr!("ui.cam.playback_machine_held", why = why));
        } else {
            red(ui, "cam_playback_machine_cant", &tr!("ui.cam.playback_machine_cant", why = why));
        }
    }
    if st.only.as_ref().is_some_and(|id| player.operations().iter().all(|o| o.id != *id)) {
        ui_kit::text(ui, tr!("ui.cam.playback_nothing_of_it"), ui_kit::Text::Note("cam_playback_nothing_of_it"));
    }
    if !player.skipped().is_empty() {
        let names = player.skipped().iter().map(|k| format!("'{}'", k.name)).collect::<Vec<_>>().join(", ");
        red(ui, "cam_playback_skipped", &tr!("ui.cam.playback_skipped", names = &names));
    }
}

type Found<'a> = Option<(&'a [PlayMark], &'a [String])>;

/// The bar's three rows. The other of the toolpaths and the program, when it was picked.
fn controls(
    ui: &mut egui::Ui,
    st: &mut State,
    player: &Player,
    lines: &mut u8,
    pictured: (&str, Option<&str>),
    found_by_it: Found<'_>,
    drawn_so: &[String],
) -> Option<bool> {
    let marks = found_by_it.map_or(&[][..], |(marks, _)| marks);
    let times: Vec<Option<f64>> = marks.iter().map(|m| player.time_of(&m.operation, m.move_index?)).collect();
    let found = head(ui, st, player, pictured, found_by_it);
    ui_kit::Container::new(ui.ctx(), ui_kit::Surface::Popup)
        .menu(&found)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| list(ui, st, player, found_by_it, &times, drawn_so));
    let span = st.span(player);
    if let Some(at) = strip(ui, player, st.operation(player), span, st.at, marks, &times) {
        st.at = at.clamp(span.0, span.1);
        // It waits where it is let go.
        st.playing = false;
    }
    let one_row = ui.available_width() >= ONE_ROW;
    let mut other = None;
    ui.horizontal(|ui| {
        transport(ui, st, player);
        speed(ui, st);
        if one_row {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| other = choices(ui, st, player, lines));
        }
    });
    if !one_row {
        ui.horizontal(|ui| ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| other = choices(ui, st, player, lines)));
    }
    other
}

/// The first row: the toolpath being cut with its picture, the machine where its op is on more than
/// one, what was found, and how far along the setup is.
fn head(ui: &mut egui::Ui, st: &State, player: &Player, (icon, machine): (&str, Option<&str>), found: Found<'_>) -> Response {
    let t = Tokens::get();
    let side = ui_kit::row_height();
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), side), Sense::hover());
    let middle = rect.center().y;
    let small = egui::FontId::proportional(t.font_label);
    let (from, to) = st.span(player);
    let time = tr!("ui.cam.playback_clock", at = &clock(st.at - from), total = &clock(to - from));
    let time = rows::words(ui, &time, small.clone(), t.form_ink, rect.width() / 2.0);
    let mut right = rect.right() - time.size().x;
    ui.painter().galley(pos2(right, middle - time.size().y / 2.0), time, t.form_ink);
    right -= t.space_12;
    // What was found, from the end: red and yellow as in the list, then that some of it, or all,
    // was not looked at. All of it is one button.
    let end = right;
    let (red, yellow, unchecked) = summed(found);
    let others = tr!("ui.cam.playback_found_others", count = &st.others.map_or(0, |(n, _)| n).to_string()).to_string();
    let words = match (red + yellow, unchecked) {
        (_, true) => Some((tr!("ui.cam.playback_unchecked"), t.warning)),
        // Nothing in the one toolpath played says nothing of the others.
        (0, false) if st.others.is_some_and(|(n, _)| n > 0) => {
            Some((others.as_str(), if st.others.is_some_and(|(_, red)| red) { t.error } else { t.warning }))
        }
        (0, false) => Some((tr!("ui.cam.playback_clear"), t.form_dim)),
        _ => None,
    };
    if let Some((words, ink)) = words {
        let shown = rows::words(ui, words, small.clone(), ink, rect.width() / 3.0);
        right -= shown.size().x;
        ui.painter().galley(pos2(right, middle - shown.size().y / 2.0), shown, ink);
        right -= t.space_6;
    }
    for (count, colour) in [(yellow, t.warning), (red, t.error)] {
        if count > 0 {
            right = rows::pill(ui, pos2(right, middle), count, colour).left() - t.space_4;
        }
    }
    let spot = Rect::from_min_max(pos2(right, rect.top()), pos2(end, rect.bottom()));
    let button = ui.interact(spot, ui.scope_id().with("cam_playback_found"), Sense::click());
    if button.hovered() {
        ui.painter().rect_stroke(spot.expand2(vec2(t.space_4, 0.0)), t.radius_sm, egui::Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
    }
    crate::scenario::publish_target("cam:playback-found", spot);
    let said = match found {
        None => tr!("ui.cam.playback_not_checked").to_string(),
        Some((marks, left)) => found_lines(marks, left, false, st.others).into_iter().map(|(line, _)| line).collect::<Vec<_>>().join("\n"),
    };
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &said));
    let button = button.backing_on_hover_text(said);

    let picture = side * 0.8;
    let at = Rect::from_min_size(pos2(rect.left(), middle - picture / 2.0), vec2(picture, picture));
    crate::icons::paint_icon(ui.painter(), at, icon, 1.0);
    if let Some(op) = st.operation(player) {
        let left = at.right() + t.space_8;
        let with = machine.map_or_else(|| op.tool.clone(), |m| format!("{} · {m}", op.tool));
        let tool = rows::words(ui, &with, small, t.form_dim, (right - left) * 0.4);
        let name = rows::words(ui, &op.name, ui_kit::type_face::semibold(t.font_button), t.form_ink, right - left - tool.size().x - t.space_16);
        let after = left + name.size().x + t.space_8;
        ui.painter().galley(pos2(left, middle - name.size().y / 2.0), name, t.form_ink);
        ui.painter().galley(pos2(after, middle - tool.size().y / 2.0), tool, t.form_dim);
    }
    button
}

/// How many red and yellow things were found, one met at many moves counted once as on the
/// toolpath's row, and whether anything was left unchecked.
pub(super) fn summed(found: Found<'_>) -> (usize, usize, bool) {
    let Some((marks, left)) = found else { return (0, 0, true) };
    let count = |red: bool| marks.iter().filter(|m| !m.again && m.red == red).count();
    (count(true), count(false), !left.is_empty())
}

/// The list behind the first row's counts: what Simulate found, each going to its moment, what it
/// did not look at, and what is drawn otherwise than the job.
fn list(ui: &mut egui::Ui, st: &mut State, player: &Player, found_by_it: Found<'_>, times: &[Option<f64>], drawn_so: &[String]) {
    ui.set_width(Tokens::get().space_24 * 16.0);
    let high = ui_kit::row_height() * LIST_ROWS;
    egui::ScrollArea::vertical().id_salt("cam_playback_list").max_height(high).auto_shrink([false, true]).show(ui, |ui| {
        match found_by_it {
            None => {
                ui_kit::text(ui, tr!("ui.cam.playback_not_checked"), ui_kit::Text::Note("cam_playback_not_checked"));
            }
            Some((marks, left)) => found_rows(ui, st, st.span(player), marks, left, times),
        }
        for (k, line) in drawn_so.iter().enumerate() {
            ui_kit::text(ui, line, ui_kit::Text::Note(&format!("cam_playback_drawn_{k}")));
        }
        for (k, note) in player.notes().iter().enumerate() {
            ui_kit::text(ui, note, ui_kit::Text::Note(&format!("cam_playback_note_{k}")));
        }
    });
}

fn found_rows(ui: &mut egui::Ui, st: &mut State, (from, to): (f64, f64), marks: &[PlayMark], left: &[String], times: &[Option<f64>]) {
    for (k, (line, red)) in found_lines(marks, left, times.iter().any(Option::is_some), st.others).into_iter().enumerate() {
        let key = format!("cam_playback_found_{k}");
        let quiet = marks.is_empty() && !red;
        ui_kit::text(ui, &line, if quiet { ui_kit::Text::Note(&key) } else { ui_kit::Text::Report(&key, red) });
    }
    for (k, (mark, at)) in marks.iter().zip(times).take(MARKS_LISTED).enumerate() {
        let key = format!("cam_playback_mark_{k}");
        if mark.move_index.is_none() {
            ui_kit::text(ui, &mark.text, ui_kit::Text::Report(&key, mark.red));
            continue;
        }
        let Some(at) = *at else {
            ui_kit::text(ui, &tr!("ui.cam.playback_mark_missing", text = &mark.text), ui_kit::Text::Report(&key, mark.red));
            continue;
        };
        let line = format!("{} · {}", clock(at - from), mark.text);
        let row = ui_kit::text(ui, &line, ui_kit::Text::Report(&key, mark.red));
        let row = ui.interact(row.rect, egui::Id::unique(&key), Sense::click()).backing_on_hover_text(tr!("help.cam.playback_mark"));
        crate::scenario::publish_target(&format!("cam:playback-mark:{k}"), row.rect);
        if row.clicked() {
            st.at = at.clamp(from, to);
            st.playing = false;
        }
    }
    if marks.len() > MARKS_LISTED {
        let more = (marks.len() - MARKS_LISTED).to_string();
        ui_kit::text(ui, &tr!("ui.cam.playback_marks_more", count = &more), ui_kit::Text::Note("cam_playback_marks_more"));
    }
}

/// The setup, or the one toolpath played, `from` its start `to` its end, one block for each played toolpath (every other one
/// lighter, the one being cut in the accent colour), a warning mark where one is skipped,
/// Simulate's marks (red or warning) at the moments `found` for them, and where the playback is.
/// Hovering names what is under the pointer. A press or a drag answers the time to go to; a press
/// on a mark, the mark's.
fn strip(
    ui: &mut egui::Ui,
    player: &Player,
    now: Option<&PlayerOp>,
    (from, to): (f64, f64),
    at: f64,
    marks: &[PlayMark],
    found: &[Option<f64>],
) -> Option<f64> {
    let t = Tokens::get();
    // Over and under the blocks, room for the marks and the place to stand out.
    let (bar, hover) = ui.allocate_exact_size(vec2(ui.available_width(), STRIP + 2.0 * t.space_4), Sense::click_and_drag());
    crate::scenario::publish_target("cam:playback-slider", bar);
    let duration = to - from;
    let blocks_at = bar.shrink2(vec2(0.0, t.space_4));
    // Of one toolpath alone, neither the others nor the places of those left out are on the bar.
    let whole = duration >= player.duration();
    let ops: Vec<_> = player.operations().iter().filter(|o| whole || (o.start >= from && o.end <= to)).collect();
    let left_out = if whole { player.skipped() } else { &[] };
    let played: Vec<(f64, f64)> = ops.iter().map(|o| (o.start - from, o.end - from)).collect();
    let places: Vec<f64> = left_out.iter().map(|k| k.at - from).collect();
    let (blocks, skips) = lanes(duration, &played, &places);
    let x = |f: f32| bar.left() + f * bar.width();
    let now = now.map(|o| o.id.as_str());
    let painter = ui.painter();
    let mut named = None;
    let near = |p: egui::Pos2, f: f32| (p.x - x(f)).abs() <= t.space_4;
    for (k, (&(a, b), op)) in blocks.iter().zip(&ops).enumerate() {
        // A hair's gap between blocks, so two toolpaths never read as one.
        let block = Rect::from_min_max(pos2(x(a), blocks_at.top()), pos2((x(b) - 1.0).max(x(a) + 1.0), blocks_at.bottom()));
        // The others in the same blue, lighter, every other one a shade apart: a near-black block
        // read as "missing".
        let colour = if now == Some(op.id.as_str()) { t.accent } else { shade(t.accent, 1.0, if k % 2 == 0 { 120 } else { 80 }) };
        painter.rect_filled(block, t.radius_sm, colour);
        if hover.hover_pos().is_some_and(|p| p.x >= block.left() && p.x <= block.right()) {
            named = Some(format!("{} · {}", op.name, clock(op.end - op.start)));
        }
    }
    for (&f, skip) in skips.iter().zip(left_out) {
        painter.rect_filled(Rect::from_x_y_ranges(x(f) - 1.5..=x(f) + 1.5, blocks_at.y_range()), 0.0, t.warning);
        if hover.hover_pos().is_some_and(|p| near(p, f)) {
            named = Some(tr!("ui.cam.playback_skipped", names = &format!("'{}'", skip.name)).to_string());
        }
    }
    // Simulate's marks go over the blocks and win a press: they are what the bar is read for.
    let pressed = hover.interact_pointer_pos().filter(|_| hover.clicked());
    let mut to_mark = None;
    let along: Vec<_> = found.iter().map(|t| t.map(|t| t - from)).collect();
    for ((&place, mark), &time) in mark_places(duration, &along).iter().zip(marks).zip(found) {
        let (Some(f), Some(time)) = (place, time) else { continue };
        let tick = Rect::from_x_y_ranges(x(f) - 1.0..=x(f) + 1.0, blocks_at.top() - t.space_2..=blocks_at.bottom() + t.space_2);
        painter.rect_filled(tick, 0.0, if mark.red { t.error } else { t.warning });
        if hover.hover_pos().is_some_and(|p| near(p, f)) {
            named = Some(format!("{} · {}", clock(time - from), mark.text));
        }
        if pressed.is_some_and(|p| near(p, f)) {
            to_mark = Some(time);
        }
    }
    let place = lanes(duration, &[], &[at - from]).1.first().map_or(bar.left(), |&f| x(f));
    painter.rect_filled(Rect::from_x_y_ranges(place - 1.5..=place + 1.5, bar.y_range()), t.radius_sm, t.form_ink);
    let along = |p: egui::Pos2| f64::from(((p.x - bar.left()) / bar.width().max(1.0)).clamp(0.0, 1.0)) * duration + from;
    let dragged = hover.interact_pointer_pos().filter(|_| hover.dragged() || hover.clicked());
    hover.backing_on_hover_text(named.unwrap_or_else(|| tr!("help.cam.playback_slider").to_string()));
    to_mark.or_else(|| dragged.map(along))
}

/// The same five controls as History, with play and pause large and round between the steps.
fn transport(ui: &mut egui::Ui, st: &mut State, player: &Player) {
    let t = Tokens::get();
    let labels = || ui_kit::PlayLabels { play: tr!("help.cam.playback_play"), stop: tr!("help.cam.playback_pause") };
    let round = t.control_height + t.space_4;
    for control in ui_kit::HistoryTransport::WITH_PLAY {
        let play = control == ui_kit::HistoryTransport::Play;
        let side = if play { round } else { t.space_24 };
        let (rect, _) = ui.allocate_exact_size(vec2(side, round), Sense::hover());
        let clicked = if play {
            let button = ui.interact(rect, ui.scope_id().with("cam_playback_play"), Sense::click());
            crate::scenario::publish_target("cam:playback-play", rect);
            let fill = if button.hovered() { t.accent.gamma_multiply(0.85) } else { t.accent };
            ui.painter().circle_filled(rect.center(), side / 2.0, fill);
            ui_kit::icons::glyphs::transport_glyph(ui.painter(), rect.center(), if st.playing { "pause" } else { "play" }, t.on_accent);
            let label = control.label(st.playing, labels()).to_string();
            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
            button.on_hover_cursor(egui::CursorIcon::PointingHand).backing_on_hover_text(label).clicked()
        } else {
            let at = Rect::from_center_size(rect.center(), vec2(t.space_24, t.space_24));
            control.show_as(ui, at, st.playing, "cam:playback-", labels()).clicked()
        };
        if clicked {
            press(st, control, st.span(player), |at, forward| player.step(at, forward));
        }
    }
}

fn speed(ui: &mut egui::Ui, st: &mut State) {
    let now = SPEEDS.get(st.speed).copied().unwrap_or(1.0);
    let button = ui_kit::compact_dropdown_menu(ui, "cam_playback_speed", &format!("{now}x"), |ui| {
        for (k, speed) in SPEEDS.iter().enumerate() {
            if ui_kit::list_picker(ui, &format!("cam_playback_speed:{speed}x"), &format!("{speed}x"), k == st.speed).clicked() {
                st.speed = k;
                ui.close();
            }
        }
    });
    crate::scenario::publish_target("cam:playback-speed", button.rect);
    button.backing_on_hover_text(tr!("help.cam.playback_speed"));
}

/// From the end: the view button, what is played and which lines show. The other of the toolpaths
/// and the program, when it was picked.
fn choices(ui: &mut egui::Ui, st: &mut State, player: &Player, lines: &mut u8) -> Option<bool> {
    view_button(ui, st, player);
    let mut plays = usize::from(st.program);
    let words = [tr!("ui.cam.playback_toolpath"), tr!("ui.cam.playback_program")];
    let icons = ["cam_trace", "cam_program"];
    let targets = ["cam:playback-plays:toolpath", "cam:playback-plays:program"];
    let picked = side_by_side(ui, &mut plays, &words, &icons, &targets, tr!("help.cam.playback_plays"));
    let mut shown = usize::from(*lines).min(Lines::EVERY.len() - 1);
    let words = [tr!("ui.all"), tr!("ui.cam.playback_lines_tail"), tr!("ui.cam.playback_lines_none")];
    let icons = ["eye", "pattern_path", "suppress"];
    let targets = ["cam:playback-lines:all", "cam:playback-lines:tail", "cam:playback-lines:none"];
    side_by_side(ui, &mut shown, &words, &icons, &targets, tr!("help.cam.playback_lines"));
    *lines = u8::try_from(shown).unwrap_or_default();
    (picked && (plays == 1) != st.program).then_some(plays == 1)
}

/// Two or three choices side by side in one box, each with its picture in its own colours,
/// the picked one blue. Whether
/// another was picked.
fn side_by_side(ui: &mut egui::Ui, picked: &mut usize, words: &[&str], icons: &[&str], targets: &[&str], tip: &str) -> bool {
    let t = Tokens::get();
    let picture = ui_kit::row_height() * 0.7;
    let font = egui::FontId::proportional(t.font_label);
    let shown: Vec<_> = words.iter().map(|w| ui.painter().layout_no_wrap((*w).to_owned(), font.clone(), t.form_ink)).collect();
    let pad = t.space_8;
    let wide = |text: &egui::Galley| 2.0 * pad + picture + t.space_4 + text.size().x;
    let (all, _) = ui.allocate_exact_size(vec2(shown.iter().map(|g| wide(g)).sum(), ui_kit::row_height()), Sense::hover());
    ui.painter().rect_filled(all, t.control_radius, t.control_fill);
    let (mut left, was) = (all.left(), *picked);
    for (k, (((text, icon), target), words)) in shown.into_iter().zip(icons).zip(targets).zip(words).enumerate() {
        let part = Rect::from_min_size(pos2(left, all.top()), vec2(wide(&text), all.height()));
        left = part.right();
        let button = ui.interact(part, ui.scope_id().with(target), Sense::click());
        crate::scenario::publish_target(target, part);
        let on = k == was;
        if on || button.hovered() {
            ui.painter().rect_filled(part, t.control_radius, if on { t.selected_bg } else { t.hover });
        }
        let at = Rect::from_min_size(pos2(part.left() + pad, part.center().y - picture / 2.0), vec2(picture, picture));
        crate::icons::paint_icon(ui.painter(), at, icon, 1.0);
        button.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, *words));
        let ink = if on { t.selected_ink } else { t.form_ink };
        ui.painter().galley_with_override_text_color(pos2(at.right() + t.space_4, part.center().y - text.size().y / 2.0), text, ink);
        if button.backing_on_hover_text(tip).clicked() {
            *picked = k;
        }
    }
    ui.painter().rect_stroke(all, t.control_radius, egui::Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
    *picked != was
}

/// What else the view shows, each with its check mark.
fn view_button(ui: &mut egui::Ui, st: &mut State, player: &Player) {
    let side = ui_kit::row_height();
    let (at, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    let button = ui_kit::icon_button_at(ui, at, "settings", tr!("ui.cam.panel_view"));
    crate::scenario::publish_target("cam:playback-view", button.rect);
    let item = |id: &str, words: &str, icon: &str, on: bool, tip: &str| {
        let mut item = ui_kit::Item::action(id, words, icon).checked(on).keep_open(true);
        item.tip = (!tip.is_empty()).then(|| tip.to_string());
        item
    };
    let mut items = Vec::new();
    if st.machine.is_some() || st.machine_refused.is_some() {
        items.push(item(
            "cam_playback_show_machine",
            tr!("ui.cam.playback_show_machine"),
            "cam_machine",
            !st.hide_machine,
            tr!("help.cam.playback_show_machine"),
        ));
    }
    if !player.programs().is_empty() {
        items.push(item("cam_playback_show_program", tr!("ui.cam.playback_program_lines"), "cam_program", !st.hide_program, ""));
    }
    if items.is_empty() {
        button.backing_on_hover_text(tr!("help.cam.playback_view_none"));
        return;
    }
    match ui_kit::Menu::button_items(&button, &items).map(|i| i.id).as_deref() {
        Some("cam_playback_show_machine") => st.hide_machine = !st.hide_machine,
        Some("cam_playback_show_program") => st.hide_program = !st.hide_program,
        _ => {}
    }
}

/// Why toolpath `name` is played from its own moves while the rest follow the program, among the
/// playback's notes; `None` when it isn't.
pub(super) fn why_not_from_program<'a>(notes: &'a [String], name: &str) -> Option<&'a str> {
    let begins = format!("'{name}' is played from its toolpath");
    notes.iter().map(String::as_str).find(|n| n.starts_with(&begins))
}

/// The lines of the program round the one being run, at the view's top right.
fn program_lines(app: &SolveApp, ctx: &egui::Context, st: &mut State, free: Rect) {
    let Some((_, player)) = st.player.clone().filter(|_| !st.hide_program && st.failed.is_none()) else { return };
    let Some(first) = player.programs().first() else { return };
    let run = player.line(st.shown_at(&player)).and_then(|l| Some((player.programs().get(l.program)?, l.line)));
    let t = Tokens::get();
    // Under the axis view where that stands in the same corner.
    let axes = app.viewport.layout.as_ref().map(|l| l.axis_view).filter(|a| a.is_positive() && a.center().x > free.center().x);
    let top = axes.map_or(free.top(), |a| if a.center().y < free.center().y { a.bottom().max(free.top()) } else { free.top() });
    let anchor = pos2(free.right() - t.space_8, top + t.space_8);
    let card = ui_kit::Container::navigation_card(ctx, egui::Id::unique("cam_playback_program"), anchor, egui::Align2::RIGHT_TOP, |ui| {
        let font = egui::FontId::monospace(t.font_small);
        let wide = ui.fonts_mut(|f| f.glyph_width(&font, '0')) * (LINE_WIDE as f32 + 1.0);
        ui.set_width(wide + 2.0 * t.space_4);
        let side = ui_kit::row_height();
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), side), Sense::hover());
        let picture = Rect::from_center_size(pos2(rect.left() + side / 2.0, rect.center().y), vec2(side, side) * 0.7);
        crate::icons::paint_icon(ui.painter(), picture, "cam_program", 1.0);
        let number = format!("O{:05}", run.map_or(first, |(program, _)| program).number);
        let title = rows::words(ui, &number, ui_kit::type_face::semibold(t.font_label), t.form_ink, wide);
        ui.painter().galley(pos2(picture.right() + t.space_6, rect.center().y - title.size().y / 2.0), title, t.form_ink);
        let x = Rect::from_min_max(pos2(rect.right() - side, rect.top()), rect.max);
        if ui_kit::icon_button_at(ui, x, "close", tr!("ui.close")).clicked() {
            st.hide_program = true;
        }
        crate::scenario::publish_target("cam:playback-program-close", x);
        // A toolpath the program can't be followed through leaves no line to show: say so, never blank.
        let not_from_it = st.operation(&player).filter(|_| run.is_none()).and_then(|o| why_not_from_program(player.notes(), &o.name));
        if let Some(why) = not_from_it {
            ui_kit::text(ui, tr!("ui.cam.playback_not_from_program"), ui_kit::Text::Note("cam_playback_not_from_program")).backing_on_hover_text(why);
        } else {
            ui_kit::text(ui, &lines_round(run, LINE_WIDE), ui_kit::Text::MonoNote("cam_playback_lines"))
                .backing_on_hover_text(lines_round(run, usize::MAX));
        }
    });
    crate::scenario::publish_target("cam:playback-program", card.response.rect);
}
