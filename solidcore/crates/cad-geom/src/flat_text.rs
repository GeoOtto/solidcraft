//! Text lying on a plane as it is seen on a screen (x right, y down): which way it reads, where
//! its box and its points land, and the numbered tags that stand before a column of such boxes.
//! Plain numbers in, points out; the application makes the choices (sizes, gaps, what is drawn).
//!
//! A box is given as its reader sees it: bottom left, bottom right, top right, top left.

use cad_values::Vec2;

use crate::vec_geom::Vec2Geom as _;

/// Runs of text steeper than this part of their length read as straight up.
const STEEP: f64 = 1e-3;

/// The sine of the least slant a tag steps farther out for; flatter text can't be read anyway.
const LEAST_SLANT: f64 = 0.3;

/// The unit vector along `v`, or none of it when `v` has no length.
fn along(v: Vec2) -> Vec2 {
    v.normalized().unwrap_or(Vec2::ZERO)
}

/// Which way text lying flat reads, from the screen steps of its `right` and `down`: turned to
/// face the reader when seen from behind, and never upside down (text running straight up or down
/// the screen reads upward).
pub fn readable(right: Vec2, down: Vec2) -> (Vec2, Vec2) {
    let mirrored = right.x * down.y - right.y * down.x < 0.0;
    let right = if mirrored { right * -1.0 } else { right };
    let steep = right.x.abs() < STEEP * right.length();
    if (steep && right.y > 0.0) || (!steep && right.x < 0.0) {
        (right * -1.0, down * -1.0)
    } else {
        (right, down)
    }
}

/// Where a point `p` of a text, from its middle, lands: `right` and `down` are the screen steps
/// of one unit each way.
pub fn laid(centre: Vec2, right: Vec2, down: Vec2, p: Vec2) -> Vec2 {
    centre + right * p.x + down * p.y
}

/// The unit steps along a box's text and down its lines.
pub fn box_steps([_, _, end, start]: [Vec2; 4], below: Vec2) -> (Vec2, Vec2) {
    (along(end - start), along(below - start))
}

/// Where the middle of a text `size` big goes to stand under the box `q`, `gap` below its last
/// line and starting where the box's own text starts; `right` and `down` are the screen steps of
/// one unit of that text.
pub fn under_box(q: [Vec2; 4], size: Vec2, right: Vec2, down: Vec2, gap: f64) -> Vec2 {
    q[0] + right * (size.x * 0.5) + down * (size.y * 0.5 + gap)
}

/// The box `q` let down by `foot` for what stands under it, with `room` more on every side.
pub fn padded([a, b, end, start]: [Vec2; 4], foot: f64, room: f64) -> [Vec2; 4] {
    let (right, down) = box_steps([a, b, end, start], a);
    let (r, d) = (right * room, down * room);
    let foot = down * foot;
    [
        a + foot + d - r,
        b + foot + d + r,
        end + r - d,
        start - r - d,
    ]
}

/// The box `q` with room for what is written in it: `reach` along its text, about its middle, when
/// that is longer than the box, and `foot` more past the side a step `down` goes toward.
pub fn grown(q: [Vec2; 4], reach: f64, down: Vec2, foot: f64) -> [Vec2; 4] {
    let (right, own_down) = box_steps(q, q[0]);
    let more = right * ((reach - (q[2] - q[3]).length()) * 0.5).max(0.0);
    let foot = along(down) * foot;
    let (below, above) = if down.dot(own_down) > 0.0 {
        (foot, Vec2::ZERO)
    } else {
        (Vec2::ZERO, foot)
    };
    let [a, b, end, start] = q;
    [
        a + below - more,
        b + below + more,
        end + above + more,
        start + above - more,
    ]
}

/// How big the round tags before callouts are, and the room they keep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TagSizes {
    /// The largest radius; one before a low callout is smaller.
    pub radius: f64,
    /// Room between a tag and its callout.
    pub gap: f64,
    /// Room between two tags stepped apart.
    pub apart: f64,
}

/// Where each callout's tag goes, and its radius: before the callout's text, halfway down it,
/// stepped up past another tag already there.
pub fn tags_before(callouts: &[[Vec2; 4]], sizes: TagSizes) -> Vec<(Vec2, f64)> {
    let mut places: Vec<(Vec2, f64)> = Vec::with_capacity(callouts.len());
    for [foot, _, end, start] in callouts {
        let side = *foot - *start;
        let radius = sizes.radius.min(side.length() * 0.6 + 3.0);
        // Text seen at a slant leans over the place before it: its side is cleared, not its middle.
        let run = along(*end - *start);
        let slant = run.cross(along(side)).abs().max(LEAST_SLANT);
        let mut at = *start + side * 0.5 - run * ((radius + sizes.gap) / slant);
        for _ in 0..=places.len() {
            let Some((other, r)) = places.iter().find(|(o, r)| (*o - at).length() < radius + r)
            else {
                break;
            };
            at.y = other.y - radius - r - sizes.apart;
        }
        places.push((at, radius));
    }
    places
}

/// Whether a level box round `at`, `half` its size each way, is clear of every one in `taken`
/// (their middles and half sizes).
pub fn clear_of(taken: &[(Vec2, Vec2)], at: Vec2, half: Vec2) -> bool {
    taken
        .iter()
        .all(|(t, h)| (t.x - at.x).abs() >= h.x + half.x || (t.y - at.y).abs() >= h.y + half.y)
}

/// The parts of the line from `a` to `b` outside the box `q`, in order: all of it where the two do
/// not meet, none where it lies inside.
pub fn outside_box([a, b]: [Vec2; 2], q: [Vec2; 4]) -> Vec<[Vec2; 2]> {
    let round = (q[1] - q[0]).cross(q[2] - q[0]).signum();
    let (mut from, mut to) = (0.0_f64, 1.0_f64);
    for (p, next) in q.into_iter().zip([q[1], q[2], q[3], q[0]]) {
        // How far in from this side each end is.
        let side = next - p;
        let (start, end) = (side.cross(a - p) * round, side.cross(b - p) * round);
        if start < 0.0 && end < 0.0 {
            return vec![[a, b]];
        }
        if (start < 0.0) != (end < 0.0) {
            let t = start / (start - end);
            if start < 0.0 {
                from = from.max(t);
            } else {
                to = to.min(t);
            }
        }
    }
    if from >= to {
        return vec![[a, b]];
    }
    let at = |t: f64| a + (b - a) * t;
    [(0.0, from), (to, 1.0)]
        .into_iter()
        .filter(|(s, e)| e > s)
        .map(|(s, e)| [at(s), at(e)])
        .collect()
}

/// `by` as steps along and across the direction `dir`.
pub fn along_and_across(by: Vec2, dir: Vec2) -> Vec2 {
    Vec2::new(by.dot(dir), by.dot(dir.perp()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(x: f64, y: f64) -> Vec2 {
        Vec2::new(x, y)
    }

    #[test]
    fn flat_text_never_reads_mirrored_or_upside_down() {
        for (r, d) in [
            (v(1.0, 0.0), v(0.0, 1.0)),
            (v(-1.0, 0.0), v(0.0, 1.0)),
            (v(-0.8, 0.3), v(-0.2, -0.9)),
            (v(0.0, 1.0), v(-1.0, 0.0)),
            (v(0.4, -0.7), v(-0.5, -0.3)),
        ] {
            let (right, down) = readable(r, d);
            assert!(
                right.x * down.y - right.y * down.x > 0.0,
                "{r:?} {d:?} reads mirrored"
            );
            assert!(
                right.x > 0.0 || (right.x == 0.0 && right.y < 0.0),
                "{r:?} {d:?} reads upside down: {right:?}"
            );
        }
    }

    #[test]
    fn a_tag_before_leaning_text_keeps_its_room_to_the_boxs_own_side() {
        // Lines run along x, and lean half way over: the side is at 45 degrees to the text.
        let q = [
            v(80.0, 120.0),
            v(140.0, 120.0),
            v(160.0, 100.0),
            v(100.0, 100.0),
        ];
        let sizes = TagSizes {
            radius: 9.0,
            gap: 2.0,
            apart: 1.0,
        };
        let (at, radius) = tags_before(&[q], sizes)[0];
        assert_eq!((at.y, radius), (110.0, 9.0));
        // From the side's line, x + y = 200, the ring's middle is its radius and the gap away.
        let off = (200.0 - at.x - at.y) / 2.0_f64.sqrt();
        assert!((off - 11.0).abs() < 1e-9, "{at:?}");
    }

    #[test]
    fn a_line_is_left_out_where_it_runs_through_a_box() {
        let q = [v(0.0, 10.0), v(40.0, 10.0), v(40.0, 0.0), v(0.0, 0.0)];
        let through = outside_box([v(-10.0, 5.0), v(60.0, 5.0)], q);
        assert_eq!(
            through,
            [[v(-10.0, 5.0), v(0.0, 5.0)], [v(40.0, 5.0), v(60.0, 5.0)]]
        );
        // Either way round.
        let [a, b, c, d] = q;
        assert_eq!(
            outside_box([v(-10.0, 5.0), v(60.0, 5.0)], [d, c, b, a]),
            through
        );
        let beside = [v(-10.0, 12.0), v(60.0, 12.0)];
        assert_eq!(outside_box(beside, q), [beside]);
        // Past a corner: level with the box, never in it.
        let past = [v(-8.0, 4.0), v(4.0, -8.0)];
        assert_eq!(outside_box(past, q), [past]);
        assert_eq!(
            outside_box([v(5.0, 5.0), v(10.0, 5.0)], q),
            Vec::<[Vec2; 2]>::new()
        );
    }

    #[test]
    fn a_box_grows_to_its_words_either_way_up() {
        let q = [v(0.0, 10.0), v(40.0, 10.0), v(40.0, 0.0), v(0.0, 0.0)];
        let down = grown(q, 50.0, v(0.0, 3.0), 6.0);
        assert_eq!(
            down,
            [v(-5.0, 16.0), v(45.0, 16.0), v(45.0, 0.0), v(-5.0, 0.0)]
        );
        // Words turned to read upright have their foot over the box's own top; short ones leave it.
        let up = grown(q, 30.0, v(0.0, -3.0), 6.0);
        assert_eq!(
            up,
            [v(0.0, 10.0), v(40.0, 10.0), v(40.0, -6.0), v(0.0, -6.0)]
        );
    }

    #[test]
    fn a_box_grows_down_its_own_lines() {
        // Text 40 long and 10 high, level: 6 more under it and 2 all round.
        let q = [v(0.0, 10.0), v(40.0, 10.0), v(40.0, 0.0), v(0.0, 0.0)];
        assert_eq!(
            padded(q, 6.0, 2.0),
            [v(-2.0, 18.0), v(42.0, 18.0), v(42.0, -2.0), v(-2.0, -2.0)]
        );
        // A text 20 by 8 under it starts where it starts, its middle 1 + 4 down.
        assert_eq!(
            under_box(q, v(20.0, 8.0), v(1.0, 0.0), v(0.0, 1.0), 1.0),
            v(10.0, 15.0)
        );
    }

    #[test]
    fn tags_stand_before_their_callouts_and_clear_of_each_other() {
        let sizes = TagSizes {
            radius: 9.0,
            gap: 2.0,
            apart: 1.0,
        };
        let q = [
            v(100.0, 60.0),
            v(150.0, 60.0),
            v(150.0, 40.0),
            v(100.0, 40.0),
        ];
        let tags = tags_before(&[q, q, q], sizes);
        assert_eq!(tags[0], (v(89.0, 50.0), 9.0));
        assert_eq!(tags[1], (v(89.0, 31.0), 9.0));
        assert_eq!(tags[2], (v(89.0, 12.0), 9.0));
        // A callout with no length still has a place.
        assert!(tags_before(&[[v(5.0, 5.0); 4]], sizes)[0].0.x.is_finite());
    }

    #[test]
    fn boxes_side_by_side_are_clear_and_ones_over_each_other_are_not() {
        let taken = [(v(0.0, 0.0), v(5.0, 2.0))];
        assert!(clear_of(&taken, v(10.0, 0.0), v(5.0, 2.0)));
        assert!(clear_of(&taken, v(0.0, 4.0), v(5.0, 2.0)));
        assert!(!clear_of(&taken, v(9.0, 3.0), v(5.0, 2.0)));
        assert_eq!(along_and_across(v(0.0, 3.0), v(0.0, 1.0)), v(3.0, 0.0));
    }
}
