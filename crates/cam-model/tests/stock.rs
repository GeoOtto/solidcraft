//! A stock sized around the part by its rule (`StockRule::stock_around`).

use solidcraft_cam_model::{Stock, StockAxis, StockRule, Tenon};

const PART: ([f64; 3], [f64; 3]) = ([0.0, 0.0, -20.0], [40.0, 30.0, 0.0]);

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-9
}

#[test]
fn a_box_grows_by_its_margins_and_rounds_evenly_below_and_on_the_sides() {
    let rule = StockRule::RelativeBox { side: 1.0, top: 0.5, bottom: 2.0, round_to: None, extra: None };
    let Stock::Box { min, max, tenon: None } = rule.stock_around(PART, None, None).unwrap() else { panic!() };
    assert_eq!((min, max), ([-1.0, -1.0, -22.0], [41.0, 31.0, 0.5]));
    // Rounded to 5: 42 x 32 x 22.5 become 45 x 35 x 25, centred in X and Y, the top kept.
    let rule = StockRule::RelativeBox { side: 1.0, top: 0.5, bottom: 2.0, round_to: Some(5.0), extra: None };
    let Stock::Box { min, max, .. } = rule.stock_around(PART, None, None).unwrap() else { panic!() };
    assert!(close(min[0], -2.5) && close(max[0], 42.5) && close(min[1], -2.5) && close(max[1], 32.5), "{min:?} {max:?}");
    assert!(close(max[2], 0.5) && close(min[2], -24.5), "{min:?} {max:?}");
}

#[test]
fn a_cylinders_radius_is_half_the_diagonal_plus_the_side() {
    // Half extents 20 and 15: a 25 reach, plus 2 on the side.
    let rule = StockRule::RelativeCylinder { side: 2.0, top: 1.0, bottom: 0.0, round_to: None };
    let Stock::Cylinder { center, radius, z_min, z_max } = rule.stock_around(PART, None, None).unwrap() else { panic!() };
    assert_eq!(center, [20.0, 15.0, 0.0]);
    assert!(close(radius, 27.0) && close(z_min, -20.0) && close(z_max, 1.0));
    // Rounded to 10 on the diameter: 54 becomes 60.
    let rule = StockRule::RelativeCylinder { side: 2.0, top: 1.0, bottom: 0.0, round_to: Some(10.0) };
    let Stock::Cylinder { radius, .. } = rule.stock_around(PART, None, None).unwrap() else { panic!() };
    assert!(close(radius, 30.0));
}

#[test]
fn a_tube_keeps_its_inner_radius_and_refuses_one_too_big() {
    let rule = StockRule::RelativeCylinder { side: 0.0, top: 0.0, bottom: 0.0, round_to: None };
    let Stock::Tube { outer_radius, inner_radius, .. } = rule.stock_around(PART, Some(10.0), None).unwrap() else { panic!() };
    assert!(close(outer_radius, 25.0) && close(inner_radius, 10.0));
    assert!(rule.stock_around(PART, Some(25.0), None).is_err());
    assert!(rule.stock_around(PART, Some(0.0), None).is_err());
}

#[test]
fn a_dovetail_tenon_rides_on_a_box_only() {
    let tenon = Tenon { width: 12.7, height: 2.032, angle: 45f64.to_radians(), along: StockAxis::X };
    let rule = StockRule::RelativeBox { side: 0.0, top: 0.0, bottom: 0.0, round_to: None, extra: None };
    let Stock::Box { tenon: kept, .. } = rule.stock_around(PART, None, Some(tenon)).unwrap() else { panic!() };
    assert_eq!(kept, Some(tenon));
    let cylinder = StockRule::RelativeCylinder { side: 0.0, top: 0.0, bottom: 0.0, round_to: None };
    assert!(cylinder.stock_around(PART, None, Some(tenon)).is_err());
}

#[test]
fn bad_input_is_refused_never_a_panic() {
    let rule = StockRule::RelativeBox { side: 0.0, top: 0.0, bottom: 0.0, round_to: None, extra: None };
    assert!(rule.stock_around(([0.0, 0.0, f64::NAN], [1.0, 1.0, 1.0]), None, None).is_err());
    assert!(rule.stock_around(([2.0, 0.0, 0.0], [1.0, 1.0, 1.0]), None, None).is_err());
    let negative = StockRule::RelativeBox { side: -1.0, top: 0.0, bottom: 0.0, round_to: None, extra: None };
    assert!(negative.stock_around(PART, None, None).is_err());
    let zero_round = StockRule::RelativeBox { side: 0.0, top: 0.0, bottom: 0.0, round_to: Some(0.0), extra: None };
    assert!(zero_round.stock_around(PART, None, None).is_err());
    let point = StockRule::RelativeCylinder { side: 0.0, top: 0.0, bottom: 0.0, round_to: None };
    assert!(point.stock_around(([1.0; 3], [1.0; 3]), None, None).is_err());
}
