//! The shop's Mazak VC-Ez 16X as [`Machine`] data, from Mazak's published specifications, never
//! from another CAM product's machine files. Sources, per number:
//! - Mazak's VC-Ez X product page (mazak.com, products / VC-Ez X) and the dealer brochure built
//!   from Mazak's sheet (A.W. Miller, `VC-EzX-5-25.pdf`): travel X 27.76 in (705 mm), Y 16.14 in
//!   (410 mm), Z 16.14 in (410 mm); tilt -110 to +40 degrees; C 360 degrees; table 15.75 in
//!   (400 mm); 12,000 rpm spindle (15,000 and 20,000 optional; the shop's not confirmed);
//!   rapids 1,260 ipm in X, Y and Z; MAZATROL SmoothEz 5 control.
//! - Mazak's operating manual (CD55SG0011E) spec table: B -110 to +40 degrees, C 360 degrees.
//! - C direction from the shop's own machine (George, 2026-12-07, proshop-project #25): C+ turns
//!   the table clockwise seen from above, the same as the UMCs, so C is about -Z.
//! - B direction NOT yet confirmed. The answer on #25 said "B+90 faces the table left", but B+90
//!   is outside the manual's -110..+40 (the shop's Fusion definition reads -40..+110, the other
//!   sign), so it may have been read as the UMC's question. B stays about -Y, like the UMCs, as a
//!   placeholder until George says which way the table faces at B-90.
//! - Cutting feed 1 to 8,000 mm/min (315 ipm) in X, Y and Z, from the operating manual's table
//!   1-1 as read on proshop-project #25 (2026-12-07; the text copy's columns may be shifted, so
//!   likely until checked against the PDF). Rotary speeds read there too: B rapid 40 rpm / cut
//!   16 rpm, C rapid 50 rpm / cut 31 rpm (not modelled yet).
//! - NOT from a source: the pivot. Tool tip control (G43.4) is installed (#25), but `tcpc` and
//!   `dynamic_work_offset` stay false until the Mazak post posts under it: the post solves no
//!   rotary moves and checks only that a tilted plane's angles are within B's travel.
//!
//! The machine is a C-frame vertical with the trunnion on the table. Like the UMCs it is
//! modelled by relative motion: three linear head axes and the B/C table, which gives the same
//! tool-to-part moves. Machine coordinates follow the UMCs' convention (home 0, travel negative).
//! The pivot is nominal (travel centre in X, Y and Z) and `pivot_measured` is false, so every
//! simulation and travel check on it says it is nominal.

use solidcraft_cam_model::{Axis, AxisKind, Machine, PostOptions, RotaryLimits};

const INCH: f64 = 25.4;

fn linear(address: char, direction: [f64; 3], travel_mm: f64) -> Axis {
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

fn rotary(address: char, direction: [f64; 3], pivot: [f64; 3], limits: RotaryLimits) -> Axis {
    Axis { address, kind: AxisKind::Rotary, direction, pivot, limits, model: None, near_limit: None }
}

/// The Mazak VC-Ez 16X: 705 x 410 x 410 mm travel, B -110 to +40 degrees, C continuous, 400 mm
/// table, 12,000 rpm, 1,260 ipm rapids, posted by `mazak-smooth`. C's direction is from the
/// shop's machine; B's direction and the pivot are placeholders (see the module notes).
#[must_use]
pub fn mazak_vc_ez_16x() -> Machine {
    let (x, y, z) = (705.0, 410.0, 410.0);
    // Nominal until measured: the middle of travel.
    let pivot = [-x / 2.0, -y / 2.0, -z / 2.0];
    let rapid = 1260.0 * INCH;
    Machine {
        id: "mazak-vc-ez-16x".into(),
        name: "Mazak VC-Ez 16X".into(),
        post: "mazak-smooth".into(),
        head_axes: vec![linear('Z', [0.0, 0.0, 1.0], z), linear('Y', [0.0, 1.0, 0.0], y), linear('X', [1.0, 0.0, 0.0], x)],
        table_axes: vec![
            rotary('B', [0.0, -1.0, 0.0], pivot, RotaryLimits { min: Some((-110.0f64).to_radians()), max: Some(40.0f64.to_radians()) }),
            rotary('C', [0.0, 0.0, -1.0], pivot, RotaryLimits { min: None, max: None }),
        ],
        max_spindle_rpm: 12_000.0,
        // 8,000 mm/min cutting feed (operating manual table 1-1, see the module notes).
        max_feed: 8000.0,
        rapid_feed: rapid,
        // The shop's programs send X to machine X-27. (inches) before a tool change and before the
        // table tilts, for clearance (GeoOtto/proshop-project #25; George, 2026-12-06). The post
        // reads X alone; Z is at home by then and Y stays where it is.
        tool_change_position: Some([-27.0 * 25.4, 0.0, 0.0]),
        tcpc: false,
        dynamic_work_offset: false,
        models: Vec::new(),
        rapid: Default::default(),
        spindle_gauge: [0.0; 3],
        pivot_measured: false,
        // Smoothing (G61.1 around finishing sections) stays the programmer's choice per program;
        // the Mazak post makes none of the Haas table moves.
        // Block numbers as in the shop's other programs.
        post_defaults: PostOptions {
            sequence_numbers: Some(5),
            sequence_start: Some(10),
            smoothing: None,
            park_at_end: solidcraft_cam_model::ParkAtEnd::Stay,
            ..PostOptions::default()
        },
        home_centre: None,
        proshop_resources: Vec::new(),
        tool_library: None,
        // It touches a tool setter to check for a broken tool (George, 2026-12-22).
        tool_setter: Some(true),
        timing: Default::default(),
        // Not known: the pivot above is a placeholder, and nothing on file places the table.
        table: None,
    }
}
