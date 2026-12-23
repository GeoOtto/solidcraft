//! Going from one pass to the next: how fast a link runs over what is already clear, and how long
//! a move takes.
//!
//! A sideways move that stays down goes at a feed, never at a rapid: most Haas controls run each
//! axis of a rapid at its own full speed (setting 335 off), so the tool goes at 45 degrees first
//! and then along one axis, not along the line that was checked (Verify Vera, 2026-12-23).

use solidcraft_math::prelude::*;

/// The rapid rate a lift is timed at against a link (mm/min): 1000 in/min, at or under every
/// machine in the shop.
pub const LIFT_RAPID: f64 = 25_400.0;

/// How many times the cutting feed a link over cut floor runs (George 2026-12-22, beside Fusion:
/// his links fed at the cutting feed took minutes).
pub const LINK_FEED_TIMES: f64 = 3.0;

/// The fastest link feed (mm/min): 200 in/min.
pub const LINK_FEED_MOST: f64 = 5080.0;

/// How hard an axis is taken to speed up and slow down, mm/min per min: 0.2 g, a guess on the low
/// side of a vertical mill's. Only used to choose the quicker of two ways.
const SPEED_UP: f64 = 0.2 * 9806.65 * 3600.0;

/// The feed of a link over cut floor for a cutting feed `cutting`: [`LINK_FEED_TIMES`] as fast,
/// at most [`LINK_FEED_MOST`], never slower than the cut.
pub fn link_feed(cutting: f64) -> f64 {
    (cutting * LINK_FEED_TIMES).min(LINK_FEED_MOST).max(cutting)
}

/// About how long (min) a straight move of `length` mm at `feed` takes from a stop to a stop. A
/// short lift never gets near the rapid rate.
pub fn move_time(length: f64, feed: f64) -> f64 {
    if !(length > 0.0 && feed > 0.0) {
        return 0.0;
    }
    if length < feed * feed / SPEED_UP { 2.0 * (length / SPEED_UP).sqrt() } else { length / feed + feed / SPEED_UP }
}

/// Whether crossing from `from` to `to` at `low` at the link feed is quicker than going up to
/// `high` and across at a rapid.
pub fn low_is_quicker(from: [f64; 3], to: [f64; 3], low: f64, high: f64, cutting: f64) -> bool {
    let flat = (to[0] - from[0]).det_hypot(to[1] - from[1]);
    let way = |h: f64, feed: f64| move_time(h - from[2], LIFT_RAPID) + move_time(flat, feed) + move_time(h - to[2], LIFT_RAPID);
    way(low, link_feed(cutting)) < way(high, LIFT_RAPID)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_way_across_stays_low_and_a_long_one_goes_up() {
        // Up .25 in for 1/8 in across, at 45 in/min (135 across): down is quicker; 4 in across: up.
        let at = |x: f64| [x * 25.4, 0.0, 0.0];
        assert!(low_is_quicker(at(0.0), at(0.125), 1.0, 0.25 * 25.4, 45.0 * 25.4));
        assert!(!low_is_quicker(at(0.0), at(4.0), 1.0, 0.25 * 25.4, 45.0 * 25.4));
        // Out of a pocket 3 in deep it takes a longer way across.
        assert!(low_is_quicker(at(0.0), at(1.0), 1.0, 3.0 * 25.4, 45.0 * 25.4));
    }

    #[test]
    fn a_move_takes_its_length_at_the_feed_and_the_time_to_get_there() {
        assert_eq!(move_time(0.0, 1000.0), 0.0);
        let long = move_time(10_000.0, 1000.0);
        assert!(long > 10.0 && long < 10.01, "{long}");
        // Too short to reach the rapid rate: far longer than its length at that rate.
        assert!(move_time(5.0, LIFT_RAPID) > 5.0 * 5.0 / LIFT_RAPID);
        // The two ways of timing meet where the feed is just reached.
        let d = LIFT_RAPID * LIFT_RAPID / SPEED_UP;
        assert!((move_time(d * (1.0 - 1e-9), LIFT_RAPID) - move_time(d * (1.0 + 1e-9), LIFT_RAPID)).abs() < 1e-9);
    }
}
