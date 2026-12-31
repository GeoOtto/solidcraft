//! The warnings pop-up: how lines fold, what the panel keeps, and Esc.

use super::*;
use solidcraft_kernel::api::Vec3;

fn corner(degrees: f64, x: f64) -> ShownFinding {
    ShownFinding {
        at: Vec3::new(x, 0.0, 0.0),
        kind: FindingKind::CornerEngagement { angle: degrees * (std::f64::consts::PI / 180.0), area: 1.0, bound_area: 0.5, limit: None },
    }
}

fn uncut(edit: &str, mm: f64) -> ShownFinding {
    ShownFinding { at: Vec3::new(1.0, 2.0, 3.0), kind: FindingKind::EditLeftUncut { edit: edit.into(), length: mm } }
}

/// The words shown in one frame of `add`, as assistive technology reads them.
fn words(ctx: &egui::Context, mut add: impl FnMut(&mut egui::Ui)) -> Vec<String> {
    ctx.enable_accesskit();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| add(ui));
    out.textures_delta.clear();
    let Some(update) = out.platform_output.accesskit_update else { return Vec::new() };
    update.nodes.iter().filter_map(|(_, n)| n.value().or(n.label()).map(str::to_string)).collect()
}

#[test]
fn georges_list_of_twenty_three_folds_to_a_few_lines_the_worst_first() {
    crate::i18n::install();
    // His screen of 2026-12-23: ten corners of 69°, others up to 113°, two edits, a fixture.
    let mut found: Vec<ShownFinding> = (0..10).map(|i| corner(69.0, f64::from(i))).collect();
    found.extend([94.0, 113.0, 101.0].map(|a| corner(a, a)));
    found.extend([uncut("edit-40", 1012.74), uncut("edit-41", 1012.74)]);
    found.push(ShownFinding {
        at: Vec3::new(0.0, 0.0, 0.0),
        kind: FindingKind::FixtureUnchecked { fixture: "vise".into(), reason: "no model".into() },
    });
    assert_eq!(finding_counts(&found), Counts { red: 1, other: 13, quiet: 2 });
    let not_made = ShownFinding { at: Vec3::new(0.0, 0.0, 0.0), kind: FindingKind::NotMade { why: "nothing to cut".into(), lengths: Vec::new() } };
    assert_eq!(finding_lines(&[not_made], "in")[0].at, None, "a toolpath that was not made has no place to show");
    let groups = fold(finding_lines(&found, "in"));
    assert_eq!(groups.iter().map(|g| g.lines.len()).collect::<Vec<_>>(), [1, 13, 2], "{groups:?}");
    assert!(groups[0].lines[0].red && groups[0].lines[0].at.is_none(), "the real problem first, with no place to show: {groups:?}");
    assert!(!groups[1].lines[0].red && !groups[2].lines[0].red, "corners and hand edits are not red");
    let worst = &groups[1].lines[0];
    assert!(worst.text.contains("113") && worst.at == Some([113.0, 0.0, 0.0]), "{worst:?}");
    assert!(head_text(&groups[1]).ends_with("(and 12 more like it)"), "{}", head_text(&groups[1]));
    // Listed, its own words stand only on the first row under it.
    assert_eq!((title(&groups[1], false), title(&groups[1], true).as_str()), (head_text(&groups[1]), "13 like this:"));
    // Shop words in inches: no internal name, no millimetres.
    let edit = &groups[2].lines[0].text;
    assert!(edit.contains("39.8717 in") && !edit.contains("edit-4") && !edit.contains("mm"), "{edit}");
}

#[test]
fn lines_fold_only_when_they_say_the_same() {
    let line = |t: &str, red| Line::words(t, red);
    let groups = fold(vec![line("Move 5 at X-.5", false), line("Move 12 at X1.25", false), line("Move 5 at Y1", false), line("Move 7 at X2", true)]);
    let kinds: Vec<(usize, bool)> = groups.iter().map(|g| (g.lines.len(), g.lines[0].red)).collect();
    assert_eq!(kinds, [(1, true), (2, false), (1, false)], "a red line never folds into the others: {groups:?}");
    assert!(fold(Vec::new()).is_empty());
    // Words that end in a dot or hold odd characters keep them.
    assert_eq!(fold_key(&line("é 3. -", false)), "é #. -");
}

#[test]
fn the_panels_line_counts_problems_in_red_and_warnings_apart() {
    crate::i18n::install();
    let of = |red, other| summary(Counts { red, other, quiet: 3 });
    assert_eq!(of(0, 0), None, "what is normal for a toolpath has no line");
    assert_eq!(of(0, 2), Some((tr!("ui.cam.findings_count", count = "2").to_string(), false)));
    assert_eq!(of(1, 0), Some((tr!("ui.cam.warnings.problems", count = "1").to_string(), true)));
    assert_eq!(of(1, 1), Some((tr!("ui.cam.warnings.problems_and_warnings", problems = "1", warnings = "1").to_string(), true)));
}

#[test]
fn a_places_line_shows_it_and_a_folded_one_opens() {
    crate::i18n::install();
    let ctx = egui::Context::default();
    let groups = fold(finding_lines(&[corner(69.0, 1.0), corner(94.0, 2.0), corner(80.0, 3.0)], "in"));
    let mut open = BTreeSet::new();
    let shown = |open: &mut BTreeSet<String>| {
        words(&ctx, |ui| {
            group_rows(ui, 0, &groups[0], open, &mut Clicked { mark: None, reveal: false });
        })
    };
    let folded = shown(&mut open);
    assert!(folded.iter().any(|w| w.contains("94")) && !folded.iter().any(|w| w.contains("69")), "{folded:?}");
    open.insert(groups[0].key.clone());
    let all = shown(&mut open);
    assert!(["94", "80", "69"].iter().all(|a| all.iter().any(|w| w.contains(a))), "{all:?}");
}

/// What is normal for a toolpath: a roughing's holes still to drill, and stock beside a vise.
fn normal() -> [ShownFinding; 2] {
    [
        ("9 holes not drilled yet were passed over (the widest {})", vec![16.05]),
        ("vise keeps the tool off some of the stock, which is left there from height {} to {}", vec![0.0, -20.0]),
    ]
    .map(|(text, lengths)| ShownFinding { at: Vec3::new(1.0, 2.0, 3.0), kind: FindingKind::note(text, &lengths) })
}

#[test]
fn what_is_normal_is_in_no_count_and_gray_under_details() {
    crate::i18n::install();
    let mut found = normal().to_vec();
    assert_eq!(finding_counts(&found), Counts { red: 0, other: 0, quiet: 2 });
    assert_eq!(summary(finding_counts(&found)), None, "a toolpath with nothing else says nothing");
    found.push(corner(94.0, 1.0));
    let lines = finding_lines(&found, "in");
    assert_eq!(Counts::of_lines(&lines), Counts { red: 0, other: 1, quiet: 2 }, "the same count from the lines as from the findings");
    let quiet: Vec<Line> = lines.into_iter().filter(|l| l.quiet).collect();
    assert!(quiet.iter().all(|l| l.tone() == ui_kit::StatusTone::Dim && l.at.is_some()), "gray, and each can still be shown: {quiet:?}");

    let ctx = egui::Context::default();
    let mut open = BTreeSet::new();
    let shown = |first_open: bool, open: &mut BTreeSet<String>| {
        words(&ctx, |ui| {
            details(ui, 0, quiet.clone(), first_open, open);
        })
    };
    let says = |all: &[String], what: &str| all.iter().any(|w| w.contains(what));
    let closed = shown(false, &mut open);
    assert!(says(&closed, "Details: 2") && !says(&closed, "9 holes"), "under a warning it is one line: {closed:?}");
    let alone = shown(true, &mut open);
    assert!(says(&alone, "Details: 2") && says(&alone, "9 holes") && says(&alone, "vise keeps"), "alone it is open: {alone:?}");
    open.insert(DETAILS.to_string());
    assert!(says(&shown(false, &mut open), "9 holes"), "a click opens it");
}

#[test]
fn a_forms_list_opens_beside_it() {
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1500.0, 900.0));
    let form = |x: f32| egui::Rect::from_min_size(egui::pos2(x, 100.0), egui::vec2(400.0, 700.0));
    let (pivot, at) = beside(form(1050.0), window);
    assert!(pivot == egui::Align2::RIGHT_TOP && at.x < 1050.0, "{pivot:?} {at:?}");
    let (pivot, at) = beside(form(10.0), window);
    assert!(pivot == egui::Align2::LEFT_TOP && at.x > 410.0, "{pivot:?} {at:?}");
}

/// Where a list was before does not matter: a form's list never opens over that form.
#[test]
fn a_forms_list_stays_off_the_form_wherever_a_list_was_before() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    crate::manufacture_window::open(&mut h.app);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1500.0, 1000.0));
    for x in [1090.0, 10.0, 1090.0, 1240.0] {
        let form = egui::Rect::from_min_max(egui::pos2(x, 160.0), egui::pos2(if x > 100.0 { 1490.0 } else { 410.0 }, 900.0));
        let frame = |app: &mut SolveApp| {
            let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                offer_draft(ui.ctx(), "Pocket 1", Arc::new(finding_lines(&[corner(94.0, 1.0)], "in")), form);
                show(app, ui.ctx());
            });
            out.textures_delta.clear();
        };
        frame(&mut h.app);
        open(&h.app, &ctx, Of::Draft);
        for _ in 0..4 {
            frame(&mut h.app);
        }
        let card = ctx.data(|d| d.get_temp::<Popup>(popup_id())).expect("the list is open").card;
        let at = ctx.memory(|m| m.area_rect(card)).expect("its card");
        assert!(at.width() > 100.0 && !at.intersects(form), "{at:?} over {form:?}");
        close(&ctx);
    }
}

#[test]
fn the_list_opens_over_a_form_not_saved_yet_and_esc_closes_only_the_list() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    crate::manufacture_window::open(&mut h.app);
    let ctx = egui::Context::default();
    let esc = egui::Event::Key { key: egui::Key::Escape, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
    let frame = |app: &mut SolveApp, events: Vec<egui::Event>, offered: bool| {
        let mut left = false;
        let mut out = ctx.run_ui(egui::RawInput { events, ..Default::default() }, |ui| {
            if offered {
                offer_draft(ui.ctx(), "Pocket 1", Arc::new(finding_lines(&[corner(94.0, 1.0)], "in")), egui::Rect::ZERO);
            }
            show(app, ui.ctx());
            left = ui.input(|i| i.key_pressed(egui::Key::Escape));
        });
        out.textures_delta.clear();
        left
    };
    open(&h.app, &ctx, Of::Draft);
    frame(&mut h.app, Vec::new(), true);
    assert_eq!(opened(&ctx), Some(Of::Draft));
    assert!(!frame(&mut h.app, vec![esc.clone()], true), "the form under it does not see that Esc");
    assert_eq!(opened(&ctx), None);
    assert!(frame(&mut h.app, vec![esc], true), "with no list open, Esc is the form's again");
    // The form closed: its list goes too.
    open(&h.app, &ctx, Of::Draft);
    frame(&mut h.app, Vec::new(), true);
    for _ in 0..4 {
        frame(&mut h.app, Vec::new(), false);
    }
    assert_eq!(opened(&ctx), None);
    // An operation that is gone has no list.
    open(&h.app, &ctx, Of::Operation("gone".into()));
    frame(&mut h.app, Vec::new(), false);
    assert_eq!(opened(&ctx), None);
}

/// A mark clicked in the view: the list opens with that one of the many under its line unfolded, lit
/// and scrolled to, not only the line that stands for them all.
#[test]
fn a_clicked_mark_opens_the_list_at_its_own_line() {
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    crate::manufacture_window::open(&mut h.app);
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1500.0, 1000.0));
    let corners: Vec<_> = (0..60).map(|i| corner(90.0 + f64::from(i), f64::from(i))).collect();
    let lines = Arc::new(finding_lines(&corners, "in"));
    let form = egui::Rect::from_min_max(egui::pos2(1090.0, 160.0), egui::pos2(1490.0, 900.0));
    let frame = |app: &mut SolveApp| {
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
            offer_draft(ui.ctx(), "Pocket 1", lines.clone(), form);
            show(app, ui.ctx());
        });
        out.textures_delta.clear();
    };
    frame(&mut h.app);
    // The least of them, so the last in the list.
    open_at(&h.app, &ctx, Of::Draft, [0.0, 0.0, 0.0]);
    for _ in 0..40 {
        frame(&mut h.app);
    }
    let popup = ctx.data(|d| d.get_temp::<Popup>(popup_id())).expect("the list is open");
    assert_eq!((popup.open.len(), popup.reveal, popup.spot), (1, 0, Some([0.0; 3])));
    let card = ctx.memory(|m| m.area_rect(popup.card)).expect("its card");
    let lit = solidcraft_ui_registry::rect_of("cam:warnings-shown").expect("a line stands out");
    assert!(card.contains_rect(lit), "{lit:?} in {card:?}");

    // The next mark clicked keeps what is unfolded; a line that names no place stands out as well.
    open_at(&h.app, &ctx, Of::Draft, [59.0, 0.0, 0.0]);
    frame(&mut h.app);
    let popup = ctx.data(|d| d.get_temp::<Popup>(popup_id())).expect("the list is open");
    assert_eq!((popup.open.len(), popup.spot), (1, Some([59.0, 0.0, 0.0])));
    let at = |of: Of, x: f64| shows(&ctx, &of, [x, 0.0, 0.0]);
    assert_eq!((at(Of::Draft, 59.0), at(Of::Draft, 0.0), at(Of::Setup("s".into()), 59.0)), (true, false, false));
    let whole = finding_lines(&[ShownFinding { at: Vec3::new(1.0, 2.0, 3.0), kind: FindingKind::Other }], "in");
    assert_eq!((whole[0].at, whole[0].mark), (None, Some([1.0, 2.0, 3.0])));
}

#[test]
fn what_several_toolpaths_say_in_the_same_words_is_one_line_naming_them() {
    let at = |text: &str, at| Line { at, ..Line::words(text, true) };
    let said = vec![
        ("Pocket 1".to_string(), at("The vise was not read", Some([1.0; 3]))),
        ("Pocket 1".to_string(), at("The first pass is 0.2 deep", Some([2.0; 3]))),
        ("Pocket 2".to_string(), at("The vise was not read", Some([3.0; 3]))),
        ("Pocket 2".to_string(), at("The first pass is 0.3 deep", Some([4.0; 3]))),
    ];
    let lines = once_for_all(said);
    let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, ["Pocket 1, Pocket 2: The vise was not read", "Pocket 1: The first pass is 0.2 deep", "Pocket 2: The first pass is 0.3 deep"]);
    assert_eq!((lines[0].at, lines[1].at), (None, Some([2.0; 3])));
    assert!(lines.iter().all(|l| l.red));
}
