use super::*;

const INCH: f64 = 25.4;
const SFM: f64 = 0.3048; // m/min per surface foot per minute

fn close(a: Option<f64>, b: f64) -> bool {
    a.is_some_and(|a| (a - b).abs() <= 1e-6 * b.abs().max(1.0))
}

// A 1/2 inch 3 flute end mill.
const D: f64 = 12.7;

#[test]
fn surface_speed_and_rpm_follow_each_other_by_the_diameter() {
    // 500 SFM on a 1/2 inch tool is 3819.7 rpm.
    let v = relink(Linked { surface_speed: Some(500.0 * SFM), ..Linked::default() }, Edited::SurfaceSpeed, D, 3);
    assert!(close(v.rpm, 500.0 * 12.0 / (PI * 0.5)), "{v:?}");
    let back = relink(Linked { rpm: v.rpm, ..Linked::default() }, Edited::Rpm, D, 3);
    assert!(close(back.surface_speed, 500.0 * SFM), "{back:?}");
}

#[test]
fn a_feed_typed_any_way_sets_the_other_two() {
    let start = Linked { rpm: Some(4000.0), ..Linked::default() };
    // .003 IPT x 3 flutes x 4000 rpm = 36 IPM, .009 IPR.
    let t = relink(Linked { feed_per_tooth: Some(0.003 * INCH), ..start }, Edited::FeedPerTooth, D, 3);
    assert!(close(t.feed, 36.0 * INCH) && close(t.feed_per_rev, 0.009 * INCH), "{t:?}");
    let f = relink(Linked { feed: Some(36.0 * INCH), ..start }, Edited::Feed, D, 3);
    assert!(close(f.feed_per_tooth, 0.003 * INCH) && close(f.feed_per_rev, 0.009 * INCH), "{f:?}");
    let r = relink(Linked { feed_per_rev: Some(0.009 * INCH), ..start }, Edited::FeedPerRev, D, 3);
    assert!(close(r.feed, 36.0 * INCH) && close(r.feed_per_tooth, 0.003 * INCH), "{r:?}");
}

#[test]
fn a_speed_change_keeps_the_chip_load_and_the_feed_follows() {
    let v = relink(Linked { rpm: Some(4000.0), feed_per_tooth: Some(0.003 * INCH), ..Linked::default() }, Edited::FeedPerTooth, D, 3);
    let faster = relink(Linked { rpm: Some(8000.0), ..v }, Edited::Rpm, D, 3);
    assert!(close(faster.feed, 72.0 * INCH) && close(faster.feed_per_tooth, 0.003 * INCH), "{faster:?}");
    let by_sfm = relink(Linked { surface_speed: v.surface_speed.map(|s| s * 2.0), ..v }, Edited::SurfaceSpeed, D, 3);
    assert!(close(by_sfm.rpm, 8000.0) && close(by_sfm.feed, 72.0 * INCH), "{by_sfm:?}");
}

#[test]
fn a_drill_with_no_flutes_given_still_links_per_rev() {
    // .004 IPR at 2000 rpm = 8 IPM; per tooth can't be worked out without flutes.
    let v = relink(Linked { rpm: Some(2000.0), feed_per_rev: Some(0.004 * INCH), ..Linked::default() }, Edited::FeedPerRev, 6.35, 0);
    assert!(close(v.feed, 8.0 * INCH) && v.feed_per_tooth.is_none(), "{v:?}");
}

#[test]
fn missing_or_bad_values_work_nothing_out_and_never_panic() {
    for bad in [None, Some(f64::NAN), Some(-1.0), Some(f64::INFINITY)] {
        let v = relink(Linked { rpm: bad, feed: Some(100.0), ..Linked::default() }, Edited::Rpm, D, 3);
        assert!(v.surface_speed.is_none() && v.feed_per_rev.is_none(), "{bad:?} {v:?}");
        let v = relink(Linked { rpm: Some(1000.0), surface_speed: bad, ..Linked::default() }, Edited::SurfaceSpeed, D, 3);
        assert!(v.rpm.is_none(), "{bad:?} {v:?}");
    }
    let v = relink(Linked { rpm: Some(1000.0), ..Linked::default() }, Edited::Rpm, 0.0, 3);
    assert!(v.surface_speed.is_none());
    let v = relink(Linked { rpm: Some(0.0), feed: Some(100.0), ..Linked::default() }, Edited::Feed, D, 3);
    assert!(v.feed_per_rev.is_none(), "{v:?}");
}

#[test]
fn stored_rpm_and_feed_open_with_their_loads() {
    let v = from_stored(Some(4000.0), Some(36.0 * INCH), D, 3);
    assert!(close(v.feed_per_tooth, 0.003 * INCH) && close(v.surface_speed, 4000.0 * PI * D / 1000.0), "{v:?}");
}

#[test]
fn drills_and_taps_feed_per_rev_and_mills_per_tooth() {
    use solidcraft_cam_model::ToolKind as K;
    assert!(per_rev_kind(K::Drill) && per_rev_kind(K::Tap) && per_rev_kind(K::Reamer));
    assert!(!per_rev_kind(K::FlatEndMill) && !per_rev_kind(K::BallEndMill) && !per_rev_kind(K::ChamferMill));
}
