//! Where the words of a print's dimensions stand on the screen: beside the part, each with a leader
//! to what it is for, none over another and no two leaders crossed.

/// A label to stand beside the part: where its leader ends, and how big it is. Screen points, y down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Label {
    pub tip: [f64; 2],
    pub size: [f64; 2],
}

/// Least room between two labels, and between a label and the part.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub apart: f64,
    pub off: f64,
}

/// A box on the screen: its least and greatest corner.
pub type Box2 = [[f64; 2]; 2];

/// The middle of each label, in the order given: in a column left or right of `part`, on the side
/// its tip is nearer to, kept inside `view`. A column that is full gives its rest to the other;
/// what fits in neither has none, so a crowded view never piles them up.
pub fn beside(labels: &[Label], part: Box2, view: Box2, room: Room) -> Vec<Option<[f64; 2]>> {
    let middle = (part[0][0] + part[1][0]) * 0.5;
    let height = view[1][1] - view[0][1];
    let mut sides: [Vec<usize>; 2] = Default::default();
    let mut used = [0.0f64; 2];
    let sound = |l: &Label| l.tip.iter().chain(&l.size).all(|v| v.is_finite());
    for (i, l) in labels.iter().enumerate().filter(|(_, l)| sound(l)) {
        let near = usize::from(l.tip[0] > middle);
        let need = l.size[1] + room.apart;
        let Some(side) = [near, 1 - near].into_iter().find(|s| used.get(*s).is_some_and(|u| u + need <= height + room.apart)) else { continue };
        if let (Some(u), Some(column)) = (used.get_mut(side), sides.get_mut(side)) {
            *u += need;
            column.push(i);
        }
    }
    let mut out = vec![None; labels.len()];
    for (right, mut column) in sides.into_iter().enumerate().map(|(s, c)| (s == 1, c)) {
        let of = |i: usize| labels.get(i).copied().unwrap_or(Label { tip: [0.0; 2], size: [0.0; 2] });
        column.sort_by(|a, b| of(*a).tip[1].total_cmp(&of(*b).tip[1]));
        // Uncrossed by trading places: each trade makes the leaders shorter together, so it ends;
        // the count is only a stop.
        for _ in 0..column.len() * column.len() {
            let at = stand(&column, labels, part, view, room, right);
            let crossed = (0..column.len()).flat_map(|a| (a + 1..column.len()).map(move |b| (a, b))).find(|(a, b)| {
                let (Some(i), Some(j), Some(p), Some(q)) = (column.get(*a), column.get(*b), at.get(*a), at.get(*b)) else { return false };
                cross([start(*p, of(*i), right), of(*i).tip], [start(*q, of(*j), right), of(*j).tip])
            });
            let Some((a, b)) = crossed else { break };
            column.swap(a, b);
        }
        for (i, at) in column.iter().zip(stand(&column, labels, part, view, room, right)) {
            if let Some(o) = out.get_mut(*i) {
                *o = Some(at);
            }
        }
    }
    out
}

/// Where a label's leader starts: the middle of its side toward the part.
pub fn start(at: [f64; 2], label: Label, right_of_part: bool) -> [f64; 2] {
    let half = label.size[0] * 0.5;
    [if right_of_part { at[0] - half } else { at[0] + half }, at[1]]
}

/// The middles of a column's labels from the top down: each level with its tip where it can be.
fn stand(column: &[usize], labels: &[Label], part: Box2, view: Box2, room: Room, right: bool) -> Vec<[f64; 2]> {
    let list: Vec<Label> = column.iter().filter_map(|i| labels.get(*i).copied()).collect();
    let mut ys: Vec<f64> = list.iter().map(|l| l.tip[1]).collect();
    let gap = |a: &Label, b: &Label| (a.size[1] + b.size[1]) * 0.5 + room.apart;
    // Pushed down off the one above, then back up from the bottom of the view.
    let mut above: Option<(f64, Label)> = None;
    for (y, l) in ys.iter_mut().zip(&list) {
        let least = above.map_or(view[0][1] + l.size[1] * 0.5, |(at, up)| at + gap(&up, l));
        *y = y.max(least);
        above = Some((*y, *l));
    }
    let mut below: Option<(f64, Label)> = None;
    for (y, l) in ys.iter_mut().zip(&list).rev() {
        let most = below.map_or(view[1][1] - l.size[1] * 0.5, |(at, down)| at - gap(l, &down));
        *y = y.min(most);
        below = Some((*y, *l));
    }
    let across = |l: &Label| {
        let half = l.size[0] * 0.5;
        let own = if right { part[1][0] + room.off + half } else { part[0][0] - room.off - half };
        own.min(view[1][0] - half).max(view[0][0] + half)
    };
    list.iter().zip(ys).map(|(l, y)| [across(l), y]).collect()
}

/// Whether two lines cross between their ends.
fn cross([a, b]: [[f64; 2]; 2], [c, d]: [[f64; 2]; 2]) -> bool {
    let side = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
    side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEW: Box2 = [[0.0, 0.0], [1000.0, 600.0]];
    const PART: Box2 = [[300.0, 150.0], [700.0, 450.0]];
    const ROOM: Room = Room { apart: 6.0, off: 20.0 };

    fn at(tip: [f64; 2]) -> Label {
        Label { tip, size: [120.0, 24.0] }
    }

    fn check(labels: &[Label]) -> usize {
        let out = beside(labels, PART, VIEW, ROOM);
        let placed: Vec<(Label, [f64; 2])> = labels.iter().copied().zip(&out).filter_map(|(l, o)| Some((l, (*o)?))).collect();
        for (n, (l, p)) in placed.iter().enumerate() {
            assert!(
                p[0] - 60.0 >= -1e-9 && p[0] + 60.0 <= 1000.0 + 1e-9 && p[1] - 12.0 >= -1e-9 && p[1] + 12.0 <= 600.0 + 1e-9,
                "in the view: {p:?}"
            );
            assert!(p[0] + 60.0 < 300.0 || p[0] - 60.0 > 700.0, "off the part: {p:?}");
            for (m, q) in placed.iter().skip(n + 1) {
                assert!((p[0] - q[0]).abs() >= 120.0 || (p[1] - q[1]).abs() >= 30.0 - 1e-9, "{p:?} is on {q:?}");
                let line = |l: &Label, p: &[f64; 2]| [start(*p, *l, p[0] > 500.0), l.tip];
                if (p[0] > 500.0) == (q[0] > 500.0) {
                    assert!(!cross(line(l, p), line(m, q)), "{l:?} {m:?}");
                }
            }
        }
        placed.len()
    }

    #[test]
    fn a_lone_label_stands_level_with_what_it_is_for() {
        assert_eq!(beside(&[at([350.0, 200.0]), at([650.0, 420.0])], PART, VIEW, ROOM), [Some([220.0, 200.0]), Some([780.0, 420.0])]);
    }

    #[test]
    fn labels_for_a_row_of_holes_keep_off_each_other_and_uncrossed() {
        let row: Vec<Label> = (0..12).map(|i| at([310.0 + 32.0 * f64::from(i), 300.0])).collect();
        assert_eq!(check(&row), 12);
        // All over the part, by a fixed walk.
        let spread: Vec<Label> = (0..24u32).map(|i| at([300.0 + f64::from(i * 167 % 400), 150.0 + f64::from(i * 211 % 300)])).collect();
        assert_eq!(check(&spread), 24);
    }

    #[test]
    fn a_full_side_uses_the_other_and_what_fits_nowhere_is_left_out() {
        let left: Vec<Label> = (0..60).map(|i| at([310.0 + f64::from(i), 160.0 + 4.0 * f64::from(i)])).collect();
        let placed = check(&left);
        assert_eq!(placed, 40, "20 of 30 points each fill a side of 600");
        assert_eq!(beside(&[at([f64::NAN, 1.0])], PART, VIEW, ROOM), [None]);
        assert!(beside(&[], PART, VIEW, ROOM).is_empty());
    }
}
