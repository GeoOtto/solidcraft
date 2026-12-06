use super::*;

fn inch_doc() -> Document {
    Document { units: "in".into(), ..Default::default() }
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
    sync(&doc, &mut t, &mut seen, 12.7, 3);
    assert_eq!((t.rpm.as_str(), t.feed.as_str()), ("4000", "36"));
    assert_eq!((t.surface_speed.as_str(), t.feed_per_tooth.as_str(), t.feed_per_rev.as_str()), ("523.6", "0.003", "0.009"));
}

#[test]
fn typing_any_box_fixes_the_others() {
    let doc = inch_doc();
    let mut t = texts("4000", "36");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, 12.7, 3);
    // Double the rpm: the chip load stays, the feed doubles.
    t.rpm = "8000".into();
    sync(&doc, &mut t, &mut seen, 12.7, 3);
    assert_eq!((t.feed.as_str(), t.feed_per_tooth.as_str(), t.surface_speed.as_str()), ("72", "0.003", "1047.2"));
    // Type a chip load: the feed follows.
    t.feed_per_tooth = "0.002".into();
    sync(&doc, &mut t, &mut seen, 12.7, 3);
    assert_eq!((t.feed.as_str(), t.feed_per_rev.as_str()), ("48", "0.006"));
    // Type SFM: rpm and the feed follow.
    t.surface_speed = "500".into();
    sync(&doc, &mut t, &mut seen, 12.7, 3);
    assert_eq!((t.rpm.as_str(), t.feed.as_str()), ("3820", "22.92"));
    // Type the feed: the loads follow, rpm stays.
    t.feed = "30".into();
    sync(&doc, &mut t, &mut seen, 12.7, 3);
    assert_eq!((t.rpm.as_str(), t.feed.as_str(), t.feed_per_tooth.as_str()), ("3820", "30", "0.0026"));
}

#[test]
fn a_drill_types_inch_per_rev() {
    let doc = inch_doc();
    let mut t = texts("2000", "");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, 6.35, 2);
    t.feed_per_rev = "0.004".into();
    sync(&doc, &mut t, &mut seen, 6.35, 2);
    assert_eq!((t.feed.as_str(), t.feed_per_tooth.as_str()), ("8", "0.002"));
}

#[test]
fn a_new_diameter_changes_the_sfm_and_keeps_rpm_and_feed() {
    let doc = inch_doc();
    let mut t = texts("4000", "36");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, 12.7, 3);
    sync(&doc, &mut t, &mut seen, 25.4, 3);
    assert_eq!((t.rpm.as_str(), t.feed.as_str(), t.surface_speed.as_str()), ("4000", "36", "1047.2"));
    sync(&doc, &mut t, &mut seen, 25.4, 5);
    assert_eq!(t.feed_per_tooth, "0.0018");
}

#[test]
fn blank_or_junk_text_leaves_the_others_alone_and_never_panics() {
    let doc = inch_doc();
    let mut t = texts("4000", "36");
    let mut seen = Seen::default();
    sync(&doc, &mut t, &mut seen, 12.7, 3);
    let before = t.clone();
    for junk in ["", "abc", "-5", "NaN", "inf"] {
        t.surface_speed = junk.into();
        sync(&doc, &mut t, &mut seen, 12.7, 3);
        assert_eq!((t.rpm.as_str(), t.feed.as_str()), (before.rpm.as_str(), before.feed.as_str()), "{junk}");
    }
    let mut t = FeedTexts::default();
    sync(&doc, &mut t, &mut Seen::default(), 0.0, 0);
    assert_eq!(t, FeedTexts::default());
}

#[test]
fn a_millimetre_design_shows_metric_units() {
    let doc = Document::default();
    let mut t = texts("1000", "300");
    sync(&doc, &mut t, &mut Seen::default(), 10.0, 3);
    assert_eq!((t.surface_speed.as_str(), t.feed_per_tooth.as_str()), ("31.4", "0.1"));
}
