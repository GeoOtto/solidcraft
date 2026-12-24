//! The shop's Haas UMC-750 and UMC-500 as [`Machine`] data, from Haas's published specifications,
//! never from another CAM product's machine files. Sources, per number:
//! - UMC-750: Haas's UMC-750 specification page (haascnc.com, machines / universal machine /
//!   UMC-750): travel 30 x 20 x 20 in, tilt +120 / -35 degrees, C 360 degrees, platter 500 mm,
//!   8,100 rpm, rapids 900 ipm, cutting 650 ipm, spindle nose to platter 4.0 in minimum.
//! - UMC-500: travel 24 x 16 x 16 in and 8,100 rpm from Haas's UMC series flyer
//!   (haascnc.com, `24.11_UMC_4_Pager.pdf`); Haas's B -35 to +120 degrees and the 4.0 in minimum
//!   spindle nose to platter clearance from Haas's UMC-500 machine layout drawing
//!   (`UMC-500_MLD_2019_07_r1.pdf`, Haas UK); platter 400 mm from the same drawing's platter
//!   view and trade press. Rapid and cutting feeds are NOT from a source: the UMC-750's are used
//!   until read off the shop's machine. B's minus limit is the shop's machine's, -30 degrees
//!   (George, 2026-12-07: "I know this machine can go -30"); the plus limit is still Haas's
//!   published +120 until read off the machine.
//! - Rotary directions: the shop's own UMCs (George, 2026-12-05).
//!
//! Machine coordinates are Haas's: home is 0 on every linear axis and travel runs negative, and
//! the Z value is the spindle gauge line. B tilts the trunnion about a line parallel to Y and C
//! turns the platter; at B = 0 the C axis is vertical and meets the B axis (Haas aligns the two to
//! intersect). Directions, confirmed on the shop's machines (2026-12-05): B+90 turns the platter
//! to face the machine's left (-X), and C+ turns the platter clockwise seen from above. A positive
//! angle turns the table right-handed about the axis `direction`, so B is about -Y and C about -Z.
//!
//! Where the B and C axes sit (the pivot) differs per machine: Haas measures it into Settings 255
//! (B centreline X), 256 (C centreline Y) and 257 (B centreline Z), from home, in machine
//! coordinates of the gauge line. The pivots here are the shop's own machines' settings, read off
//! their controls by George (photos, 2026-12-07), so `pivot_measured` is true:
//! - UMC-750 (5X-01): 255 -12.8579 in, 256 -10.0501 in, 257 -18.6935 in; Setting 254 (the
//!   distance between the rotary centres) -0.0014 in.
//! - UMC-500 (5X-02): 255 -10.3516 in, 256 -8.0030 in, 257 -17.0252 in; Setting 254 0.0003 in.
//!
//! Setting 254 is left out of the model (B and C are taken to meet): at 0.0014 in (0.04 mm) it is
//! far below what a travel check or the machine simulation resolves. MRZP master/slave Settings
//! 300-305 are 0 on both. A Y pivot at the middle of Y travel on both machines agrees with Haas
//! setting the C axis at the table's centre. TCPC and DWO use the control's own settings, so
//! posted programs do not depend on these; simulation and travel checks do. A machine re-measured
//! after a crash or a service visit needs its new settings here (or through [`with_mrzp`]).

use solidcraft_cam_model::{Axis, AxisKind, BodyRole, BodyShape, Machine, Primitive, RotaryLimits, TableTop};

use crate::frame::Vec3;

const INCH: f64 = 25.4;

fn degrees(d: f64) -> f64 {
    d.to_radians()
}

fn linear(address: char, direction: Vec3, travel_mm: f64) -> Axis {
    Axis {
        address,
        kind: AxisKind::Linear,
        direction,
        pivot: [0.0; 3],
        limits: RotaryLimits { min: Some(-travel_mm), max: Some(0.0) },
        model: None,
        near_limit: None,
    }
}

/// A Haas UMC with the given travels (inches), its MRZP Settings 255-257 (inches), and rapid
/// and cutting feeds (inches per minute).
#[allow(clippy::too_many_arguments)]
fn umc(id: &str, name: &str, travel_in: Vec3, b_deg: [f64; 2], mrzp_in: Vec3, platter_mm: f64, rapid_ipm: f64, max_feed_ipm: f64) -> Machine {
    let [x, y, z] = travel_in.map(|t| t * INCH);
    let pivot = mrzp_in.map(|v| v * INCH);
    let machine = Machine {
        id: id.into(),
        name: name.into(),
        post: "haas-ngc".into(),
        // From the spindle back to the frame: on the UMC the head carries X, Y and Z.
        head_axes: vec![linear('Z', [0.0, 0.0, 1.0], z), linear('Y', [0.0, 1.0, 0.0], y), linear('X', [1.0, 0.0, 0.0], x)],
        // From the frame out to the platter: the B trunnion, then the C platter it carries.
        table_axes: vec![
            Axis {
                address: 'B',
                kind: AxisKind::Rotary,
                direction: [0.0, -1.0, 0.0],
                pivot,
                limits: RotaryLimits { min: Some(degrees(b_deg[0])), max: Some(degrees(b_deg[1])) },
                model: None,
                near_limit: None,
            },
            Axis {
                address: 'C',
                kind: AxisKind::Rotary,
                direction: [0.0, 0.0, -1.0],
                pivot,
                limits: RotaryLimits { min: None, max: None },
                model: None,
                near_limit: None,
            },
        ],
        max_spindle_rpm: 8100.0,
        max_feed: max_feed_ipm * INCH,
        rapid_feed: rapid_ipm * INCH,
        // Haas changes tools at Z home with X and Y wherever they are.
        tool_change_position: None,
        tcpc: true,
        dynamic_work_offset: true,
        // Bodies for the machine check (see `bodies`): the head, measured or nominal, the nominal platter and cradle.
        models: crate::bodies::haas_head(id).into_iter().chain(crate::bodies::umc_table(pivot, platter_mm, travel_in[2])).collect(),
        rapid: Default::default(),
        spindle_gauge: [0.0; 3],
        pivot_measured: false,
        // The shop's UMC programs all post brake codes (Fusion survey: clamp codes on in every
        // program); B is the 4th axis (M10/M11) and C the 5th (M12/M13), George 2026-12-06.
        // The shop's Haas defaults (see `haas_shop_post_defaults`) with the brakes on.
        post_defaults: solidcraft_cam_model::PostOptions { rotary_clamps: true, ..crate::haas_vertical::haas_shop_post_defaults() },
        home_centre: None,
        proshop_resources: Vec::new(),
        tool_library: None,
        // On the table of both UMCs (George, 2026-12-22).
        tool_setter: Some(true),
        timing: crate::haas_vertical::haas_timing(Some(2.8), true),
        // The platter's middle is the C centerline, as the MRZP has it. Its top is not on the control.
        table: Some(TableTop {
            middle: [pivot[0], pivot[1], crate::bodies::umc_platter_top(pivot, travel_in[2])],
            size: [platter_mm; 2],
            round: true,
            measured: false,
            source: "X and Y: the C centerline, Settings 255 and 256. Top 2.0 in under the B centerline (the shop's UMC-750 Fusion definition; taken for the UMC-500 too), not measured. Haas: platter diameter.".into(),
        }),
    };
    with_mrzp(machine, pivot[0], pivot[1], pivot[2])
}

/// The Haas UMC-750 (2020): 30 x 20 x 20 in travel, B -35 to +120 degrees, C continuous, 500 mm
/// platter, 8,100 rpm, 900 ipm rapids, 650 ipm cutting, 4 in lowest spindle nose to platter;
/// pivot from the shop's machine's Settings 255-257 (see the module notes).
#[must_use]
pub fn umc_750() -> Machine {
    umc("haas-umc-750", "Haas UMC-750", [30.0, 20.0, 20.0], [-35.0, 120.0], [-12.8579, -10.0501, -18.6935], 500.0, 900.0, 650.0)
}

/// The Haas UMC-500 (2020): 24 x 16 x 16 in travel, B -30 (the shop's machine) to +120 (Haas's
/// published, not yet read off the machine) degrees, C continuous, 400 mm platter, 8,100 rpm, 4 in
/// lowest spindle nose to platter. Rapid and cutting feeds are taken as the UMC-750's until
/// confirmed from the machine; pivot from the shop's
/// machine's Settings 255-257 (see the module notes).
#[must_use]
pub fn umc_500() -> Machine {
    umc("haas-umc-500", "Haas UMC-500", [24.0, 16.0, 16.0], [-30.0, 120.0], [-10.3516, -8.0030, -17.0252], 400.0, 900.0, 650.0)
}

/// True while `machine` has a rotary axis (head or table) whose pivot is nominal, not its measured
/// MRZP: the model's `pivot_measured` flag is false, until [`with_mrzp`] or whoever enters the
/// settings sets it. Any machine with a rotary axis, under any id, counts as nominal until it says
/// otherwise. A machine with no rotary axis (a 3-axis mill) has no pivot, so it is never nominal.
#[must_use]
pub fn pivot_is_nominal(machine: &Machine) -> bool {
    let has_rotary = machine.head_axes.iter().chain(&machine.table_axes).any(|a| a.kind == AxisKind::Rotary);
    has_rotary && !machine.pivot_measured
}

/// `machine` with its B/C pivot from the control's MRZP settings, in millimetres (a machine
/// working in inches: multiply the settings by 25.4): `setting_255` the B centreline in X,
/// `setting_256` the C centreline in Y, `setting_257` the B centreline in Z, each from home. A
/// platter nobody measured was placed from the old pivot, so it moves by the same amount: the
/// table ([`Machine::table`]) and the nominal platter and cradle bodies together. A measured table
/// says where it is on the machine, whatever the settings, so then none of them move.
#[must_use]
pub fn with_mrzp(mut machine: Machine, setting_255: f64, setting_256: f64, setting_257: f64) -> Machine {
    let pivot = [setting_255, setting_256, setting_257];
    let before = machine.table_axes.iter().find(|a| a.kind == AxisKind::Rotary).map(|a| a.pivot);
    if let (Some(table), Some(before)) = (&mut machine.table, before)
        && !table.measured
    {
        let shift = |p: &mut Vec3| {
            for i in 0..3 {
                p[i] += pivot[i] - before[i];
            }
        };
        shift(&mut table.middle);
        for body in machine.models.iter_mut().filter(|b| matches!(b.role, BodyRole::Platter | BodyRole::Trunnion)) {
            let BodyShape::Primitives { shapes } = &mut body.shape else { continue };
            for shape in shapes.iter_mut().chain(&mut body.envelope) {
                match shape {
                    Primitive::Box { min, max } => {
                        shift(min);
                        shift(max);
                    }
                    Primitive::Cylinder { base, .. } | Primitive::Frustum { base, .. } => shift(base),
                }
            }
        }
    }
    for axis in &mut machine.table_axes {
        if axis.kind == AxisKind::Rotary {
            axis.pivot = pivot;
        }
    }
    machine.pivot_measured = true;
    machine
}
