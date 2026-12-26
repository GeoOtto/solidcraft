//! What holds the stock: jaw tops, held and open sides, one stock in several vises, and what is
//! said when there is no answer or a doubtful one.

use solidcraft_cam_fixture::holding::{HoldNote, JawsAbove, JawsOver, StockHolding, on_the_part, stock_holding};
use solidcraft_cam_fixture::{StockBox, place};
use solidcraft_cam_model::{
    FixtureConfig, FixtureDef, FixtureKind, FixtureUse, Frame, JawCut, JawGrip, JawSet, ModelRef, Opening, Parallels, QuarterTurn, Seat,
    SetupFinding, Slide, Stock, StockAxis, Tenon,
};
use solidcraft_math::{Rigid3, Vec3};

const X: [f64; 3] = [1.0, 0.0, 0.0];
const Z: [f64; 3] = [0.0, 0.0, 1.0];

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

fn at(origin: [f64; 3]) -> Option<Frame> {
    Some(Frame { origin, x_axis: X, z_axis: Z })
}

/// The bed of the jaws 50 mm up, jaws 40 high and 120 long, the fixed jaw's face on y = 0.
fn vise() -> FixtureDef {
    FixtureDef {
        proshop: None,
        id: "vise".into(),
        name: "Vise".into(),
        kind: FixtureKind::Vise,
        source: "test".into(),
        model: ModelRef { path: "vise.step".into(), sha256: "0".repeat(64) },
        parts: vec![],
        slide: Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 200.0, centering: false }),
        jaw_sets: vec![],
        seat: Some(Seat { frame: Frame { origin: [0.0, 0.0, 50.0], x_axis: X, z_axis: Z }, jaw_height: 40.0, jaw_width: Some(120.0) }),
        mounts: vec![],
        stations: vec![],
        min_grip: None,
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    }
}

fn config(grip: f64) -> FixtureConfig {
    FixtureConfig {
        name: String::new(),
        jaw_set: None,
        plain_jaws: false,
        gripper: false,
        opening: Opening::ToStock,
        grip: Some(grip),
        turn: QuarterTurn::R0,
        on: None,
        parallels: None,
        cut: None,
        reversed: None,
    }
}

fn used(id: &str, def: FixtureDef, config: FixtureConfig, at: Option<Frame>) -> FixtureUse {
    FixtureUse { id: id.into(), def, config, at, offset: None, idle: false, group: None, joined: None, piece: None, jaws: None }
}

/// 400 x 60 x 30, its top at Z 0.
const LONG: StockBox = ([0.0, 0.0, -30.0], [400.0, 60.0, 0.0]);

fn long_stock() -> Stock {
    Stock::Box { min: LONG.0, max: LONG.1, tenon: None }
}

fn holding(uses: &[FixtureUse], stock: &Stock) -> StockHolding {
    stock_holding(uses, stock, None, &place(uses, stock, None).unwrap())
}

/// A second vise on a place of its own, its jaws typed to `open`: on the table under the first.
fn second(x: f64, open: f64) -> FixtureUse {
    let config = FixtureConfig { opening: Opening::Value { mm: open }, ..config(10.0) };
    used("vise-2", vise(), config, at([x, 0.0, -110.0]))
}

#[test]
fn one_vise_names_its_jaw_top_and_its_sides_however_it_is_turned() {
    let stock = long_stock();
    let h = holding(&[used("", vise(), config(10.0), None)], &stock);
    assert!(h.none.is_none() && h.cautions.is_empty(), "{h:?}");
    assert!(near(h.jaw_top_z().unwrap(), -20.0), "{h:?}");
    assert_eq!(h.held_sides(), Some([[0.0, -1.0], [0.0, 1.0]]), "the fixed jaw first");
    assert_eq!(h.open_sides(), Some([[-1.0, 0.0], [1.0, 0.0]]));
    let hold = &h.holds[0];
    assert!(near(hold.width, 60.0) && near(hold.between, 60.0) && near(hold.grip, 10.0) && near(hold.to_bed, 40.0), "{hold:?}");
    // Turned a quarter: across the long way. Turned half: the fixed jaw on the other side.
    for (turn, fixed) in [(QuarterTurn::R90, [1.0, 0.0]), (QuarterTurn::R180, [0.0, 1.0]), (QuarterTurn::R270, [-1.0, 0.0])] {
        let c = FixtureConfig { turn, ..config(10.0) };
        let h = holding(&[used("", vise(), c, None)], &stock);
        let [f, m] = h.held_sides().unwrap();
        assert!((0..2).all(|k| near(f[k], fixed[k]) && near(m[k], -fixed[k])), "{turn:?} {f:?} {m:?}");
        assert!(near(h.jaw_top_z().unwrap(), -20.0));
    }
    // The slide drawn the other way: the fixed jaw is at the back.
    let mut flipped = vise();
    flipped.slide = flipped.slide.map(|s| Slide { axis: [0.0, -1.0, 0.0], ..s });
    assert_eq!(holding(&[used("", flipped, config(10.0), None)], &stock).held_sides().unwrap()[0], [0.0, 1.0]);
}

#[test]
fn a_point_is_at_a_jaw_below_its_top_and_within_its_width() {
    let stock = long_stock();
    let h = holding(&[used("", vise(), config(10.0), None)], &stock);
    // The jaws are 120 long at the stock's middle, x 140 to 260, their tops at z -20.
    assert_eq!(h.beside_jaw([200.0, -5.0, -25.0]), Some(true));
    assert_eq!(h.beside_jaw([200.0, 65.0, -25.0]), Some(true));
    assert_eq!(h.beside_jaw([200.0, -5.0, -15.0]), Some(false), "over the jaw");
    assert_eq!(h.beside_jaw([100.0, -5.0, -25.0]), Some(false), "past the end of the jaw");
    assert_eq!(h.beside_jaw([200.0, 30.0, -25.0]), Some(false), "between the jaws");
    let mut unmeasured = vise();
    unmeasured.seat = unmeasured.seat.map(|s| Seat { jaw_width: None, ..s });
    let h = holding(&[used("", unmeasured, config(10.0), None)], &stock);
    assert_eq!(h.beside_jaw([200.0, -5.0, -25.0]), None, "the jaw width is not known");
    assert_eq!(h.beside_jaw([200.0, -5.0, -15.0]), Some(false), "over the jaw whatever its width");
}

#[test]
fn one_part_in_two_vises_is_held_by_both() {
    let stock = long_stock();
    // The first is placed by the stock at x 200; the second closed on it at x 60.
    let first = used("", vise(), config(10.0), None);
    let h = holding(&[first.clone(), second(60.0, 60.0)], &stock);
    assert_eq!(h.holds.iter().map(|h| h.fixture.as_str()).collect::<Vec<_>>(), ["vise", "vise-2"], "{h:?}");
    assert!(h.cautions.is_empty(), "{h:?}");
    assert!(near(h.jaw_top_z().unwrap(), -20.0));
    assert!(h.held_sides().is_some() && h.open_sides().is_some());
    assert_eq!(h.beside_jaw([60.0, -5.0, -25.0]), Some(true), "at the second vise's jaw");
    // The second stands .5 mm higher: the highest jaw top, and it is said.
    let mut higher = second(60.0, 60.0);
    higher.at = at([60.0, 0.0, -109.5]);
    let mut h = holding(&[first.clone(), higher], &stock);
    h.compare_tops();
    assert!(near(h.jaw_top_z().unwrap(), -19.5) && h.cautions == [HoldNote::TopsDiffer], "{h:?}");
    // Its jaws not closed on the stock: the first still answers, and the second is said.
    let h = holding(&[first.clone(), second(60.0, 80.0)], &stock);
    assert_eq!((h.holds.len(), h.cautions.clone()), (1, vec![HoldNote::NotTouching { fixture: "vise-2".into() }]), "{h:?}");
    // Standing clear of the stock it has nothing to do with it.
    let h = holding(&[first.clone(), second(700.0, 60.0)], &stock);
    assert!(h.holds.len() == 1 && h.cautions.is_empty(), "{h:?}");
    // Placed by the same stock, it isn't really there.
    let h = holding(&[first, used("vise-2", vise(), config(10.0), None)], &stock);
    assert_eq!(h.cautions, [HoldNote::SamePlace { fixture: "vise-2".into(), first: "vise".into() }]);
    assert_eq!(h.cautions[0].to_string(), "vise-2 and vise claim this stock at the same spot: give vise-2 its own place");
    assert!(h.jaw_top_z().is_some());
}

#[test]
fn vises_that_hold_different_sides_give_no_sides_but_still_a_height() {
    let stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [60.0, 60.0, 0.0], tenon: None };
    // The second turned a quarter on its place: its slide along -X, its fixed jaw at x 60.
    let mut turned = second(0.0, 60.0);
    turned.at = Some(Frame { origin: [60.0, 30.0, -110.0], x_axis: [0.0, 1.0, 0.0], z_axis: Z });
    let h = holding(&[used("", vise(), config(10.0), None), turned], &stock);
    assert_eq!((h.holds.len(), h.cautions.clone()), (2, vec![HoldNote::SidesDiffer]), "{h:?}");
    assert!(h.held_sides().is_none() && h.open_sides().is_none() && h.jaw_top_z().is_some());
}

#[test]
fn no_answer_always_says_why() {
    let stock = long_stock();
    assert_eq!(holding(&[], &stock).none, Some(HoldNote::NothingModelled));
    let bare = FixtureDef { kind: FixtureKind::Plate, seat: None, slide: None, ..vise() };
    let h = holding(&[used("", bare, FixtureConfig { grip: None, ..config(1.0) }, at([0.0; 3]))], &stock);
    assert_eq!(h.none, Some(HoldNote::NoJaws));
    assert!(h.jaw_top_z().is_none() && h.held_sides().is_none() && h.open_sides().is_none() && h.beside_jaw([0.0; 3]).is_none());
    // The one the stock places, with its jaws typed open past it.
    let wide = FixtureConfig { opening: Opening::Value { mm: 80.0 }, ..config(10.0) };
    assert_eq!(holding(&[used("", vise(), wide, None)], &stock).none, Some(HoldNote::NotTouching { fixture: "vise".into() }));
    // A body stock whose box was not given.
    let one = [used("", vise(), config(10.0), None)];
    let placement = place(&one, &stock, None).unwrap();
    let h = stock_holding(&one, &Stock::Body { body: "Casting".into(), also: vec![] }, None, &placement);
    assert!(matches!(h.none, Some(HoldNote::NotPlaced(_))), "{h:?}");
}

#[test]
fn the_higher_of_the_typed_and_the_real_jaw_top_is_given_and_said() {
    let h = holding(&[used("", vise(), config(10.0), None)], &long_stock());
    let with = |top: Result<f64, String>| {
        let mut h = h.clone();
        h.measured("vise", top);
        (h.jaw_top_z().unwrap(), h.cautions)
    };
    assert_eq!(with(Ok(-19.95)).1, [], "within .004 in");
    let (z, said) = with(Ok(-15.0));
    assert!(near(z, -15.0) && matches!(&said[..], [HoldNote::ModelHigher { by, .. }] if near(*by, 5.0)), "{z} {said:?}");
    let (z, said) = with(Ok(-22.0));
    assert!(near(z, -20.0) && matches!(&said[..], [HoldNote::TypedHigher { by, .. }] if near(*by, 2.0)), "{z} {said:?}");
    for bad in [Err("its model is missing".to_string()), Ok(f64::NAN)] {
        let (z, said) = with(bad);
        assert!(near(z, -20.0) && matches!(&said[..], [HoldNote::TypedOnly { .. }]), "{z} {said:?}");
    }
    // A point just under a tall jaw's real top is at the jaw.
    let mut tall = h.clone();
    tall.measured("vise", Ok(-15.0));
    assert_eq!((h.beside_jaw([200.0, -5.0, -16.0]), tall.beside_jaw([200.0, -5.0, -16.0])), (Some(false), Some(true)));
}

#[test]
fn a_tilted_operation_gets_no_answer_and_a_turned_one_gets_its_own_sides() {
    let h = holding(&[used("", vise(), config(10.0), None)], &long_stock());
    let tilted = h.in_frame(&Rigid3 { x: Vec3::X, y: Vec3::Z, z: -Vec3::Y, shift: Vec3::ZERO });
    assert!(tilted.none.is_none() && tilted.holds.len() == 1);
    assert!(tilted.jaw_top_z().is_none() && tilted.held_sides().is_none() && tilted.open_sides().is_none() && tilted.beside_jaw([0.0; 3]).is_none());
    let upside_down = h.in_frame(&Rigid3 { x: Vec3::X, y: -Vec3::Y, z: -Vec3::Z, shift: Vec3::ZERO });
    assert!(upside_down.jaw_top_z().is_none());
    // A quarter turn about the tool, the zero 5 mm lower.
    let turned = h.in_frame(&Rigid3 { x: Vec3::Y, y: -Vec3::X, z: Vec3::Z, shift: Vec3::new(0.0, 0.0, 5.0) });
    assert!(near(turned.jaw_top_z().unwrap(), -15.0));
    let [f, _] = turned.held_sides().unwrap();
    assert!(near(f[0], 1.0) && near(f[1], 0.0), "{f:?}");
}

#[test]
fn a_dovetail_and_gripper_lips_are_closed_on_what_they_grip() {
    let set = |name: &str, grips, height: f64, grip_inset| JawSet {
        name: name.into(),
        fixed_bodies: vec![],
        moving_bodies: vec![],
        seat: vise().seat.map(|s| Seat { jaw_height: height, ..s }),
        grips,
        model: None,
        frame: None,
        replaces: vec![],
        grip_inset,
    };
    let def = FixtureDef { jaw_sets: vec![set("lips", JawGrip::Gripper, 3.0, Some(1.5))], ..vise() };
    let c = FixtureConfig { gripper: true, grip: None, ..config(1.0) };
    let h = holding(&[used("", def, c, None)], &long_stock());
    let hold = &h.holds[0];
    assert_eq!((hold.jaw_set.as_deref(), &hold.grips), (Some("lips"), &JawGrip::Gripper));
    assert!(near(hold.width, 60.0) && near(hold.between, 57.0) && near(hold.grip, 3.0), "{hold:?}");
    // Soft jaws standing forward of their own faces leave no room beside the stock, and cut into
    // it they are nearer each other by what they are cut.
    for (into, between) in [(0.0, 60.0), (5.0, 50.0)] {
        let def = FixtureDef { jaw_sets: vec![set("soft", JawGrip::Plain, 40.0, Some(-15.0))], ..vise() };
        let cut = Some(solidcraft_cam_model::JawCut { into, clearance: 0.0, to: None });
        let c = FixtureConfig { jaw_set: Some("soft".into()), cut, ..config(10.0) };
        let hold = holding(&[used("", def, c, None)], &long_stock()).holds.remove(0);
        assert!(near(hold.width, 60.0) && near(hold.between, between), "{hold:?}");
    }
    // Plain jaws on dovetail stock close on the tenon, the stock's step on their tops.
    let tenon = Tenon { width: 40.0, height: 2.0, angle: 0.35, along: StockAxis::X };
    let stock = Stock::Box { min: [0.0, 0.0, -30.0], max: [400.0, 60.0, 0.0], tenon: Some(tenon) };
    let h = holding(&[used("", vise(), FixtureConfig { grip: None, ..config(1.0) }, None)], &stock);
    assert!(near(h.jaw_top_z().unwrap(), -28.0) && near(h.holds[0].width, tenon.far_width()), "{h:?}");
}

#[test]
fn jaws_above_the_stock_or_the_part_are_named_with_how_much() {
    let stock = long_stock();
    let over = |grip: f64, top: Option<f64>| {
        let part = top.map(|z| ([0.0, 0.0, -30.0], [400.0, 60.0, z]));
        holding(&[used("", vise(), config(grip), None)], &stock).jaws_above(&LONG, part.as_ref())
    };
    // Stock 30 tall from z -30: jaws 10 deep on it stand well under it and the part.
    assert!(over(10.0, Some(-1.0)).is_empty());
    let by = |got: Vec<JawsAbove>, over: JawsOver, by: f64| {
        assert!(matches!(&got[..], [a] if a.fixture == "vise" && a.over == over && near(a.by, by)), "{got:?}");
    };
    by(over(36.0, Some(-1.0)), JawsOver::Stock, 6.0);
    by(over(28.0, Some(-5.0)), JawsOver::Part, 3.0);
    assert!(over(28.0, None).is_empty(), "no part to stand above");
    assert!(over(30.05, None).is_empty(), "level, within the tolerance");
}

/// George's 2-10865 (12-24): a .375 bar with .100 under the part, held .1875 deep, put the jaws
/// where the outside gets cut.
#[test]
fn jaws_up_the_side_of_a_part_with_bar_under_it_are_said() {
    let stock = long_stock();
    let over = |c: FixtureConfig, part: StockBox| holding(&[used("", vise(), c, None)], &stock).jaws_above(&LONG, Some(&part));
    let part = |under: f64, side: f64| ([5.0, side, -30.0 + under], [395.0, 60.0 - side, -1.0]);
    let got = over(config(4.7625), part(2.54, 2.0));
    assert!(matches!(&got[..], [a] if a.over == JawsOver::PartBottom && near(a.by, 4.7625 - 2.54)), "{got:?}");
    assert!(over(config(2.5), part(2.54, 2.0)).is_empty(), "held by the bar alone");
    // Its sides are done: the jaws hold the part itself.
    assert!(over(config(10.0), part(2.54, 0.0)).is_empty());
    // A skim under it is no bar to hold: how much of its sides is out of reach is said, never red.
    let got = over(config(10.0), part(0.5, 2.0));
    assert!(matches!(&got[..], [a] if a.over == JawsOver::PartSides && near(a.by, 9.5)), "{got:?}");
    assert!(!SetupFinding::JawsOnPartSides { fixture: "vise".into(), by: 9.5 }.is_red());
    // Stock past the part only where no jaw is.
    assert!(over(config(10.0), ([5.0, 0.0, -20.0], [395.0, 60.0, -1.0])).is_empty());
    let cut = Some(JawCut { into: 1.5, clearance: 0.0, to: None });
    assert!(over(FixtureConfig { cut, ..config(10.0) }, part(2.54, 2.0)).is_empty(), "jaws cut to the part");
}

/// On the sheet: the jaws above the stock or the part, and stock off the bed that no parallels
/// carry.
#[test]
fn heights_worth_a_word_are_findings_for_the_sheet() {
    let stock = long_stock();
    let said = |c: FixtureConfig, top: Option<f64>| {
        let uses = [used("", vise(), c, None)];
        let part = top.map(|z| ([0.0, 0.0, -30.0], [400.0, 60.0, z]));
        holding(&uses, &stock).height_findings(&uses, &LONG, part.as_ref())
    };
    let full = vise().seat.unwrap().jaw_height;
    let off_bed = |f: &SetupFinding, up: f64| matches!(f, SetupFinding::StockAboveBed { fixture, by } if fixture == "vise" && near(*by, up));
    let low = said(config(10.0), Some(-1.0));
    assert!(matches!(&low[..], [f] if off_bed(f, full - 10.0)), "{low:?}");
    let parallels = Some(Parallels { height: 30.0, fixed_thickness: 6.0, moving_thickness: 6.0, length: None });
    assert_eq!(said(FixtureConfig { parallels, grip: None, ..config(10.0) }, Some(-1.0)), vec![], "parallels carry it");
    let cut = Some(JawCut { into: 1.5, clearance: 0.0, to: None });
    assert_eq!(said(FixtureConfig { cut, ..config(10.0) }, Some(-1.0)), vec![], "its own pocket carries it");
    let high = said(config(36.0), Some(-1.0));
    assert!(matches!(&high[0], SetupFinding::JawsAboveStock { by, .. } if near(*by, 6.0)), "{high:?}");
    let part = said(config(28.0), Some(-5.0));
    assert!(matches!(&part[0], SetupFinding::JawsAbovePart { by, .. } if near(*by, 3.0)), "{part:?}");
}

/// George's 2-10865 (12-24), its second side: a 1.25 bar cut to a 1.000 part, and the vise stayed
/// open to the bar with the part loose in it.
#[test]
fn a_vise_closes_on_the_part_an_earlier_setup_cut() {
    let bar = ([0.0, 0.0, -9.525], [57.15, 31.75, 0.0]);
    let part = ([3.175, 3.175, -6.985], [53.975, 28.575, -2.54]);
    let held = |opening: Opening, turn: QuarterTurn| on_the_part(&[used("", vise(), FixtureConfig { opening, turn, ..config(4.0) }, None)], bar, &part);
    let on_part = ([3.175, 3.175, -6.985], [53.975, 28.575, 0.0]);
    assert_eq!(held(Opening::ToPart, QuarterTurn::R0), on_part, "its sides and bottom, the stock's top");
    assert_eq!(held(Opening::ToStock, QuarterTurn::R0), bar);
    // On what is left past the part's sides: never wider than the bar, never inside the part.
    let left = ([3.175, 2.413, -6.985], [57.15, 28.575, 0.0]);
    assert_eq!(held(Opening::ToLeft { past: [-1.0, 0.762, 99.0, f64::NAN] }, QuarterTurn::R0), left);
    // One typed round the part is the part's; one saved before that stays where it was.
    assert_eq!(held(Opening::ValueOnPart { mm: 25.4 }, QuarterTurn::R90), on_part);
    assert_eq!(held(Opening::Value { mm: 25.4 }, QuarterTurn::R0), bar);
    // Nothing of the part in the bar, or no vise that holds it.
    let away = ([100.0, 0.0, -5.0], [120.0, 20.0, -1.0]);
    let uses = [used("", vise(), FixtureConfig { opening: Opening::ToPart, ..config(4.0) }, None)];
    assert_eq!(on_the_part(&uses, bar, &away), bar);
    assert_eq!(on_the_part(&[], bar, &part), bar);
    // Placed, both jaws are on the part and it is as wide as the opening.
    let stock = Stock::FromSetup { setup: "op50".into(), cuts: vec![], tenon: None };
    let placed = place(&uses, &stock, Some(on_the_part(&uses, bar, &part))).unwrap();
    assert!(placed.fixtures[0].opening.is_some_and(|mm| near(mm, 25.4)), "{:?}", placed.fixtures);
    // A typed opening is where the jaws are: off the part, they don't hold it, and it says so.
    for (mm, holds) in [(25.4, true), (28.0, false), (24.0, false)] {
        let uses = [used("", vise(), FixtureConfig { opening: Opening::ValueOnPart { mm }, ..config(4.0) }, None)];
        let held = on_the_part(&uses, bar, &part);
        let placed = place(&uses, &stock, Some(held)).unwrap();
        let off = placed.findings.iter().any(|f| matches!(f, SetupFinding::OpeningNotOnStock { opening, stock, .. } if *opening == mm && near(*stock, 25.4)));
        assert_eq!((off, stock_holding(&uses, &stock, Some(held), &placed).holds.is_empty()), (!holds, !holds), "{mm}: {:?}", placed.findings);
    }
}
