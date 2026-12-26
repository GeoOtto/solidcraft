//! Every point in the metal is in a box, and the open room between a vise's jaws is in none.

use super::*;

/// The faces with only their boxes known.
fn boxed(faces: &[Corners]) -> Vec<Face> {
    faces.iter().map(|f| Face { whole: *f, edges: Vec::new() }).collect()
}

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
    let boxes = boxes_by_level(&boxed(&faces), &levels);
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
    let boxes = boxes_by_level(&boxed(&faces), &levels);
    assert!(inside(&boxes, [79.0, 12.0, 54.9]) && inside(&boxes, [79.0, 12.0, 40.1]), "{boxes:?}");
    assert!(!inside(&boxes, [79.0, 12.0, 20.0]), "{boxes:?}");
    // The top seen from above over the arm is the arm's.
    let top = boxes.iter().filter(|b| b.0[0] <= 79.0 && b.1[0] >= 79.0).map(|b| b.1[2]).fold(0.0, f64::max);
    assert!((top - 55.0).abs() < 1e-9);

    // A housing narrower at its foot, on a bed.
    let (x, y, z) = ([0.0, 10.0, 40.0, 50.0], [0.0, 60.0, 100.0], [0.0, 10.0, 20.0, 30.0]);
    let (faces, levels) = sides(&x, &y, &z, &|i, j, k| k == 0 || (j == 1 && (k == 2 || i == 1)));
    let boxes = boxes_by_level(&boxed(&faces), &levels);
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
        let boxes = boxes_by_level(&boxed(&faces), &levels);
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
        let boxes = boxes_by_level(&boxed(&faces), &levels);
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
    let boxes = boxes_by_level(&boxed(&faces), &levels);
    assert_eq!(boxes.len(), 2, "{boxes:?}");
    assert!(!inside(&boxes, [20.0, 30.0, 10.05]) && inside(&boxes, [20.0, 80.0, 29.0]), "{boxes:?}");
}

/// The faces leave out a height the solid stands in: they don't tell all of it.
#[test]
fn a_height_with_no_face_gives_no_boxes() {
    let line = [0.0, 10.0];
    let (mut faces, _) = sides(&line, &line, &line, &|_, _, _| true);
    faces.extend(sides(&line, &line, &[30.0, 40.0], &|_, _, _| true).0);
    assert!(boxes_by_level(&boxed(&faces), &[10.0, 30.0]).is_empty());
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
        let boxes = boxes_by_level(&boxed(&faces), &levels);
        // The same whatever order the faces come in.
        let (mut mixed, mut heights) = (faces.clone(), levels.clone());
        for i in (1..mixed.len()).rev() {
            mixed.swap(i, (roll() % (i as u64 + 1)) as usize);
        }
        heights.reverse();
        assert_eq!(boxes, boxes_by_level(&boxed(&mixed), &heights), "turn {turn}");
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
    assert_eq!(boxes_by_level(&boxed(&faces), &[12.0]), vec![([0.0; 3], [25.0; 3])]);
    assert!(boxes_by_level(&[], &[1.0]).is_empty());
    assert!(boxes_by_level(&boxed(&[([0.0; 3], [f64::NAN, 1.0, 1.0])]), &[]).is_empty());
    assert!(boxes_by_level(&boxed(&vec![([0.0; 3], [1.0; 3]); MOST_FACES + 1]), &[]).is_empty());
}

/// A flat side whose outline is `at`, the corners in order.
fn flat(at: &[[f64; 3]]) -> Face {
    let whole = (
        [0, 1, 2].map(|k| at.iter().map(|p| p[k]).fold(f64::INFINITY, f64::min)),
        [0, 1, 2].map(|k| at.iter().map(|p| p[k]).fold(f64::NEG_INFINITY, f64::max)),
    );
    let edges = (0..at.len()).map(|i| Edge::Straight { ends: [at[i], at[(i + 1) % at.len()]], tolerance: 1e-5 }).collect();
    Face { whole, edges }
}

/// A solid drawn as the outline `side` in Y and Z, `wide` in X: its two ends are one flat face
/// each, however many steps the outline has.
fn drawn(side: &[[f64; 2]], wide: f64) -> (Vec<Face>, Vec<f64>) {
    let mut faces: Vec<Face> = [0.0, wide].iter().map(|x| flat(&side.iter().map(|p| [*x, p[0], p[1]]).collect::<Vec<_>>())).collect();
    let mut levels = Vec::new();
    for i in 0..side.len() {
        let (a, b) = (side[i], side[(i + 1) % side.len()]);
        faces.push(flat(&[[0.0, a[0], a[1]], [wide, a[0], a[1]], [wide, b[0], b[1]], [0.0, b[0], b[1]]]));
        if a[1] == b[1] {
            levels.push(a[1]);
        }
    }
    (faces, levels)
}

/// A housing flush with both sides of the bed: each side of the body is one L-shaped face.
#[test]
fn a_housing_flush_with_the_beds_sides_leaves_the_bed_open() {
    let (mut faces, levels) = drawn(&[[0.0, 0.0], [300.0, 0.0], [300.0, 88.0], [250.0, 88.0], [250.0, 60.0], [0.0, 60.0]], 100.0);
    let boxes = boxes_by_level(&faces, &levels);
    assert_eq!(boxes.len(), 2, "{boxes:?}");
    assert!(!inside(&boxes, [50.0, 100.0, 60.1]) && inside(&boxes, [50.0, 251.0, 87.9]) && inside(&boxes, [1.0, 1.0, 59.9]), "{boxes:?}");
    // A side with an edge missing from its list counts whole: one box.
    faces[0].edges.retain(|e| !matches!(e, Edge::Straight { ends, .. } if ends[0][1] == 300.0 && ends[1][1] == 300.0));
    faces[0].edges.retain(|e| !matches!(e, Edge::Straight { ends, .. } if ends[0][2] == 88.0 || ends[1][2] == 88.0));
    let whole = ([0.0; 3], [100.0, 300.0, 88.0]);
    assert!(boxes_by_level(&faces, &levels).iter().any(|b| holds(b, &([0.0, 0.0, 60.0], whole.1))), "{:?}", faces[0]);
    // An edge known only by a box of its own is taken whole.
    let (mut faces, levels) = drawn(&[[0.0, 0.0], [300.0, 0.0], [300.0, 88.0], [250.0, 88.0], [250.0, 60.0], [0.0, 60.0]], 100.0);
    faces[0].edges.push(Edge::Within(([0.0, 100.0, 55.0], [0.0, 120.0, 70.0])));
    let boxes = boxes_by_level(&faces, &levels);
    assert!(inside(&boxes, [1.0, 110.0, 69.0]), "{boxes:?}");
}

/// Whatever stepped and slanted outline: a point in the metal is in a box, at any height and just
/// beside each level.
#[test]
fn the_boxes_hold_all_the_metal_under_any_outline() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut roll = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let mut freed = 0;
    for turn in 0..400 {
        // Tops of a row of columns; some run at a slant to the next one's.
        let n = 2 + roll(6) as usize;
        let tops: Vec<[f64; 2]> = (0..n).map(|_| [10.0 + 7.0 * roll(6) as f64, if roll(3) == 0 { 6.0 } else { 0.0 }]).collect();
        let mut side = vec![[20.0 * n as f64, 0.0], [0.0, 0.0]];
        for (i, [z, slant]) in tops.iter().enumerate() {
            for p in [[20.0 * i as f64, *z], [20.0 * (i + 1) as f64, z + slant]] {
                if side.last() != Some(&p) {
                    side.push(p);
                }
            }
        }
        side.reverse();
        let (faces, levels) = drawn(&side, 30.0);
        let boxes = boxes_by_level(&faces, &levels);
        for (i, [z, slant]) in tops.iter().enumerate() {
            for t in [0.001, 0.5, 0.999] {
                let y = 20.0 * (i as f64 + t);
                let top = z + slant * t;
                let near = levels.iter().flat_map(|l| [l - 1e-6, *l, l + 1e-6]).filter(|h| *h >= 0.0 && *h <= top);
                for h in near.chain([1e-6, 0.5 * top, top - 1e-6]) {
                    assert!(boxes.is_empty() || inside(&boxes, [15.0, y, h]), "turn {turn}: {y} {h} of {boxes:?}");
                }
                freed += usize::from(!boxes.is_empty() && !inside(&boxes, [15.0, y, top + 3.0]));
            }
        }
    }
    assert!(freed > 1500, "the open room is mostly kept open: {freed}");
}

/// A step of any small height on the bed, wider than the housing over it: held, whichever level it
/// is joined to.
#[test]
fn a_thin_step_wider_than_the_housing_is_held() {
    for thin in [1e-4, 5e-3, 0.012, 0.0254, 0.06] {
        let step = 60.0 + thin;
        let (faces, levels) =
            drawn(&[[0.0, 0.0], [300.0, 0.0], [300.0, 88.0], [250.0, 88.0], [250.0, step], [200.0, step], [200.0, 60.0], [0.0, 60.0]], 100.0);
        let boxes = boxes_by_level(&faces, &levels);
        for y in [200.1, 225.0, 249.9] {
            assert!(inside(&boxes, [50.0, y, step - 1e-9]) || boxes.is_empty(), "{thin}: {boxes:?}");
        }
        assert!(!boxes.is_empty() && !inside(&boxes, [50.0, 100.0, 60.2]), "{thin}: {boxes:?}");
    }
}

/// A bed a hair off level: its top still ends the bed, and its high end is held.
#[test]
fn a_bed_a_hair_off_level_is_held_to_its_high_end() {
    for tilt in [1e-5, 4e-3, 0.02, 0.3] {
        let side = [[0.0, 0.0], [300.0, 0.0], [300.0, 88.0], [250.0, 88.0], [250.0, 60.0], [0.0, 60.0 + tilt]];
        let (faces, _) = drawn(&side, 100.0);
        let boxes = boxes_by_level(&faces, &[60.0]);
        for t in [0.0, 0.25, 0.5, 0.9] {
            let top = 60.0 + tilt * (1.0 - t);
            assert!(inside(&boxes, [50.0, 250.0 * t, top - 1e-9]) || boxes.is_empty(), "{tilt} {t}: {boxes:?}");
        }
    }
}
