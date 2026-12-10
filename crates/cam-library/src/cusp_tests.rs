use super::*;

#[test]
fn a_spacing_and_its_cusp_height_give_each_other_back() {
    // A quarter-inch ball, 0.010 in apart: s² / 8 rho, 0.0001 in high.
    let inch = 25.4;
    let rho = 0.125 * inch;
    let h = height(rho, 0.010 * inch).unwrap_or_default();
    assert!((h / inch - 0.0001).abs() < 1e-6, "{}", h / inch);
    let s = spacing(rho, h).unwrap_or_default();
    assert!((s - 0.010 * inch).abs() < 1e-9, "{s}");
    for spacing_mm in [0.01, 0.1, 0.5, 1.0, 3.0, 6.0] {
        let h = height(3.175, spacing_mm).unwrap_or_default();
        assert!((spacing(3.175, h).unwrap_or_default() - spacing_mm).abs() < 1e-9, "{spacing_mm}");
    }
    // Wider than the end: the ridge is the whole radius, and that radius asks for the end's width.
    assert_eq!(height(2.0, 5.0), Some(2.0));
    assert_eq!(spacing(2.0, 3.0), Some(4.0));
    assert_eq!((height(0.0, 1.0), height(2.0, f64::NAN), spacing(-1.0, 0.1), spacing(2.0, 0.0)), (None, None, None, None));
}
