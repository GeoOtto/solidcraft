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
//!
//! The spindle nose and head of the UMC-750, VM-3, VF-9 and VF-2 are measured off solid models of
//! those machines, to 0.1 in ([`measured`]); the VF-2SS has the VF-2's head (George, 2026-12-24).

use solidcraft_cam_model::{BodyMount, BodyRole, BodyShape, Machine, MachineBody, Primitive, Vec3};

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

/// How a spindle nose and head measure, inches: up from the spindle face, out from the spindle's
/// centerline, the head's front to -Y.
struct Measured {
    /// The round nose: (from, to, radius).
    nose: &'static [(f64, f64, f64)],
    /// The head, in boxes that overlap: (from, half its width in X, front, back). Its front corners
    /// are cut off, so the box that reaches furthest forward is the narrowest.
    head: &'static [(f64, f64, f64, f64)],
}

/// The heads measured, by machine id. Not in them: the coolant nozzles beside the nose, and the
/// block in front of the UMC-750's.
fn measured(id: &str) -> Option<Measured> {
    Some(match id {
        "haas-vf-2ss" => {
            Measured { nose: &[(0.0, 4.2, 2.6), (4.2, 4.7, 3.4)], head: &[(4.7, 5.2, 6.6, 17.6), (4.7, 6.3, 4.4, 17.6), (4.7, 6.8, 1.5, 17.6)] }
        }
        "haas-vm-3-2013" | "haas-vm-3-2017" => {
            Measured { nose: &[(0.0, 4.2, 2.6), (4.2, 5.4, 3.4)], head: &[(5.4, 5.2, 6.6, 26.0), (5.4, 6.3, 4.4, 26.0), (5.4, 6.8, 1.5, 26.0)] }
        }
        "haas-vf-9" => {
            Measured { nose: &[(0.0, 4.2, 2.6), (4.2, 5.1, 3.4)], head: &[(5.1, 6.9, 6.6, 40.0), (5.1, 8.0, 4.4, 40.0), (5.1, 8.5, 1.5, 40.0)] }
        }
        "haas-umc-750" => Measured {
            nose: &[(0.0, 4.4, 2.6), (4.4, 6.0, 3.5), (6.0, 7.0, 3.7), (7.0, 7.5, 4.1), (7.5, 8.1, 4.5)],
            head: &[(8.1, 6.0, 9.7, 7.7), (8.1, 7.1, 7.5, 7.7), (9.1, 7.1, 7.5, 8.4)],
        },
        _ => return None,
    })
}

/// How far up the measured heads are taken: past the longest tool and holder over the lowest cut.
const MEASURED_TOP: f64 = 20.0;

/// The spindle nose and the head above it of the machine `id`, on Z (which rides Y and X on these
/// machines): as [`measured`], else the rough one.
pub(crate) fn haas_head(id: &str) -> Vec<MachineBody> {
    let Some(m) = measured(id) else { return rough_head() };
    let source = if id == "haas-vf-2ss" {
        "Measured off a solid model of a VF-2, whose head is the same, to 0.1 in. Its coolant nozzles are not in it."
    } else {
        "Measured off a solid model of the machine, to 0.1 in. What hangs beside the nose (coolant nozzles, a block) is not in it."
    };
    let z = || BodyMount::Axis { address: 'Z' };
    let ring = |&(from, to, r): &(f64, f64, f64)| Primitive::Cylinder {
        base: [0.0, 0.0, from * INCH],
        axis: [0.0, 0.0, 1.0],
        radius: r * INCH,
        height: (to - from) * INCH,
    };
    let block = |&(from, half, front, back): &(f64, f64, f64, f64)| Primitive::Box {
        min: [-half * INCH, -front * INCH, from * INCH],
        max: [half * INCH, back * INCH, MEASURED_TOP * INCH],
    };
    vec![
        body("spindle-nose", "Spindle nose", source, z(), BodyRole::SpindleNose, m.nose.iter().map(ring).collect()),
        body("head", "Spindle head", source, z(), BodyRole::Head, m.head.iter().map(block).collect()),
    ]
}

/// `machine`'s spindle nose and head. A design keeps the copy of the machine it was given, so one
/// saved before the shop's machine of that id was measured has the rough head: the measured one
/// stands in for it. One changed to anything else is used as it is.
#[must_use]
pub fn spindle_bodies(machine: &Machine) -> Vec<MachineBody> {
    let own: Vec<MachineBody> = machine.models.iter().filter(|b| matches!(b.role, BodyRole::SpindleNose | BodyRole::Head)).cloned().collect();
    if own == rough_head() { haas_head(&machine.id) } else { own }
}

/// The rough spindle nose and head of a machine not measured.
fn rough_head() -> Vec<MachineBody> {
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
    use solidcraft_cam_model::{BodyMount, BodyRole, BodyShape, Primitive, check_bodies};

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
    fn a_measured_head_is_no_guess_and_stands_in_for_the_rough_one_an_older_design_kept() {
        let rough = |m: &solidcraft_cam_model::Machine| super::spindle_bodies(m).iter().any(|b| b.source.starts_with("Nominal"));
        for m in haas_verticals().into_iter().chain([umc_750(), umc_500()]) {
            let guess = matches!(m.id.as_str(), "haas-vm-6" | "haas-smm2" | "haas-umc-500");
            assert_eq!(rough(&m), guess, "{}", m.name);
            let mut old = m.clone();
            old.models.retain(|b| !matches!(b.role, BodyRole::SpindleNose | BodyRole::Head));
            old.models.extend(super::rough_head());
            assert_eq!(super::spindle_bodies(&old), super::spindle_bodies(&m), "{}", m.name);
            // One somebody measured himself stays.
            for b in old.models.iter_mut().filter(|b| b.role == BodyRole::Head) {
                b.source = "Measured by hand".into();
            }
            assert!(super::spindle_bodies(&old).iter().any(|b| b.source == "Measured by hand"), "{}", m.name);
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
