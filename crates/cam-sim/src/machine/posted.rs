//! The posted program checked on its machine, in one call for the Post command: the full check
//! when the setup says where its work offsets sit on the machine, else what [`super::fit`] can
//! check without them.
//!
//! - Tool lengths come from the tool list: each length offset (H) is the tool's stick-out plus its
//!   holder's height, gauge line to tip. They are nominal until measured lengths are read (plan
//!   call 3), and a line says so.
//! - With every offset the program uses given ([`PostedOffsets`]), the program is replayed
//!   ([`super::replay`]) and checked by [`super::check_path`]: travel on every axis, and the
//!   machine's bodies, placed by the kinematics given or else by the machine's own axes
//!   ([`super::MachineChain`]). A machine whose axes cannot place them has them listed as not
//!   checked; travel is still checked.
//! - Without them, or with one the program uses missing, the windows are worked out instead.

use solidcraft_cam_model::{Machine, NcMode, NcReadBack, Tool, Vec3, WorkOffset};

use super::chain::MachineChain;
use super::fit::{PostedFit, WINDOWS_ASSUME, fit};
use super::replay::{NotChecked, ReplayOptions, replay};
use super::scene::{MachineCheck, SceneOptions, WorkBody, check_path, check_path_with};
use crate::kinematics::{KinematicsError, MachineKinematics, RigidPose};

/// Where each work offset sits on the machine (mm, machine coordinates, probed at B0 C0), as the
/// setup gives it. `None` when the setup does not say.
pub type PostedOffsets = Option<Vec<(WorkOffset, Vec3)>>;

/// What was checked.
#[derive(Clone, Debug, PartialEq)]
pub enum PostedCheck {
    /// Every offset's place was known: the whole machine check, on every line it could follow.
    Full { check: MachineCheck, not_checked: Vec<NotChecked> },
    /// Some offset's place was not known: the rotaries and machine moves exactly, and the
    /// window each offset must be probed in.
    Windows(PostedFit),
}

/// The check, and the plain lines to show beside it (what it rests on).
#[derive(Clone, Debug, PartialEq)]
pub struct PostedReport {
    pub check: PostedCheck,
    pub notes: Vec<String>,
}

/// Two lengths closer than this (mm) are the same tool length.
const SAME_LENGTH: f64 = 0.01;

/// Each length offset's tool length from the tool list: stick-out plus the holder's height (mm),
/// and a plain line for each length offset that two tools of different lengths share (the first
/// tool's length is the one checked; neither is the safe pick, since a longer tool raises the
/// spindle and a shorter one lowers it). A tool with a length that is not a number is left out
/// (its moves are then not checked, by name).
pub fn tool_lengths(tools: &[Tool]) -> (Vec<(u32, f64)>, Vec<String>) {
    let mut out: Vec<(u32, f64, u32)> = Vec::new();
    let mut notes = Vec::new();
    for t in tools {
        let holder: f64 = t.holder.as_ref().map_or(0.0, |h| h.segments.iter().map(|s| s.height).sum());
        let l = t.body_length + holder;
        if !(l.is_finite() && l > 0.0) {
            continue;
        }
        match out.iter().find(|(h, ..)| *h == t.length_offset) {
            None => out.push((t.length_offset, l, t.number)),
            Some(&(h, used, first)) if (used - l).abs() > SAME_LENGTH => notes.push(format!(
                "H{h}: T{first} and T{} have different lengths ({:.3} / {:.3} in); checked with {:.3} in only.",
                t.number,
                used / INCH,
                l / INCH,
                used / INCH
            )),
            Some(_) => {}
        }
    }
    (out.into_iter().map(|(h, l, _)| (h, l)).collect(), notes)
}

const INCH: f64 = 25.4;

/// No machine bodies: travel needs no poses.
struct JointsOnly;

impl MachineKinematics for JointsOnly {
    fn joints(&self, _: [f64; 3], _: [f64; 3], _: Option<&[f64]>) -> Result<Vec<f64>, KinematicsError> {
        Err(KinematicsError::Unreachable("joints only".into()))
    }
    fn body_transforms(&self, j: &[f64]) -> Result<Vec<RigidPose>, KinematicsError> {
        Ok(vec![RigidPose::IDENTITY; j.len()])
    }
}

/// Checks `program` (read back from what was posted) on `machine` with the job's `tools`.
/// `kinematics` places the machine's bodies; `None` places them by the machine's own axes.
///
/// # Errors
/// A machine the replay cannot model, or a check that was stopped.
pub fn check_posted(
    program: &NcReadBack,
    machine: &Machine,
    tools: &[Tool],
    offsets: &PostedOffsets,
    kinematics: Option<&dyn MachineKinematics>,
    cancel: &dyn Fn() -> bool,
) -> Result<PostedReport, String> {
    check_posted_with(program, machine, tools, offsets, kinematics, &[], cancel)
}

/// [`check_posted`] with the job's stock, fixtures and part on the table (`work`, placed in the
/// same machine coordinates as `offsets`). With no offsets given they cannot be placed, and a
/// note says they were not checked against the machine.
///
/// # Errors
/// As [`check_posted`].
pub fn check_posted_with(
    program: &NcReadBack,
    machine: &Machine,
    tools: &[Tool],
    offsets: &PostedOffsets,
    kinematics: Option<&dyn MachineKinematics>,
    work: &[WorkBody],
    cancel: &dyn Fn() -> bool,
) -> Result<PostedReport, String> {
    let (lengths, clashes) = tool_lengths(tools);
    let mut notes = vec!["Tool lengths are taken from the tool list (stick-out plus holder), not measured on the machine.".to_owned()];
    notes.extend(clashes);
    let used: Vec<WorkOffset> = program
        .motions
        .iter()
        .filter_map(|m| match m.mode {
            NcMode::Work { offset } | NcMode::Dwo { offset } | NcMode::Tcpc { offset } => Some(offset),
            NcMode::Machine => None,
        })
        .collect();
    let given = offsets.as_ref().filter(|o| used.iter().all(|u| o.iter().any(|(w, _)| w == u)));
    let Some(given) = given else {
        let options = ReplayOptions { tool_lengths: lengths, ..ReplayOptions::default() };
        notes.push(WINDOWS_ASSUME.to_owned());
        if !work.is_empty() {
            notes.push("The stock, fixtures and part are not checked against the machine: the work offsets are not set.".to_owned());
        }
        return Ok(PostedReport { check: PostedCheck::Windows(fit(program, machine, &options, cancel)?), notes });
    };
    let options = ReplayOptions { offsets: given.clone(), tool_lengths: lengths, ..ReplayOptions::default() };
    notes.push("Work offsets are taken as the setup places them, probed with the table at B0 C0.".to_owned());
    let r = replay(program, machine, &options, cancel)?;
    let check = match kinematics {
        Some(k) => check_path_with(machine, k, &r.samples, None, work, SceneOptions::default(), cancel),
        // The machine's own axes place its bodies.
        None => match MachineChain::new(machine) {
            Ok(k) => check_path_with(machine, &k, &r.samples, None, work, SceneOptions::default(), cancel),
            Err(e) => {
                // Bodies with nothing to place them: travel alone, and every body named.
                let bare = Machine { models: Vec::new(), ..machine.clone() };
                check_path(&bare, &JointsOnly, &r.samples, None, SceneOptions::default(), cancel).map(|mut c| {
                    c.not_checked.extend(machine.models.iter().map(|b| format!("{} ({}): not placed ({e})", b.id, b.name)));
                    c.not_checked.extend(work.iter().map(|w| format!("{}: not placed ({e})", w.name)));
                    c
                })
            }
        },
    }
    .map_err(|e| e.to_string())?;
    Ok(PostedReport { check: PostedCheck::Full { check, not_checked: r.not_checked }, notes })
}

#[cfg(test)]
mod tests {
    use solidcraft_cam_model::{Axis, AxisKind, NcAxes, NcMotion, NcMotionKind, RotaryLimits};

    use super::*;
    use crate::machine::MachineFinding;

    const G54: WorkOffset = WorkOffset::Standard { number: 54 };

    fn vertical() -> Machine {
        let lin = |address, direction: Vec3, t: f64| Axis {
            address,
            kind: AxisKind::Linear,
            direction,
            pivot: [0.0; 3],
            limits: RotaryLimits { min: Some(-t), max: Some(0.0) },
            model: None,
            near_limit: None,
        };
        Machine {
            id: "v".into(),
            name: "vertical".into(),
            post: "haas-ngc".into(),
            head_axes: vec![lin('Z', [0.0, 0.0, 1.0], 508.0), lin('Y', [0.0, 1.0, 0.0], 508.0), lin('X', [1.0, 0.0, 0.0], 762.0)],
            table_axes: Vec::new(),
            max_spindle_rpm: 8100.0,
            max_feed: 16510.0,
            rapid_feed: 25400.0,
            tool_change_position: None,
            tcpc: false,
            dynamic_work_offset: false,
            models: Vec::new(),
            rapid: Default::default(),
            spindle_gauge: [0.0; 3],
            pivot_measured: false,
            post_defaults: solidcraft_cam_model::PostOptions::default(),
            proshop_resources: Vec::new(),
            tool_library: None,
        }
    }

    fn tool(h: u32, stick_out: f64, holder: &[f64]) -> Tool {
        let mut t = crate::tests::tool(solidcraft_cam_model::ToolKind::FlatEndMill, 10.0, 0.0, 20.0, stick_out, 10.0);
        t.length_offset = h;
        t.holder = None;
        if !holder.is_empty() {
            t.holder = Some(solidcraft_cam_model::Holder {
                description: String::new(),
                product_id: None,
                segments: holder
                    .iter()
                    .map(|&height| solidcraft_cam_model::HolderSegment { height, lower_diameter: 30.0, upper_diameter: 30.0 })
                    .collect(),
            });
        }
        t
    }

    fn mv(line: usize, x: f64, z: f64) -> NcMotion {
        NcMotion {
            line,
            section: None,
            kind: NcMotionKind::Linear,
            target: NcAxes { x: Some(x), y: Some(0.0), z: Some(z), ..NcAxes::default() },
            mode: NcMode::Work { offset: G54 },
            h: Some(1),
            feed: 500.0,
            spindle: 5000.0,
            spindle_on: true,
            tool: Some(1),
            unknown: Vec::new(),
        }
    }

    #[test]
    fn a_tool_length_is_the_stick_out_plus_the_holder_and_a_shared_h_with_two_lengths_is_named() {
        // T13 shares H1 with T1 at a different length (99 mm against 95): named, 95 checked.
        let mut t13 = tool(1, 99.0, &[]);
        t13.number = 13;
        let (lengths, notes) = tool_lengths(&[tool(1, 40.0, &[30.0, 25.0]), tool(2, 50.0, &[]), t13]);
        assert_eq!(lengths, vec![(1, 95.0), (2, 50.0)]);
        assert_eq!(notes, vec!["H1: T1 and T13 have different lengths (3.740 / 3.898 in); checked with 3.740 in only.".to_owned()]);
        // The same length on a shared H says nothing.
        let mut twin = tool(1, 95.0, &[]);
        twin.number = 13;
        assert!(tool_lengths(&[tool(1, 40.0, &[30.0, 25.0]), twin]).1.is_empty());
        // And the note reaches the report.
        let p = NcReadBack { motions: vec![mv(1, -50.0, 10.0)], findings: Vec::new() };
        let mut t13 = tool(1, 99.0, &[]);
        t13.number = 13;
        let r = check_posted(&p, &vertical(), &[tool(1, 40.0, &[30.0, 25.0]), t13], &None, None, &|| false).unwrap();
        assert!(r.notes.iter().any(|n| n.starts_with("H1: T1 and T13")), "{:?}", r.notes);
    }

    #[test]
    fn with_the_offset_placed_the_full_check_runs_and_without_it_the_windows() {
        // G54 at X −700, Z −300; the tool is 40 + 55 = 95 mm. X−100 reaches −800: past X travel.
        let p = NcReadBack { motions: vec![mv(1, -50.0, 10.0), mv(2, -100.0, 10.0)], findings: Vec::new() };
        let tools = [tool(1, 40.0, &[30.0, 25.0])];
        let placed = Some(vec![(G54, [-700.0, -200.0, -300.0])]);
        let r = check_posted(&p, &vertical(), &tools, &placed, None, &|| false).unwrap();
        let PostedCheck::Full { check, not_checked } = &r.check else { panic!("{:?}", r.check) };
        assert!(not_checked.is_empty());
        assert_eq!(check.findings, vec![MachineFinding::OutOfTravel { axis: 'X', value: -800.0, line: 2 }]);
        assert!(r.notes.iter().any(|n| n.contains("tool list")));
        // Not placed: the window, with the Z reach 10 + 95 = 105.
        let r = check_posted(&p, &vertical(), &tools, &None, None, &|| false).unwrap();
        let PostedCheck::Windows(f) = &r.check else { panic!("{:?}", r.check) };
        let z = f.windows.iter().find(|w| w.axis == 'Z').unwrap();
        assert!((z.highest - (-105.01)).abs() < 1e-9, "{z:?}");
        assert!(r.notes.iter().any(|n| n == WINDOWS_ASSUME));
        // The job's bodies cannot be placed with no offsets: said so.
        let vise = [crate::machine::WorkBody {
            name: "vise".into(),
            kind: crate::machine::WorkKind::Fixture,
            shapes: vec![solidcraft_cam_model::Primitive::Box { min: [0.0; 3], max: [1.0; 3] }],
        }];
        let r = check_posted_with(&p, &vertical(), &tools, &None, None, &vise, &|| false).unwrap();
        assert!(r.notes.iter().any(|n| n.starts_with("The stock, fixtures and part are not checked")), "{:?}", r.notes);
        // Placed, but not the offset the program uses: the windows too.
        let other = Some(vec![(WorkOffset::Standard { number: 55 }, [0.0; 3])]);
        assert!(matches!(check_posted(&p, &vertical(), &tools, &other, None, &|| false).unwrap().check, PostedCheck::Windows(_)));
    }

    fn body(
        id: &str,
        on: solidcraft_cam_model::BodyMount,
        role: solidcraft_cam_model::BodyRole,
        min: Vec3,
        max: Vec3,
    ) -> solidcraft_cam_model::MachineBody {
        solidcraft_cam_model::MachineBody {
            id: id.into(),
            name: id.into(),
            source: String::new(),
            on,
            role,
            shape: solidcraft_cam_model::BodyShape::Primitives { shapes: vec![solidcraft_cam_model::Primitive::Box { min, max }] },
            envelope: Vec::new(),
        }
    }

    #[test]
    fn the_machine_bodies_are_placed_by_its_own_axes_and_checked() {
        // The head (on Z) reaches 50 mm below the gauge line; the table top is at machine Z −400.
        // G54 Z at −500 and no length offset: Z100 puts the head's bottom at −350 (clear), Z10 at
        // −440 (into the table).
        let mut m = vertical();
        m.models = vec![
            body(
                "head",
                solidcraft_cam_model::BodyMount::Axis { address: 'Z' },
                solidcraft_cam_model::BodyRole::Head,
                [-60.0, -60.0, 50.0],
                [60.0, 60.0, 400.0],
            ),
            body(
                "table",
                solidcraft_cam_model::BodyMount::Frame,
                solidcraft_cam_model::BodyRole::Table,
                [-900.0, -600.0, -450.0],
                [100.0, 100.0, -400.0],
            ),
        ];
        let mut a = mv(1, -50.0, 100.0);
        let mut b = mv(2, -50.0, 10.0);
        a.h = None;
        b.h = None;
        let p = NcReadBack { motions: vec![a, b], findings: Vec::new() };
        let r = check_posted(&p, &m, &[], &Some(vec![(G54, [-300.0, -200.0, -500.0])]), None, &|| false).unwrap();
        let PostedCheck::Full { check, .. } = &r.check else { panic!("{:?}", r.check) };
        let hits: Vec<(&str, &str, usize)> = check
            .findings
            .iter()
            .filter_map(|f| match f {
                MachineFinding::Collision { a, b, line, .. } => Some((a.as_str(), b.as_str(), *line)),
                _ => None,
            })
            .collect();
        assert_eq!(hits, vec![("head", "table", 2)], "{:?}", check.findings);
    }
}
