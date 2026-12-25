//! Every point in the metal is in a box, and the open room between a vise's jaws is in none.

use super::*;

/// The faces' boxes of a solid made of cells: which cells of the grid `x`, `y`, `z` are metal.
/// One face per run of cell sides is not needed: a side per cell touches its neighbours too.
fn sides(x: &[f64], y: &[f64], z: &[f64], metal: &dyn Fn(usize, usize, usize) -> bool) -> (Vec<Corners>, Vec<f64>) {
    let n = [x.len() - 1, y.len() - 1, z.len() - 1];
    let at = |c: [isize; 3]| (0..3).all(|k| c[k] >= 0 && (c[k] as usize) < n[k]) && metal(c[0] as usize, c[1] as usize, c[2] as usize);
    let (mut faces, mut levels) = (Vec::new(), Vec::new());
    for i in 0..n[0] {
        for j in 0..n[1] {
            for k in 0..n[2] {
                if !metal(i, j, k) {
                    continue;
                }
                let (lo, hi) = ([x[i], y[j], z[k]], [x[i + 1], y[j + 1], z[k + 1]]);
                for axis in 0..3 {
                    for (step, side) in [(-1, lo), (1, hi)] {
                        let mut c = [i as isize, j as isize, k as isize];
                        c[axis] += step;
                        if at(c) {
                            continue;
                        }
                        let (mut a, mut b) = (lo, hi);
                        (a[axis], b[axis]) = (side[axis], side[axis]);
                        faces.push((a, b));
                        if axis == 2 {
                            levels.push(side[2]);
                        }
                    }
                }
            }
        }
    }
    (faces, levels)
}

fn inside(boxes: &[Corners], p: [f64; 3]) -> bool {
    boxes.iter().any(|b| (0..3).all(|k| p[k] >= b.0[k] - 1e-9 && p[k] <= b.1[k] + 1e-9))
}

/// A vise's body: a bed of two ways over a floor, and a housing across the back that stands
/// higher. A drill between the jaws ends lower than the housing's top, where the body is open.
#[test]
fn the_room_between_the_jaws_is_open_and_the_housing_behind_the_fixed_jaw_is_not() {
    let x = [-50.0, -20.0, 20.0, 50.0];
    let y = [-240.0, 20.0, 70.0, 75.0];
    let z = [-60.0, -45.0, 0.0, 30.0];
    let (faces, levels) = sides(&x, &y, &z, &|i, j, k| k == 0 || (k == 1 && (i != 1 || j == 1)) || (k == 2 && j == 1));
    let boxes = boxes_by_level(&faces, &levels);
    assert!(boxes.len() <= 3, "{boxes:?}");
    for hole in [0.0, 19.0, -19.0] {
        assert!(!inside(&boxes, [hole, -13.0, 0.25]), "{boxes:?}");
    }
    assert!(inside(&boxes, [0.0, 40.0, 29.9]) && !inside(&boxes, [0.0, 40.0, 30.1]));
    assert!(inside(&boxes, [40.0, -120.0, -0.1]), "a way");
}

/// Metal over open room: a clamp's arm is kept out of from above, and an undercut housing holds
/// its overhang.
#[test]
fn metal_over_open_room_is_held() {
    let (x, y, z) = ([0.0, 20.0, 80.0], [0.0, 25.0], [0.0, 40.0, 55.0]);
    // A post at one end, an arm on it that reaches out over nothing.
    let (faces, levels) = sides(&x, &y, &z, &|i, _, k| i == 0 || k == 1);
    let boxes = boxes_by_level(&faces, &levels);
    assert!(inside(&boxes, [79.0, 12.0, 54.9]) && inside(&boxes, [79.0, 12.0, 40.1]), "{boxes:?}");
    assert!(!inside(&boxes, [79.0, 12.0, 20.0]), "{boxes:?}");
    // The top seen from above over the arm is the arm's.
    let top = boxes.iter().filter(|b| b.0[0] <= 79.0 && b.1[0] >= 79.0).map(|b| b.1[2]).fold(0.0, f64::max);
    assert!((top - 55.0).abs() < 1e-9);

    // A housing narrower at its foot, on a bed.
    let (x, y, z) = ([0.0, 10.0, 40.0, 50.0], [0.0, 60.0, 100.0], [0.0, 10.0, 20.0, 30.0]);
    let (faces, levels) = sides(&x, &y, &z, &|i, j, k| k == 0 || (j == 1 && (k == 2 || i == 1)));
    let boxes = boxes_by_level(&faces, &levels);
    assert!(inside(&boxes, [1.0, 80.0, 25.0]) && inside(&boxes, [49.0, 80.0, 29.9]), "{boxes:?}");
    assert!(!inside(&boxes, [25.0, 30.0, 10.1]), "{boxes:?}");
}

/// Two level faces a hair apart, and faces whose edges miss each other by a hair.
#[test]
fn a_thin_level_and_edges_that_dont_quite_meet_lose_nothing() {
    let (x, y) = ([0.0, 30.0, 60.0], [0.0, 40.0]);
    for thin in [1e-7, 1e-4, 4e-3, 9e-3, 0.015, 0.025, 0.4] {
        let z = [0.0, 10.0, 10.0 + thin, 25.0];
        // The right half ends at one height, the left goes on: a step of `thin` in the bed.
        let (mut faces, levels) = sides(&x, &y, &z, &|i, _, k| k < 1 || (k == 1 && i == 1) || (k == 2 && i == 0) || (k == 1 && i == 0));
        // Every face .0005 in short all round.
        for f in &mut faces {
            for k in 0..2 {
                if f.1[k] - f.0[k] > 1.0 {
                    (f.0[k], f.1[k]) = (f.0[k] + 0.012, f.1[k] - 0.012);
                }
            }
        }
        let boxes = boxes_by_level(&faces, &levels);
        for (px, top) in [(45.0, 10.0 + thin), (15.0, 25.0)] {
            for h in [0.0, 5.0, 10.0 - 1e-6, 10.0, 10.0 + 0.5 * thin, top] {
                assert!(inside(&boxes, [px, 20.0, h.min(top)]), "{thin}: {px} {h} of {boxes:?}");
            }
        }
        assert!(!inside(&boxes, [45.0, 20.0, 10.5]), "{thin}: {boxes:?}");
    }
}

/// A lip a hair thick that reaches out of the side at a level: held, or no boxes at all.
#[test]
fn a_lip_a_hair_thick_is_never_left_out() {
    let (x, y) = ([0.0, 30.0, 60.0], [0.0, 40.0]);
    for thin in [1e-5, 1e-3, 9e-3, 0.015, 0.05] {
        let (faces, levels) = sides(&x, &y, &[0.0, 10.0, 10.0 + thin, 25.0], &|i, _, k| i == 0 || k == 1);
        let boxes = boxes_by_level(&faces, &levels);
        assert!(boxes.is_empty() || inside(&boxes, [59.0, 20.0, 10.0 + 0.5 * thin]), "{thin}: {boxes:?}");
    }
}

/// Faces told a hair large, by their own tolerance, still end at their level.
#[test]
fn faces_told_a_hair_large_keep_the_open_room() {
    let (x, y, z) = ([0.0, 40.0], [0.0, 60.0, 100.0], [0.0, 10.0, 30.0]);
    let (mut faces, levels) = sides(&x, &y, &z, &|_, j, k| k == 0 || j == 1);
    for f in &mut faces {
        for k in 0..3 {
            (f.0[k], f.1[k]) = (f.0[k] - 0.008, f.1[k] + 0.008);
        }
    }
    let boxes = boxes_by_level(&faces, &levels);
    assert_eq!(boxes.len(), 2, "{boxes:?}");
    assert!(!inside(&boxes, [20.0, 30.0, 10.05]) && inside(&boxes, [20.0, 80.0, 29.0]), "{boxes:?}");
}

/// The faces leave out a height the solid stands in: they don't tell all of it.
#[test]
fn a_height_with_no_face_gives_no_boxes() {
    let line = [0.0, 10.0];
    let (mut faces, _) = sides(&line, &line, &line, &|_, _, _| true);
    faces.extend(sides(&line, &line, &[30.0, 40.0], &|_, _, _| true).0);
    assert!(boxes_by_level(&faces, &[10.0, 30.0]).is_empty());
}

/// Whatever shape: no metal outside the boxes, and never more than the whole box.
#[test]
fn the_boxes_hold_all_the_metal_of_any_stepped_solid() {
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut roll = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut freed = 0;
    for turn in 0..400 {
        let n = [2 + (roll() % 4) as usize, 2 + (roll() % 4) as usize, 1 + (roll() % 5) as usize];
        let full = 25 + roll() % 70;
        let cells: Vec<bool> = (0..n[0] * n[1] * n[2]).map(|_| roll() % 100 < full).collect();
        if !cells.contains(&true) {
            continue;
        }
        let metal = |i: usize, j: usize, k: usize| cells[(i * n[1] + j) * n[2] + k];
        let line = |n: usize| (0..=n).map(|i| i as f64 * 7.3 - 11.0).collect::<Vec<_>>();
        let (x, y, z) = (line(n[0]), line(n[1]), line(n[2]));
        let (faces, levels) = sides(&x, &y, &z, &metal);
        let boxes = boxes_by_level(&faces, &levels);
        // The same whatever order the faces come in.
        let (mut mixed, mut heights) = (faces.clone(), levels.clone());
        for i in (1..mixed.len()).rev() {
            mixed.swap(i, (roll() % (i as u64 + 1)) as usize);
        }
        heights.reverse();
        assert_eq!(boxes, boxes_by_level(&mixed, &heights), "turn {turn}");
        let stood: Vec<usize> = (0..n[2]).filter(|k| (0..n[0] * n[1]).any(|c| cells[c * n[2] + k])).collect();
        if stood.last().zip(stood.first()).is_some_and(|(l, f)| l - f + 1 != stood.len()) {
            assert!(boxes.is_empty(), "turn {turn}: nothing at one height between two that stand");
            continue;
        }
        assert!(!boxes.is_empty() && boxes.len() <= MOST_BOXES, "turn {turn}: {}", boxes.len());
        for i in 0..n[0] {
            for j in 0..n[1] {
                for k in 0..n[2] {
                    let low = [x[i], y[j], z[k]];
                    // The middle and just inside each corner.
                    let held = [0.5, 1e-6, 1.0 - 1e-6].iter().all(|t| inside(&boxes, low.map(|v| v + t * 7.3)));
                    assert!(held || !metal(i, j, k), "turn {turn}: cell {i} {j} {k} of {boxes:?}");
                    freed += usize::from(!held);
                }
            }
        }
    }
    assert!(freed > 1000, "the open room is mostly kept open: {freed}");
}

#[test]
fn a_block_is_one_box_and_faces_that_say_nothing_give_none() {
    let line = [0.0, 10.0, 25.0];
    let (faces, _) = sides(&line, &line, &line, &|_, _, _| true);
    // Cut half way up, where a counterbore's floor would be: still one box.
    assert_eq!(boxes_by_level(&faces, &[12.0]), vec![([0.0; 3], [25.0; 3])]);
    assert!(boxes_by_level(&[], &[1.0]).is_empty());
    assert!(boxes_by_level(&[([0.0; 3], [f64::NAN, 1.0, 1.0])], &[]).is_empty());
    assert!(boxes_by_level(&vec![([0.0; 3], [1.0; 3]); MOST_FACES + 1], &[]).is_empty());
}
