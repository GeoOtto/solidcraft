//! Every point in the metal is in a box, and the open room between a vise's jaws is in none.

use super::*;

const IN: f64 = 25.4;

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

/// 2-10865, 2026-12-25: the 4 in vise's body, its numbers read off its model. A drill to Z1.1047
/// between the jaws was said to go .0171 in into the body, which is open there.
#[test]
fn the_room_between_the_jaws_is_open_and_the_housing_behind_the_fixed_jaw_is_not() {
    let x = [-2.047, -0.807, 0.807, 2.047].map(|v| v * IN);
    let y = [-9.613, 0.730, 2.651, 2.828].map(|v| v * IN);
    let z = [-2.5, -1.7717, 0.0, 1.122].map(|v| v * IN);
    // A floor, two ways on it, and the housing at the back across both.
    let (faces, levels) = sides(&x, &y, &z, &|i, j, k| k == 0 || (k == 1 && (i != 1 || j == 1)) || (k == 2 && j == 1));
    let boxes = boxes_by_level(&faces, &levels);
    assert!(boxes.len() <= 3, "{boxes:?}");
    let at = |x: f64, y: f64, z: f64| [x * IN, y * IN, z * IN];
    for hole in [0.0, 0.75, -0.75] {
        assert!(!inside(&boxes, at(hole, -0.525, 0.01)), "{boxes:?}");
    }
    assert!(inside(&boxes, at(0.0, 1.5, 1.12)) && !inside(&boxes, at(0.0, 1.5, 1.13)));
    assert!(inside(&boxes, at(1.5, -5.0, -0.01)), "a way");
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
