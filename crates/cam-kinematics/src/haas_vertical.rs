//! The shop's six Haas vertical mills as [`Machine`] data: three linear axes (Z on the head, X and
//! Y on the table), no rotary, posted
//! by `haas-ngc` (one Haas NGC post serves every Haas in the shop, the 2013 VM-3's Classic
//! control included; George, 2026-12-05). Figures from Haas's published specifications, never
//! from another CAM product's machine files. Sources, per machine:
//! - VF-2SS, VM-3, VM-6, VF-9: Haas Automation UK's machine pages (haas.co.uk/machine/vf-2ss,
//!   /vm-3, /vm-6, /vf-9-40), which carry Haas's specification tables. haascnc.com's own pages
//!   could not be fetched from here; the travels of the VM-3 and VM-6 agree with Haas's machine
//!   layout drawings (haascnc.com pdp_feed `vm-3_mld_01_2022.pdf`, `vm-6_mld_01_2022.pdf`).
//! - Super Mini Mill 2: travel 20 x 16 x 14 in, 10,000 rpm, 1,200 ipm rapids, from Haas's
//!   Mini Mill 2 release (Today's Medical Developments, "Mini Mill 2 extended travels") and
//!   Haas's Mini Mill 2 layout drawing (haas.co.uk `MLD-MM2_SMM2_G_Dimensions-1.pdf`: X 20 in,
//!   Y 16 in); 833 ipm cutting and a 20-pocket carousel from Haas's Mini Mill series flyer.
//! - Tables (length x width, and spindle nose to table with Z home): VF-2SS 36 x 14 in, 24 in and
//!   VF-9 84 x 36 in, 34 in, from the pages above; VM-3 54 x 25 in (`VM-3_Dimensions.pdf`; the
//!   page says 24), 29.2 in (the page); VM-6 64 x 28 in, 34 in (`VM-6_Dimensions.pdf`); Super Mini
//!   Mill 2 40 x 14 in, 18 in (haascnc.com pdp_feed `mini mill 2_mld__2_2022.pdf`).
//!
//! These are today's published figures. The shop's machines are 2013 to 2022 builds, so a
//! number can differ on an older one (most likely spindle speed or tool count): read it off the
//! machine's own settings when one matters. Tool count has no field in [`Machine`]; it is given
//! in each function's notes for the tool library and the setup sheet.
//!
//! Machine coordinates follow the UMCs' convention: home 0, travel negative. `proshop_resources`
//! is empty: which work cell a machine is in the shop's own system is kept in the shop's file
//! (`machine_resources` in `shop-defaults.json`).

use solidcraft_cam_model::{Axis, AxisKind, Machine, MachineTiming, PostOptions, RotaryLimits, TableTop};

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

/// One Haas vertical: travel in inches, the table (its length and width, and how far it is under
/// the spindle nose with Z home) in inches, spindle rpm, rapid and cutting feed in inches a minute, and
/// whether it has a tool setter on its table (George, 2026-12-22: the VF-2SS, VM-6 and Super Mini
/// Mill 2 do; the VF-9 and both VM-3s don't).
#[allow(clippy::too_many_arguments)]
fn vertical(
    id: &str,
    name: &str,
    travel_in: [f64; 3],
    table_in: [f64; 3],
    rpm: f64,
    rapid_ipm: f64,
    max_feed_ipm: f64,
    tool_setter: bool,
    tool_change_s: Option<f64>,
) -> Machine {
    let [x, y, z] = travel_in.map(|t| t * INCH);
    Machine {
        id: id.into(),
        name: name.into(),
        post: "haas-ngc".into(),
        // The head carries only Z; the table carries X and Y (the saddle Y on the base, the table
        // X on the saddle), listed from the frame out. A joint is still the machine coordinate of
        // the tool over the table, so the table runs the other way (see cam-sim's MachineChain).
        head_axes: vec![linear('Z', [0.0, 0.0, 1.0], z)],
        table_axes: vec![linear('Y', [0.0, 1.0, 0.0], y), linear('X', [1.0, 0.0, 0.0], x)],
        max_spindle_rpm: rpm,
        max_feed: max_feed_ipm * INCH,
        rapid_feed: rapid_ipm * INCH,
        tool_change_position: None,
        tcpc: false,
        dynamic_work_offset: false,
        // The head for the machine check, measured or nominal (see `bodies`). No table body: `table` below
        // is nominal, and the vise or fixture on it is checked as the job's own body.
        models: crate::bodies::haas_head(id),
        rapid: Default::default(),
        spindle_gauge: [0.0; 3],
        // Nothing to measure: no rotary pivot.
        pivot_measured: false,
        post_defaults: haas_shop_post_defaults(),
        home_centre: None,
        proshop_resources: Vec::new(),
        tool_library: None,
        tool_setter: Some(tool_setter),
        timing: haas_timing(tool_change_s, false),
        // Taken, not published: the middle of the table is under the spindle at half of X and
        // half of Y travel.
        table: Some(TableTop {
            middle: [-x / 2.0, -y / 2.0, -table_in[2] * INCH],
            size: [table_in[0] * INCH, table_in[1] * INCH],
            round: false,
            measured: false,
            source: "Haas: table size and the most from spindle nose to table. The middle is taken as the middle of X and Y travel, not measured."
                .into(),
        }),
    }
}

/// The post options every Haas in the shop starts from (a programmer can change them per
/// program). Taken from the shop's own posted Haas programs: the Fusion survey's 99 Haas NGC
/// programs, where block numbers from N10 by 5, an optional stop before each tool change and the
/// next tool called up early are set in every one, and its VF-2SS trial programs,
/// which end by bringing the table forward (`G53 Y0.`) and write control smoothing: G187 P2
/// roughing, P3 finishing, P1 facing (a bare G187 before drilling). George keeps smoothing on (2026-12-06);
/// a programmer can turn it off per program.
#[must_use]
pub fn haas_shop_post_defaults() -> PostOptions {
    PostOptions {
        sequence_numbers: Some(5),
        sequence_start: Some(10),
        optional_stop: true,
        prestage_next_tool: true,
        park_at_end: solidcraft_cam_model::ParkAtEnd::TableForward,
        smoothing: Some(solidcraft_cam_model::ControlSmoothing { rough: 2, finish: 3, tolerance: None, face: Some(1) }),
        ..PostOptions::default()
    }
}

/// Haas VF-2SS, the first machine SolidCraft CAM is planned for: travel
/// 30 x 16 x 20 in, 12,000 rpm 40-taper, 1,400 ipm rapids, 833 ipm cutting, 30+1 side-mount
/// tool changer.
#[must_use]
pub fn vf_2ss() -> Machine {
    vertical("haas-vf-2ss", "Haas VF-2SS", [30.0, 16.0, 20.0], [36.0, 14.0, 24.0], 12_000.0, 1400.0, 833.0, true, Some(1.6))
}

/// Haas VM-3 2013, on the Classic Haas control (posted by the NGC post, which
/// runs on it): travel 40 x 26 x 25 in, 12,000 rpm 40-taper, 710 ipm rapids, 500 ipm cutting,
/// 30+1 side-mount tool changer.
#[must_use]
pub fn vm_3_2013() -> Machine {
    vertical("haas-vm-3-2013", "Haas VM-3 (2013)", [40.0, 26.0, 25.0], [54.0, 25.0, 29.2], 12_000.0, 710.0, 500.0, false, Some(2.8))
}

/// Haas VM-3 2017: as the 2013 one, on the NGC control.
#[must_use]
pub fn vm_3_2017() -> Machine {
    vertical("haas-vm-3-2017", "Haas VM-3 (2017)", [40.0, 26.0, 25.0], [54.0, 25.0, 29.2], 12_000.0, 710.0, 500.0, false, Some(2.8))
}

/// What the shop calls machine `id`, that is named `name`, as the screen says it: the two VM-3s go
/// by their letters, whatever a job saved before holds. A machine renamed in its job keeps that name.
#[must_use]
pub fn shown_name<'a>(id: &str, name: &'a str) -> &'a str {
    match (id, name) {
        ("haas-vm-3-2013", "Haas VM-3 (2013)") => "Haas VM3-A",
        ("haas-vm-3-2017", "Haas VM-3 (2017)") => "Haas VM3-B",
        _ => name,
    }
}

/// Haas VF-9: travel 84 x 40 x 30 in, 8,100 rpm 40-taper, 600 ipm rapids,
/// 500 ipm cutting, 30+1 side-mount tool changer.
#[must_use]
pub fn vf_9() -> Machine {
    vertical("haas-vf-9", "Haas VF-9", [84.0, 40.0, 30.0], [84.0, 36.0, 34.0], 8100.0, 600.0, 500.0, false, Some(2.8))
}

/// Haas VM-6: travel 64 x 32 x 30 in, 12,000 rpm 40-taper, 600 ipm rapids,
/// 500 ipm cutting, 30+1 side-mount tool changer.
#[must_use]
pub fn vm_6() -> Machine {
    vertical("haas-vm-6", "Haas VM-6", [64.0, 32.0, 30.0], [64.0, 28.0, 34.0], 12_000.0, 600.0, 500.0, true, Some(2.8))
}

/// Haas Super Mini Mill 2 (the shop's SMM2SS): travel 20 x 16 x 14 in,
/// 10,000 rpm 40-taper, 1,200 ipm rapids, 833 ipm cutting, 20-pocket carousel.
#[must_use]
pub fn super_mini_mill_2() -> Machine {
    vertical("haas-smm2", "Haas Super Mini Mill 2", [20.0, 16.0, 14.0], [40.0, 14.0, 18.0], 10_000.0, 1200.0, 833.0, true, None)
}

/// The shop's own machine with this id.
fn shop_machine(id: &str) -> Option<Machine> {
    haas_verticals().into_iter().chain([crate::umc_750(), crate::umc_500(), crate::mazak_vc_ez_16x()]).find(|m| m.id == id)
}

/// The times Haas publishes for the models it sells today (so 2.8 s is today's VM-3, not a figure
/// for the shop's 2013 one, and so for the other older machines): tool to tool from the specification table on each
/// machine's page (haas.co.uk/machines: VF-2SS 1.6 s; VM-3, VM-6, VF-9/40 and UMC-500 2.8 s;
/// haascnc.com's UMC-750 page 2.8 s). The Super Mini Mill 2 has none: Haas lists only the Super
/// Mini Mill, with a different time for each kind of tool changer. B and C 50 degrees a second
/// from both UMC pages. One block takes no less than 1 ms ("up to 1000 blocks per second",
/// haas.co.uk, "How does the Haas High Speed Machining option work?"): that is with the High Speed
/// Machining option, so a control without it is slower on very short moves. Haas publishes no acceleration, look-ahead depth or spindle start time that
/// was found (2026-12-23), so there is no field for them and the estimate says so.
pub(crate) fn haas_timing(tool_change_s: Option<f64>, rotary: bool) -> MachineTiming {
    MachineTiming { tool_change_s, rotary_rate: rotary.then(|| 50.0_f64.to_radians()), block_s: Some(0.001) }
}

/// `machine`'s own times; a job saved before they were kept carries a copy with none, so then the
/// shop's own machine of the same id gives them. Empty: nobody has said.
#[must_use]
pub fn timing(machine: &Machine) -> MachineTiming {
    if !machine.timing.is_empty() {
        return machine.timing;
    }
    shop_machine(&machine.id).map(|m| m.timing).unwrap_or_default()
}

/// Whether the tool change time used for `machine` is the maker's published one for today's model,
/// so an older machine may be slower. False with a time of its own, or none.
#[must_use]
pub fn published_tool_change(machine: &Machine) -> bool {
    let published = shop_machine(&machine.id).and_then(|m| m.timing.tool_change_s);
    published.is_some() && timing(machine).tool_change_s == published
}

/// Whether `machine` has a tool setter on its table: what it says itself, else what the shop's own
/// machine of the same id says, since a job saved before the field carries a copy with nothing in
/// it (Verify Vera on #693). `None`: nobody has said.
#[must_use]
pub fn tool_setter(machine: &Machine) -> Option<bool> {
    machine.tool_setter.or_else(|| shop_machine(&machine.id)?.tool_setter)
}

/// The six verticals, the VF-2SS first.
#[must_use]
pub fn haas_verticals() -> Vec<Machine> {
    vec![vf_2ss(), vm_3_2013(), vm_3_2017(), vf_9(), vm_6(), super_mini_mill_2()]
}
