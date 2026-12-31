//! Soft jaws cut to the part: the material each jaw loses against the hand formula, that the pocket
//! follows the part, the clearance, and a jaw that can't be cut left out with why.

use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::{FixtureConfig, Frame, JawCut, Setup, SetupFinding, SoftJawNote, Stock};
use solidcraft_math::prelude::*;

use super::super::manufacture_fixture_keepout::{FixtureKeepout, SAME_FRAME, fixture_keepout, fixture_keepout_as_cut};
use super::super::manufacture_fixture_solids::{FixtureSolids, fixture_solids, tests as solids_tests};
use super::*;
use crate::Session;

/// A jaw of the test vise, 120 x 20 x 40.
const JAW: f64 = 96_000.0;

/// A session with the part made by `command`, and its setup: 60 x 50 x 30 stock held 10 deep in the
/// test vise, the part `into` mm into each jaw.
fn held(dir: &std::path::Path, command: &str, params: serde_json::Value, cut: JawCut) -> (Session, Setup) {
    held_in(&solids_tests::write_vise(dir), command, params, cut)
}

/// [`held`] in the vise whose file has this hash.
fn held_in(hash: &str, command: &str, params: serde_json::Value, cut: JawCut) -> (Session, Setup) {
    let mut s = Session::default();
    s.execute(command, &params).unwrap();
    s.execute("cam.setup.create", &json!({})).unwrap();
    let mut setup = s.doc.manufacture.setups[0].clone();
    let config = FixtureConfig { grip: Some(10.0), cut: Some(cut), ..solids_tests::plain() };
    let made = solids_tests::setup(Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 50.0, 0.0], tenon: None }, solids_tests::vise(hash), config);
    (setup.stock, setup.workholding, setup.wcs) = (made.stock, made.workholding, made.wcs);
    (s, setup)
}

fn cut_with_notes(dir: &std::path::Path, s: &Session, setup: &Setup) -> (FixtureSolids, Vec<SetupFinding>) {
    let mut solids = fixture_solids(setup, Some(dir), None, &|| false).unwrap();
    let held = held_now(s, setup);
    let mut cut = cut_to_part(&mut solids, setup, &held, &|| false);
    cut.findings.extend(overlaps(&solids, setup, &held, &cut.done).unwrap());
    (solids, cut.findings)
}

fn cut(dir: &std::path::Path, s: &Session, setup: &Setup) -> FixtureSolids {
    cut_with_notes(dir, s, setup).0
}

fn held_now(s: &Session, setup: &Setup) -> Held {
    super::held(setup, &s.world_state().unwrap())
}

fn said(what: SoftJawNote) -> SetupFinding {
    SetupFinding::SoftJaws { fixture: "vise".into(), what }
}

/// What each jaw lost, fixed then moving, mm3.
fn lost(solids: &FixtureSolids) -> [f64; 2] {
    ["Fixed", "Moving"].map(|n| {
        let jaw = solids.solids.iter().find(|s| s.body == n).unwrap_or_else(|| panic!("{n}: {:?}", solids.unchecked));
        JAW - jaw.solid.volume_at(0.0).unwrap()
    })
}

#[test]
fn a_block_leaves_its_own_pocket_in_each_jaw() {
    let dir = solids_tests::folder();
    let block = json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "body_name": "Part"});
    let (s, setup) = held(dir.path(), "solid.box", block, JawCut { into: 5.0, clearance: 0.0, to: None });
    let (solids, notes) = cut_with_notes(dir.path(), &s, &setup);
    // Touching the pocket all round is not running into it.
    assert_eq!(notes, vec![said(SoftJawNote::FinishedPart)]);
    // 60 long, 5 into the jaw, 10 deep.
    for v in lost(&solids) {
        assert!((v - 3000.0).abs() < 1e-3, "{v}");
    }
    // The base is not a jaw: whole, though the part is over it.
    assert!((solids.solids.iter().find(|s| s.body == "Body").unwrap().solid.volume_at(0.0).unwrap() - 120.0 * 130.0 * 50.0).abs() < 1e-3);
}

/// Puts blanks of `sizes` on the vise of `setup`, their hard jaws read off its model.
fn put_blanks(dir: &std::path::Path, s: &mut Session, setup: &mut Setup, sizes: [[f64; 3]; 2]) {
    use solidcraft_doc::manufacture::model::JawBlank;
    s.cam_fixture_folder = Some(dir.to_string_lossy().into_owned());
    let u = &mut setup.workholding[0];
    let blanks = sizes.map(|[thickness, height, width]| JawBlank { thickness, height, width, own: None });
    u.config.jaw_set = solidcraft_cam_fixture::soft_blank::fit_blanks(&mut u.def, &blanks).ok();
    super::super::manufacture_soft_blank::settle(s, &mut setup.workholding);
}

/// Blanks of a size of their own stand where the hard jaws do, and the pocket comes out of them;
/// what nobody typed is the usual size for that vise.
#[test]
fn the_pocket_comes_out_of_a_blank_of_its_own_size() {
    let dir = solids_tests::folder();
    let block = json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "body_name": "Part"});
    let (mut s, setup) = held(dir.path(), "solid.box", block, JawCut { into: 5.0, clearance: 0.0, to: None });
    for (sizes, made) in [
        ([[25.0, 45.0, 100.0]; 2], [[25.0, 45.0, 100.0]; 2]),
        ([[25.0, 45.0, 100.0], [30.0, 50.0, 110.0]], [[25.0, 45.0, 100.0], [30.0, 50.0, 110.0]]),
        // The hard jaws are 20 thick, 40 tall and 120 wide.
        ([[0.0; 3]; 2], [[25.4, 50.8, 120.0]; 2]),
    ] {
        let mut setup = setup.clone();
        put_blanks(dir.path(), &mut s, &mut setup, sizes);
        let (solids, _) = cut_with_notes(dir.path(), &s, &setup);
        assert!(solids.unchecked.is_empty() && solids.solids.len() == 3, "{:?}", solids.unchecked);
        let jaw = |n: &str| &solids.solids.iter().find(|s| s.body == n).unwrap().solid;
        for (n, [thick, tall, wide]) in ["Fixed", "Moving"].into_iter().zip(made) {
            let b = jaw(n).exact_bounds().unwrap();
            let size = b.max - b.min;
            assert!((size.x - wide).abs() < 1e-6 && (size.y - thick).abs() < 1e-6 && (size.z - tall).abs() < 1e-6, "{n}: {size:?}");
            // 60 long and 5 into the jaw, as deep as this jaw's top is over the part's bottom.
            let deep = b.max.z + 30.0;
            let left = jaw(n).volume_at(0.0).unwrap();
            assert!((thick * tall * wide - left - 300.0 * deep).abs() < 1e-3, "{n}: {left}");
        }
        // Their faces are 5 into the part from each side, and they stand on the same floor.
        let [f, m] = ["Fixed", "Moving"].map(|n| jaw(n).exact_bounds().unwrap());
        assert!((f.max.y - 5.0).abs() < 1e-6 && (m.min.y - 45.0).abs() < 1e-6, "{f:?} {m:?}");
        assert!((f.min.z - m.min.z).abs() < 1e-6, "{f:?} {m:?}");
        // The lower of the two holds the 10 asked for.
        assert!((f.max.z.min(m.max.z) + 20.0).abs() < 1e-6, "{f:?} {m:?}");
    }
}

/// Saved under a name with the vise, a pair of its own size is one more pair every job can pick: the
/// same blocks where the setup's own stood, not cut, and cut to the part like them.
#[test]
fn a_special_pair_is_saved_with_the_vise_and_picked_like_any_other() {
    let dir = solids_tests::folder();
    let folder = dir.path().to_string_lossy().into_owned();
    let block = json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "body_name": "Part"});
    let (mut s, setup) = held(dir.path(), "solid.box", block, JawCut { into: 5.0, clearance: 0.0, to: None });
    let def = setup.workholding[0].def.clone();
    s.execute("cam.fixtures.save", &json!({"folder": folder, "fixture": def})).unwrap();
    let save = json!({"folder": folder, "fixture": def.id, "name": " Tall ", "fixed": {"thickness": 25, "height": 45, "width": 100}, "moving": {"thickness": 30}});
    let answer = s.execute("cam.fixtures.soft_jaws.save", &save).unwrap();
    let listed = s.execute("cam.fixtures.library", &json!({"folder": folder})).unwrap();
    assert_eq!(listed["fixtures"], json!([answer["fixture"]]));
    let vise: solidcraft_doc::manufacture::model::FixtureDef = serde_json::from_value(answer["fixture"].clone()).unwrap();
    let set = vise.jaw_sets.last().unwrap();
    assert!(set.name == "Tall" && set.pair.is_none() && set.model.is_some());
    assert_eq!((&vise.model, vise.jaw_sets.len()), (&def.model, def.jaw_sets.len() + 1));

    let of = |solids: &FixtureSolids| {
        let mut all: Vec<[i64; 7]> = solids
            .solids
            .iter()
            .map(|b| {
                let e = b.solid.exact_bounds().unwrap();
                [b.solid.volume_at(0.0).unwrap(), e.min.x, e.min.y, e.min.z, e.max.x, e.max.y, e.max.z].map(|v| (v * 1000.0).round() as i64)
            })
            .collect();
        all.sort_unstable();
        all
    };
    for cut in [false, true] {
        let [mut own, mut saved] = [setup.clone(), setup.clone()];
        put_blanks(dir.path(), &mut s, &mut own, [[25.0, 45.0, 100.0], [30.0, 0.0, 0.0]]);
        saved.workholding[0].def = vise.clone();
        saved.workholding[0].config.jaw_set = Some("Tall".into());
        if !cut {
            own.workholding[0].config.cut = None;
            saved.workholding[0].config.cut = None;
        }
        let [own, saved] = [own, saved]
            .map(|setup| if cut { self::cut(dir.path(), &s, &setup) } else { fixture_solids(&setup, Some(dir.path()), None, &|| false).unwrap() });
        assert!(saved.unchecked.is_empty(), "{:?}", saved.unchecked);
        assert_eq!(of(&own), of(&saved), "cut: {cut}");
    }
    // The name is taken now, and a vise the library doesn't have can't take a pair.
    assert!(s.execute("cam.fixtures.soft_jaws.save", &save).unwrap_err().to_string().contains("already has jaws named"));
    let other = json!({"folder": folder, "fixture": "none", "name": "A"});
    assert!(s.execute("cam.fixtures.soft_jaws.save", &other).is_err());
}

/// The hard jaw's screws go with it, what it is bolted to stays, and a vise drawn with its jaws in
/// one piece with something else is left out with why.
#[test]
fn a_blank_takes_the_hard_jaws_screws_off_and_leaves_what_it_bolts_to() {
    let dir = solids_tests::folder();
    let vise = |blocks: &[(&str, [i32; 3], [i32; 3])]| {
        let mut s = Session::default();
        for (name, corner, size) in blocks {
            let block = json!({"length": size[0], "width": size[1], "height": size[2], "corner": corner, "operation": "new_body", "body_name": name});
            s.execute("solid.box", &block).unwrap();
        }
        let path = dir.path().join("vise.step");
        s.execute("file.export", &json!({"path": path.to_string_lossy()})).unwrap();
        crate::cmd::manufacture_fixture_solids::sha256_hex(&std::fs::read(&path).unwrap())
    };
    let hash = vise(&[
        ("Body", [-60, -80, 0], [120, 210, 50]),
        ("Fixed", [-60, -20, 50], [120, 20, 40]),
        ("Carrier", [-60, -60, 50], [120, 40, 38]),
        ("Moving", [-60, 50, 50], [120, 20, 40]),
        ("Screw", [30, 55, 65], [10, 15, 10]),
    ]);
    let block = json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "body_name": "Part"});
    let (mut s, mut setup) = held_in(&hash, "solid.box", block, JawCut { into: 5.0, clearance: 0.0, to: None });
    for (part, more) in setup.workholding[0].def.parts.iter_mut().skip(1).zip(["Carrier", "Screw"]) {
        part.bodies.push(more.into());
    }
    put_blanks(dir.path(), &mut s, &mut setup, [[0.0; 3]; 2]);
    let (solids, notes) = cut_with_notes(dir.path(), &s, &setup);
    // The part never gets to the carrier, nor should it: only the blanks are cut.
    assert!(!notes.iter().any(|n| matches!(n, SetupFinding::SoftJaws { what: SoftJawNote::NotReached { .. }, .. })), "{notes:?}");
    let mut there: Vec<&str> = solids.solids.iter().map(|b| b.body.as_str()).collect();
    there.sort_unstable();
    assert_eq!(there, ["Body", "Carrier", "Fixed", "Moving"], "{:?}", solids.unchecked);
    // The blank's back stands on the carrier, as the hard jaw's did.
    let [front, back] = ["Fixed", "Carrier"].map(|n| solids.solids.iter().find(|b| b.body == n).unwrap().solid.exact_bounds().unwrap());
    assert!((front.min.y - back.max.y).abs() < 1e-6, "{front:?} {back:?}");

    // A hard jaw down in a slot of the bed: only what stands where it stood goes down there.
    setup.workholding[0].def.model.sha256 = vise(&[
        ("Body", [-60, -80, 0], [120, 210, 47]),
        ("Rail", [-60, 0, 47], [120, 50, 3]),
        ("Fixed", [-60, -20, 47], [120, 20, 43]),
        ("Moving", [-60, 50, 47], [120, 20, 43]),
    ]);
    setup.workholding[0].def.parts[0].bodies.push("Rail".into());
    setup.workholding[0].def.parts[1].bodies.pop();
    setup.workholding[0].def.parts[2].bodies.pop();
    let cut = setup.workholding[0].config.cut.take();
    put_blanks(dir.path(), &mut s, &mut setup, [[25.0, 53.0, 120.0]; 2]);
    let solids = fixture_solids(&setup, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.unchecked.is_empty(), "{:?}", solids.unchecked);
    let one = |n: &str| &solids.solids.iter().find(|b| b.body == n).unwrap().solid;
    for n in ["Fixed", "Moving"] {
        // 5 in front of the hard jaw's face, 3 deep in the slot.
        assert!((one(n).volume_at(0.0).unwrap() - 120.0 * (25.0 * 53.0 - 5.0 * 3.0)).abs() < 1e-3, "{n}");
    }
    let [fixed, rail] = ["Fixed", "Rail"].map(one);
    assert!(solidcraft_kernel::boolean(fixed, rail, BoolOp::Intersect).unwrap().is_none(), "in the bed");
    setup.workholding[0].config.cut = cut;
    setup.workholding[0].def.parts[0].bodies.pop();

    // Nothing at the fixed jaw's face.
    setup.workholding[0].def.model.sha256 =
        vise(&[("Body", [-60, -80, 0], [120, 210, 50]), ("Fixed", [-60, -60, 50], [120, 20, 40]), ("Moving", [-60, 50, 50], [120, 20, 40])]);
    put_blanks(dir.path(), &mut s, &mut setup, [[0.0; 3]; 2]);
    let solids = fixture_solids(&setup, Some(dir.path()), None, &|| false).unwrap();
    assert!(solids.solids.is_empty() && solids.unchecked[0].reason.contains("can't be told from the rest"), "{:?}", solids.unchecked);
}

#[test]
fn a_round_part_leaves_its_round_and_the_pocket_follows_the_part() {
    let dir = solids_tests::folder();
    let round = |r: f64| json!({"radius": r, "height": 30, "base": [30, 25, -30], "body_name": "Part"});
    // Circle of radius r cut by a jaw face 20 from its middle: r2 acos(20/r) - 20 sqrt(r2 - 400), 10 deep.
    let segment = |r: f64| 10.0 * (r * r * (20.0 / r).det_acos() - 20.0 * (r * r - 400.0).sqrt());
    for r in [25.0, 23.0] {
        let (s, setup) = held(dir.path(), "solid.cylinder", round(r), JawCut { into: 5.0, clearance: 0.0, to: None });
        for v in lost(&cut(dir.path(), &s, &setup)) {
            assert!((v - segment(r)).abs() < 0.5, "radius {r}: {v}, not {}", segment(r));
        }
    }
}

#[test]
fn clearance_makes_the_pocket_that_much_bigger_all_round() {
    let dir = solids_tests::folder();
    let block = json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "body_name": "Part"});
    let (s, setup) = held(dir.path(), "solid.box", block, JawCut { into: 5.0, clearance: 1.0, to: None });
    // Square corners would leave 62 x 6 x 11 (the pocket goes 1 below the part); round ones a little less.
    for v in lost(&cut(dir.path(), &s, &setup)) {
        assert!(v > 4050.0 && v < 4092.0 + 1e-3, "{v}");
    }
}

#[test]
fn jaws_that_cant_be_cut_are_left_out_with_why() {
    let dir = solids_tests::folder();
    let block = json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "body_name": "Part"});
    let (_s, setup) = held(dir.path(), "solid.box", block, JawCut { into: 5.0, clearance: 0.0, to: None });
    let mut solids = fixture_solids(&setup, Some(dir.path()), None, &|| false).unwrap();
    assert!(cut_to_part(&mut solids, &setup, &Held::default(), &|| false).done.is_empty());
    assert!(solids.solids.is_empty());
    assert_eq!(solids.unchecked.len(), 1);
    assert!(solids.unchecked[0].reason.contains("no part"), "{}", solids.unchecked[0].reason);
}

/// The part check reads the jaws as cut: over the pocket nothing is in the way down to its floor,
/// the jaw beside it still is, and under the floor the whole jaw is. Generate reads the blank.
#[test]
fn the_check_sees_the_pocket_and_generate_the_blank() {
    let dir = solids_tests::folder();
    let block = json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "body_name": "Part"});
    let (s, setup) = held(dir.path(), "solid.box", block, JawCut { into: 5.0, clearance: 0.0, to: None });
    let now = held_now(&s, &setup);
    let inside = |k: &FixtureKeepout, x: f64, y: f64, low: f64| {
        let at = solidcraft_cam_toolpath::Vec2::new(x, y);
        k.section(low, 100.0, 0.01).iter().any(|(_, r)| solidcraft_math::Region2Geom::contains(r, at))
    };
    let cut = fixture_keepout_as_cut(&setup, &[], Some(dir.path()), None, &SAME_FRAME, Some(&now), &|| false);
    let blank = fixture_keepout(&setup, &[], Some(dir.path()), None, &SAME_FRAME, &|| false);
    // Jaw tops at -20, the pocket's floor at -30; the fixed jaw reaches in to y 5.
    for (what, x, y, low, as_cut, as_blank) in [
        ("over the jaw", 30.0, 2.5, -19.0, false, false),
        ("in the pocket", 30.0, 2.5, -25.0, false, true),
        ("at its floor", 30.0, 2.5, -30.0, true, true),
        ("under it", 30.0, 2.5, -35.0, true, true),
        ("behind it", 30.0, -5.0, -25.0, true, true),
        ("past its end", 70.0, 2.5, -25.0, true, true),
        ("in the other jaw's", 30.0, 47.5, -25.0, false, true),
    ] {
        assert_eq!((inside(&cut, x, y, low), inside(&blank, x, y, low)), (as_cut, as_blank), "{what}");
    }
    assert_eq!((cut.boxes.clone(), cut.top()), (blank.boxes.clone(), blank.top()));
    // Nothing held, or seen from the side: the whole blank.
    let side = [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, -1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
    assert!(fixture_keepout_as_cut(&setup, &[], Some(dir.path()), None, &side, Some(&now), &|| false).pockets.is_empty());
    assert!(fixture_keepout_as_cut(&setup, &[], Some(dir.path()), None, &SAME_FRAME, Some(&Held::default()), &|| false).pockets.is_empty());
}

/// A jaw with a step is a box per step, and the pocket is taken out of every one it goes through.
#[test]
fn a_stepped_jaws_pocket_goes_through_all_its_boxes() {
    let dir = solids_tests::folder();
    // The back half of each jaw's top 6 down.
    let back = |y: i32| ([-61, y, 84], [122, 11, 10]);
    let (fixed, moving) = (back(-21), back(60));
    let hash = solids_tests::write_vise_less(dir.path(), &[("Fixed", fixed.0, fixed.1), ("Moving", moving.0, moving.1)]);
    let block = json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "body_name": "Part"});
    let (s, setup) = held_in(&hash, "solid.box", block, JawCut { into: 5.0, clearance: 0.0, to: None });
    let cut = fixture_keepout_as_cut(&setup, &[], Some(dir.path()), None, &SAME_FRAME, Some(&held_now(&s, &setup)), &|| false);
    assert!(cut.unchecked.is_empty(), "{:?}", cut.unchecked);
    assert_eq!((cut.boxes.len(), cut.pockets.len()), (5, 4), "{:?}", cut.boxes);
    let inside = |x: f64, y: f64, low: f64| {
        let at = solidcraft_cam_toolpath::Vec2::new(x, y);
        cut.section(low, 100.0, 0.01).iter().any(|(_, r)| solidcraft_math::Region2Geom::contains(r, at))
    };
    // Jaw tops at -20, their backs at -26, the pocket's floor at -30.
    for (what, y, low, metal) in [
        ("in the pocket, over the step", 2.5, -22.0, false),
        ("in the pocket, under the step", 2.5, -28.0, false),
        ("under the pocket", 2.5, -31.0, true),
        ("the front behind the pocket", -2.0, -22.0, true),
        ("over the back", -10.0, -22.0, false),
        ("in the back", -10.0, -27.0, true),
    ] {
        assert_eq!(inside(30.0, y, low), metal, "{what}");
    }
}

#[test]
fn an_undercut_leaves_no_metal_over_the_part() {
    let dir = solids_tests::folder();
    // A round bar lying along the jaws, 10 across, its middle 5 up from the stock's bottom: the
    // half over its middle is narrower going up.
    let bar = json!({"radius": 5, "height": 60, "base": [0, 5, -25], "axis": [1, 0, 0], "body_name": "Part"});
    let (s, setup) = held(dir.path(), "solid.cylinder", bar, JawCut { into: 5.0, clearance: 0.0, to: None });
    let mut solids = fixture_solids(&setup, Some(dir.path()), None, &|| false).unwrap();
    let cut = cut_to_part(&mut solids, &setup, &held_now(&s, &setup), &|| false);
    assert!(
        !cut.findings.iter().any(|f| matches!(f, SetupFinding::SoftJaws { what: SoftJawNote::NotStraightDown { .. }, .. })),
        "{:?}",
        cut.findings
    );
    // The jaw's face is on the bar's middle: a quarter circle under it, and straight up 5 to the
    // jaw's top above it. 60 long.
    let fixed = solids.solids.iter().find(|s| s.body == "Fixed").unwrap();
    let want = 60.0 * (std::f64::consts::PI * 25.0 / 4.0 + 25.0);
    assert!((JAW - fixed.solid.volume_at(0.0).unwrap() - want).abs() < 0.1, "{}", JAW - fixed.solid.volume_at(0.0).unwrap());
    // The bar is nowhere near the other jaw.
    assert!(cut.findings.contains(&said(SoftJawNote::NotReached { jaw: "Moving".into() })), "{:?}", cut.findings);
}

#[test]
fn a_part_down_in_the_base_still_runs_into_it() {
    let dir = solids_tests::folder();
    // Held 10 deep the jaws' floor is 30 under the stock's bottom (z -60): a peg to z -70 is in the base.
    let peg = json!({"length": 60, "width": 50, "height": 70, "corner": [0, 0, -70], "body_name": "Part"});
    let (s, setup) = held(dir.path(), "solid.box", peg, JawCut { into: 5.0, clearance: 0.0, to: None });
    let (_, notes) = cut_with_notes(dir.path(), &s, &setup);
    let hit = notes.iter().find_map(|f| match f {
        SetupFinding::PartInWorkholding { fixture, volume, .. } if fixture == "vise" => Some(*volume),
        _ => None,
    });
    assert!(hit.is_some_and(|v| (v - 60.0 * 50.0 * 10.0).abs() < 1e-3), "{notes:?}");
}

#[test]
fn a_part_changed_since_the_jaws_were_set_is_said() {
    let dir = solids_tests::folder();
    let block = |height: i32| json!({"length": 60, "width": 50, "height": height, "corner": [0, 0, -30], "body_name": "Part"});
    let (s, mut setup) = held(dir.path(), "solid.box", block(30), JawCut { into: 5.0, clearance: 0.0, to: None });
    remember(&mut setup, &s);
    assert!(setup.workholding[0].config.cut.unwrap().to.is_some());
    assert!(!cut_with_notes(dir.path(), &s, &setup).1.contains(&said(SoftJawNote::PartChanged)));
    let mut now = Session::default();
    now.execute("solid.box", &block(29)).unwrap();
    assert!(cut_with_notes(dir.path(), &now, &setup).1.contains(&said(SoftJawNote::PartChanged)));
    // Post and the setup sheet say it too, in red.
    let posted = with_findings(setup.clone(), &now);
    let changed = said(SoftJawNote::PartChanged);
    assert!(posted.findings.contains(&changed) && changed.is_red());
    assert!(!with_findings(setup.clone(), &s).findings.contains(&changed));
    // A form that sends the fixtures again keeps it until the setup is saved.
    let mut sent = setup.workholding.clone();
    sent[0].config.cut.as_mut().unwrap().to = None;
    keep_set_to(&mut sent, &setup.workholding);
    assert_eq!(sent, setup.workholding);
}

#[test]
fn moving_the_zero_does_not_change_the_part_the_jaws_were_cut_to() {
    let dir = solids_tests::folder();
    let block = json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "body_name": "Part"});
    let (s, mut setup) = held(dir.path(), "solid.box", block, JawCut { into: 5.0, clearance: 0.0, to: None });
    remember(&mut setup, &s);
    // The zero 12.7 along X: the stock, the vise and the part all shift together in the WCS.
    setup.wcs.origin[0] += 12.7;
    setup.stock = Stock::Box { min: [-12.7, 0.0, -30.0], max: [47.3, 50.0, 0.0], tenon: None };
    let (solids, notes) = cut_with_notes(dir.path(), &s, &setup);
    assert!(!notes.contains(&said(SoftJawNote::PartChanged)), "{notes:?}");
    for v in lost(&solids) {
        assert!((v - 3000.0).abs() < 1e-3, "{v}");
    }
}

#[test]
fn soft_jaws_that_hold_nothing_here_say_they_are_not_cut() {
    let dir = solids_tests::folder();
    let block = json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "body_name": "Part"});
    let (s, mut setup) = held(dir.path(), "solid.box", block, JawCut { into: 5.0, clearance: 0.0, to: None });
    setup.workholding[0].at = Some(Frame { origin: [400.0, 0.0, -80.0], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] });
    let (solids, notes) = cut_with_notes(dir.path(), &s, &setup);
    assert_eq!(notes, vec![said(SoftJawNote::HoldsNothing)]);
    assert!(lost(&solids).iter().all(|v| v.abs() < 1e-6));
    assert!(with_findings(setup, &s).findings.contains(&said(SoftJawNote::HoldsNothing)));
}

#[test]
fn a_pocket_near_or_through_the_back_of_the_blank_is_said() {
    let dir = solids_tests::folder();
    let block = json!({"length": 60, "width": 50, "height": 30, "corner": [0, 0, -30], "body_name": "Part"});
    // The jaws are 20 thick.
    let (s, setup) = held(dir.path(), "solid.box", block, JawCut { into: 18.0, clearance: 0.0, to: None });
    let notes = cut_with_notes(dir.path(), &s, &setup).1;
    let left = notes.iter().find_map(|f| match f {
        SetupFinding::SoftJaws { what: SoftJawNote::ThinBehind { jaw, left }, .. } if jaw == "Fixed" => Some(*left),
        _ => None,
    });
    assert!(left.is_some_and(|l| (l - 2.0).abs() < 1e-6), "{notes:?}");
}
