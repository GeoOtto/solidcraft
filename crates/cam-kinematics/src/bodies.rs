//! Simple bodies for the shop's Haas machines, for the machine check in simulation: boxes and
//! cylinders that stand in for the spindle head and, on the UMCs, the platter and the trunnion
//! cradle under it. Machine coordinates with every joint at zero (Haas: home, the gauge line at
//! the origin), mm.
//!
//! These are NOMINAL. Haas publishes the travels, the platter diameter and the 4.0 in lowest
//! spindle nose to platter, and the MRZP settings place the rotary axes; it publishes no size for
//! the spindle head or the trunnion. Those are rough sizes, each named in the body's `source`, to
//! be replaced by bodies measured off the shop's own machine model
//! (`K:\Machines\haas umc-750 use this.step`). Each body says where its numbers came from.

use solidcraft_cam_model::{BodyMount, BodyRole, BodyShape, MachineBody, Primitive, Vec3};

const INCH: f64 = 25.4;

/// Rough size of a Haas 40-taper spindle nose: a cylinder up from the gauge line (the spindle
/// face). Not published.
pub(crate) const NOSE_RADIUS: f64 = 80.0;
pub(crate) const NOSE_HEIGHT: f64 = 150.0;
/// Rough size of the head casting above the nose: a box. Not published.
pub(crate) const HEAD_HALF: f64 = 150.0;
pub(crate) const HEAD_TOP: f64 = 500.0;
/// Rough thickness of a UMC platter and of the cradle under it. Not published.
pub(crate) const PLATTER_THICKNESS: f64 = 50.0;
pub(crate) const CRADLE_DEPTH: f64 = 150.0;

fn body(id: &str, name: &str, source: &str, on: BodyMount, role: BodyRole, shapes: Vec<Primitive>) -> MachineBody {
    MachineBody { id: id.into(), name: name.into(), source: source.into(), on, role, shape: BodyShape::Primitives { shapes }, envelope: Vec::new() }
}

/// The spindle nose and the head above it, on Z (which rides Y and X on these machines).
pub(crate) fn haas_head() -> Vec<MachineBody> {
    let z = BodyMount::Axis { address: 'Z' };
    vec![
        body(
            "spindle-nose",
            "Spindle nose",
            "Nominal: a 160 mm cylinder up 150 mm from the gauge line; Haas publishes no size. Replace from the shop's machine model.",
            z,
            BodyRole::SpindleNose,
            vec![Primitive::Cylinder { base: [0.0; 3], axis: [0.0, 0.0, 1.0], radius: NOSE_RADIUS, height: NOSE_HEIGHT }],
        ),
        body(
            "head",
            "Spindle head",
            "Nominal: a 300 mm square box from 150 to 500 mm over the gauge line; Haas publishes no size. Replace from the shop's machine model.",
            z,
            BodyRole::Head,
            vec![Primitive::Box { min: [-HEAD_HALF, -HEAD_HALF, NOSE_HEIGHT], max: [HEAD_HALF, HEAD_HALF, HEAD_TOP] }],
        ),
    ]
}

/// How far the B centerline is above the platter's top on a UMC: 2.0 in (50.8 mm), from the
/// shop's own UMC-750 machine definition in Fusion ("UMC-750 CURRENT", read 2026-11-29: C center
/// at the origin, B centerline at Z +50.8 mm). It agrees with the same definition's Z travel: at
/// Z home the gauge line is 525.6 mm over the platter, and the MRZP puts B 474.8 mm under home.
pub(crate) const B_OVER_PLATTER: f64 = 2.0 * INCH;

/// The Z of a UMC platter's top, machine coordinates: [`B_OVER_PLATTER`] under the B centerline, or
/// Haas's published 4.0 in under the spindle nose at the bottom of Z travel (`z_travel_in`),
/// whichever is higher.
pub(crate) fn umc_platter_top(pivot: Vec3, z_travel_in: f64) -> f64 {
    (pivot[2] - B_OVER_PLATTER).max(-(z_travel_in + 4.0) * INCH)
}

/// A UMC's platter (on C) and the trunnion cradle under it (on B). `pivot` is where B and C meet
/// (MRZP), `platter_dia_mm` Haas's platter size. Its top is [`umc_platter_top`]:
/// the higher of its two figures, the safe side for the check.
pub(crate) fn umc_table(pivot: Vec3, platter_dia_mm: f64, z_travel_in: f64) -> Vec<MachineBody> {
    let top = umc_platter_top(pivot, z_travel_in);
    let r = platter_dia_mm / 2.0;
    let bottom = top - PLATTER_THICKNESS;
    vec![
        body(
            "platter",
            "Platter",
            "Haas: platter diameter. Top 2.0 in under the B centerline (the shop's UMC-750 Fusion definition; taken for the UMC-500 too); thickness 50 mm nominal.",
            BodyMount::Axis { address: 'C' },
            BodyRole::Platter,
            vec![Primitive::Cylinder { base: [pivot[0], pivot[1], bottom], axis: [0.0, 0.0, 1.0], radius: r, height: PLATTER_THICKNESS }],
        ),
        body(
            "cradle",
            "Trunnion cradle",
            "Nominal: a box the platter's width, 150 mm deep under it; Haas publishes no size. Replace from the shop's machine model.",
            BodyMount::Axis { address: 'B' },
            BodyRole::Trunnion,
            vec![Primitive::Box { min: [pivot[0] - r, pivot[1] - r, bottom - CRADLE_DEPTH], max: [pivot[0] + r, pivot[1] + r, bottom] }],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use solidcraft_cam_model::{BodyMount, BodyShape, Primitive, check_bodies};

    use crate::haas_vertical::haas_verticals;
    use crate::umc::{umc_500, umc_750};

    #[test]
    fn every_haas_machine_carries_bodies_that_pass_the_body_rules_and_say_where_they_came_from() {
        for m in haas_verticals().into_iter().chain([umc_750(), umc_500()]) {
            assert!(check_bodies(&m).is_ok(), "{}: {:?}", m.name, check_bodies(&m));
            assert!(m.models.iter().any(|b| b.id == "spindle-nose"), "{}", m.name);
            assert!(m.models.iter().all(|b| !b.source.is_empty() && !matches!(b.on, BodyMount::Unassigned)), "{}", m.name);
        }
    }

    #[test]
    fn a_umc_platter_sits_on_c_at_the_pivot_two_inches_under_the_b_centerline() {
        for (m, dia) in [(umc_750(), 500.0), (umc_500(), 400.0)] {
            let pivot = m.table_axes[1].pivot;
            let p = m.models.iter().find(|b| b.id == "platter").unwrap();
            assert_eq!(p.on, BodyMount::Axis { address: 'C' });
            let BodyShape::Primitives { shapes } = &p.shape else { panic!() };
            let [Primitive::Cylinder { base, radius, height, .. }] = shapes.as_slice() else { panic!("{shapes:?}") };
            assert_eq!((base[0], base[1]), (pivot[0], pivot[1]), "{}", m.name);
            assert!((radius * 2.0 - dia).abs() < 1e-9);
            // 2.0 in under B: on the UMC-750 that is 525.6 mm under home, as the shop's Fusion
            // definition has it (head 610 over the platter, less its Z top of 84.385).
            let top = base[2] + height;
            assert!((pivot[2] - 50.8 - top).abs() < 1e-9, "{} {top}", m.name);
            if m.id == "haas-umc-750" {
                assert!((top - (84.385 - 610.0)).abs() < 0.1, "{top}");
            }
            let c = m.models.iter().find(|b| b.id == "cradle").unwrap();
            assert_eq!(c.on, BodyMount::Axis { address: 'B' });
        }
    }
}
