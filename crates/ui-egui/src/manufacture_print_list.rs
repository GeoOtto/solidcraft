//! The Print Callouts panel's body (George, 2026-12-22, OK'd from a picture: "that is much
//! better"): one line a callout, its tag number in the colour its tag has on the print, what the
//! print says, what the model measures, then a check to accept it and an X to leave it off. The
//! chips over the list pick which rows show (it opens on the ones still to check), and a click on
//! a line opens the rest of it under the line: the sizes to pick from, both values and the limits
//! of a row the model is outside of, a ± to type, a scan's picture, "Point at face".

use super::*;

/// Which rows the list shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Filter {
    #[default]
    ToCheck,
    Accepted,
    NotOnModel,
    LeftOff,
    All,
}

impl Filter {
    const ALL: [Self; 5] = [Self::ToCheck, Self::Accepted, Self::NotOnModel, Self::LeftOff, Self::All];

    pub(super) fn has(self, row: &Value) -> bool {
        let state = row["state"].as_str().unwrap_or_default();
        match self {
            Self::ToCheck => state == "waiting",
            Self::Accepted => state == "accepted",
            Self::NotOnModel => state == "not_on_model",
            Self::LeftOff => state == "left_off",
            Self::All => true,
        }
    }

    fn label(self, count: usize) -> String {
        let count = count.to_string();
        match self {
            Self::ToCheck => tr!("ui.print_rows.show_to_check", count = &count),
            Self::Accepted => tr!("ui.print_rows.show_accepted", count = &count),
            Self::NotOnModel => tr!("ui.print_rows.show_not_found", count = &count),
            Self::LeftOff => tr!("ui.print_rows.show_left_off", count = &count),
            Self::All => tr!("ui.print_rows.show_all", count = &count),
        }
        .to_string()
    }

    /// The colour its rows' tags have; a row to check may still be red, for a size not found.
    fn colour(self) -> Option<egui::Color32> {
        let t = solidcraft_theme::Tokens::get();
        match self {
            Self::ToCheck => Some(t.warning),
            Self::Accepted => Some(t.agent_ok),
            Self::NotOnModel => Some(t.error),
            Self::LeftOff => Some(t.text_dim),
            Self::All => None,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::ToCheck => "print_rows_to_check",
            Self::Accepted => "print_rows_accepted",
            Self::NotOnModel => "print_rows_not_found",
            Self::LeftOff => "print_rows_left_off",
            Self::All => "print_rows_all",
        }
    }
}

/// What a row's check does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Check {
    /// Accepts it, with the size it picks when the row lists several.
    Accept(Option<usize>),
    /// A person has to look first: more than one size fits, the model is outside the print's
    /// limits, there is no tolerance, or it was read from a scan. The check opens the line.
    Look,
    /// Nothing to accept.
    No,
}

/// The line that says a row's print limits; one side alone says so, none says nothing.
pub(super) fn limits_text(row: &Value, len: &dyn Fn(f64) -> String) -> Option<String> {
    let nominal = row["print_mm"].as_f64()?;
    let side = |key: &str| row[key].as_f64().map(|d| len(nominal + d));
    let text = match (side("lower_mm"), side("upper_mm")) {
        (Some(low), Some(high)) => match row["tolerance_from"].as_str() {
            Some("title_block") => tr!("ui.print_rows.limits_title_block", low = &low, high = &high),
            Some("typed") => tr!("ui.print_rows.limits_typed", low = &low, high = &high),
            _ => tr!("ui.print_rows.limits", low = &low, high = &high),
        },
        (None, Some(high)) => tr!("ui.print_rows.at_most", high = &high),
        (Some(low), None) => tr!("ui.print_rows.at_least", low = &low),
        (None, None) => return None,
    };
    Some(text.to_string())
}

/// Inside the print's limits; a side the print doesn't give isn't checked.
fn inside(row: &Value, mm: f64) -> bool {
    let Some(nominal) = row["print_mm"].as_f64() else { return true };
    let under = row["upper_mm"].as_f64().is_none_or(|u| mm <= nominal + u + LIMIT_SLACK_MM);
    let over = row["lower_mm"].as_f64().is_none_or(|l| mm >= nominal + l - LIMIT_SLACK_MM);
    under && over
}

/// A row's model sizes, each as shown once however many places have it: the ones inside the
/// print's limits, then the ones outside, as (index in the row's sizes, mm).
pub(super) fn sizes_of(row: &Value, len: &dyn Fn(f64) -> String) -> (Vec<(usize, f64)>, Vec<(usize, f64)>) {
    let mut seen: Vec<String> = Vec::new();
    let all = row["sizes"].as_array().into_iter().flatten().enumerate().filter_map(|(k, s)| Some((k, s["model_mm"].as_f64()?)));
    all.filter(|(_, mm)| {
        let text = len(*mm);
        let new = !seen.contains(&text);
        if new {
            seen.push(text);
        }
        new
    })
    .partition(|(_, mm)| inside(row, *mm))
}

/// The sizes a line stands for, as places in the row's sizes: the ones that fit while it still
/// has several to pick from (the one its check accepts, when only one does), else the first. None
/// fits: the ones it says are outside.
pub(super) fn sizes_shown(row: &Value, len: &dyn Fn(f64) -> String) -> Vec<usize> {
    if row["status"] != "several" || row["state"] == "accepted" {
        return vec![0];
    }
    let (fits, outside) = sizes_of(row, len);
    let shown = if fits.is_empty() { outside } else { fits };
    shown.into_iter().map(|(k, _)| k).collect()
}

/// The faces to light for the size at `k`. A hole's own size names no faces: they come from the
/// round faces read at the same size, never from a distance that happens to match it. An accepted
/// row is on one place, so others of its size never stand in for it.
fn size_faces(row: &Value, k: usize, len: &dyn Fn(f64) -> String) -> Vec<Sel> {
    let Some(sizes) = row["sizes"].as_array() else { return Vec::new() };
    let Some(size) = sizes.get(k) else { return Vec::new() };
    let own = faces(size);
    if !own.is_empty() || row["state"] == "accepted" || !matches!(size["what"].as_str(), Some("hole" | "counterbore" | "countersink")) {
        return own;
    }
    let shown = size["model_mm"].as_f64().map(len);
    sizes.iter().filter(|s| s["what"] == "diameter" && s["model_mm"].as_f64().map(len) == shown).flat_map(faces).collect()
}

fn needs_tolerance(row: &Value) -> bool {
    // A thread is checked with a gauge, not a ± (it goes on as its note).
    !row["tolerance_from"].is_string() && row["kind"] != "thread" && row["sizes"].as_array().is_some_and(|s| !s.is_empty())
}

pub(super) fn check_of(row: &Value, typed: bool, len: &dyn Fn(f64) -> String) -> Check {
    let no_sizes = row["sizes"].as_array().is_none_or(Vec::is_empty);
    match row["state"].as_str() {
        Some("accepted") => return Check::No,
        // A row matched to the model whose note or dimension was deleted can be accepted again.
        Some("not_on_model") if no_sizes => return Check::No,
        _ => {}
    }
    if row["asks_count"] == true {
        // How many places it covers comes first.
        return Check::Look;
    }
    if row["scan"].as_bool() == Some(true) {
        // With no piece of the picture it can't be checked, so it can only be left off.
        return if row["crop"].is_null() { Check::No } else { Check::Look };
    }
    match row["status"].as_str() {
        Some("outside") => Check::Look,
        // The print's dimensions together tell which of them it is.
        Some("several") if row["confirmed"] == true => Check::Accept(None),
        Some("several") => match sizes_of(row, len).0[..] {
            [(k, _)] if typed || !needs_tolerance(row) => Check::Accept(Some(k)),
            _ => Check::Look,
        },
        _ if needs_tolerance(row) && !typed => Check::Look,
        _ => Check::Accept(None),
    }
}

/// A typed ±, mm.
fn typed_mm(typed: &HashMap<(u64, u64), String>, key: (u64, u64), unit: &str) -> Option<f64> {
    let text = typed.get(&key)?.trim().trim_start_matches('±').trim();
    text.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0).map(|v| v / unit_scale(unit).0)
}

/// Where a row stands, as its tag's colour (on the print too).
pub(crate) fn tag_colour(row: &Value) -> egui::Color32 {
    // Red is for a size that was looked for and isn't there. A note, a frame or a row that has to
    // be read again was never looked for: it only waits.
    let never = matches!(row["looked"].as_str(), Some("not_looked_for" | "read_again"));
    state_colour(row["state"].as_str(), row["status"].as_str().or(never.then_some("note")))
}

/// The colour of a row's state, and of what the match said while it waits.
pub(crate) fn state_colour(state: Option<&str>, status: Option<&str>) -> egui::Color32 {
    let t = solidcraft_theme::Tokens::get();
    match state {
        Some("accepted") => t.agent_ok,
        Some("left_off") => t.text_dim,
        Some("waiting") if status.is_some_and(|s| s != "unmatched") => t.warning,
        _ => t.error,
    }
}

/// The row's number in its ring, as its tag on the print.
fn tag(ui: &mut egui::Ui, number: u64, row: &Value) {
    let t = solidcraft_theme::Tokens::get();
    let side = ui.available_height().min(ui_kit::row_height());
    let (rect, response) = ui.allocate_exact_size(egui::vec2(side, side), egui::Sense::hover());
    let colour = tag_colour(row);
    ui.painter().circle_stroke(rect.center(), side / 2.0 - t.space_2, egui::Stroke::new(1.5, colour));
    let font = egui::FontId::proportional(t.font_small);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, number.to_string(), font, colour);
    let tip = match row["state"].as_str() {
        Some("accepted") if row["kept_as_note"] == true => tr!("ui.print_rows.tag_note"),
        Some("accepted") => tr!("ui.print_rows.accepted"),
        Some("left_off") => tr!("ui.print_rows.left_off"),
        Some("waiting") if row["looked"] == "not_found" => tr!("ui.print_rows.tag_not_found"),
        Some("waiting") => tr!("ui.print_rows.tag_waiting"),
        _ => tr!("ui.print_rows.tag_not_found"),
    };
    ui_kit::BackingTooltipExt::backing_on_hover_text(response, tip);
}

/// A size of a row: a length in the job's unit, an angle in degrees.
fn size_said(row: &Value, size: f64, len: &dyn Fn(f64) -> String) -> String {
    if row["kind"] == "angle" { format!("{size:.2}\u{00B0}") } else { len(size) }
}

/// What the model measures, and whether that is trouble.
fn model_text(row: &Value, len: &dyn Fn(f64) -> String) -> (String, bool) {
    let first = row["sizes"].as_array().and_then(|s| s.first()).and_then(|s| s["model_mm"].as_f64());
    let several = row["status"] == "several" && row["state"] != "accepted";
    match first {
        Some(_) if several => match sizes_of(row, len) {
            (fits, _) if fits.len() == 1 => (len(fits[0].1), false),
            (fits, out) if fits.is_empty() => (tr!("ui.print_rows.none_fit", count = &out.len().to_string()).to_string(), true),
            (fits, _) => (tr!("ui.print_rows.sizes_fit", count = &fits.len().to_string()).to_string(), false),
        },
        Some(mm) => (len(mm), row["status"] == "outside"),
        None if row["state"] == "not_on_model" || (row["looked"] == "not_found" && row["state"] == "waiting") => {
            (tr!("ui.print_rows.not_found").to_string(), true)
        }
        None => (tr!("ui.print_rows.a_note").to_string(), false),
    }
}

/// What the body did this frame, for the card.
#[derive(Default)]
pub(super) struct Drawn {
    pub ask: Option<Ask>,
    pub hovered: Vec<Sel>,
    /// The open row's faces.
    pub selected: Vec<Sel>,
    pub row: Option<(u64, u64)>,
}

pub(super) fn body(app: &SolveApp, ui: &mut egui::Ui, card: &mut Card) -> Drawn {
    let mut out = Drawn::default();
    let t = solidcraft_theme::Tokens::get();
    let busy = working();
    let unit = crate::length_input::unit(&app.session.doc).to_string();
    let len = |mm: f64| format_length(mm, &unit, PLACES);
    let prints = match &card.reply {
        Ok(v) => v["prints"].as_array().cloned().unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    // One print at a time: the one picked, else the first.
    let print = prints.iter().find(|p| p["plane"].as_u64() == card.print).or_else(|| prints.first());
    let plane = print.and_then(|p| p["plane"].as_u64());
    tools(app, ui, plane, busy, &mut out.ask);
    work(ui, &mut out.ask);
    if let Some((_, unsure)) = &card.unsure {
        ui_kit::text(ui, unsure, ui_kit::Text::Error("print_rows_unsure"));
    }
    if !card.choices.is_empty() {
        ui_kit::text(ui, &tr!("ui.print_rows.choices", why = card.choices_why.as_str()), ui_kit::Text::Note("print_rows_choices"));
        for (n, path) in card.choices.iter().enumerate() {
            let file = std::path::Path::new(path).file_name().map_or_else(|| path.clone(), |f| f.to_string_lossy().into_owned());
            ui.push_id(("print_rows_choice", n), |ui| {
                if tip(ui_kit::icon_label_button(ui, &file, "drawing_print", !busy, false), path).clicked() {
                    out.ask = Some(Ask::ReadChoice(path.clone()));
                }
            });
        }
    }
    if let Err(e) = &card.reply {
        ui_kit::text(ui, e, ui_kit::Text::Error("print_rows_error"));
        return out;
    }
    let (Some(print), Some(plane)) = (print, plane) else {
        ui_kit::text(ui, tr!("ui.print_rows.none"), ui_kit::Text::Note("print_rows_none"));
        return out;
    };
    if prints.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            for p in &prints {
                let (Some(id), name) = (p["plane"].as_u64(), p["name"].as_str().unwrap_or_default()) else { continue };
                if tip(ui_kit::choice_chip(ui, &format!("print_rows_print:{id}"), name, id == plane), name).clicked() {
                    card.print = Some(id);
                }
            }
        });
    }
    read_units(ui, print, plane, busy, &mut out.ask);
    zero(ui, print, plane, busy, &len, &mut out.ask);
    // A sentence of the print is no line to check: it is under the list, until it is opened there.
    let (general, rows): (Vec<&Value>, Vec<&Value>) = print["rows"].as_array().into_iter().flatten().partition(|r| {
        r["general_note"] == true && r["number"].as_u64().is_none_or(|n| card.open != Some((plane, n)) && card.scroll_to != Some((plane, n)))
    });
    #[cfg(not(target_arch = "wasm32"))]
    crate::manufacture_print_on_part::section(app, ui, plane);
    filters(ui, card, &rows);
    let confirmed = print["confirmed"].as_u64().unwrap_or(0);
    let footer = if confirmed > 0 { t.control_height + t.space_8 * 2.0 } else { 0.0 };
    let full = ui.available_rect_before_wrap();
    egui::ScrollArea::vertical().id_salt("print_rows_list").max_height((full.height() - footer).max(0.0)).auto_shrink([false, false]).show(
        ui,
        |ui| {
            list(app, ui, card, print, plane, &rows, &len, &unit, &mut out);
            sheet_text(ui, card, &mut out.ask, print, plane, &general);
        },
    );
    // Accept all stays at the panel's bottom, as a form's Save does.
    if confirmed > 0 {
        let strip = egui::Rect::from_min_max(egui::pos2(full.left(), full.bottom() - footer), full.max);
        ui.painter().hline(strip.x_range(), strip.top(), egui::Stroke::new(1.0, t.border));
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(strip.shrink2(egui::vec2(0.0, t.space_8))).layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                let label = tr!("ui.print_rows.accept_matching", count = &confirmed.to_string());
                let button = ui_kit::icon_label_action(ui, &label, Some("finish"), true, true);
                if tip(button, tr!("ui.print_rows.accept_all_tip")).clicked() {
                    out.ask = Some(Ask::AcceptAll { plane });
                }
            },
        );
    }
    out
}

/// What the print says that is no dimension of the part, folded away under the list: its general
/// notes, a press on one opening its line, then its tables, revisions and title block, where a
/// press on a line with a number says it is a dimension after all.
fn sheet_text(ui: &mut egui::Ui, card: &mut Card, ask: &mut Option<Ask>, print: &Value, plane: u64, general: &[&Value]) {
    let aside: Vec<(usize, &Value)> = print["aside"].as_array().into_iter().flatten().enumerate().collect();
    let count = general.len() + aside.len();
    if count == 0
        || !crate::manufacture_rows::fold(ui, "print_rows_sheet", Some("drawing_print"), tr!("ui.print_rows.sheet_text"), &count.to_string(), false)
    {
        return;
    }
    for row in general {
        let said = ui_kit::text(ui, row["text"].as_str().unwrap_or_default(), ui_kit::Text::Note("print_rows_general"));
        if tip(said.interact(egui::Sense::click()), tr!("ui.print_rows.sheet_note_tip")).clicked() {
            card.open = row["number"].as_u64().map(|n| (plane, n));
        }
    }
    for (from, heading) in [
        ("table", tr!("ui.print_rows.sheet_tables")),
        ("revision", tr!("ui.print_rows.sheet_revisions")),
        ("label", tr!("ui.print_rows.sheet_labels")),
        ("title_block", tr!("ui.print_rows.sheet_title_block")),
    ] {
        let texts: Vec<(usize, &str)> =
            aside.iter().filter(|(_, a)| a["from"] == from).filter_map(|(n, a)| Some((*n, a["text"].as_str()?))).collect();
        if texts.is_empty() {
            continue;
        }
        ui_kit::text(ui, heading, ui_kit::Text::Inline);
        for (index, text) in texts {
            let said = ui_kit::text(ui, text, ui_kit::Text::Note("print_rows_aside"));
            if !text.chars().any(|c| c.is_ascii_digit()) {
                continue;
            }
            if tip(said.interact(egui::Sense::click()), tr!("ui.print_rows.sheet_count_in_tip")).clicked() {
                let units = if print["units"] == "mm" { "mm" } else { "in" };
                *ask = Some(Ask::CountIn { plane, index, text: text.to_owned(), units });
            }
        }
    }
}

/// "Show:" and one joined strip of the kinds of row, right over the list, each with the colour its
/// tags have. Joined, so they read as one choice for the list under them and not as the buttons of
/// the print's views above (George, 2026-12-24: "It's not super obvious that these are filters").
fn filters(ui: &mut egui::Ui, card: &mut Card, rows: &[&Value]) {
    let t = solidcraft_theme::Tokens::get();
    // An empty kind is left out, but never the one showing.
    let shown: Vec<(Filter, String)> = Filter::ALL
        .into_iter()
        .map(|f| (f, rows.iter().filter(|r| f.has(r)).count()))
        .filter(|(f, count)| *count > 0 || *f == card.filter || *f == Filter::ToCheck)
        .map(|(f, count)| (f, f.label(count)))
        .collect();
    let labels: Vec<&str> = shown.iter().map(|(_, label)| label.as_str()).collect();
    let targets: Vec<String> = shown.iter().map(|(f, _)| format!("dialog:list:{}", f.key())).collect();
    let targets: Vec<&str> = targets.iter().map(String::as_str).collect();
    let mut selected = shown.iter().position(|(f, _)| *f == card.filter).unwrap_or(0);
    let font = egui::FontId::proportional(t.font_small);
    let width_of = |ui: &egui::Ui, text: &str| ui.painter().layout_no_wrap(text.to_owned(), font.clone(), t.form_ink).size().x;
    let dot = t.space_8;
    let need: f32 = labels.iter().map(|l| width_of(ui, l) + dot + t.space_24).sum();
    let line = egui::vec2(ui.available_width(), t.control_height);
    ui.allocate_ui_with_layout(line, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.add(egui::Label::new(egui::RichText::new(tr!("ui.print_rows.show")).size(t.font_small).color(t.form_dim)));
        let paint = |painter: &egui::Painter, rect: egui::Rect, index: usize, ink: egui::Color32| {
            let Some((filter, label)) = shown.get(index) else { return };
            let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
            let text = painter.layout_no_wrap(label.clone(), font.clone(), ink);
            let mark = filter.colour().map_or(0.0, |_| dot + t.space_4);
            let row = egui::Rect::from_center_size(rect.center(), text.size() + egui::vec2(mark, 0.0));
            // Too long for its place, it starts at the edge and is cut at the end.
            let row = row.translate(egui::vec2((rect.left() - row.left()).max(0.0), 0.0));
            if let Some(colour) = filter.colour() {
                painter.circle_filled(row.left_center() + egui::vec2(dot / 2.0, 0.0), dot / 2.0, colour);
            }
            painter.galley(row.left_top() + egui::vec2(mark, 0.0), text, ink);
        };
        let look = ui_kit::Segments { targets: &targets, small: true, compact: true, proportional: true, glyphs: Some(&paint), ..Default::default() };
        let width = need.min(ui.available_width());
        if ui.allocate_ui(egui::vec2(width, t.control_height - t.space_4), |ui| ui_kit::segmented(ui, &mut selected, &labels, look)).inner
            && let Some((filter, _)) = shown.get(selected)
        {
            card.filter = *filter;
        }
    });
}

fn tip(response: egui::Response, text: &str) -> egui::Response {
    ui_kit::BackingTooltipExt::backing_on_hover_text(response, text)
}

/// Read print, Show print, Tagged copy, and the rest behind the dots.
fn tools(app: &SolveApp, ui: &mut egui::Ui, plane: Option<u64>, busy: bool, ask: &mut Option<Ask>) {
    #[cfg(not(target_arch = "wasm32"))]
    let viewing = plane.is_some() && crate::manufacture_print_view::viewing(app) == plane;
    #[cfg(target_arch = "wasm32")]
    let _ = app;
    // With a print, a narrow panel keeps the main button's words and shows the others as icons: a
    // row too long for the panel would push the list past its edge.
    let labels = [(tr!("ui.print_rows.read"), false), (tr!("ui.print_rows.view"), true), (tr!("ui.print_rows.tagged"), false)];
    let gap = ui.spacing().item_spacing.x;
    let all: f32 = labels.iter().map(|(l, primary)| ui_kit::icon_label_width(ui, l, Some("open"), *primary) + gap).sum();
    let compact = plane.is_some() && all + ui_kit::row_height() * 1.5 > ui.available_width();
    let action = |ui: &mut egui::Ui, label: &str, icon: &str| {
        if compact { ui_kit::icon_action(ui, label, icon, !busy, false) } else { ui_kit::icon_label_action(ui, label, Some(icon), !busy, false) }
    };
    ui.horizontal_wrapped(|ui| {
        let read = if plane.is_some() {
            action(ui, tr!("ui.print_rows.read"), "open")
        } else {
            ui_kit::icon_label_action(ui, tr!("ui.print_rows.read"), Some("open"), !busy, true)
        };
        if tip(read, tr!("ui.print_rows.read_tip")).clicked() {
            *ask = Some(Ask::ReadPrint);
        }
        if let Some(plane) = plane {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let label = if viewing { tr!("ui.print_rows.view_hide") } else { tr!("ui.print_rows.view") };
                if tip(ui_kit::icon_label_action(ui, label, Some("drawing_print"), !busy, !viewing), tr!("ui.print_rows.view_tip")).clicked() {
                    *ask = Some(Ask::ViewPrint { plane });
                }
            }
            let copy = action(ui, tr!("ui.print_rows.tagged"), "export");
            if tip(copy, tr!("ui.print_rows.tagged_tip")).clicked() {
                *ask = Some(Ask::TaggedCopy { plane });
            }
        }
        let more = tip(ui_kit::icon_action(ui, tr!("ui.print_rows.more"), "dots", !busy, false), tr!("ui.print_rows.more"));
        let entry = |id: &str, label: &str, icon: &str, why: &str| {
            let mut item = ui_kit::Item::action(id, label, icon);
            item.tip = Some(why.to_owned());
            item
        };
        let items = [
            entry("ui.print_rows.read_other", tr!("ui.print_rows.read_other"), "open", tr!("ui.print_rows.read_other_tip")),
            entry("ui.print_rows.read_scan", tr!("ui.print_rows.read_scan_button"), "drawing_print", tr!("ui.print_rows.read_scan_tip")),
        ];
        match ui_kit::Menu::button_items(&more, &items).map(|i| i.id) {
            Some(id) if id == "ui.print_rows.read_other" => *ask = Some(Ask::ReadOther),
            Some(id) if id == "ui.print_rows.read_scan" => *ask = Some(Ask::ReadScan),
            _ => {}
        }
    });
}

/// The box saying what is being done to a print right now (George, 2026-12-23: "maybe a wheel and
/// like a little box that says finding the print, reading the print"): a turning wheel, the step
/// it is really on with its counts, the seconds so far, and Stop.
pub(super) fn work(ui: &mut egui::Ui, ask: &mut Option<Ask>) {
    let Some((step, stopping, seconds)) = WORK.with(|w| {
        w.borrow().as_ref().map(|w| {
            #[cfg(not(target_arch = "wasm32"))]
            let seconds = w.started.elapsed().as_secs();
            #[cfg(target_arch = "wasm32")]
            let seconds = 0;
            (w.progress.step(), w.progress.stopped(), seconds)
        })
    }) else {
        return;
    };
    let t = solidcraft_theme::Tokens::get();
    let text = if stopping { tr!("ui.print_rows.work_stopping").to_string() } else { step_text(step) };
    egui::Frame::new().stroke(egui::Stroke::new(1.0, t.border)).corner_radius(t.radius_md).inner_margin(t.space_8).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(t.form_icon_size));
            let stop = tr!("ui.print_rows.work_stop");
            // The step keeps to the width Stop leaves it, and wraps in a narrow panel.
            let width = ui.available_width() - ui_kit::icon_label_width(ui, stop, Some("stop"), false) - ui.spacing().item_spacing.x;
            ui.vertical(|ui| {
                ui.set_width(width.max(t.control_height));
                ui.add(egui::Label::new(egui::RichText::new(text).color(t.text)).wrap());
                let so_far = tr!("ui.print_rows.work_seconds", seconds = &seconds.to_string());
                ui.add(egui::Label::new(egui::RichText::new(so_far).size(t.font_small).color(t.form_dim)));
            });
            let button = ui_kit::icon_label_action(ui, stop, Some("stop"), !stopping, false);
            if tip(button, tr!("ui.print_rows.work_stop_tip")).clicked() {
                *ask = Some(Ask::Stop);
            }
        });
    });
}

/// A step in shop words, with its counts where there are any.
fn step_text(step: PrintStep) -> String {
    let counted = |done: usize, total: usize| (done.min(total).to_string(), total.to_string());
    match step {
        PrintStep::Finding { total: 0, .. } => tr!("ui.print_rows.work_finding").to_string(),
        PrintStep::Finding { done, total } => {
            let (done, total) = counted(done, total);
            tr!("ui.print_rows.work_finding_count", done = &done, total = &total).to_string()
        }
        PrintStep::Opening => tr!("ui.print_rows.work_opening").to_string(),
        PrintStep::Page { page, of } => {
            let (page, of) = counted(page, of);
            tr!("ui.print_rows.work_page", page = &page, of = &of).to_string()
        }
        PrintStep::Measuring { total: 0, .. } => tr!("ui.print_rows.work_measuring").to_string(),
        PrintStep::Measuring { done, total } => {
            let (done, total) = counted(done, total);
            tr!("ui.print_rows.work_measuring_count", done = &done, total = &total).to_string()
        }
        PrintStep::Matching { done, total } => {
            let (done, total) = counted(done, total);
            tr!("ui.print_rows.work_matching", done = &done, total = &total).to_string()
        }
        PrintStep::Laying => tr!("ui.print_rows.work_laying").to_string(),
        PrintStep::Tagging => tr!("ui.print_rows.work_tagging").to_string(),
    }
}

/// The unit the print was read in, why when the print doesn't say, and the press that reads it in
/// the other one. A scan is read off its picture, with its own file: the line alone.
fn read_units(ui: &mut egui::Ui, print: &Value, plane: u64, busy: bool, ask: &mut Option<Ask>) {
    let metric = match print["units"].as_str() {
        Some("mm") => true,
        Some("in") => false,
        _ => return,
    };
    let text = match (metric, print["units_from"].as_str()) {
        (true, Some("model")) => tr!("ui.print_rows.units_model"),
        (false, Some("default")) => tr!("ui.print_rows.units_default"),
        (true, _) => tr!("ui.print_rows.units_mm"),
        (false, _) => tr!("ui.print_rows.units_in"),
    };
    let scan = print["rows"].as_array().is_some_and(|r| r.iter().any(|r| r["scan"] == true));
    // The line and its press one under the other, as the zero's are: beside each other a long line
    // pushes the press out of a narrow panel.
    ui_kit::text(ui, text, ui_kit::Text::Note("print_rows_units"));
    if !scan {
        let (label, units) = if metric { (tr!("ui.print_rows.read_in_in"), "in") } else { (tr!("ui.print_rows.read_in_mm"), "mm") };
        if tip(ui_kit::icon_label_action(ui, label, Some("refresh"), !busy, false), tr!("ui.print_rows.read_in_tip")).clicked() {
            *ask = Some(Ask::ReadIn { plane, units });
        }
    }
    let kept = print["rows"].as_array().into_iter().flatten().filter(|r| r["state"] == "accepted" && r["read_in"].is_string()).count();
    if kept > 0 {
        let count = kept.to_string();
        let text = if metric { tr!("ui.print_rows.units_kept_in", count = &count) } else { tr!("ui.print_rows.units_kept_mm", count = &count) };
        ui_kit::text(ui, &text, ui_kit::Text::Error("print_rows_units_kept"));
    }
}

/// A place or a move along an axis, and what the print's zero is on there: the center of the
/// diameter `round`, or a flat face.
pub(super) fn zero_on(at: &str, round: &Value, len: &dyn Fn(f64) -> String) -> String {
    match round.as_f64() {
        Some(dia) => tr!("ui.print_rows.zero_on_round", at = at, dia = &len(dia)).to_string(),
        None => tr!("ui.print_rows.zero_on_face", at = at).to_string(),
    }
}

/// Where the print's dimensions are measured from, when that is not the model's origin, and the
/// press that moves the part there. With no zero on the print, or the part already there, the
/// press is gray and its hover says why.
fn zero(ui: &mut egui::Ui, print: &Value, plane: u64, busy: bool, len: &dyn Fn(f64) -> String, ask: &mut Option<Ask>) {
    let zero = &print["zero"];
    let axes = || ["X", "Y", "Z"].iter().enumerate();
    let differ: Vec<String> = axes()
        .filter_map(|(k, axis)| {
            let at = |i: usize| zero["differ_mm"][k][i].as_f64();
            Some(tr!("ui.print_rows.zero_differ", axis = axis, a = &len(at(0)?), b = &len(at(1)?)).to_string())
        })
        .collect();
    let found = axes().any(|(k, _)| zero["zero_mm"][k].is_f64());
    let why_not = match zero["at_origin"].as_bool() {
        Some(false) if !found => Some(differ.join(" ")),
        Some(false) => None,
        Some(true) => Some(tr!("ui.print_rows.zero_there").to_string()),
        None => Some(tr!("ui.print_rows.zero_none").to_string()),
    };
    if why_not.is_none() {
        let at: Vec<String> = axes()
            .filter_map(|(k, axis)| zero["zero_mm"][k].as_f64().map(|mm| zero_on(&format!("{axis} {}", len(mm)), &zero["round_mm"][k], len)))
            .collect();
        let stays: Vec<&str> =
            axes().filter(|(k, _)| zero["zero_mm"][*k].is_null() && zero["differ_mm"][*k].is_null()).map(|(_, axis)| *axis).collect();
        let mut text = tr!("ui.print_rows.zero", at = &at.join(", ")).to_string();
        if !stays.is_empty() {
            text = format!("{text} {}", tr!("ui.print_rows.zero_stays", axes = &stays.join(", ")));
        }
        ui_kit::text(ui, &text, ui_kit::Text::Note("print_rows_zero"));
    }
    if !differ.is_empty() {
        ui_kit::text(ui, &differ.join(" "), ui_kit::Text::Note("print_rows_zero_differ"));
    }
    let button = ui_kit::icon_label_action(ui, tr!("ui.print_rows.zero_move"), Some("point"), !busy && why_not.is_none(), false);
    let button = match why_not {
        Some(why) => button.on_disabled_hover_text(why),
        None => tip(button, tr!("ui.print_rows.zero_move_tip")),
    };
    if button.clicked() {
        *ask = Some(Ask::ZeroMove { plane });
    }
}

#[allow(clippy::too_many_arguments)]
fn list(
    app: &SolveApp,
    ui: &mut egui::Ui,
    card: &mut Card,
    print: &Value,
    plane: u64,
    rows: &[&Value],
    len: &dyn Fn(f64) -> String,
    unit: &str,
    out: &mut Drawn,
) {
    let side = ui_kit::row_height();
    // Room for "Look" whole beside the X; a narrow panel shows its icon.
    let narrow = ui.available_width() < NARROW;
    let look = side * 1.5 + ui_kit::icon_label_width(ui, tr!("ui.print_rows.look"), None, false) + 8.0;
    // At its narrowest the line has no "Look" beside the sizes: a press on the line does the same.
    let bare = ui.available_width() < BARE;
    let accepts = || {
        rows.iter().any(|r| {
            let typed = r["number"].as_u64().and_then(|number| typed_mm(&card.typed, (plane, number), unit));
            matches!(check_of(r, typed.is_some(), len), Check::Accept(_))
        })
    };
    let actions = match (narrow, bare && !accepts()) {
        (_, true) => side * 1.5,
        (true, false) => side * 3.0,
        (false, false) => look.max(side * 3.0),
    };
    let columns = [
        ui_kit::Column::new(tr!("ui.print_rows.col_tag"), 0.1).min_content_width(side + 2.0),
        ui_kit::Column::new(tr!("ui.print_rows.col_print"), 1.0).flex(),
        ui_kit::Column::new(tr!("ui.print_rows.col_model"), 0.1).min_content_width(if bare { BARE_MODEL_WIDTH } else { MODEL_WIDTH }),
        ui_kit::Column::new(tr!("ui.print_rows.col_ok"), 0.4).icon_only().min_content_width(actions),
    ];
    // A tag clicked on the print opens its line, whatever the list was showing.
    let scroll_to = card.scroll_to.take();
    if let Some((_, number)) = scroll_to {
        if !rows.iter().any(|r| r["number"].as_u64() == Some(number) && card.filter.has(r)) {
            card.filter = Filter::All;
        }
        card.open = scroll_to;
    }
    // Another line open, by its check, its Look or its tag: its sizes outside the limits start
    // folded away.
    if card.outside_shown.is_some_and(|key| card.open != Some(key)) {
        card.outside_shown = None;
    }
    let empty = if card.filter == Filter::ToCheck { tr!("ui.print_rows.all_checked") } else { tr!("ui.print_rows.nothing_here") };
    let sizes_faces = |row: &Value| -> Vec<Sel> { sizes_shown(row, len).into_iter().flat_map(|k| size_faces(row, k, len)).collect() };
    let mut jump = None;
    ui_kit::table_fitted(ui, "print_rows", &columns, empty, |ui, table| {
        table.headers(ui, |_, _| false);
        let filter = card.filter;
        for row in rows.iter().filter(|r| filter.has(r)) {
            let Some(number) = row["number"].as_u64() else { continue };
            let sized = |size: f64| size_said(row, size, len);
            let len: &dyn Fn(f64) -> String = &sized;
            let key = (plane, number);
            let is_open = card.open == Some(key);
            let linked = card.linked == Some(key);
            let typed = typed_mm(&card.typed, key, unit);
            let check = check_of(row, typed.is_some(), len);
            // Said on its line: nothing on the part shows it (one left off is a person's choice).
            let nowhere = row["state"] != "left_off" && crate::manufacture_print_dims::on_part(app, key) == Some(false);
            // The text takes its own clicks, so they are passed on to the line.
            let mut on_text = false;
            let line = table.row(ui, &number.to_string(), is_open || linked, |cells| {
                cells.cell(|ui| tag(ui, number, row));
                cells.cell(|ui| on_text = ui_kit::text(ui, row["text"].as_str().unwrap_or_default(), ui_kit::Text::Cell).clicked());
                cells.cell(|ui| {
                    let (text, bad) = if nowhere { (tr!("ui.print_rows.not_found").to_string(), true) } else { model_text(row, len) };
                    // Every line is in the job's unit: the number is what has to be read.
                    let text = if bare { text.strip_suffix(unit).map(|n| n.trim_end().to_owned()).unwrap_or(text) } else { text };
                    ui_kit::text(ui, &text, ui_kit::Text::Value("print_rows_model", bad));
                });
                cells.cell(|ui| {
                    if let Some(ask) = row_buttons(ui, row, key, check, typed, [narrow, bare]) {
                        match ask {
                            RowPress::Ask(ask) => out.ask = Some(ask),
                            RowPress::Open => card.open = if is_open { None } else { Some(key) },
                        }
                    }
                });
            });
            if scroll_to == Some(key) {
                jump = Some(line.rect);
            }
            if ui.rect_contains_pointer(line.rect) {
                out.hovered = sizes_faces(row);
                out.row = Some(key);
            } else if linked && out.row.is_none() {
                // Under the pointer on the part: one place's tag, or the callout with all of them.
                let sub = crate::manufacture_print_dims::hovered().and_then(|(of, sub)| sub.filter(|_| of == key));
                let place = sub.and_then(|n| row["places_listed"].as_array()?.iter().find(|p| p["sub"] == n));
                out.hovered = place.map_or_else(|| sizes_faces(row), faces);
            }
            if is_open {
                out.selected = sizes_faces(row);
            }
            if line.clicked() || on_text {
                card.open = if is_open { None } else { Some(key) };
            }
            if is_open {
                let under = egui::Frame::NONE.inner_margin(egui::Margin { left: (side + 16.0) as i8, right: 12, top: 4, bottom: 10 });
                under.show(ui, |ui| ui.push_id(("print_rows_more", number), |ui| more(app, ui, card, print, row, key, check, len, unit, out)));
            }
        }
    });
    // Asked for out here: inside, the table's own sideways scrolling takes the jump and drops it.
    if let Some(rect) = jump {
        ui.scroll_to_rect(rect, Some(egui::Align::Center));
    }
}

enum RowPress {
    Ask(Ask),
    Open,
}

fn accept(key: (u64, u64), pick: Option<usize>, outside_ok: bool, tolerance: Option<f64>) -> Ask {
    let mut row = json!({"number": key.1, "outside_ok": outside_ok});
    if let Some(k) = pick {
        row["pick"] = json!(k);
    }
    if let Some(t) = tolerance {
        row["plus_mm"] = json!(t);
        row["minus_mm"] = json!(t);
    }
    Ask::Accept { plane: key.0, row }
}

/// The check and the X at a line's right end.
fn row_buttons(ui: &mut egui::Ui, row: &Value, key: (u64, u64), check: Check, typed: Option<f64>, [narrow, bare]: [bool; 2]) -> Option<RowPress> {
    let mut press = None;
    ui.push_id(("print_rows_buttons", key), |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if row["state"] == "waiting" && ui_kit::icon_action(ui, tr!("ui.print_rows.leave_off_tip"), "close", true, false).clicked() {
                press = Some(RowPress::Ask(Ask::LeaveOff { plane: key.0, number: key.1 }));
            }
            match check {
                Check::Accept(pick) => {
                    if ui_kit::icon_action(ui, accept_words(row, typed.is_some()).1, "finish", true, false).clicked() {
                        press = Some(RowPress::Ask(accept(key, pick, false, typed)));
                    }
                }
                Check::Look if bare => {}
                Check::Look => {
                    let look = if narrow {
                        ui_kit::icon_action(ui, tr!("ui.print_rows.look_tip"), "eye", true, false)
                    } else {
                        tip(ui_kit::button(ui, tr!("ui.print_rows.look"), ui_kit::Button::Small), tr!("ui.print_rows.look_tip"))
                    };
                    if look.clicked() {
                        press = Some(RowPress::Open);
                    }
                }
                Check::No => {}
            }
        });
    });
    press
}

/// The model's size whole, "12.5000 in".
const MODEL_WIDTH: f32 = 76.0;

/// The model's size without its unit, in the narrowest list.
const BARE_MODEL_WIDTH: f32 = 56.0;

/// The list narrower than this shows "Look" as its icon.
const NARROW: f32 = 370.0;

/// The list narrower than this has no "Look" and no units on its lines.
const BARE: f32 = 270.0;

/// A callout this short is never cut on its line, characters.
const SHORT_CALLOUT: usize = 6;

/// The rest of a row, under its line.
#[allow(clippy::too_many_arguments)]
fn more(
    app: &SolveApp,
    ui: &mut egui::Ui,
    card: &mut Card,
    print: &Value,
    row: &Value,
    key: (u64, u64),
    check: Check,
    len: &dyn Fn(f64) -> String,
    unit: &str,
    out: &mut Drawn,
) {
    let (plane, _) = key;
    let state = row["state"].as_str().unwrap_or_default();
    // The callout whole, where its line may have cut it short.
    let text = row["text"].as_str().unwrap_or_default();
    if text.chars().count() > SHORT_CALLOUT {
        ui_kit::text(ui, text, ui_kit::Text::Hint("print_rows_text"));
    }
    if let Some(text) = limits_text(row, len) {
        ui_kit::text(ui, &text, ui_kit::Text::Note("print_rows_limits"));
    }
    if state == "not_on_model" {
        let why = row["why"].as_str().unwrap_or_default();
        ui_kit::text(ui, &tr!("ui.print_rows.not_on_model", why = why), ui_kit::Text::Note("print_rows_why"));
    }
    if row["scan"].as_bool() == Some(true) && state != "accepted" {
        ui_kit::text(ui, tr!("ui.print_rows.scan"), ui_kit::Text::Note("print_rows_scan"));
        scan_picture(app, ui, card, print, row, plane, out);
    }
    if let Some(left) = row["tolerance_left"].as_str() {
        let said = match state {
            "waiting" => Some(tr!("ui.print_rows.tolerance_left", what = left)),
            // Still for whoever inspects it.
            "accepted" => Some(tr!("ui.print_rows.tolerance_left_accepted", what = left)),
            _ => None,
        };
        if let Some(said) = said {
            ui_kit::text(ui, &said, ui_kit::Text::Note("print_rows_tolerance_left"));
        }
    }
    if let Some(places) = row["one_of"].as_u64() {
        let places = places.to_string();
        let said = match (state, row["on_view"].as_bool()) {
            ("accepted", _) if row["kept_as_note"] == true => tr!("ui.print_rows.one_of_note").into(),
            ("accepted", _) => tr!("ui.print_rows.one_of", places = &places),
            (_, Some(true)) => tr!("ui.print_rows.one_of_left_lines", places = &places),
            (_, Some(false)) => tr!("ui.print_rows.one_of_left_elsewhere", places = &places),
            (_, None) => tr!("ui.print_rows.one_of_left", places = &places),
        };
        ui_kit::text(ui, &said, ui_kit::Text::Note("print_rows_one_of"));
    }
    let typed = typed_mm(&card.typed, key, unit);
    let asks = row["asks_count"] == true;
    if state == "waiting" && !(asks && row["looked"] == "found") {
        says(ui, row, typed.is_some(), len);
    } else if asks {
        // The one thing it waits for is said alone.
        places_line(ui, row);
    }
    places_picked(ui, card, row, key, out);
    if asks {
        ask_places(ui, card, row, key, out);
    } else if check != Check::No {
        if needs_tolerance(row) {
            ui_kit::text(ui, tr!("ui.print_rows.typed_label"), ui_kit::Text::Note("print_rows_typed"));
            ui.allocate_ui(egui::vec2(96.0, ui_kit::row_height()), |ui| {
                ui_kit::text_field_tip(ui, card.typed.entry(key).or_default(), "±", tr!("ui.print_rows.typed_tip"));
            });
        }
        let typed = typed_mm(&card.typed, key, unit);
        if let Some(ask) = pick(ui, card, row, key, typed, len, out) {
            out.ask = Some(ask);
        }
    }
    if state == "waiting" || row["kept_as_note"].as_bool() == Some(true) {
        faces_buttons(ui, card, row, key, state, out);
    }
}

/// The sub-numbers of a callout with several places, 24.1 to 24.4 (George's pick, 2026-12-24):
/// under the pointer a place is lit on the part, and pressed it stays lit.
fn places_picked(ui: &mut egui::Ui, card: &mut Card, row: &Value, key: (u64, u64), out: &mut Drawn) {
    let Some(places) = row["places_listed"].as_array().filter(|p| !p.is_empty()) else { return };
    ui.horizontal_wrapped(|ui| {
        for place in places {
            let (Some(sub), Some(label)) = (place["sub"].as_u64(), place["label"].as_str()) else { continue };
            let picked = card.place == Some((key, sub));
            let chip = tip(ui_kit::choice_chip(ui, &format!("print_rows_place:{label}"), label, picked), tr!("ui.print_rows.place_tip"));
            if chip.hovered() {
                out.hovered = faces(place);
            }
            if chip.clicked() {
                card.place = if picked { None } else { Some((key, sub)) };
            }
            if picked {
                out.selected = faces(place);
            }
        }
    });
}

/// "How many?" of a TYP with no number, starting at what the model has: it can't be accepted, nor
/// its places numbered, until a person says.
fn ask_places(ui: &mut egui::Ui, card: &mut Card, row: &Value, key: (u64, u64), out: &mut Drawn) {
    ui_kit::text(ui, tr!("ui.print_rows.how_many"), ui_kit::Text::Note("print_rows_how_many"));
    let on_model = row["places"].as_u64().map(|n| n.to_string()).unwrap_or_default();
    ui.horizontal(|ui| {
        let typed = card.counts.entry(key).or_insert(on_model);
        ui.allocate_ui(egui::vec2(64.0, ui_kit::row_height()), |ui| {
            ui_kit::text_field_tip(ui, typed, "4", tr!("ui.print_rows.how_many_tip"));
        });
        let count = typed.trim().trim_end_matches(['x', 'X']).trim().parse::<u32>().ok().filter(|n| (1..=999).contains(n));
        let set = ui_kit::icon_label_action(ui, tr!("ui.print_rows.how_many_set"), Some("finish"), count.is_some(), true);
        if tip(set, tr!("ui.print_rows.how_many_tip")).clicked()
            && let Some(count) = count
        {
            out.ask = Some(Ask::Places { plane: key.0, number: key.1, count });
        }
    });
}

/// How many faces measure a row of this kind, with the button's words and its hover; none for a
/// row that isn't a size.
fn measured_by(row: &Value) -> Option<(usize, &'static str, &'static str)> {
    if !matches!(row["looked"].as_str(), Some("found" | "not_found")) {
        return None;
    }
    Some(match row["kind"].as_str()? {
        // A size printed with no diameter sign may have come nearest a hole: it is still a distance.
        "diameter" if row["no_sign"] == true => (2, tr!("ui.print_rows.measure_ends"), tr!("ui.print_rows.measure_ends_tip")),
        "linear" => (2, tr!("ui.print_rows.measure_ends"), tr!("ui.print_rows.measure_ends_tip")),
        "angle" => (2, tr!("ui.print_rows.measure_two"), tr!("ui.print_rows.measure_angle_tip")),
        "diameter" | "radius" => (1, tr!("ui.print_rows.measure_round"), tr!("ui.print_rows.measure_round_tip")),
        "chamfer" => (1, tr!("ui.print_rows.measure_chamfer"), tr!("ui.print_rows.measure_chamfer_tip")),
        _ => return None,
    })
}

/// Picking faces for a row: a size is measured off them, a note is moved onto one ("HARDEN THIS
/// FACE"). A size already matched needs none, so there it is behind the dots and not beside Accept
/// as if a face were still missing (George, 2026-12-24).
fn faces_buttons(ui: &mut egui::Ui, card: &Card, row: &Value, key: (u64, u64), state: &str, out: &mut Drawn) {
    let (plane, number) = key;
    let cancel = |ui: &mut egui::Ui| ui_kit::icon_label_action(ui, tr!("ui.cancel"), Some("close"), true, false).clicked();
    if let Some(m) = card.measuring.as_ref().filter(|m| m.key == key) {
        let line = match (m.need, m.picked.len()) {
            (1, _) => tr!("ui.print_rows.measure_click_one"),
            (_, 0) if row["kind"] != "angle" => tr!("ui.print_rows.measure_ends_first"),
            (_, 0) => tr!("ui.print_rows.measure_click_first"),
            _ if row["kind"] != "angle" => tr!("ui.print_rows.measure_ends_second"),
            _ => tr!("ui.print_rows.measure_click_second"),
        };
        ui_kit::text(ui, line, ui_kit::Text::Note("print_rows_measure"));
        ui.horizontal_wrapped(|ui| {
            // The size may be one round face's own, printed with no diameter sign.
            if m.need == 2 && row["kind"] != "angle" && matches!(m.picked[..], [Picked::Face(..)]) {
                let one = ui_kit::icon_label_action(ui, tr!("ui.print_rows.measure_just_one"), Some("measure"), true, false);
                if tip(one, tr!("ui.print_rows.measure_just_one_tip")).clicked() {
                    out.ask = Some(Ask::MeasureNow);
                }
            }
            if cancel(ui) {
                out.ask = Some(Ask::MeasureCancel);
            }
        });
        return;
    }
    if card.pointing == Some(key) {
        ui_kit::text(ui, tr!("ui.print_rows.point_click"), ui_kit::Text::Note("print_rows_point"));
        if cancel(ui) {
            out.ask = Some(Ask::PointCancel);
        }
        return;
    }
    if !row["words_at"].is_null()
        && tip(ui_kit::icon_label_action(ui, tr!("ui.print_rows.words_back"), Some("undo"), true, false), tr!("ui.print_rows.words_back_tip"))
            .clicked()
    {
        out.ask = Some(Ask::WordsBack { plane, number });
    }
    let point = (tr!("ui.print_rows.point"), tr!("ui.print_rows.point_tip"));
    let measured = measured_by(row).filter(|_| state == "waiting");
    let Some((need, label, hover)) = measured else {
        if tip(ui_kit::icon_label_action(ui, point.0, Some("point"), true, false), point.1).clicked() {
            out.ask = Some(Ask::PointAt { plane, number });
        }
        return;
    };
    let missing = row["looked"] == "not_found" || row["status"] == "outside";
    ui.horizontal_wrapped(|ui| {
        if missing && tip(ui_kit::icon_label_action(ui, label, Some("measure"), true, false), hover).clicked() {
            out.ask = Some(Ask::Measure { plane, number, need });
        }
        let more = tip(ui_kit::icon_action(ui, tr!("ui.print_rows.more"), "dots", true, false), tr!("ui.print_rows.more"));
        let entry = |id: &str, label: &str, icon: &str, why: &str| {
            let mut item = ui_kit::Item::action(id, label, icon);
            item.tip = Some(why.to_owned());
            item
        };
        let mut items = vec![entry("ui.print_rows.point", point.0, "point", point.1)];
        if !missing {
            items.insert(0, entry("ui.print_rows.measure", label, "measure", hover));
        }
        match ui_kit::Menu::button_items(&more, &items).map(|i| i.id) {
            Some(id) if id == "ui.print_rows.measure" => out.ask = Some(Ask::Measure { plane, number, need }),
            Some(_) => out.ask = Some(Ask::PointAt { plane, number }),
            None => {}
        }
    });
}

/// What Accept makes of a row with one size or none: its button's words and the hover. A dimension
/// needs a tolerance, printed or typed.
fn accept_words(row: &Value, typed: bool) -> (&'static str, &'static str) {
    if row["looked"] != "found" && row["looked"].is_string() {
        return (tr!("ui.print_rows.keep_note"), tr!("ui.print_rows.keep_note_tip"));
    }
    let toleranced = row["tolerance_from"].is_string() || typed;
    let hover =
        if row["makes_dimension"] == true && toleranced { tr!("ui.print_rows.accept_dimension_tip") } else { tr!("ui.print_rows.accept_note_tip") };
    (tr!("ui.print_rows.accept"), hover)
}

/// Says what a waiting row is, in a line: matched, looked for and not found, or never looked for,
/// and what Accept does with it. The rest is in the line's hover. A row outside the limits or with
/// several sizes has its own words over its buttons.
fn says(ui: &mut egui::Ui, row: &Value, typed: bool, len: &dyn Fn(f64) -> String) {
    let (line, hover, missing) = match row["looked"].as_str() {
        Some("found") if row["status"] == "outside" || row["status"] == "several" => {
            places_line(ui, row);
            return;
        }
        Some("found") => {
            let size = row["sizes"][0]["model_mm"].as_f64().map(len);
            let size = size.unwrap_or_default();
            let toleranced = row["tolerance_from"].is_string() || typed;
            let (line, hover) = match (row["makes_dimension"] == true, toleranced) {
                (true, true) => (tr!("ui.print_rows.says_dimension", size = &size), tr!("ui.print_rows.accept_dimension_tip")),
                (false, true) => (tr!("ui.print_rows.says_checked_note", size = &size), tr!("ui.print_rows.accept_note_tip")),
                (true, false) => (tr!("ui.print_rows.says_no_tolerance", size = &size), tr!("ui.print_rows.accept_note_tip")),
                (false, false) => (tr!("ui.print_rows.says_found_note", size = &size), tr!("ui.print_rows.accept_note_tip")),
            };
            (line.to_string(), hover, false)
        }
        Some("not_found") => (tr!("ui.print_rows.says_not_found").to_string(), tr!("ui.print_rows.says_not_found_tip"), true),
        Some("read_again") => (tr!("ui.print_rows.says_read_again").to_string(), tr!("ui.print_rows.says_read_again_tip"), false),
        Some(_) if row["kind"] == "gdt" => (tr!("ui.print_rows.says_frame").to_string(), tr!("ui.print_rows.says_note_tip"), false),
        Some(_) => (tr!("ui.print_rows.says_note").to_string(), tr!("ui.print_rows.says_note_tip"), false),
        None => return,
    };
    let style = if missing { ui_kit::Text::Report("print_rows_says", true) } else { ui_kit::Text::Note("print_rows_says") };
    tip(ui_kit::text(ui, &line, style), hover);
    if let Some((how, also)) = row["sizes"].get(0).map(|size| ways(size, len)) {
        if let Some(how) = how {
            ui_kit::text(ui, &how, ui_kit::Text::Note("print_rows_how"));
        }
        if let Some(also) = also {
            ui_kit::text(ui, &also, ui_kit::Text::Report("print_rows_also", true));
        }
    }
    places_line(ui, row);
}

/// Which way the faces of a size were measured, and another way that is inside the print's limits
/// too, as a row's lines or the status line says them.
pub(super) fn ways(size: &Value, len: &dyn Fn(f64) -> String) -> (Option<String>, Option<String>) {
    let how = size["how"].as_str().map(|how| match how {
        "straight" => tr!("ui.print_rows.how_straight").to_string(),
        axis => tr!("ui.print_rows.how_along", axis = &axis.to_uppercase()).to_string(),
    });
    let also = size["also"]["model_mm"].as_f64().map(len).map(|size_text| match size["also"]["how"].as_str().unwrap_or_default() {
        "straight" => tr!("ui.print_rows.also_straight", size = &size_text).to_string(),
        "leg" => tr!("ui.print_rows.also_leg", size = &size_text).to_string(),
        axis => tr!("ui.print_rows.also_along", axis = &axis.to_uppercase(), size = &size_text).to_string(),
    });
    (how, also)
}

/// How many places the print calls out against how many the model has, when either is over one.
fn places_line(ui: &mut egui::Ui, row: &Value) {
    let (Some(print), Some(model)) = (row["count"].as_u64(), row["places"].as_u64()) else { return };
    let (print_text, model_text) = (print.to_string(), model.to_string());
    if print > 1 && print == model {
        ui_kit::text(ui, &tr!("ui.print_rows.places_same", count = &model_text), ui_kit::Text::Note("print_rows_places"));
    } else if print > 1 {
        let line = tr!("ui.print_rows.places_differ", print = &print_text, model = &model_text);
        ui_kit::text(ui, &line, ui_kit::Text::Report("print_rows_places", true));
    } else if model > 1 {
        ui_kit::text(ui, &tr!("ui.print_rows.places_unsaid", model = &model_text), ui_kit::Text::Note("print_rows_places"));
    }
}

/// The sizes a row can take, or its one Accept; the ones outside the print's limits only after
/// both values are shown.
fn pick(
    ui: &mut egui::Ui,
    card: &mut Card,
    row: &Value,
    key: (u64, u64),
    typed: Option<f64>,
    len: &dyn Fn(f64) -> String,
    out: &mut Drawn,
) -> Option<Ask> {
    let mut ask = None;
    let status = row["status"].as_str().unwrap_or_default();
    let print = row["print_mm"].as_f64().map(len).unwrap_or_default();
    let size = |k: usize| size_faces(row, k, len);
    match status {
        "outside" => {
            let mm = row["sizes"][0]["model_mm"].as_f64().map(len).unwrap_or_default();
            ui_kit::text(ui, &tr!("ui.print_rows.outside", model = &mm, print = &print), ui_kit::Text::Report("print_rows_outside", true));
            let anyway = ui_kit::icon_label_action(ui, tr!("ui.print_rows.accept_anyway"), Some("finish"), true, false);
            if tip(anyway, tr!("ui.print_rows.accept_anyway_tip")).clicked() {
                ask = Some(accept(key, None, true, typed));
            }
        }
        "several" => {
            let (fits, outside) = sizes_of(row, len);
            if !fits.is_empty() {
                // One size, but on more than one thing: the check takes it, "Accept the N" doesn't.
                let line = match fits[..] {
                    _ if row["confirmed"] == true => tr!("ui.print_rows.told_together").to_string(),
                    [(_, mm)] => tr!("ui.print_rows.says_same_size", size = &len(mm)).to_string(),
                    _ => tr!("ui.print_rows.pick").to_string(),
                };
                ui_kit::text(ui, &line, ui_kit::Text::Note("print_rows_pick"));
                ui.horizontal_wrapped(|ui| {
                    for (k, mm) in &fits {
                        let button = tip(ui_kit::button(ui, len(*mm), ui_kit::Button::Enabled(true)), tr!("ui.print_rows.use_tip"));
                        if button.hovered() {
                            out.hovered = size(*k);
                        }
                        if button.clicked() {
                            ask = Some(accept(key, Some(*k), false, typed));
                        }
                    }
                });
            }
            if !outside.is_empty() {
                let shown = card.outside_shown == Some(key) || fits.is_empty();
                let label = tr!("ui.print_rows.outside_sizes", count = &outside.len().to_string());
                if !fits.is_empty() && ui_kit::button(ui, label, ui_kit::Button::Small).clicked() {
                    card.outside_shown = if shown { None } else { Some(key) };
                }
                if shown {
                    ui_kit::text(ui, &tr!("ui.print_rows.outside_pick", print = &print), ui_kit::Text::Report("print_rows_outside", true));
                    ui.horizontal_wrapped(|ui| {
                        for (k, mm) in &outside {
                            let label = tr!("ui.print_rows.use_anyway", size = &len(*mm));
                            let button = tip(ui_kit::button(ui, label, ui_kit::Button::Enabled(true)), tr!("ui.print_rows.accept_anyway_tip"));
                            if button.hovered() {
                                out.hovered = size(*k);
                            }
                            if button.clicked() {
                                ask = Some(accept(key, Some(*k), true, typed));
                            }
                        }
                    });
                }
            }
        }
        // Accept always goes through (George): a row with no tolerance, or one that can't be a
        // dimension yet, is kept as its note, OK'd, and the status line says so.
        _ => {
            let (label, hover) = accept_words(row, typed.is_some());
            if tip(ui_kit::icon_label_action(ui, label, Some("finish"), true, true), hover).clicked() {
                ask = Some(accept(key, None, false, typed));
            }
        }
    }
    ask
}

/// A scanned row's piece of the picture, or why there is none.
fn scan_picture(app: &SolveApp, ui: &mut egui::Ui, card: &mut Card, print: &Value, row: &Value, plane: u64, out: &mut Drawn) {
    if row["crop"].is_null() {
        let why = row["no_crop"].as_str().unwrap_or_default();
        ui_kit::text(ui, &tr!("ui.print_rows.no_picture", why = why), ui_kit::Text::Note("print_rows_no_picture"));
        return;
    }
    let pdf = PDFS.with(|c| c.borrow().get(&(app.session.document_id.clone(), plane)).cloned());
    let sha = print["sha256"].as_str().unwrap_or_default();
    let picture = row_picture(ui.ctx(), &mut card.pages, &mut card.pictures, plane, sha, pdf.as_deref(), row);
    let failed = matches!(picture, Some(Err(_)));
    match picture {
        Some(Ok(texture)) => {
            let image = egui::Image::new(&texture).max_size(egui::vec2(ui.available_width(), PICTURE_HEIGHT)).shrink_to_fit();
            tip(ui.add(image), tr!("ui.print_rows.scan_picture_tip"));
        }
        Some(Err(why)) => {
            ui_kit::text(ui, &tr!("ui.print_rows.no_picture", why = &why), ui_kit::Text::Note("print_rows_no_picture"));
        }
        None => {}
    }
    // The PDF not known (or not the one read): ask where it is.
    if pdf.is_none() || failed {
        let show = ui_kit::icon_label_action(ui, tr!("ui.print_rows.show_print"), Some("drawing_print"), true, false);
        if tip(show, tr!("ui.print_rows.show_print_tip")).clicked() {
            out.ask = Some(Ask::ShowPrint { plane });
        }
    }
}
