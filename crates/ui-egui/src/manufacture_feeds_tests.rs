use super::*;

fn inch_doc() -> Document {
    Document { units: "in".into(), ..Default::default() }
}

fn tool(diameter: f64, flutes: u32) -> FeedTool {
    FeedTool { diameter, flutes, tap_pitch: None }
}

fn texts(rpm: &str, feed: &str) -> FeedTexts {
    FeedTexts { rpm: rpm.into(), feed: feed.into(), ..FeedTexts::default() }
}

#[test]
fn a_tool_opens_with_its_sfm_and_chip_load_worked_out() {
    let doc = inch_doc();
    let mut t = texts("4000", "36");
    let mut seen = Seen::default();
    // A 1/2 inch 3 flute end mill: 4000 rpm is 523.6 SFM; 36 IPM is .003 IPT, .009 IPR.
    sync(&doc, &mut t, &mut seen, tool(12.7, 3));
    assert_eq!((t.rpm.as_str(), t.feed.as_str()), ("4000", "36"));
    assert_eq!((t.surface_speed.as_str(), t.feed_per_tooth.as_str(), t.feed_per_rev.as_str()), ("523.6", "0.003", "0.009"));
}

#[test]
fn typing_any_box_fixes_the_others() {
    let doc = inch_doc();
    let mut t = texts("4000", "36");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, tool(12.7, 3));
    // Double the rpm: the chip load stays, the feed doubles.
    t.rpm = "8000".into();
    sync(&doc, &mut t, &mut seen, tool(12.7, 3));
    assert_eq!((t.feed.as_str(), t.feed_per_tooth.as_str(), t.surface_speed.as_str()), ("72", "0.003", "1047.2"));
    // Type a chip load: the feed follows.
    t.feed_per_tooth = "0.002".into();
    sync(&doc, &mut t, &mut seen, tool(12.7, 3));
    assert_eq!((t.feed.as_str(), t.feed_per_rev.as_str()), ("48", "0.006"));
    // Type SFM: rpm and the feed follow.
    t.surface_speed = "500".into();
    sync(&doc, &mut t, &mut seen, tool(12.7, 3));
    assert_eq!((t.rpm.as_str(), t.feed.as_str()), ("3820", "22.92"));
    // Type the feed: the loads follow, rpm stays.
    t.feed = "30".into();
    sync(&doc, &mut t, &mut seen, tool(12.7, 3));
    assert_eq!((t.rpm.as_str(), t.feed.as_str(), t.feed_per_tooth.as_str()), ("3820", "30", "0.00262"));
}

#[test]
fn a_drill_types_inch_per_rev() {
    let doc = inch_doc();
    let mut t = texts("2000", "");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, tool(6.35, 2));
    t.feed_per_rev = "0.004".into();
    sync(&doc, &mut t, &mut seen, tool(6.35, 2));
    assert_eq!((t.feed.as_str(), t.feed_per_tooth.as_str()), ("8", "0.002"));
}

#[test]
fn a_new_diameter_changes_the_sfm_and_keeps_rpm_and_feed() {
    let doc = inch_doc();
    let mut t = texts("4000", "36");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, tool(12.7, 3));
    sync(&doc, &mut t, &mut seen, tool(25.4, 3));
    assert_eq!((t.rpm.as_str(), t.feed.as_str(), t.surface_speed.as_str()), ("4000", "36", "1047.2"));
    sync(&doc, &mut t, &mut seen, tool(25.4, 5));
    assert_eq!(t.feed_per_tooth, "0.0018");
}

#[test]
fn blank_or_junk_text_leaves_the_others_alone_and_never_panics() {
    let doc = inch_doc();
    let mut t = texts("4000", "36");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, tool(12.7, 3));
    let before = t.clone();
    for junk in ["", "abc", "-5", "NaN", "inf"] {
        t.surface_speed = junk.into();
        sync(&doc, &mut t, &mut seen, tool(12.7, 3));
        assert_eq!((t.rpm.as_str(), t.feed.as_str()), (before.rpm.as_str(), before.feed.as_str()), "{junk}");
    }
    let mut t = FeedTexts::default();
    sync(&doc, &mut t, &mut Seen::default(), tool(0.0, 0));
    assert_eq!(t, FeedTexts::default());
}

#[test]
fn a_millimetre_design_shows_metric_units() {
    let doc = Document::default();
    let mut t = texts("1000", "300");
    sync(&doc, &mut t, &mut Seen::default(), tool(10.0, 3));
    assert_eq!((t.surface_speed.as_str(), t.feed_per_tooth.as_str()), ("31.4", "0.1"));
}

#[test]
fn a_value_that_cant_be_worked_out_never_blanks_the_saved_rpm_or_feed() {
    let doc = inch_doc();
    // No flute count: a typed chip load gives no feed, and the stored feed stays.
    let mut t = texts("4000", "36");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, tool(12.7, 0));
    assert_eq!(t.feed_per_tooth, "");
    t.feed_per_tooth = "0.002".into();
    sync(&doc, &mut t, &mut seen, tool(12.7, 0));
    assert_eq!((t.rpm.as_str(), t.feed.as_str()), ("4000", "36"));
    // No diameter: a typed SFM gives no rpm, and the stored rpm stays.
    let mut t = texts("4000", "36");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, tool(0.0, 3));
    t.surface_speed = "500".into();
    sync(&doc, &mut t, &mut seen, tool(0.0, 3));
    assert_eq!((t.rpm.as_str(), t.feed.as_str()), ("4000", "36"));
}

#[test]
fn clearing_the_per_rev_box_leaves_the_others_as_they_were() {
    let doc = inch_doc();
    let mut t = texts("2000", "8");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, tool(6.35, 2));
    t.feed_per_rev = String::new();
    sync(&doc, &mut t, &mut seen, tool(6.35, 2));
    assert_eq!((t.rpm.as_str(), t.feed.as_str(), t.feed_per_tooth.as_str(), t.feed_per_rev.as_str()), ("2000", "8", "0.002", ""));
    // Typing it again drives the feed.
    t.feed_per_rev = "0.003".into();
    sync(&doc, &mut t, &mut seen, tool(6.35, 2));
    assert_eq!(t.feed, "6");
}

#[test]
fn a_taps_feed_is_its_pitch_times_the_rpm_whatever_is_typed() {
    let doc = inch_doc();
    // A 1/4-20 tap: pitch .05 in = 1.27 mm. At 500 rpm the feed is 25 IPM.
    let tap = FeedTool { diameter: 6.35, flutes: 4, tap_pitch: Some(1.27) };
    let mut t = texts("500", "40");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, tap);
    assert_eq!((t.feed.as_str(), t.feed_per_rev.as_str()), ("25", "0.05"));
    t.rpm = "600".into();
    sync(&doc, &mut t, &mut seen, tap);
    assert_eq!(t.feed, "30");
    for (field, text) in [("feed", "99"), ("per_rev", "0.1"), ("per_tooth", "0.1")] {
        match field {
            "feed" => t.feed = text.into(),
            "per_rev" => t.feed_per_rev = text.into(),
            _ => t.feed_per_tooth = text.into(),
        }
        sync(&doc, &mut t, &mut seen, tap);
        assert_eq!((t.feed.as_str(), t.feed_per_rev.as_str()), ("30", "0.05"), "{field}");
    }
}

#[test]
fn a_small_chip_load_keeps_its_digits_through_two_speed_changes() {
    let doc = inch_doc();
    // A 1/32 two flute end mill at .00015 IPT and 20000 rpm feeds 6 IPM.
    let mut t = texts("20000", "6");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, tool(0.79375, 2));
    assert_eq!(t.feed_per_tooth, "0.00015");
    t.rpm = "24000".into();
    sync(&doc, &mut t, &mut seen, tool(0.79375, 2));
    assert_eq!(t.feed, "7.2");
    t.rpm = "30000".into();
    sync(&doc, &mut t, &mut seen, tool(0.79375, 2));
    assert_eq!((t.feed.as_str(), t.feed_per_tooth.as_str()), ("9", "0.00015"));
}

#[test]
fn opening_a_tool_or_changing_its_size_leaves_rpm_and_feed_as_stored() {
    let doc = inch_doc();
    let mut t = texts("3055.8", "27.5");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, tool(12.7, 3));
    assert_eq!((t.rpm.as_str(), t.feed.as_str()), ("3055.8", "27.5"));
    sync(&doc, &mut t, &mut seen, tool(12.7, 4));
    sync(&doc, &mut t, &mut seen, tool(10.0, 4));
    assert_eq!((t.rpm.as_str(), t.feed.as_str()), ("3055.8", "27.5"));
}

/// The unit is what tells surface speed from cutting feed: it stays read in the narrowest panel.
#[test]
fn a_narrow_tool_form_keeps_the_unit_of_every_speed_and_feed() {
    crate::i18n::install();
    let doc = inch_doc();
    for (per_rev, names) in [
        (false, [tr!("ui.cam_feeds_sfm"), tr!("ui.cam_feeds_ipm"), tr!("ui.cam_feeds_ipt")]),
        (true, [tr!("ui.cam_feeds_sfm"), tr!("ui.cam_feeds_ipm"), tr!("ui.cam_feeds_ipr")]),
    ] {
        let ctx = crate::fonts::test_context();
        let mut t = texts("12000", "123.45");
        let mut seen = Seen::default();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(234.0, 400.0));
        let mut shapes = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                crate::manufacture_label_icons::within(ui, |ui| rows(ui, &doc, &mut t, &mut seen, tool(12.7, 3), per_rev));
            });
            out.textures_delta.clear();
            shapes = out.shapes;
        }
        let mut drawn = Vec::new();
        for shape in &shapes {
            if let egui::Shape::Text(text) = &shape.shape {
                drawn.push((text.galley.job.text.clone(), text.galley.elided));
            }
        }
        for name in names {
            assert!(drawn.iter().any(|(text, elided)| text == name && !elided), "{name} is cut: {drawn:?}");
        }
        for value in [&t.rpm, &t.surface_speed, &t.feed] {
            assert!(drawn.iter().any(|(text, elided)| text == value && !elided), "{value} is cut: {drawn:?}");
        }
    }
}
