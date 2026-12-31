//! 3D adaptive roughing: level by level, the area the tool may stand in at that height, cleared by
//! the 2D adaptive fronts. Every expected distance is worked out by hand from the shape (a sphere on
//! a plate, a flat end mill), never taken from another CAM product.

use std::sync::atomic::{AtomicBool, Ordering};

use solidcraft_cam_model::{Coolant, Finding, FindingKind, MoveKind, MoveRole, Tool, ToolKind};
use solidcraft_cam_surface::{Frame, Part3d, Stack, Stop, verify::verify};
use solidcraft_cam_toolpath::Stop as KeepStop;
use solidcraft_cam_toolpath::adaptive::FrontStyle;
use solidcraft_cam_toolpath::outline::{fit_outline, regions_of};
use solidcraft_cam_toolpath::remaining::{Nothing, Remaining};
use solidcraft_cam_toolpath::rough3d::{
    BESIDE_FIXTURE_NOTE, BOTTOM_LEFT_NOTE, COARSE_NOTE, FARTHER_OUT_NOTE, FLOOR_LEFT_NOTE, HOLDER_STOCK_LEFT, LANE_NOTE, LevelDone, MAX_FLOOR_SKIN,
    MAX_WALL_SKIN, MAX_WALL_SKIN_WITH_SECTION, MAY_RUB_NOTE, NO_WORKHOLDING, Outside, Rough3d, Rough3dError, SHANK_STOCK_LEFT, SLIVER_LEFT_NOTE,
    SPINDLE_STOCK_LEFT, STEERED_LEVELS_NOTE, STEERED_OFF_NOTE, Spread, UNDER_FIXTURE_NOTE, WALL_SKIN_NOTE, levels, rough, rough_outside,
    rough_spread,
};
use solidcraft_cam_toolpath::{Cutter, Feeds, Loop2, Region2, Seg2, ToolpathError, Vec2};
use solidcraft_kernel::backend::Solidcore;
use solidcraft_kernel_api::record::Vec3;
use solidcraft_math::prelude::*;

const K: Solidcore = Solidcore;
const SPHERE: f64 = 15.0;

fn ok<T>(r: solidcraft_kernel::Result<T>) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("{e}"),
    }
}

fn flat_tool(d: f64) -> Tool {
    Tool {
        id: "t".into(),
        number: 1,
        length_offset: 1,
        diameter_offset: 1,
        kind: ToolKind::FlatEndMill,
        description: String::new(),
        vendor: None,
        product_id: None,
        diameter: d,
        corner_radius: 0.0,
        tip_angle: None,
        flute_length: 25.0,
        shoulder_length: 30.0,
        body_length: 40.0,
        overall_length: 75.0,
        shaft_diameter: d,
        neck_diameter: None,
        taper_angle: None,
        flutes: 3,
        centre_cutting: None,
        thread_teeth: None,
        profile_angle: None,
        tip_diameter: None,
        thread_pitch: None,
        material: None,
        coolant: Coolant::Flood,
        shaft: Vec::new(),
        source: None,
        manual_tool_change: false,
        holder: None,
        presets: vec![],
        extra: Default::default(),
    }
}

/// A sphere of radius 15 at the origin standing on a plate whose top is at 0.
fn dome_on_plate() -> Part3d {
    let sphere = ok(solidcraft_kernel::sphere(Vec3::ZERO, SPHERE));
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -5.0), Vec3::new(40.0, 40.0, 0.0)));
    match Part3d::read(&[sphere.record(), plate.record()], &Frame::IDENTITY) {
        Ok(p) => p,
        Err(e) => panic!("{e}"),
    }
}

fn square(h: f64) -> Region2 {
    let v = |x: f64, y: f64| Vec2::new(x, y);
    let (a, b, c, d) = (v(-h, -h), v(h, -h), v(h, h), v(-h, h));
    Region2 {
        outer: Loop2 { segs: vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] },
        holes: vec![],
    }
}

/// A rectangle `x` and `y` either side of zero.
fn sides(x: f64, y: f64) -> Region2 {
    let c = [[-x, -y], [x, -y], [x, y], [-x, y]].map(|p| Vec2::new(p[0], p[1]));
    Region2 { outer: Loop2 { segs: (0..4).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect() }, holes: vec![] }
}

fn feeds() -> Feeds {
    Feeds {
        spindle_rpm: 8000.0,
        cutting: 1000.0,
        plunge: 300.0,
        ramp: 500.0,
        coolant: Coolant::Flood,
        feed_plane: None,
        light_cuts: 1.5,
        both_ways: false,
        link: None,
    }
}

thread_local! {
    /// The trial switch in this thread's [`settings`]: today's tests are run again with it on.
    static TRIAL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A limit for today's passes, and the one for the new ones where the trial switch is on.
fn limit<T>(today: T, new: T) -> T {
    if TRIAL.get() { new } else { today }
}

/// Today's `tests` with the new Adaptive passes in place of today's.
fn with_the_trial_on(tests: &[fn()]) {
    TRIAL.set(true);
    for t in tests {
        t();
    }
}

fn settings() -> Rough3d {
    Rough3d {
        top: 16.0,
        bottom: 4.0,
        stepdown: 4.0,
        ae: 2.0,
        tolerance: 0.1,
        ramp_angle: Some(2f64.to_radians()),
        helix_diameter: None,
        retract_height: 20.0,
        clearance_height: 25.0,
        style: FrontStyle::Blend,
        fine_stepdown: None,
        flats: Vec::new(),
        foot: Vec::new(),
        floors: Vec::new(),
        body_over: None,
        foot_cut: None,
        flutes: f64::INFINITY,
        steered: TRIAL.get(),
        between: solidcraft_cam_model::BetweenPasses::StayDown,
        lane: true,
    }
}

#[test]
fn levels_step_down_from_the_top_and_end_on_the_bottom() {
    assert_eq!(levels(16.0, 4.0, 4.0).unwrap(), vec![12.0, 8.0, 4.0]);
    assert_eq!(levels(10.0, 3.0, 4.0).unwrap(), vec![6.0, 3.0]);
    // 1.0 in down to .7 in by .1: three levels, though the millimeters come out a hair over them.
    assert_eq!(levels(25.4, 0.7 * 25.4, 0.1 * 25.4).unwrap().len(), 3);
    for (t, b, s) in [(1.0, 2.0, 1.0), (2.0, 1.0, 0.0), (f64::NAN, 1.0, 1.0), (1e12, 0.0, 1e-6)] {
        assert!(levels(t, b, s).is_err(), "{t} {b} {s} should be refused");
    }
}

/// A long part with a big cutter is ordinary work: cut, off the part, with nothing refused and
/// nothing said of the size (George, 2026-12-23: 2 in face mill, .004 in tolerance, "Nothing was
/// cut: the cell size (too fine for the area)").
#[test]
fn a_long_part_is_roughed_with_a_big_cutter() {
    const IN: f64 = 25.4;
    let (long, wide) = (34.0 * IN, 2.0 * IN);
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, -10.0), Vec3::new(long, wide, 0.0)));
    let rib = ok(solidcraft_kernel::box_solid(Vec3::new(8.0 * IN, 0.75 * IN, 0.0), Vec3::new(long, 1.25 * IN, 12.0)));
    let part = Part3d::read(&[plate.record(), rib.record()], &Frame::IDENTITY).unwrap();
    let facets = facets_of(&[&plate, &rib], 0.0125);
    let tool = Tool { kind: ToolKind::BullNoseEndMill, corner_radius: 0.06 * IN, ..flat_tool(2.0 * IN) };
    let stack = Stack::of(&tool, 0.0).unwrap();
    let v = |x: f64, y: f64| Vec2::new(x, y);
    // Room round the part for the tool.
    let past = 2.1 * IN;
    let (a, b, c, d) = (v(-past, -past), v(long + past, -past), v(long + past, wide + past), v(-past, wide + past));
    let blank = Region2 {
        outer: Loop2 { segs: vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] },
        holes: vec![],
    };
    let s = Rough3d { top: 12.0, bottom: 0.0, stepdown: 12.0, ae: 0.8 * IN, tolerance: 0.1016, ..settings() };
    let got = rough(&K, &facets, &stack, Cutter::of(&tool).unwrap(), &[blank], &s, &feeds(), None, Stop::NEVER).unwrap();
    verify(&part, &stack, None, &got.moves, None, s.tolerance, Stop::NEVER).unwrap();
    let cut = |x: f64| {
        got.moves
            .windows(2)
            .any(|w| w[1].kind != MoveKind::Rapid && w[1].to[2] < 1e-6 && w[0].to[0].min(w[1].to[0]) <= x && x <= w[0].to[0].max(w[1].to[0]))
    };
    assert!((1..34).all(|x| cut(f64::from(x) * IN)), "cut from end to end");
    assert!(!got.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text == COARSE_NOTE)), "{:?}", got.findings);
}

#[test]
fn every_level_round_a_dome_stays_off_it_and_passes_the_last_check() {
    // A flat end mill of radius 5 may stand with its tip at z beside a sphere of radius 15 only where
    // its rim clears the sphere there: rho - 5 >= sqrt(15² - z²).
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let s = settings();
    let heard = std::cell::RefCell::new(Vec::new());
    let report = |f: f64| heard.borrow_mut().push(f);
    let got = match rough(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER.with_progress(&report)) {
        Ok(g) => g,
        Err(e) => panic!("{e}"),
    };
    // Progress rises level by level and ends at the whole.
    let heard = heard.into_inner();
    assert!(heard.len() >= 2 && heard.windows(2).all(|w| w[0] <= w[1]), "{heard:?}");
    assert_eq!(heard.last().copied(), Some(1.0));
    let mut cut_at = [0usize; 3];
    let mut last = [0.0, 0.0, 25.0];
    for m in &got.moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        let feeding = !matches!(m.kind, MoveKind::Rapid);
        let flat_at = (m.to[2] - last[2]).abs() < 1e-9;
        if feeding && flat_at {
            for (i, z) in [12.0, 8.0, 4.0].into_iter().enumerate() {
                if (m.to[2] - z).abs() < 1e-9 {
                    cut_at[i] += 1;
                    let need = 5.0 + (SPHERE * SPHERE - z * z).sqrt();
                    for p in [last, m.to] {
                        let rho = p[0].hypot(p[1]);
                        assert!(rho >= need - 1e-6, "at z {z} the tool centre is {rho} from the axis, inside {need}");
                    }
                }
            }
        }
        assert!(m.to[2] >= 4.0 - 1e-9, "a move goes below the bottom: {:?}", m.to);
        let most = 30.0 + limit(1e-6, 2.5e-4);
        assert!(m.to[0].abs() <= most && m.to[1].abs() <= most, "a move leaves the boundary: {:?}", m.to);
        last = m.to;
    }
    assert!(cut_at.iter().all(|n| *n > 0), "every level is cut: {cut_at:?} {:?}", got.findings);
    // How much more than asked is left: at each level the path comes within half a millimetre of
    // the closest the tool may be (the margin, the fit's slack and the cells' steps together, at
    // tolerance 0.1).
    let cuts = level_cuts(&got.moves);
    for z in [12.0, 8.0, 4.0] {
        let need = 5.0 + (SPHERE * SPHERE - z * z).sqrt();
        let closest = cuts
            .iter()
            .filter(|(_, q)| (q[2] - z).abs() < 1e-9)
            .flat_map(|(p, q)| [p[0].hypot(p[1]), q[0].hypot(q[1])])
            .fold(f64::INFINITY, f64::min);
        assert!(closest <= need + limit(0.5, 0.515), "at {z} the path comes no closer than {closest}, {} past {need}", closest - need);
    }
    // Links go over the whole dome.
    for m in got.moves.iter().filter(|m| matches!(m.kind, MoveKind::Rapid)) {
        assert!(m.to[2] >= 4.0 - 1e-9);
    }
    // Each level was proved with the link into it, so the kept moves pass as one toolpath too,
    // and no level was left out.
    let whole = verify(&part, &stack, None, &got.moves, None, s.tolerance, solidcraft_cam_surface::Stop::NEVER);
    assert!(whole.is_ok(), "{whole:?}");
    assert!(got.findings.iter().all(|f| !matches!(f.kind, FindingKind::Unreached)), "{:?}", got.findings);
}

#[test]
fn a_level_round_a_dome_is_cut_all_the_way_round_close_to_it() {
    // The finish lap leaves out wall the passes ran along. It stands .37 off the closest the tool may
    // stand here (the tolerance is .1), and where one pass ends and the next starts up to .15 more is
    // left, looked at every half degree.
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let s = settings();
    let run = |spread| rough_spread(&K, &part, &stack, Cutter::of(&tool).unwrap(), &[square(30.0)], &s, &feeds(), None, Stop::NEVER, spread, None);
    let got = run(None).unwrap();
    assert_eq!(got, run(Some(&on_threads)).unwrap());
    let mut last = [0.0, 0.0, 25.0];
    let mut cuts: Vec<(f64, Seg2)> = Vec::new();
    for m in &got.moves {
        let (a, b) = (Vec2::new(last[0], last[1]), Vec2::new(m.to[0], m.to[1]));
        if (m.to[2] - last[2]).abs() < 1e-9 && a.dist(b) > 0.0 {
            match &m.kind {
                MoveKind::Linear => cuts.push((m.to[2], Seg2::Line { a, b })),
                MoveKind::Arc { center, normal, ccw } => {
                    let c = Vec2::new(center[0], center[1]);
                    let (from, to) = ((a.y - c.y).atan2(a.x - c.x), (b.y - c.y).atan2(b.x - c.x));
                    let turn = std::f64::consts::TAU;
                    let sweep = if *ccw == (normal[2] > 0.0) { (to - from).rem_euclid(turn) } else { -(from - to).rem_euclid(turn) };
                    cuts.push((m.to[2], Seg2::Arc { center: c, radius: a.dist(c), start: from, sweep }));
                }
                _ => {}
            }
        }
        if !matches!(m.kind, MoveKind::Section { .. }) {
            last = m.to;
        }
    }
    for z in [12.0, 8.0, 4.0] {
        let need = 5.0 + (SPHERE * SPHERE - z * z).sqrt();
        for i in 0..720 {
            let a = f64::from(i) * 0.5f64.to_radians();
            let p = Vec2::new(need * a.cos(), need * a.sin());
            let nearest = |p: Vec2| cuts.iter().filter(|c| (c.0 - z).abs() < 1e-9).map(|c| c.1.distance_to(p)).fold(f64::INFINITY, f64::min);
            let off = nearest(p);
            // Between two of the new passes there may be a gap along the wall, where a pass would only
            // take a hair. How long it is hangs on the last digits (.52 to .63 off for loads .0000001
            // apart, so another computer has its own number) and says nothing of the stock, which is
            // cut as near the wall all the same.
            assert!(TRIAL.get() || off <= 0.55, "at {z} the wall at {p:?} is {off} off the nearest cut");
            let stock = p * ((need - 5.0 + 0.55) / need);
            let left = nearest(stock) - 5.0;
            assert!(left <= 1e-9, "at {z} by the wall at {p:?} the stock stands {left} farther out");
        }
    }
}

#[test]
fn a_stop_ends_the_roughing_and_bad_values_are_refused() {
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let stop = AtomicBool::new(true);
    stop.store(true, Ordering::Relaxed);
    let r = rough(&K, &part, &stack, cutter, &[square(30.0)], &settings(), &feeds(), None, Stop::on(&stop));
    assert!(matches!(r, Err(Rough3dError::Toolpath(ToolpathError::Cancelled)) | Err(Rough3dError::Surface(_))), "{r:?}");
    for bad in [
        Rough3d { tolerance: 0.0, ..settings() },
        Rough3d { tolerance: f64::NAN, ..settings() },
        Rough3d { stepdown: -1.0, ..settings() },
        Rough3d { retract_height: f64::INFINITY, ..settings() },
        Rough3d { bottom: 20.0, ..settings() },
    ] {
        assert!(rough(&K, &part, &stack, cutter, &[square(30.0)], &bad, &feeds(), None, Stop::NEVER).is_err(), "{bad:?} should be refused");
    }
    assert!(rough(&K, &part, &stack, cutter, &[], &settings(), &feeds(), None, Stop::NEVER).is_err(), "no boundary");
}

/// Points along a fitted loop, arcs by their angle.
fn along(lp: &Loop2) -> Vec<Vec2> {
    let mut out = Vec::new();
    for s in &lp.segs {
        match *s {
            Seg2::Line { a, b } => out.extend((0..=20).map(|k| a + (b - a) * (k as f64 / 20.0))),
            Seg2::Arc { center, radius, start, sweep } => {
                out.extend((0..=40).map(|k| {
                    let t = start + sweep * k as f64 / 40.0;
                    center + Vec2::new(t.cos(), t.sin()) * radius
                }));
            }
            _ => panic!("a fitted outline is lines and arcs"),
        }
    }
    out
}

#[test]
fn a_level_outline_is_fitted_with_few_pieces_that_take_in_no_more_than_the_slack() {
    // A flat end mill of radius 5 beside a sphere of radius 15 may have its tip at 12 only where
    // rho >= 5 + sqrt(15² - 12²) = 14. The level's outline round it is proved (never inside 14)
    // and traced along cells; the fit may take in up to the slack past it.
    use solidcraft_cam_surface::{Stop as SurfaceStop, waterline};
    let sphere = ok(solidcraft_kernel::sphere(Vec3::ZERO, SPHERE));
    let part = match Part3d::read(&[sphere.record()], &Frame::IDENTITY) {
        Ok(p) => p,
        Err(e) => panic!("{e}"),
    };
    let stack = Stack::of(&flat_tool(10.0), 0.0).unwrap();
    let (cell, slack) = (0.1, 0.1);
    let level = waterline::level(&part, &stack, 12.0, [-25.0, -25.0], [25.0, 25.0], cell, 0.1, SurfaceStop::NEVER).unwrap();
    let hole = level.loops.iter().find(|lp| lp.iter().all(|p| p[0].hypot(p[1]) < 20.0)).expect("the hole round the sphere");
    let fitted = fit_outline(hole, slack, 1.5 * cell);
    assert!(fitted.segs.len() <= 16, "{} pieces for {} corners", fitted.segs.len(), hole.len());
    // The loop closes: each piece starts where the one before ends.
    for k in 0..fitted.segs.len() {
        let gap = (fitted.segs[k].start() - fitted.segs[(k + fitted.segs.len() - 1) % fitted.segs.len()].end()).length();
        assert!(gap < 1e-9, "a gap of {gap} before piece {k}");
    }
    for p in along(&fitted) {
        let rho = p.length();
        assert!(rho >= 14.0 - slack - 1e-9, "the fit takes in {rho}, inside 14 - {slack}");
        // Corners within a cell's diagonal or so of the true outline, and the fit may leave out
        // half the slack and the steps past them.
        assert!(rho <= 14.0 + 2.0 * cell + 0.5 * slack + 1.5 * cell, "the fit leaves out too much: {rho}");
    }
}

#[test]
fn a_level_outline_round_a_block_has_one_arc_at_each_corner_tangent_to_the_sides() {
    // A flat end mill of radius 3 beside a block 40 x 30: its centre stays 3 from the block, so
    // the level's outline is the block's sides moved out by 3 with a quarter circle at each
    // corner. The fit gives each corner ONE arc that leaves and meets the straight sides without
    // a change of direction: a join with a kink leaves a tiny piece every time it is offset.
    use solidcraft_cam_surface::{Stop as SurfaceStop, waterline};
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-20.0, -15.0, 0.0), Vec3::new(20.0, 15.0, 20.0)));
    let part = Part3d::read(&[block.record()], &Frame::IDENTITY).unwrap();
    let stack = Stack::of(&flat_tool(6.0), 0.0).unwrap();
    let (cell, slack) = (0.1, 0.1);
    let level = waterline::level(&part, &stack, 10.0, [-40.0, -40.0], [40.0, 40.0], cell, 0.1, SurfaceStop::NEVER).unwrap();
    let hole = level.loops.iter().find(|lp| lp.iter().all(|p| p[0].abs() < 30.0 && p[1].abs() < 30.0)).expect("the hole round the block");
    let fitted = fit_outline(hole, slack, 1.5 * cell);
    let m = fitted.segs.len();
    assert_eq!(m, 8, "four sides and four corners: {:?}", fitted.segs);
    // The direction a piece starts and ends in.
    let dirs = |s: &Seg2| match *s {
        Seg2::Line { a, b } => {
            let d = (b - a) * (1.0 / (b - a).length());
            (d, d)
        }
        Seg2::Arc { start, sweep, .. } => {
            let at = |t: f64| Vec2::new(-t.sin(), t.cos()) * sweep.signum();
            (at(start), at(start + sweep))
        }
        _ => panic!("a fitted outline is lines and arcs"),
    };
    for k in 0..m {
        let (here, next) = (&fitted.segs[k], &fitted.segs[(k + 1) % m]);
        assert_ne!(matches!(here, Seg2::Arc { .. }), matches!(next, Seg2::Arc { .. }), "sides and corners take turns");
        assert!((next.start() - here.end()).length() < 1e-9, "a gap after piece {k}");
        let kink = (dirs(next).0 - dirs(here).1).length();
        assert!(kink < 1e-9, "the direction jumps by {kink} after piece {k}");
    }
    // How far a point is from the block.
    let away = |p: Vec2| (p.x.abs() - 20.0).max(0.0).hypot((p.y.abs() - 15.0).max(0.0));
    for p in along(&fitted) {
        let d = away(p);
        assert!(d >= 3.0 - slack - 1e-9, "the fit takes in {d}, inside 3 - {slack}");
        assert!(d <= 3.0 + 2.0 * cell + 0.5 * slack + 1.5 * cell, "the fit leaves out too much: {d}");
    }
}

#[test]
fn holes_go_in_the_smallest_outline_that_holds_them() {
    let sq = |h: f64, ccw: bool| {
        let mut v = vec![[-h, -h], [h, -h], [h, h], [-h, h]];
        if !ccw {
            v.reverse();
        }
        v
    };
    // A frame (outer 30, hole 20) with an island (10) holding its own hole (5).
    let regions = regions_of(&[sq(5.0, false), sq(30.0, true), sq(10.0, true), sq(20.0, false)], 0.1, 0.15);
    assert_eq!(regions.len(), 2);
    let mut holes: Vec<usize> = regions.iter().map(|r| r.holes.len()).collect();
    holes.sort();
    assert_eq!(holes, vec![1, 1]);
    let total: f64 = regions.iter().map(|r| r.area()).sum();
    let want = 60.0f64.powi(2) - 40.0f64.powi(2) + 20.0f64.powi(2) - 10.0f64.powi(2);
    assert!((total - want).abs() < 1e-6, "area {total}, want {want}");
}

/// Material left as a ring round the dome, the same at every height from `bottom` to `top`. It
/// notes each band it is asked for.
struct Ring {
    inner: f64,
    outer: f64,
    bottom: f64,
    top: f64,
    skin: f64,
    asked: std::sync::Mutex<Vec<(f64, f64)>>,
}

impl Ring {
    fn new(inner: f64, outer: f64, bottom: f64, top: f64) -> Ring {
        Ring { inner, outer, bottom, top, skin: 0.0, asked: Default::default() }
    }
}

impl Remaining for Ring {
    fn section(&self, low: f64, high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        self.asked.lock().unwrap().push((low, high));
        if low > self.top || high < self.bottom {
            return Ok(Vec::new());
        }
        Ok(vec![Region2 { outer: Loop2::circle(Vec2::new(0.0, 0.0), self.outer), holes: vec![Loop2::circle(Vec2::new(0.0, 0.0), self.inner)] }])
    }
    fn top(&self) -> Option<f64> {
        Some(self.top)
    }
    fn floor_skin(&self) -> f64 {
        self.skin
    }
}

/// The feed moves along a level (both ends at the same height), by height.
fn level_cuts(moves: &[solidcraft_cam_model::Move]) -> Vec<([f64; 3], [f64; 3])> {
    let mut out = Vec::new();
    let mut last: Option<[f64; 3]> = None;
    for m in moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if let Some(p) = last
            && !matches!(m.kind, MoveKind::Rapid)
            && (m.to[2] - p[2]).abs() < 1e-9
        {
            out.push((p, m.to));
        }
        last = Some(m.to);
    }
    out
}

#[test]
fn a_ledge_left_between_two_levels_is_cleared_at_the_lower_one() {
    // Material left only in a ledge 9.5..10.5 high, between the levels at 12 and 8. The level at 8
    // reads the band up to 12 (the level above), finds the ledge and clears round it; the level at
    // 4 reads 4..8, where nothing is left.
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let ledge = Ring::new(14.0, 18.0, 9.5, 10.5);
    let got = match rough(&K, &part, &stack, cutter, &[square(30.0)], &settings(), &feeds(), Some(&ledge), Stop::NEVER) {
        Ok(g) => g,
        Err(e) => panic!("{e}"),
    };
    let cuts = level_cuts(&got.moves);
    assert!(cuts.iter().any(|(_, q)| (q[2] - 8.0).abs() < 1e-9), "the ledge is cleared at 8");
    assert!(!cuts.iter().any(|(_, q)| q[2] < 8.0 - 1e-9), "nothing is left below 8 to cut");
    let asked = ledge.asked.lock().unwrap();
    assert!(asked.contains(&(8.0, 12.0)), "the level at 8 reads up to 12: {asked:?}");
    assert!(asked.contains(&(4.0, 8.0)), "the level at 4 reads up to 8: {asked:?}");
}

#[test]
fn rest_roughing_cuts_only_where_material_is_left() {
    // Material is left only in a ring 14..18 from the axis, up to 10 high: the levels at 12 and
    // above have nothing to cut, and at 8 and 4 the tool's centre stays within 18 + 5 of the axis.
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let ring = Ring::new(14.0, 18.0, f64::NEG_INFINITY, 10.0);
    let got = match rough(&K, &part, &stack, cutter, &[square(30.0)], &settings(), &feeds(), Some(&ring), Stop::NEVER) {
        Ok(g) => g,
        Err(e) => panic!("{e}"),
    };
    let mut cuts = 0;
    let mut last = [0.0, 0.0, 25.0];
    for m in &got.moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if !matches!(m.kind, MoveKind::Rapid) && (m.to[2] - last[2]).abs() < 1e-9 && m.to[2] < 11.0 {
            cuts += 1;
            for p in [last, m.to] {
                let rho = p[0].hypot(p[1]);
                assert!(rho <= 23.0 + 1e-6, "a cut at {p:?} is {rho} from the axis, beyond the ring's reach");
                let need = 5.0 + (SPHERE * SPHERE - p[2] * p[2]).sqrt();
                assert!(rho >= need - 1e-6, "a cut at {p:?} is inside the dome's {need}");
            }
        }
        // Level feed moves only where material is left (ramps come down through the air at feed:
        // the material left never turns a feed into a rapid).
        let level = (m.to[2] - last[2]).abs() < 1e-9;
        assert!(
            matches!(m.kind, MoveKind::Rapid) || !level || m.to[2] <= 10.0 + 1e-9 || m.to[2] >= 16.0 - 1e-9,
            "a feed move at {:?} above the material",
            m.to
        );
        last = m.to;
    }
    assert!(cuts > 0, "the ring is cut");
    // Nothing left: nothing is cut.
    let none = rough(&K, &part, &stack, cutter, &[square(30.0)], &settings(), &feeds(), Some(&Nothing), Stop::NEVER).unwrap();
    assert!(none.moves.is_empty(), "{} moves with nothing left", none.moves.len());
}

#[test]
fn the_floor_skin_changes_only_which_band_is_read_never_the_cuts_links_or_rapids() {
    // The ring is the same in every band it reaches, so with or without a skin each level reads
    // the same section: every move, rapid and link must come out the same.
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let plain = Ring::new(14.0, 18.0, f64::NEG_INFINITY, 10.0);
    let mut skinned = Ring::new(14.0, 18.0, f64::NEG_INFINITY, 10.0);
    skinned.skin = 0.2;
    let run = |r: &Ring| match rough(&K, &part, &stack, cutter, &[square(30.0)], &settings(), &feeds(), Some(r), Stop::NEVER) {
        Ok(g) => g,
        Err(e) => panic!("{e}"),
    };
    let (a, b) = (run(&plain), run(&skinned));
    assert!(!a.moves.is_empty());
    assert_eq!(a.moves, b.moves, "the skin changed the toolpath");
    // Only the bands moved up.
    let (pa, pb) = (plain.asked.lock().unwrap(), skinned.asked.lock().unwrap());
    assert_eq!(pa.len(), pb.len());
    for (x, y) in pa.iter().zip(pb.iter()) {
        assert!((y.0 - (x.0 + 0.2).min(x.1)).abs() < 1e-12 && y.1 == x.1, "{x:?} -> {y:?}");
    }
}

#[test]
fn the_stock_s_own_floor_skin_is_used_whole_up_to_the_most_allowed_and_not_at_all_above_it() {
    // A stock grid that says 0.4 mm: each band is read from 0.4 above its level (a quarter of
    // the stepdown is more). A coarse one that says 1.9 mm gets no skin: the bands are read from
    // the levels themselves, as with no skin named.
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let s = settings();
    let zs = levels(s.top, s.bottom, s.stepdown).unwrap();
    for (skin, used) in [(0.4, 0.4), (MAX_FLOOR_SKIN, MAX_FLOOR_SKIN), (MAX_FLOOR_SKIN + 0.01, 0.0), (1.9, 0.0)] {
        let mut ring = Ring::new(14.0, 18.0, f64::NEG_INFINITY, 10.0);
        ring.skin = skin;
        if let Err(e) = rough(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), Some(&ring), Stop::NEVER) {
            panic!("{e}");
        }
        let used: f64 = f64::min(used, 0.25 * s.stepdown);
        let asked = ring.asked.lock().unwrap();
        assert!(!asked.is_empty());
        for &(low, high) in asked.iter() {
            // The floor of a pocket is also looked at just under a level: at most 0.254 mm down from it.
            let floor = zs.contains(&high) && low <= high && high - low <= 0.254 + 1e-12;
            assert!(
                floor || zs.iter().any(|z| (low - (z + used).min(high)).abs() < 1e-12),
                "skin {skin}: band {low}..{high} not read from a level plus {used}"
            );
        }
    }
}

/// Every job on its own thread, answers in order.
fn on_threads(n: usize, job: &(dyn Fn(usize) -> LevelDone + Sync), wait: &mut dyn FnMut()) -> Vec<Option<LevelDone>> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..n).map(|i| scope.spawn(move || job(i))).collect();
        while handles.iter().any(|h| !h.is_finished()) {
            wait();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        wait();
        handles.into_iter().map(|h| h.join().ok()).collect()
    })
}

#[test]
fn levels_worked_out_at_once_give_the_same_toolpath_as_one_after_another() {
    // Plain roughing round the dome, and rest roughing where the top levels are skipped and a
    // ledge is read across two levels (so a guess about the level above is wrong and the rest
    // are worked out again).
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let s = settings();
    let one = rough(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER).unwrap();
    let heard = std::cell::RefCell::new(Vec::new());
    let report = |f: f64| heard.borrow_mut().push(f);
    let all =
        rough_spread(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER.with_progress(&report), Some(&on_threads), None)
            .unwrap();
    assert!(one.moves.len() > 100);
    assert_eq!(one, all);
    let heard = heard.into_inner();
    assert!(heard.windows(2).all(|w| w[0] <= w[1]) && heard.last().copied() == Some(1.0), "{heard:?}");
    // The bar moves while the levels are being worked out, not only as each is joined.
    let count = solidcraft_cam_toolpath::rough3d::levels(s.top, s.bottom, s.stepdown).unwrap().len() as f64;
    assert!(heard.iter().any(|f| (f * count).fract() > 1e-6), "only whole levels heard: {heard:?}");

    for (bottom, top) in [(0.0, 9.0), (0.0, 30.0), (6.0, 10.5)] {
        let ring = Ring::new(20.0, 28.0, bottom, top);
        let one = rough(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), Some(&ring), Stop::NEVER).unwrap();
        let ring = Ring::new(20.0, 28.0, bottom, top);
        let all = rough_spread(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), Some(&ring), Stop::NEVER, Some(&on_threads), None).unwrap();
        assert_eq!(one, all, "material from {bottom} to {top}");
    }

    // Straight walls between a floor, a step and a dome: the levels at once take one height's
    // outline for the others it stands for, and each read for itself is the same.
    let boxed = |a: [f64; 3], b: [f64; 3]| ok(solidcraft_kernel::box_solid(Vec3::new(a[0], a[1], a[2]), Vec3::new(b[0], b[1], b[2])));
    let (low, high) = (boxed([-16.0, -12.0, 0.0], [14.0, 12.0, 6.0]), boxed([-9.0, -8.0, 5.0], [6.0, 8.0, 13.0]));
    let stepped = facets_of(&[&low, &high], 0.01);
    let s = Rough3d { top: 14.0, bottom: 0.0, stepdown: 1.0, fine_stepdown: Some(0.4), ..settings() };
    let one = rough(&K, &stepped, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER).unwrap();
    let all = rough_spread(&K, &stepped, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER, Some(&on_threads), None).unwrap();
    assert!(one.moves.len() > 100);
    assert_eq!(one, all);

    // A stop set before it starts ends it, at once or from inside a level.
    let flag = AtomicBool::new(true);
    let stopped = rough_spread(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::on(&flag), Some(&on_threads), None);
    assert!(stopped.is_err());
}

/// A 10 x 8 in plate, 1/4 in end mill, 2 in deep (George, 2026-12-07), as it is and with a smaller
/// block each depth, so no two levels share their passes; with the trial's new passes too.
#[test]
#[ignore = "timing"]
fn big_plate_timing() {
    for (stepped, steered) in [(false, false), (false, true), (true, false), (true, true)] {
        eprintln!("every level its own: {stepped}, new passes: {steered}");
        time_big_plate(stepped, steered);
    }
}

fn time_big_plate(stepped: bool, steered: bool) {
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(0.0, 0.0, -60.0), Vec3::new(252.0, 202.0, -50.8)));
    let step = if stepped { 3.0 } else { 0.0 };
    let block = |i: u32| {
        let (at, z) = (step * f64::from(i), -6.35 * f64::from(i));
        ok(solidcraft_kernel::box_solid(Vec3::new(84.0 - at, 74.0 - at, z - 6.35), Vec3::new(166.0 + at, 126.0 + at, z)))
    };
    let blocks: Vec<_> = (0..8).map(block).collect();
    // On facets, as the app reads a part: exact faces take most of the time, whatever the passes.
    let part = facets_of(&std::iter::once(&plate).chain(&blocks).collect::<Vec<_>>(), 0.0125);
    let tool = flat_tool(6.35);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let v = |x: f64, y: f64| Vec2::new(x, y);
    let (a, b, c, d) = (v(-2.0, -2.0), v(254.0, -2.0), v(254.0, 204.0), v(-2.0, 204.0));
    let region = Region2 {
        outer: Loop2 { segs: vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] },
        holes: vec![],
    };
    let s = Rough3d {
        top: 0.0,
        bottom: -50.8,
        stepdown: 6.35,
        ae: 0.635,
        tolerance: 0.1016,
        ramp_angle: None,
        helix_diameter: None,
        retract_height: 5.0,
        clearance_height: 10.0,
        style: FrontStyle::Blend,
        fine_stepdown: None,
        flats: Vec::new(),
        foot: Vec::new(),
        floors: Vec::new(),
        body_over: None,
        foot_cut: None,
        flutes: f64::INFINITY,
        steered,
        between: solidcraft_cam_model::BetweenPasses::StayDown,
        lane: true,
    };
    let t0 = std::time::Instant::now();
    let all =
        rough_spread(&K, &part, &stack, cutter, std::slice::from_ref(&region), &s, &feeds(), None, Stop::NEVER, Some(&on_threads), None).unwrap();
    println!("at once: {:.1} s, {} moves, {} findings", t0.elapsed().as_secs_f64(), all.moves.len(), all.findings.len());
    let t0 = std::time::Instant::now();
    let one = rough(&K, &part, &stack, cutter, &[region], &s, &feeds(), None, Stop::NEVER).unwrap();
    println!("one after another: {:.1} s", t0.elapsed().as_secs_f64());
    assert_eq!(one, all);
}

/// Box stock, `half` either side of the axis in X and Y, up to `top`.
struct BoxStock {
    half: f64,
    top: f64,
}

impl Remaining for BoxStock {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(if low > self.top { Vec::new() } else { vec![square(self.half)] })
    }
    fn top(&self) -> Option<f64> {
        Some(self.top)
    }
}

/// A top height set above the stock: with rest milling off the level over the stock was cut all
/// round in air, from a helix. Only the levels in the stock are cut, as from a top at the stock.
#[test]
fn a_level_over_the_stocks_top_is_not_cut_with_rest_milling_off() {
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let stock = BoxStock { half: 20.0, top: 11.0 };
    let outside = Outside { stock: &stock, standing: None, past_boundary: true, fixtures: None };
    let got =
        rough_outside(&K, &boss_on_plate(8.0), &stack, cutter, &[square(25.0)], &settings(), &feeds(), None, Stop::NEVER, None, None, Some(outside))
            .unwrap();
    let mut heights: Vec<f64> = level_points(&got.moves).iter().map(|p| p[2]).collect();
    heights.sort_by(f64::total_cmp);
    heights.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    assert!(heights.iter().any(|z| (z - 4.0).abs() < 1e-6), "{heights:?}");
    assert!(heights.iter().all(|z| *z < 11.0), "a pass over the stock's top: {heights:?}");
}

/// Top and bottom both above the stock, with rest milling off: it says there is no stock at those
/// levels, not that toolpaths before it (there are none) left nothing.
#[test]
fn a_roughing_all_over_the_stock_says_there_is_no_stock_there() {
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let stock = BoxStock { half: 20.0, top: 3.0 };
    let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
    let got =
        rough_outside(&K, &boss_on_plate(2.0), &stack, cutter, &[square(25.0)], &settings(), &feeds(), None, Stop::NEVER, None, None, Some(outside))
            .unwrap();
    assert!(got.moves.is_empty(), "{} moves", got.moves.len());
    let said: Vec<&str> = got
        .findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::Note { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(said.iter().any(|t| t.contains("at 3 of 3 levels there is no stock")), "{:?}", got.findings);
    assert!(!said.iter().any(|t| t.contains("earlier toolpaths")), "{said:?}");
}

/// Points a few tenths apart along every cutting move that stays level, its arcs followed round.
fn level_points(moves: &[solidcraft_cam_model::Move]) -> Vec<[f64; 3]> {
    let mut out = Vec::new();
    let mut last: Option<[f64; 3]> = None;
    for m in moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if let Some(p) = last
            && !matches!(m.kind, MoveKind::Rapid)
            && (m.to[2] - p[2]).abs() < 1e-9
        {
            let q = m.to;
            match m.kind {
                MoveKind::Arc { center, ccw, .. } => {
                    let r = (p[0] - center[0]).hypot(p[1] - center[1]);
                    let a0 = (p[1] - center[1]).atan2(p[0] - center[0]);
                    let turn = std::f64::consts::TAU;
                    let by = (q[1] - center[1]).atan2(q[0] - center[0]) - a0;
                    let by = if ccw { by.rem_euclid(turn) } else { -(-by).rem_euclid(turn) };
                    let n = (r * by.abs() / 0.3).ceil().max(1.0) as usize;
                    out.extend((0..=n).map(|k| a0 + by * k as f64 / n as f64).map(|a| [center[0] + r * a.cos(), center[1] + r * a.sin(), q[2]]));
                }
                _ => {
                    let n = ((q[0] - p[0]).hypot(q[1] - p[1]) / 0.3).ceil().max(1.0) as usize;
                    out.extend((0..=n).map(|k| k as f64 / n as f64).map(|t| [p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t, q[2]]));
                }
            }
        }
        last = Some(m.to);
    }
    out
}

/// Bar stock along Y: `half` either side of the axis in X, 50 in Y, up to 16.
struct WideStock {
    half: f64,
}

impl Remaining for WideStock {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        let (x, y) = (self.half, 50.0);
        let c = [[-x, -y], [x, -y], [x, y], [-x, y]].map(|p| Vec2::new(p[0], p[1]));
        let outer = Loop2 { segs: (0..4).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect() };
        Ok(if low > 16.0 { Vec::new() } else { vec![Region2 { outer, holes: Vec::new() }] })
    }
    fn top(&self) -> Option<f64> {
        Some(16.0)
    }
}

/// The last ring round the middle, .012 and .046 farther out than the tool's radius, left a thread
/// standing at every level: the round after it was taken for one that cuts nothing (2026-12-24).
#[test]
fn no_thread_of_stock_is_left_standing_in_the_middle() {
    let floor = ok(solidcraft_kernel::box_solid(Vec3::new(-50.0, -50.0, -5.0), Vec3::new(50.0, 50.0, -1.0)));
    let part = facets_of(&[&floor], 0.01);
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    for (half, ae) in [(18.0, 2.0), (18.0, 3.0), (28.034, 4.0)] {
        let stock = BoxStock { half, top: 16.0 };
        let s = Rough3d { bottom: 12.0, ae, ramp_angle: None, ..settings() };
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
        let area = [square(half + 6.0)];
        let got = rough_outside(&K, &part, &stack, cutter, &area, &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside)).unwrap();
        let near = level_points(&got.moves).iter().map(|q| q[0].hypot(q[1])).fold(f64::INFINITY, f64::min);
        assert!(near <= 5.0, "stock {half}, load {ae}: the nearest cut is {near} from the middle");
    }
}

/// How many corners of `turn` degrees or more the passes at one height have, from cut to cut.
fn sharp_corners(moves: &[solidcraft_cam_model::Move], turn: f64) -> usize {
    let (mut sharp, mut at, mut going) = (0, None::<[f64; 3]>, None::<Vec2>);
    for m in moves.iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })) {
        let from = at.replace(m.to);
        let Some(from) = from.filter(|f| m.role == MoveRole::Cut && (f[2] - m.to[2]).abs() < 1e-6) else {
            going = None;
            continue;
        };
        let (a, b) = (Vec2::new(from[0], from[1]), Vec2::new(m.to[0], m.to[1]));
        let (starts, ends) = match m.kind {
            MoveKind::Arc { center, ccw, .. } => {
                let way = |p: Vec2| {
                    let out = p - Vec2::new(center[0], center[1]);
                    if ccw { Vec2::new(-out.y, out.x) } else { Vec2::new(out.y, -out.x) }
                };
                (way(a), way(b))
            }
            _ => (b - a, b - a),
        };
        let (Some(starts), Some(ends)) = (starts.normalized(), ends.normalized()) else { continue };
        if going.is_some_and(|g| g.dot(starts) <= turn.to_radians().det_cos()) {
            sharp += 1;
        }
        going = Some(ends);
    }
    sharp
}

/// Laps closing in on the middle of a long plate, cut both ways: their corners get rounder lap by lap.
/// Once the strip left was narrower than that rounding, the laps after went on as square boxes, whose
/// corners stood out past the round ones.
#[test]
fn laps_stay_round_to_the_middle_of_a_long_plate() {
    let floor = ok(solidcraft_kernel::box_solid(Vec3::new(-28.0, -50.0, -5.0), Vec3::new(28.0, 50.0, -1.0)));
    let part = facets_of(&[&floor], 0.01);
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let stock = WideStock { half: 28.0 };
    let s = Rough3d { bottom: 12.0, ae: 0.8, ramp_angle: None, style: FrontStyle::Sharp, ..settings() };
    let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
    let feeds = Feeds { both_ways: true, ..feeds() };
    let got = rough_outside(&K, &part, &stack, cutter, &[sides(33.0, 55.0)], &s, &feeds, None, Stop::NEVER, None, None, Some(outside)).unwrap();
    assert_eq!(sharp_corners(&got.moves, 45.0), 0);
    // And the strip in the middle is cut: some pass runs within the tool's radius of all of it.
    let cuts = level_cuts(&got.moves);
    for y in (-46..=46).map(f64::from) {
        for x in [-4.0, -2.0, 0.0, 2.0, 4.0] {
            let p = Vec2::new(x, y);
            let near = cuts.iter().map(|(a, b)| off_line(p, *a, *b)).fold(f64::INFINITY, f64::min);
            assert!(near <= 5.0, "at {x}, {y} the nearest pass is {near} away");
        }
    }
}

/// How far `p` is from the straight line between `a` and `b`, seen from above.
fn off_line(p: Vec2, a: [f64; 3], b: [f64; 3]) -> f64 {
    let (a, b) = (Vec2::new(a[0], a[1]), Vec2::new(b[0], b[1]));
    let along = b - a;
    let t = if along.dot(along) > 0.0 { ((p - a).dot(along) / along.dot(along)).clamp(0.0, 1.0) } else { 0.0 };
    p.dist(a + along * t)
}

/// A block with a closed pocket and a step open to the outside: at each height the step is cut first,
/// from outside the stock, and only then does the tool ramp down into the pocket.
#[test]
fn what_is_open_to_the_outside_is_cut_before_a_closed_pocket() {
    let block = |a: [f64; 3], b: [f64; 3]| ok(solidcraft_kernel::box_solid(Vec3::new(a[0], a[1], a[2]), Vec3::new(b[0], b[1], b[2])));
    let less = |a, b| ok(solidcraft_kernel::ops::boolean(&a, &b, solidcraft_kernel::BoolOp::Cut)).expect("one body");
    // The pocket is on either side: which area comes first must not hang on where it lies.
    for side in [-1.0, 1.0] {
        let along = |a: f64, b: f64| if side > 0.0 { (a, b) } else { (-b, -a) };
        let ((pa, pb), (sa, sb)) = (along(-20.0, 10.0), along(25.0, 60.0));
        let body = less(block([-28.0, -50.0, 0.0], [28.0, 50.0, 16.0]), block([-15.0, pa, 4.0], [15.0, pb, 20.0]));
        let part = facets_of(&[&less(body, block([-40.0, sa, 4.0], [40.0, sb, 20.0]))], 0.01);
        let tool = flat_tool(10.0);
        let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
        let stock = WideStock { half: 28.0 };
        let s = Rough3d { bottom: 4.0, ..settings() };
        for past in [5.0, 10.0] {
            let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
            let area = [sides(28.0 + past, 50.0 + past)];
            let got = rough_outside(&K, &part, &stack, cutter, &area, &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside)).unwrap();
            let in_pocket = |p: [f64; 3]| p[0].abs() < 15.0 && pa < p[1] && p[1] < pb;
            let mut heights: Vec<f64> = level_cuts(&got.moves).iter().map(|c| c.1[2]).collect();
            heights.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
            let mut seen = 0;
            for z in heights {
                let cuts: Vec<_> = level_cuts(&got.moves).into_iter().filter(|c| (c.1[2] - z).abs() < 1e-6).collect();
                let (Some(pocket), Some(open)) = (cuts.iter().position(|c| in_pocket(c.1)), cuts.iter().rposition(|c| !in_pocket(c.1))) else {
                    continue;
                };
                assert!(open < pocket, "at {z} the pocket is cut before the step, side {side}, {past} past");
                seen += 1;
            }
            assert!(seen >= 2, "both are cut at only {seen} heights, side {side}, {past} past");
            // The tool never ramps outside the pocket.
            assert!(got.moves.iter().all(|m| m.role != MoveRole::Ramp || in_pocket(m.to)));
        }
    }
}

/// A step 4 wide down one whole side of an 80 square block, each side in turn: the tool comes down
/// where the first pass starts, not at the far end of the air beside it to feed all the way back at
/// every level (2026-12-24).
#[test]
fn the_tool_comes_down_beside_where_its_first_pass_starts() {
    let block = |lo: [f64; 3], hi: [f64; 3]| ok(solidcraft_kernel::box_solid(Vec3::new(lo[0], lo[1], lo[2]), Vec3::new(hi[0], hi[1], hi[2])));
    let stock = BoxStock { half: 40.0, top: 16.0 };
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let s = Rough3d { bottom: 6.5, stepdown: 3.5, ramp_angle: None, ..settings() };
    for side in 0..4 {
        let mut half = [[-40.0, -40.0], [40.0, 40.0]];
        half[side / 2][side % 2] *= 0.9;
        let (low, up) = (block([-40.0, -40.0, 0.0], [40.0, 40.0, 6.0]), block([half[0][0], half[0][1], 6.0], [half[1][0], half[1][1], 16.0]));
        let part = facets_of(&[&low, &up], 0.01);
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
        let got =
            rough_outside(&K, &part, &stack, cutter, &[square(50.0)], &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside)).unwrap();
        // How far it feeds level from where it comes down to the first cut, at each level.
        let (mut last, mut fed, mut down) = ([0.0f64; 3], None, Vec::new());
        for m in got.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })) {
            let level = (m.to[0] - last[0]).hypot(m.to[1] - last[1]);
            match m.role {
                _ if m.to[2] < last[2] - 1.0 => fed = Some(0.0),
                MoveRole::Cut => down.extend(fed.take()),
                _ => fed = fed.map(|f: f64| f + level),
            }
            last = m.to;
        }
        assert!(down.len() >= 2 && down.iter().all(|&f| f < 25.0), "side {side}: {down:?}");
    }
}

#[test]
fn a_region_near_one_side_of_the_stock_is_not_cut_past_on_the_others() {
    // A region 20 either way, D10 tool. The stock ends 4 past it in X, where the tool comes in
    // from the air, and runs on 30 past it in Y: what lies over 5 (the radius) past the region
    // there is not to be cut (row 215 of the SurfCAM comparison, 2026-12-23).
    let (part, stock) = (dome_on_plate(), WideStock { half: 24.0 });
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
    let got = rough_outside(&K, &part, &stack, cutter, &[square(20.0)], &settings(), &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap();
    let cuts = level_points(&got.moves);
    assert!(cuts.iter().any(|q| q[0].abs() > 24.0), "it still comes in from the side");
    for at in &cuts {
        // Past the region in Y the stock is kept from a radius out. Round the region's corner the
        // nearest of it is at the stock's side, (24, 23.15).
        let (x, y) = (at[0].abs(), at[1].abs());
        let clear = if x < 20.0 { 25.1 - y } else { (x - 24.0).hypot((23.15 - y).max(0.0)) };
        assert!(clear > 5.0 - 0.3, "at {at:?} it cuts stock the region keeps");
    }
    assert!(cuts.iter().any(|q| q[0].abs() < 16.0 && q[1].abs() < 16.0), "the middle is cut");
}

#[test]
fn a_drawn_region_holds_the_tool_s_center() {
    // The same region and stock as above, drawn by the person: the tool's center stays in it (it
    // went out to 28, a radius past the stock), and the whole region is still cut.
    let (part, stock) = (dome_on_plate(), WideStock { half: 24.0 });
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let go = |h: f64| {
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: false };
        rough_outside(&K, &part, &stack, cutter, &[square(h)], &settings(), &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap().moves
    };
    let cuts = level_points(&go(20.0));
    let most = 20.0 + limit(1e-6, 2.5e-4);
    assert!(cuts.iter().all(|q| q[0].abs() < most && q[1].abs() < most), "the center leaves the region");
    for x in [-19.0, 0.0, 19.0] {
        assert!(cuts.iter().any(|q| (q[2] - 12.0).abs() < 1e-9 && (q[0] - x).hypot(q[1] - 19.0) < 5.0), "{x} is left");
    }
    // Drawn past the stock's side, it still comes in from there: straight down beside it.
    let downs = descents(&go(32.0));
    for z in [12.0, 8.0, 4.0] {
        let first = downs.iter().find(|(_, q)| (q[2] - z).abs() < 1e-9);
        assert!(first.is_some_and(|(p, q)| q[0].abs() > 29.0 && p[0] == q[0] && p[1] == q[1]), "at {z}: {first:?}");
    }
}

/// Each descent onto a cutting level: (from, to) of every feed move that goes down.
fn descents(moves: &[solidcraft_cam_model::Move]) -> Vec<([f64; 3], [f64; 3])> {
    let mut out = Vec::new();
    let mut last: Option<[f64; 3]> = None;
    for m in moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if let Some(p) = last
            && !matches!(m.kind, MoveKind::Rapid)
            && m.to[2] < p[2] - 1e-9
        {
            out.push((p, m.to));
        }
        last = Some(m.to);
    }
    out
}

fn outside_rough(stock: &BoxStock) -> solidcraft_cam_toolpath::rough3d::Roughed {
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let outside = Outside { stock, standing: None, fixtures: None, past_boundary: true };
    match rough_outside(&K, &part, &stack, cutter, &[square(30.0)], &settings(), &feeds(), None, Stop::NEVER, None, None, Some(outside)) {
        Ok(g) => g,
        Err(e) => panic!("{e}"),
    }
}

/// Rest off from a stock body: the box round it says where the tool goes, and going straight down is
/// judged on the body itself.
#[test]
fn going_straight_down_is_judged_on_the_stock_s_own_shape_and_the_path_is_the_same() {
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let stock = BoxStock { half: 25.0, top: 16.0 };
    let s = Rough3d { ramp_angle: Some(3f64.to_radians()), ..settings() };
    let go = |standing: Option<&dyn Remaining>| {
        let outside = Outside { stock: &stock, standing, fixtures: None, past_boundary: true };
        rough_outside(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap()
    };
    let red = |got: &solidcraft_cam_toolpath::rough3d::Roughed| got.findings.iter().any(|f| matches!(f.kind, FindingKind::StraightIntoStock { .. }));
    let (boxed, wider) = (go(None), go(Some(&BoxStock { half: 40.0, top: 16.0 })));
    assert!(!red(&boxed), "it comes down beside the box: {:?}", boxed.findings);
    assert!(red(&wider), "stock stands where it comes down: {:?}", wider.findings);
    assert_eq!(boxed.moves, wider.moves);
}

#[test]
fn an_open_level_is_entered_from_outside_the_stock_straight_down_in_the_air() {
    // Box stock 50 x 50 round the dome, D10 tool: the stock grown by the tool radius reaches 30
    // from the axis, so the tool comes straight down beyond that (the boundary is 30, the air
    // beside it is let in) and cuts in from the side: no helix, no ramp.
    let stock = BoxStock { half: 25.0, top: 16.0 };
    let got = outside_rough(&stock);
    let downs = descents(&got.moves);
    assert!(!downs.is_empty());
    for (p, q) in &downs {
        assert!((p[0] - q[0]).abs() < 1e-9 && (p[1] - q[1]).abs() < 1e-9, "every descent is straight down: {p:?} -> {q:?}");
        // A descent below the stock's top stays outside the stock grown by the tool radius.
        if q[2] < stock.top {
            assert!(q[0].abs() >= 30.0 || q[1].abs() >= 30.0, "came down beside the stock, not into it: {q:?}");
        }
    }
    let cuts = level_cuts(&got.moves);
    for z in [12.0, 8.0, 4.0] {
        assert!(cuts.iter().any(|(_, q)| (q[2] - z).abs() < 1e-9 && q[0].abs() < 25.0 && q[1].abs() < 25.0), "the level at {z} cuts into the stock");
    }
    // Nothing said of a vise the setup doesn't have (George's card, 2026-12-25).
    assert!(!got.findings.iter().any(|f| matches!(f.kind, FindingKind::FixtureUnchecked { .. })), "{:?}", got.findings);
    // Every move is clear of the part.
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    assert!(verify(&dome_on_plate(), &stack, None, &got.moves, None, 0.1, Stop::NEVER).is_ok());
}

/// Stock standing farther past the boundary than the tool reaches closes off a part that is open all
/// round: the tool comes in from the stock's edge down one lane, the same at every level, and says so.
#[test]
fn stock_far_past_the_boundary_is_come_into_down_a_lane_from_its_edge() {
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let stock = BoxStock { half: 45.0, top: 16.0 };
    let run = |s: &Rough3d, past_boundary: bool, left: Option<&dyn Remaining>| {
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary };
        rough_outside(&K, &part, &stack, cutter, &[square(30.0)], s, &feeds(), left, Stop::NEVER, None, None, Some(outside)).unwrap()
    };
    let lane = |f: &&Finding| matches!(&f.kind, FindingKind::Note { text, .. } if text == LANE_NOTE);
    for (left, steered) in [(None, false), (Some(&stock as &dyn Remaining), false), (Some(&stock as &dyn Remaining), true)] {
        let s = Rough3d { steered, ramp_angle: Some(3f64.to_radians()), ..settings() };
        let got = run(&s, true, left);
        // Straight down only, and only where no stock stands.
        let mut downs = 0;
        for (p, q) in descents(&got.moves).into_iter().filter(|(p, q)| p[2] - q[2] > 0.01) {
            assert!((p[0] - q[0]).hypot(p[1] - q[1]) < 1e-6, "ramped {p:?} to {q:?}, new passes {steered}");
            assert!(q[0].abs().max(q[1].abs()) > 50.0, "down in the stock at {q:?}, new passes {steered}");
            downs += 1;
        }
        assert!(downs > 0);
        assert_eq!(got.findings.iter().filter(lane).count(), 1, "{:?}", got.findings);
        // Past the boundary only in the one lane: a tool diameter wide for the center, on one side.
        let past: Vec<[f64; 3]> = got.moves.iter().map(|m| m.to).filter(|p| p[2] < 16.0 && p[0].abs().max(p[1].abs()) > 30.5).collect();
        let along = |k: usize| past.iter().map(|p| p[k]).fold((f64::INFINITY, f64::NEG_INFINITY), |a, v| (a.0.min(v), a.1.max(v)));
        let (x, y) = (along(0), along(1));
        assert!((x.1 - x.0).min(y.1 - y.0) < 10.0 + 0.1, "{x:?} {y:?}");
        assert!(verify(&part, &stack, None, &got.moves, None, 0.1, Stop::NEVER).is_ok());
        // Not past a boundary the person drew, nor the outline of the faces they picked.
        for drawn in [run(&s, false, left), run(&Rough3d { lane: false, ..s.clone() }, true, left)] {
            assert_eq!(drawn.findings.iter().filter(lane).count(), 0);
            assert!(drawn.moves.iter().all(|m| m.to[2] >= 16.0 || m.to[0].abs().max(m.to[1].abs()) < 30.0 + 1e-6));
        }
    }
}

/// A body narrower than its stock, with a block nearly as wide as the stock at its end: once the holder
/// is down beside the stock, the tool still comes in from outside and never down on the stock's edge. The
/// air starts farther out there, by as much as the holder is wider, and wasn't joined to what is cut.
#[test]
fn below_the_holder_the_tool_still_comes_in_from_outside_the_stock() {
    let block = |a: [f64; 3], b: [f64; 3]| ok(solidcraft_kernel::box_solid(Vec3::new(a[0], a[1], a[2]), Vec3::new(b[0], b[1], b[2])));
    let (body, end) = (block([-30.0, -8.0, 6.0], [10.0, 8.0, 30.0]), block([10.0, -28.0, 0.0], [30.0, 28.0, 28.0]));
    let part = facets_of(&[&body, &end], 0.02);
    let tool = flat_tool(20.0);
    let cutter = Cutter::of(&tool).unwrap();
    let mut stack = Stack::of(&tool, 0.0).unwrap();
    // Down beside the stock from height 15 on.
    stack.pieces.push(solidcraft_cam_surface::Piece::cylinder(18.0, 15.0, solidcraft_cam_surface::Part::Holder));
    let stock = BoxStock { half: 30.0, top: 30.0 };
    let s = Rough3d { top: 30.0, bottom: 0.0, stepdown: 5.0, ae: 8.0, retract_height: 35.0, clearance_height: 40.0, ramp_angle: None, ..settings() };
    for steered in [false, true] {
        let s = Rough3d { steered, ..s.clone() };
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
        let got =
            rough_outside(&K, &part, &stack, cutter, &[square(50.0)], &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside)).unwrap();
        // The lowest cut over each place of the stock, millimeter by millimeter.
        let mut high = vec![30.0f64; 60 * 60];
        let under = |p: [f64; 3]| {
            let over = move |k: &usize| (((k % 60) as f64) - 29.5 - p[0]).hypot(((k / 60) as f64) - 29.5 - p[1]) < 9.5;
            (0..60 * 60).filter(over).collect::<Vec<usize>>()
        };
        let (mut last, mut deep) = (None::<[f64; 3]>, 0);
        for m in got.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })) {
            if let Some(from) = last {
                if m.to[2] < from[2] && m.to[2] < 30.0 {
                    let on = under(m.to).iter().filter(|k| high[**k] > m.to[2] + 0.05).count();
                    assert_eq!(on, 0, "down on the stock at {:?}, new passes {steered}", m.to);
                    deep += usize::from(m.to[2] < 14.0);
                }
                if m.to[2] < 30.0 {
                    samples(from, m, 1.0).into_iter().for_each(|p| under(p).into_iter().for_each(|k| high[k] = high[k].min(p[2])));
                }
            }
            last = Some(m.to);
        }
        assert!(deep > 0, "nothing is cut below the holder, new passes {steered}");
    }
}

/// Clamps on three sides: the lane is on the fourth, clear of them. On all four: no lane, a helix, and
/// nothing said of one. With one side of the stock cut away before, the tool comes in there.
#[test]
fn a_lane_keeps_off_the_clamps_and_is_not_cut_where_a_side_is_open() {
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let stock = BoxStock { half: 45.0, top: 16.0 };
    let s = Rough3d { ramp_angle: Some(3f64.to_radians()), ..settings() };
    let run = |fixtures: Option<&(dyn solidcraft_cam_toolpath::fixtures::Fixtures + Sync)>, left: &(dyn Remaining + Sync)| {
        let outside = Outside { stock: left, standing: None, fixtures, past_boundary: true };
        rough_outside(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), Some(left), Stop::NEVER, None, None, Some(outside)).unwrap()
    };
    let lanes = |g: &solidcraft_cam_toolpath::rough3d::Roughed| {
        g.findings.iter().filter(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text == LANE_NOTE)).map(|f| f.at).collect::<Vec<_>>()
    };
    let ramps = |g: &solidcraft_cam_toolpath::rough3d::Roughed| {
        descents(&g.moves).iter().filter(|(p, q)| p[2] - q[2] > 0.01 && (p[0] - q[0]).hypot(p[1] - q[1]) > 1e-6).count()
    };
    let sides = [([37.0, -45.0, 0.0], [45.0, 45.0, 20.0]), ([-45.0, -45.0, 0.0], [-37.0, 45.0, 20.0]), ([-45.0, 37.0, 0.0], [45.0, 45.0, 20.0])];
    let three = Jaws(sides.to_vec());
    let got = run(Some(&three), &stock);
    let at = lanes(&got);
    assert!(at.len() == 1 && at[0][1] < -29.0, "{at:?}");
    assert_eq!(ramps(&got), 0);
    let off = 5.0 + solidcraft_cam_model::FixtureAvoid::DEFAULT.radial - 0.01;
    for m in got.moves.iter().filter(|m| m.to[2] < 20.0) {
        for (a, b) in &sides {
            let (dx, dy) = ((a[0] - m.to[0]).max(m.to[0] - b[0]).max(0.0), (a[1] - m.to[1]).max(m.to[1] - b[1]).max(0.0));
            assert!(dx.hypot(dy) >= off, "beside a clamp at {:?}", m.to);
        }
    }
    let four = Jaws(sides.iter().copied().chain([([-45.0, -45.0, 0.0], [45.0, -37.0, 20.0])]).collect());
    let shut = run(Some(&four), &stock);
    assert!(lanes(&shut).is_empty() && ramps(&shut) > 0, "{:?}", shut.findings);
    let cut_before = SideCut(-24.0);
    let open = run(None, &cut_before);
    assert!(lanes(&open).is_empty() && ramps(&open) == 0, "{:?} {}", open.findings, ramps(&open));
}

/// Box stock out to 45 and up to 16, cut away already where y is under this.
struct SideCut(f64);

impl Remaining for SideCut {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        let c = [[-45.0, self.0], [45.0, self.0], [45.0, 45.0], [-45.0, 45.0]].map(|p| Vec2::new(p[0], p[1]));
        let outer = Loop2 { segs: (0..4).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect() };
        Ok(if low > 16.0 { Vec::new() } else { vec![Region2 { outer, holes: Vec::new() }] })
    }
    fn top(&self) -> Option<f64> {
        Some(16.0)
    }
}

#[test]
fn a_level_with_no_room_beside_the_stock_is_entered_by_the_helix() {
    // Stock 200 x 200: its edge is farther than a lane is cut from the boundary, so there is no air
    // and each level helixes in, with no warning.
    let stock = BoxStock { half: 100.0, top: 16.0 };
    let got = outside_rough(&stock);
    let downs = descents(&got.moves);
    assert!(downs.iter().any(|(p, q)| (p[0] - q[0]).abs() > 1e-6 || (p[1] - q[1]).abs() > 1e-6), "a helix goes down round, not straight");
    assert!(!got.findings.iter().any(|f| matches!(f.kind, FindingKind::FixtureUnchecked { .. })), "{:?}", got.findings);
}

/// A box boss from (-10, -10) to (10, 10), `height` tall, standing on a plate whose top is at 0.
fn boss_on_plate(height: f64) -> Part3d {
    let boss = ok(solidcraft_kernel::box_solid(Vec3::new(-10.0, -10.0, 0.0), Vec3::new(10.0, 10.0, height)));
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -5.0), Vec3::new(40.0, 40.0, 0.0)));
    match Part3d::read(&[boss.record(), plate.record()], &Frame::IDENTITY) {
        Ok(p) => p,
        Err(e) => panic!("{e}"),
    }
}

fn rough_with(part: &Part3d, s: &Rough3d) -> solidcraft_cam_toolpath::rough3d::Roughed {
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    match rough(&K, part, &stack, cutter, &[square(30.0)], s, &feeds(), None, Stop::NEVER) {
        Ok(g) => g,
        Err(e) => panic!("{e}"),
    }
}

/// The boss's own body, a layer `thick` on its walls and a lump on the wall at x = 10 (out to
/// x = 16, 8 wide), the same at every height up to `top`;
/// the reader says a cut wall may show `skin` where nothing is left.
struct Walled {
    thick: f64,
    top: f64,
    skin: f64,
    /// What a section adds on top of the skin.
    spread: f64,
}

impl Remaining for Walled {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        if low > self.top {
            return Ok(Vec::new());
        }
        let h = 10.0 + self.thick;
        let at = [[-h, -h], [h, -h], [h, -4.0], [16.0, -4.0], [16.0, 4.0], [h, 4.0], [h, h], [-h, h]];
        let segs = (0..at.len())
            .map(|i| (at[i], at[(i + 1) % at.len()]))
            .map(|(p, q)| Seg2::Line { a: Vec2::new(p[0], p[1]), b: Vec2::new(q[0], q[1]) })
            .collect();
        Ok(vec![Region2 { outer: Loop2 { segs }, holes: vec![] }])
    }
    fn top(&self) -> Option<f64> {
        Some(self.top)
    }
    fn wall_skin(&self) -> f64 {
        self.skin
    }
    fn section_spread(&self, _tol: f64) -> f64 {
        self.spread
    }
}

fn rest_round_the_boss(left: &dyn Remaining) -> solidcraft_cam_toolpath::rough3d::Roughed {
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let outside = Outside { stock: left, standing: None, fixtures: None, past_boundary: true };
    match rough_outside(
        &K,
        &boss_on_plate(16.0),
        &stack,
        cutter,
        &[square(30.0)],
        &settings(),
        &feeds(),
        Some(left),
        Stop::NEVER,
        None,
        None,
        Some(outside),
    ) {
        Ok(g) => g,
        Err(e) => panic!("{e}"),
    }
}

/// Rest roughing beside a boss an earlier tool finished: a real lump is left on one wall, and the
/// stock still shows a 0.25 mm skin on the others (George's plate, 2026-12-10: the rest operation
/// went round every finished wall, and did the same again when run twice). With the reader's wall
/// skin only the lump is cut, and the toolpath says so once; with no skin named, or one above
/// the most allowed, the tool goes round the boss as before; a real layer on the walls is still
/// cut, with nothing said.
#[test]
fn a_wall_skin_is_not_cut_again_and_a_real_layer_on_a_wall_still_is() {
    let notes = |g: &solidcraft_cam_toolpath::rough3d::Roughed| {
        g.findings.iter().filter(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text == WALL_SKIN_NOTE)).count()
    };
    // The lump stands at x 10..16: a cut at x below -10 is at the far wall.
    let far = |g: &solidcraft_cam_toolpath::rough3d::Roughed| level_cuts(&g.moves).iter().filter(|(p, q)| p[0] < -10.0 && q[0] < -10.0).count();
    let near = |g: &solidcraft_cam_toolpath::rough3d::Roughed| level_cuts(&g.moves).iter().filter(|(p, _)| p[0] > 10.0).count();
    for named in [0.3, MAX_WALL_SKIN] {
        let skin = rest_round_the_boss(&Walled { thick: 0.25, top: 16.0, skin: named, spread: 0.0 });
        assert!(near(&skin) > 0, "the lump is cut");
        assert_eq!(far(&skin), 0, "the skin on the far wall was gone over");
        assert_eq!(notes(&skin), 1, "said once: {:?}", skin.findings);
        // A real layer on the walls, well over the skin, is still cut, and nothing is said.
        let layer = rest_round_the_boss(&Walled { thick: named + 0.5, top: 16.0, skin: named, spread: 0.0 });
        assert!(far(&layer) > 0, "a real layer on the far wall is left uncut: {:?}", layer.findings);
        assert_eq!(notes(&layer), 0, "nothing is left out: {:?}", layer.findings);
    }
    // No skin named, or one above the most allowed (a coarse stock): any touch counts, as before.
    let plain = rest_round_the_boss(&Walled { thick: 0.25, top: 16.0, skin: 0.0, spread: 0.0 });
    assert!(far(&plain) > 0, "with no skin named, any touch counts");
    assert_eq!(notes(&plain), 0);
    let coarse = rest_round_the_boss(&Walled { thick: 0.25, top: 16.0, skin: MAX_WALL_SKIN + 0.01, spread: 0.0 });
    assert_eq!(coarse.moves, plain.moves, "a skin above the most allowed must count as none");
    assert_eq!(notes(&coarse), 0);
    // The section's own squares ride on top of the stock's skin (Vera, 2026-12-10): 0.366 of the
    // stock's own and 0.141 of the section's is 0.507 in all, and gets its skin whole (a layer
    // 0.45 thick, under it, is left; one well over it is cut).
    let on_top = rest_round_the_boss(&Walled { thick: 0.45, top: 16.0, skin: 0.366, spread: 0.141 });
    assert_eq!(far(&on_top), 0, "0.507 in all is allowed for: the far wall was gone over");
    assert_eq!(notes(&on_top), 1, "{:?}", on_top.findings);
    let layer = rest_round_the_boss(&Walled { thick: 1.0, top: 16.0, skin: 0.366, spread: 0.141 });
    assert!(far(&layer) > 0, "a real layer is left uncut: {:?}", layer.findings);
    // Just over the most in all (0.45 + 0.16 = 0.61 > 0.6): none, though the stock's own is
    // under its ceiling.
    let over = rest_round_the_boss(&Walled { thick: 0.25, top: 16.0, skin: 0.45, spread: 0.16 });
    assert_eq!(over.moves, plain.moves, "over {MAX_WALL_SKIN_WITH_SECTION} in all must count as no skin");
    assert_eq!(notes(&over), 0);
    // And a spread with no skin of the stock's own is no skin.
    let bare = rest_round_the_boss(&Walled { thick: 0.25, top: 16.0, skin: 0.0, spread: 0.141 });
    assert_eq!(bare.moves, plain.moves);
}

/// What an earlier tool left round a boss 40 tall: a layer `thick` on its walls down to `deep`, and under
/// that the whole block, 30 either side.
struct HalfWayDown {
    thick: f64,
    deep: f64,
}

impl Remaining for HalfWayDown {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(match low {
            z if z >= 40.0 => Vec::new(),
            z if z >= self.deep => vec![square(10.0 + self.thick)],
            _ => vec![square(30.0)],
        })
    }
    fn top(&self) -> Option<f64> {
        Some(40.0)
    }
    fn wall_skin(&self) -> f64 {
        0.5
    }
}

/// An earlier tool went half way down a boss and left up to a wall skin on it, which is not gone over
/// again. Cut to the wall itself under that, the tool above its flutes rubbed on the layer, .02 in deep,
/// and so did every rapid up out of there: down there it stays as far off as the layer is thick.
#[test]
fn what_is_left_on_a_wall_over_the_flutes_keeps_the_tool_off_under_it() {
    let nearest = |thick: f64, flutes: f64| {
        let left = HalfWayDown { thick, deep: 24.0 };
        let tool = Tool { flute_length: flutes, shoulder_length: flutes, ..flat_tool(10.0) };
        let s = Rough3d { top: 40.0, bottom: 16.0, retract_height: 45.0, clearance_height: 50.0, tolerance: 0.05, flutes, ..settings() };
        let outside = Outside { stock: &left, standing: None, fixtures: None, past_boundary: true };
        let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
        let part = boss_on_plate(40.0);
        let make = |on: Option<Spread>| {
            rough_outside(&K, &part, &stack, cutter, &[square(40.0)], &s, &feeds(), Some(&left), Stop::NEVER, on, None, Some(outside)).unwrap()
        };
        let got = make(None);
        assert_eq!(got.moves, make(Some(&on_threads)).moves, "the same worked out at once");
        // How near the tool's side comes to the boss, where the layer stands over its flutes and where not.
        let mut near = [f64::INFINITY; 2];
        for (p, q) in level_cuts(&got.moves) {
            for at in [p, q] {
                let off = (at[0].abs() - 10.0).max(0.0).hypot((at[1].abs() - 10.0).max(0.0)) - 5.0;
                let under = usize::from(p[2] + flutes < 40.0);
                near[under] = near[under].min(off);
            }
        }
        near
    };
    // The levels are at 20 and under: flutes 12 long end below the boss's top at all of them.
    let [_, under] = nearest(0.4, 12.0);
    assert!(under > 0.39 && under < 0.6, "beside a layer .4 thick: {under}");
    // As long as the boss is tall, they take the layer off as they go by.
    let [clear, _] = nearest(0.4, 40.0);
    assert!(clear < 0.2, "long flutes: {clear}");
    // With nothing left over it, it goes in to the wall.
    let [_, bare] = nearest(0.0, 12.0);
    assert!(bare < 0.2, "a clean wall: {bare}");
}

/// What an earlier tool left in a pocket 40 square and 40 deep: a layer .49 thick on its walls down to 24.
struct InPocket;

impl Remaining for InPocket {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        let hole = square(20.0 - 0.49).outer.reversed();
        Ok(match low {
            z if z >= 40.0 => Vec::new(),
            z if z >= 24.0 => vec![Region2 { holes: vec![hole], ..square(30.0) }],
            _ => vec![square(30.0)],
        })
    }
    fn top(&self) -> Option<f64> {
        Some(40.0)
    }
    fn wall_skin(&self) -> f64 {
        0.5
    }
}

/// `x0, y0` to `x1, y1`.
fn block(a: [f64; 2], b: [f64; 2]) -> Region2 {
    let v = |x: f64, y: f64| Vec2::new(x, y);
    let (a, b, c, d) = (v(a[0], a[1]), v(b[0], a[1]), v(b[0], b[1]), v(a[0], b[1]));
    let segs = vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }];
    Region2 { outer: Loop2 { segs }, holes: vec![] }
}

/// What an earlier tool left in a channel 11.2 wide and 40 deep: a layer .49 thick on its walls down to 24.
struct InChannel;

impl Remaining for InChannel {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(match low {
            z if z >= 40.0 => Vec::new(),
            z if z >= 24.0 => vec![block([-30.0, -20.0], [-5.11, 20.0]), block([5.11, -20.0], [30.0, 20.0])],
            _ => vec![block([-30.0, -20.0], [30.0, 20.0])],
        })
    }
    fn top(&self) -> Option<f64> {
        Some(40.0)
    }
    fn wall_skin(&self) -> f64 {
        0.5
    }
}

/// Where the tool keeps off what stands over its flutes, more than that is left in a corner, and the note
/// says how much. Where keeping off would leave most of a cut, the levels above go to the wall itself and
/// their flutes take what the shank would rub on.
#[test]
fn a_note_says_what_is_left_in_a_corner_under_a_wall_skin_and_where_the_shank_may_rub() {
    let tool = Tool { flute_length: 12.0, shoulder_length: 12.0, ..flat_tool(10.0) };
    let s = Rough3d { top: 40.0, bottom: 16.0, retract_height: 45.0, clearance_height: 50.0, tolerance: 0.05, flutes: 12.0, ..settings() };
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let said = |part: &Part3d, area: Region2, left: &(dyn Remaining + Sync)| {
        let outside = Outside { stock: left, standing: None, fixtures: None, past_boundary: true };
        let got = rough_outside(&K, part, &stack, cutter, &[area], &s, &feeds(), Some(left), Stop::NEVER, None, None, Some(outside)).unwrap();
        let of = |note: &str| -> Vec<f64> {
            let notes = got.findings.iter().filter_map(|f| match &f.kind {
                FindingKind::Note { text, lengths } if text == note => Some(lengths[0]),
                _ => None,
            });
            notes.collect()
        };
        (of(WALL_SKIN_NOTE), of(MAY_RUB_NOTE), got.moves)
    };
    let wall = |a: [f64; 2], b: [f64; 2]| ok(solidcraft_kernel::box_solid(Vec3::new(a[0], a[1], 0.0), Vec3::new(b[0], b[1], 40.0)));
    let walls = [
        wall([-30.0, -30.0], [-20.0, 30.0]),
        wall([20.0, -30.0], [30.0, 30.0]),
        wall([-20.0, -30.0], [20.0, -20.0]),
        wall([-20.0, 20.0], [20.0, 30.0]),
    ];
    let floor = ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -5.0), Vec3::new(40.0, 40.0, 0.0)));
    let records: Vec<_> = walls.iter().chain([&floor]).map(|b| b.record()).collect();
    let pocket = Part3d::read(&records, &Frame::IDENTITY).unwrap_or_else(|e| panic!("{e}"));
    let (left, rubs, moves) = said(&pocket, square(19.0), &InPocket);
    assert!(!moves.is_empty() && left.len() == 1 && rubs.is_empty(), "{left:?} {rubs:?}");
    assert!(left[0] > 0.52 && left[0] < 0.7, "in a square corner of two layers .49 thick: {left:?}");

    // In a channel 1.2 wider than the tool, a layer on both walls: off both of them, hardly anything is cut.
    let sides = [wall([-30.0, -20.0], [-5.6, 20.0]), wall([5.6, -20.0], [30.0, 20.0])];
    let records: Vec<_> = sides.iter().chain([&floor]).map(|b| b.record()).collect();
    let channel = Part3d::read(&records, &Frame::IDENTITY).unwrap_or_else(|e| panic!("{e}"));
    let (_, rubs, moves) = said(&channel, block([-3.0, -25.0], [3.0, 25.0]), &InChannel);
    assert!(rubs.is_empty(), "nothing is left to rub on: {rubs:?}");
    // The tool's center has .6 to each side of the middle, less what the outline stands in for its tolerance. Where a
    // level goes out to the wall, the flutes of one before it took the layer at every height its shank goes by.
    let cuts = level_cuts(&moves);
    let along = |(p, q): &([f64; 3], [f64; 3])| {
        let (p, q) = (*p, *q);
        (0..=20).map(move |k| f64::from(k) / 20.0).map(move |t| [0, 1].map(|i| p[i] + t * (q[i] - p[i])))
    };
    let reach = |z: f64, side: f64| {
        let here = cuts.iter().filter(|(p, _)| (p[2] - z).abs() < 1e-6).flat_map(along);
        here.filter(|p| p[1].abs() < 14.0).map(|p| side * p[0]).fold(0.0, f64::max)
    };
    let levels = [36.0, 32.0, 28.0, 24.0, 20.0, 16.0];
    for side in [-1.0, 1.0] {
        assert!(levels.iter().all(|&z| reach(z, side) < 0.6));
        let to_wall = |z: f64| reach(z, side) > 0.6 - 3.0 * 0.05;
        assert!(to_wall(20.0) && to_wall(16.0), "the floor is cut from wall to wall");
        for (k, &z) in levels.iter().enumerate().filter(|(_, z)| to_wall(**z)) {
            for h in (24..40).map(|h| f64::from(h) + 0.5).filter(|h| *h > z + 12.0) {
                assert!(levels[..k].iter().any(|&y| y < h && h < y + 12.0 && to_wall(y)), "the shank rubs at {h} with the tool at {z}, side {side}");
            }
        }
    }
    let (boss, left) = (boss_on_plate(40.0), HalfWayDown { thick: 0.4, deep: 24.0 });
    let (_, rubs, _) = said(&boss, square(40.0), &left);
    assert!(rubs.is_empty(), "{rubs:?}");
}

/// The boss's stock read twice: the usual way, too coarse to tell a finished wall, and closer.
struct TwoWays {
    usual: Walled,
    closer: Walled,
}

impl Remaining for TwoWays {
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<Region2>, String> {
        self.usual.section(low, high, tol)
    }
    fn top(&self) -> Option<f64> {
        self.usual.top()
    }
    fn wall_skin(&self) -> f64 {
        self.usual.wall_skin()
    }
    fn section_spread(&self, tol: f64) -> f64 {
        self.usual.section_spread(tol)
    }
    fn closer(&self) -> Option<&dyn Remaining> {
        Some(&self.closer)
    }
}

/// Where the usual stock is too coarse to tell a finished wall, the closer reading says what there
/// is to cut: the lump alone, from the air beside the usual one. A real layer on the walls is cut.
#[test]
fn a_closer_reading_of_the_stock_says_what_there_is_to_cut() {
    let far = |g: &solidcraft_cam_toolpath::rough3d::Roughed| level_cuts(&g.moves).iter().filter(|(p, q)| p[0] < -10.0 && q[0] < -10.0).count();
    let near = |g: &solidcraft_cam_toolpath::rough3d::Roughed| level_cuts(&g.moves).iter().filter(|(p, _)| p[0] > 10.0).count();
    let usual = || Walled { thick: 0.9, top: 16.0, skin: 0.95, spread: 0.1 };
    assert!(far(&rest_round_the_boss(&usual())) > 0, "the usual one alone goes round");
    let got = rest_round_the_boss(&TwoWays { usual: usual(), closer: Walled { thick: 0.25, top: 16.0, skin: 0.3, spread: 0.0 } });
    assert!(near(&got) > 0, "the lump is cut: {:?}", got.findings);
    assert_eq!(far(&got), 0, "a finished wall is gone round");
    assert!(!got.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached | FindingKind::NoEntry { .. })), "{:?}", got.findings);
    let layer = rest_round_the_boss(&TwoWays { usual: usual(), closer: Walled { thick: 0.8, top: 16.0, skin: 0.3, spread: 0.0 } });
    assert!(far(&layer) > 0, "a real layer is left uncut: {:?}", layer.findings);
}

/// Step up (George, 2026-12-10: "Our 3d adaptive lacks the step up"): round a dome the levels 4 mm
/// apart leave steps on its slope; with a 1 mm fine stepdown each space is cut again at 1 mm
/// steps, only in the band the slope left (a flat end mill of radius 5 at height z touches the
/// sphere of radius 15 out to 5 + sqrt(15² - z²)), and every move passes the last check.
#[test]
fn step_up_cuts_the_steps_a_slope_left_between_levels_and_nothing_else() {
    let part = dome_on_plate();
    let plain = rough_with(&part, &settings());
    let s = Rough3d { fine_stepdown: Some(1.0), ..settings() };
    let got = rough_with(&part, &s);
    let main = [12.0, 8.0, 4.0];
    let is_main = |z: f64| main.iter().any(|m| (m - z).abs() < 1e-6);
    assert!(!level_cuts(&plain.moves).iter().any(|(_, q)| !is_main(q[2])), "without it, only the levels");
    let steps: Vec<([f64; 3], [f64; 3])> = level_cuts(&got.moves).into_iter().filter(|(_, q)| !is_main(q[2])).collect();
    let heights: std::collections::BTreeSet<i64> = steps.iter().map(|(_, q)| (q[2] * 1000.0).round() as i64).collect();
    // Each space is stepped up; the kernel may refuse a level's fronts now and then (that level
    // is then left quietly), so most, not all, of the step heights are asked for.
    let asked = [6000, 7000, 9000, 10000, 11000, 13000, 14000];
    let found = asked.iter().filter(|z| heights.contains(z)).count();
    assert!(found + 1 >= asked.len(), "step-up levels at {heights:?}");
    for gap in [5000..8000, 9000..12000, 13000..16000] {
        assert!(heights.iter().any(|z| gap.contains(z)), "no step-up level in {gap:?}: {heights:?}");
    }
    assert!(!got.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached) && !main.contains(&f.at[2])), "{:?}", got.findings);
    // Each step-up cut stands in the band between the level below's reach and this one's, or
    // comes to it from the cleared area beside it.
    for (p, q) in &steps {
        let z = q[2];
        let below = main.iter().copied().filter(|m| *m < z).fold(f64::NEG_INFINITY, f64::max);
        let inner = 5.0 + (SPHERE * SPHERE - z * z).max(0.0).sqrt();
        let outer = 5.0 + (SPHERE * SPHERE - below * below).max(0.0).sqrt();
        for r in [p[0].hypot(p[1]), q[0].hypot(q[1])] {
            // The tool comes down in the cleared area within its own width of the band.
            assert!(r > inner - 0.5 && r < outer + 10.0 + 0.5, "a step-up cut at z {z} radius {r} is out of the band {inner}..{outer}");
        }
    }
    // Far less cutting than the levels themselves.
    let length = |c: &[([f64; 3], [f64; 3])]| c.iter().map(|(p, q)| (q[0] - p[0]).hypot(q[1] - p[1])).sum::<f64>();
    let all = level_cuts(&got.moves);
    let levels_only: Vec<_> = all.iter().copied().filter(|(_, q)| is_main(q[2])).collect();
    assert!(length(&steps) < length(&levels_only), "{} vs {}", length(&steps), length(&levels_only));
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    if let Err(e) = verify(&part, &stack, None, &got.moves, None, s.tolerance, Stop::NEVER) {
        panic!("{e}");
    }
}

/// Straight walls leave no steps: the step-up levels between levels round a box boss cut nothing
/// (the two levels' fitted outlines of a wall differ by a sliver, which is not cut).
#[test]
fn straight_walls_need_no_step_up() {
    let part = boss_on_plate(12.0);
    let s = Rough3d { top: 12.0, fine_stepdown: Some(1.0), ..settings() };
    let got = rough_with(&part, &s);
    let cuts = level_cuts(&got.moves);
    assert!(cuts.iter().any(|(_, q)| (q[2] - 4.0).abs() < 1e-6));
    let off: Vec<f64> = cuts.iter().map(|(_, q)| q[2]).filter(|z| (z - 8.0).abs() > 1e-6 && (z - 4.0).abs() > 1e-6).collect();
    assert!(off.is_empty(), "step-up cuts by straight walls: {off:?}");
}

/// Flats (George, 2026-12-10: "I also want it to detect where flats are"): a boss whose top is at
/// 10, between the levels at 12 and 8. Without it, its top keeps 2 mm (the level at 8 cannot stand
/// over it); with the flat given, a level just above 10 clears over the boss top.
#[test]
fn a_flat_between_two_levels_gets_its_own_level() {
    let part = boss_on_plate(10.0);
    let over_top = |r: &solidcraft_cam_toolpath::rough3d::Roughed| {
        level_cuts(&r.moves).iter().filter(|(_, q)| q[0].abs() < 9.0 && q[1].abs() < 9.0).map(|(_, q)| q[2]).fold(f64::INFINITY, f64::min)
    };
    let plain = rough_with(&part, &settings());
    assert!((over_top(&plain) - 12.0).abs() < 1e-6, "without flats the boss top is cut at 12 only: {}", over_top(&plain));
    let s = Rough3d { flats: vec![10.0], ..settings() };
    let got = rough_with(&part, &s);
    let z = over_top(&got);
    assert!(z >= 10.0 && z <= 10.0 + 0.75 * s.tolerance + 1e-6, "the flat's level stands just above it: {z}");
    // A flat outside the levels' span, or within a tolerance of a level, adds nothing.
    let s = Rough3d { flats: vec![30.0, 12.0 - 0.75 * 0.1, 2.0], ..settings() };
    let got = rough_with(&part, &s);
    let heights: std::collections::BTreeSet<i64> = level_cuts(&got.moves).iter().map(|(_, q)| (q[2] * 1000.0).round() as i64).collect();
    assert_eq!(heights.into_iter().collect::<Vec<_>>(), vec![4000, 8000, 12000]);
}

/// The cutting moves at height `z`: (from, to).
fn cuts_at(moves: &[solidcraft_cam_model::Move], z: f64) -> Vec<([f64; 3], [f64; 3])> {
    level_cuts(moves).into_iter().filter(|(p, q)| (p[2] - z).abs() < 1e-6 && (q[2] - z).abs() < 1e-6).collect()
}

fn length(cuts: &[([f64; 3], [f64; 3])]) -> f64 {
    cuts.iter().map(|(p, q)| (0..3).map(|k| (q[k] - p[k]).powi(2)).sum::<f64>().sqrt()).sum()
}

#[test]
fn a_flat_is_cut_only_where_the_level_below_could_not_reach() {
    // The boss's top (10) stands between the levels at 12 and 8, which clear everything round the
    // boss: its level cuts over the boss alone, never another trip round the outside.
    let s = Rough3d { flats: vec![10.0], ..settings() };
    let got = rough_with(&boss_on_plate(10.0), &s);
    let flat = cuts_at(&got.moves, 10.0 + 0.75 * s.tolerance);
    assert!(flat.iter().any(|(_, q)| q[0].abs() < 9.0 && q[1].abs() < 9.0), "the boss's top is cleared");
    let round = length(&cuts_at(&got.moves, 8.0));
    assert!(length(&flat) < 0.5 * round, "{:.0} at the flat, {round:.0} round the boss at 8", length(&flat));
    // The boss and a tool radius about it, plus the tool's way in from the cleared side.
    for (_, q) in &flat {
        assert!(q[0].abs() < 27.0 && q[1].abs() < 27.0, "cut again beside the boss: {q:?}");
    }
}

#[test]
fn a_flat_just_above_the_bottom_adds_no_second_trip() {
    // The flat's level would stand within a tolerance of the bottom level, which clears the same ground.
    let part = boss_on_plate(16.5);
    let plain = rough_with(&part, &settings());
    let got = rough_with(&part, &Rough3d { flats: vec![4.0], ..settings() });
    let (a, b) = (cut_length(&plain.moves), cut_length(&got.moves));
    assert!((a - b).abs() < 0.02 * a, "{a:.0} without the flat, {b:.0} with it");
}

#[test]
fn a_flat_with_nothing_cleared_under_it_is_cut_as_a_level() {
    // The plate's top is at 5 all across the boundary: the bottom level (4) has nowhere to cut.
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -5.0), Vec3::new(40.0, 40.0, 5.0)));
    let part = Part3d::read(&[plate.record()], &Frame::IDENTITY).unwrap();
    let s = Rough3d { flats: vec![5.0], ..settings() };
    let got = rough_with(&part, &s);
    let flat = length(&cuts_at(&got.moves, 5.0 + 0.75 * s.tolerance));
    let above = length(&cuts_at(&got.moves, 8.0));
    assert!(above > 0.0 && (flat - above).abs() < 0.1 * above, "{flat:.0} at the flat, {above:.0} at the level above");
}

#[test]
fn a_pocket_floor_too_tight_to_enter_is_named_at_the_pocket() {
    // A block 40 square and 11 tall with a pocket 11.5 square at (10, 10), its floor at 10, between
    // the levels at 12 and 8: a D10 tool stands in it, with no room for the helix. The levels clear
    // over and round the block, so the floor's own level has the pocket alone to cut.
    let b = |x: f64, h: f64, z: [f64; 2]| ok(solidcraft_kernel::box_solid(Vec3::new(x - h, x - h, z[0]), Vec3::new(x + h, x + h, z[1])));
    let block = ok(solidcraft_kernel::boolean(&b(0.0, 20.0, [0.0, 11.0]), &b(10.0, 5.75, [10.0, 20.0]), solidcraft_kernel_api::BoolOp::Cut)).unwrap();
    let part = Part3d::read(&[block.record(), b(0.0, 40.0, [-5.0, 0.0]).record()], &Frame::IDENTITY).unwrap();
    let got = rough_with(&part, &Rough3d { flats: vec![10.0], ..settings() });
    let floor: Vec<_> = got.findings.iter().filter(|f| (f.at[2] - 10.075).abs() < 1e-6).collect();
    assert!(!floor.is_empty(), "{:?}", got.findings);
    for f in floor {
        assert!((f.at[0] - 10.0).abs() < 5.75 && (f.at[1] - 10.0).abs() < 5.75, "named away from the pocket: {f:?}");
    }
}

/// Stock standing against one wall of a pocket, this far out from it.
struct OnWall(f64);

impl Remaining for OnWall {
    fn section(&self, _: f64, _: f64, _: f64) -> Result<Vec<Region2>, String> {
        let c = [(5.75 - self.0, -5.0), (8.0, -5.0), (8.0, 5.0), (5.75 - self.0, 5.0)].map(|(x, y)| Vec2::new(x, y));
        let strip = Loop2 { segs: (0..4).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect() };
        Ok(vec![Region2 { outer: strip, holes: Vec::new() }])
    }
    fn top(&self) -> Option<f64> {
        Some(16.0)
    }
}

/// A pocket the tool stands in with no room to get in: what is said goes by the stock that stays, not
/// by how little room there is (Vera, 2026-12-24: under .020 in nothing, more a plain line).
#[test]
fn stock_left_where_there_is_no_room_to_get_in_is_said_by_how_far_it_stands() {
    let b = |h: f64, z: [f64; 2]| ok(solidcraft_kernel::box_solid(Vec3::new(-h, -h, z[0]), Vec3::new(h, h, z[1])));
    let block = ok(solidcraft_kernel::boolean(&b(20.0, [0.0, 20.0]), &b(5.75, [2.0, 30.0]), solidcraft_kernel_api::BoolOp::Cut)).unwrap();
    let part = Part3d::read(&[block.record()], &Frame::IDENTITY).unwrap();
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let said = |stands: f64| {
        let stock = OnWall(stands);
        let got = rough(&K, &part, &stack, cutter, &[square(30.0)], &settings(), &feeds(), Some(&stock), Stop::NEVER).unwrap();
        assert!(level_cuts(&got.moves).is_empty(), "{stands}: no room to cut anything");
        let red = got.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached | FindingKind::NoEntry { .. }));
        let plain: Vec<f64> = got
            .findings
            .iter()
            .filter_map(|f| match &f.kind {
                FindingKind::Note { text, lengths } if text == SLIVER_LEFT_NOTE => lengths.first().copied(),
                _ => None,
            })
            .collect();
        (red, plain)
    };
    assert_eq!(said(0.45), (false, Vec::new()), "less than .020 in: nothing");
    let (red, plain) = said(2.0);
    assert!(!red && plain.len() == 1 && (plain[0] - 2.0).abs() < 0.35, "one plain line, on all levels together: {red} {plain:?}");
    let (red, plain) = said(7.0);
    assert!(red && plain.is_empty(), "a place left out, not a sliver: {plain:?}");
}

#[test]
fn a_heavy_load_s_ridges_on_a_flat_floor_are_said() {
    // A .75 in tool with a .12 in corner is flat .51 in across. Passes .6 in apart meet .045 in up
    // each corner: .12 - sqrt(.12^2 - .045^2) = .00876 in stays between them.
    let i = 25.4;
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-60.0, -60.0, -5.0), Vec3::new(60.0, 60.0, 4.0)));
    let part = Part3d::read(&[plate.record()], &Frame::IDENTITY).unwrap();
    let mut tool = flat_tool(0.75 * i);
    tool.corner_radius = 0.12 * i;
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let ridge = |ae: f64, left: f64| {
        let s = Rough3d { ae: ae * i, floors: vec![[4.0, 4.0 + left]], style: FrontStyle::Sharp, ..settings() };
        let got = rough(&K, &part, &stack, cutter, &[square(40.0)], &s, &feeds(), None, Stop::NEVER).unwrap();
        solidcraft_cam_toolpath::rough3d::floor_ridges(&got.moves, &s, cutter.radius, tool.corner_radius)
    };
    let said = ridge(0.6, 0.0).expect("the ridges are said");
    let FindingKind::Note { lengths, .. } = &said.kind else { panic!("{said:?}") };
    assert!((lengths[0] / i - 0.00876).abs() < 1e-5 && said.at[2] < 4.3, "{said:?}");
    // Within the flat, or with stock left for a finishing pass, nothing is said.
    assert_eq!(ridge(0.4, 0.0), None);
    assert_eq!(ridge(0.6, 0.3), None);
}

/// A level that falls right on a flat face is cut just above it, not dropped for want of room
/// (Finn's pocket, 2026-12-22: a whole stepdown stood on its floor), whether or not flats have
/// levels of their own; one in the stock to leave on the face stands on that stock.
#[test]
fn a_level_right_on_a_floor_is_cut_just_above_it() {
    // The plate's top is at 4, the bottom level, all across the boundary.
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -5.0), Vec3::new(40.0, 40.0, 4.0)));
    let part = Part3d::read(&[plate.record()], &Frame::IDENTITY).unwrap();
    for left in [0.0, 0.3] {
        let s = Rough3d { floors: vec![[4.0, 4.0 + left]], ..settings() };
        let got = rough_with(&part, &s);
        let floor = length(&cuts_at(&got.moves, 4.0 + left + 0.75 * s.tolerance));
        let above = length(&cuts_at(&got.moves, 8.0));
        assert!(above > 0.0 && (floor - above).abs() < 0.1 * above, "{left}: {floor:.0} at the floor, {above:.0} at the level above");
    }
    // The bottom a hair over the floor (.002 and .005 in), and one deep level to it (row 215 of the
    // SurfCAM comparison, 2026-12-23: the whole inch over the floor stayed, with nothing said).
    for (over, stepdown) in [(0.0, 20.0), (0.0508, 20.0), (0.127, 20.0), (0.0508, 4.0), (0.127, 4.0)] {
        let s = Rough3d { bottom: 4.0 + over, stepdown, floors: vec![[4.0, 4.0]], ..settings() };
        let got = rough_with(&part, &s);
        assert!(
            length(&cuts_at(&got.moves, 4.0 + over.max(0.75 * s.tolerance))) > 100.0,
            "{over} over the floor, stepdown {stepdown}: {:?}",
            got.findings
        );
    }
    // A floor between two levels with flats off is said, with how much stays; with a level of its
    // own nothing is.
    let said =
        |s: &Rough3d| rough_with(&part, s).findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text == FLOOR_LEFT_NOTE));
    let between = Rough3d { bottom: 2.0, stepdown: 7.0, floors: vec![[4.0, 4.0]], ..settings() };
    assert!(said(&between));
    assert!(!said(&Rough3d { flats: vec![4.0], ..between.clone() }));
    // Step up cuts between the levels (16, 9, 2: at 5.5 with a fine step of 3.5), so less stays, and
    // with one near enough to the floor nothing is said.
    let most = |s: &Rough3d| {
        rough_with(&part, s).findings.iter().find_map(|f| match &f.kind {
            FindingKind::Note { text, lengths } if text == FLOOR_LEFT_NOTE => lengths.first().copied(),
            _ => None,
        })
    };
    assert!(most(&between).is_some_and(|l| (l - 5.0).abs() < 1e-6), "{:?}", most(&between));
    let fine = Rough3d { fine_stepdown: Some(3.5), ..between.clone() };
    assert!(most(&fine).is_some_and(|l| (l - 1.5).abs() < 1e-6), "{:?}", most(&fine));
    assert_eq!(most(&Rough3d { fine_stepdown: Some(1.0), ..between }), None);
    assert!(!said(&Rough3d { floors: vec![[4.0, 4.0]], ..settings() }));
    // What the shank's note goes by: the level lifted off the floor (by three quarters of the tolerance),
    // and so the deeper one after it.
    let cut = solidcraft_cam_toolpath::rough3d::levels_cut(&Rough3d { bottom: 2.0, stepdown: 6.0, floors: vec![[4.0, 4.3]], ..settings() }).unwrap();
    assert!(cut.len() == 3 && cut[0] == 10.0 && (cut[1] - 4.375).abs() < 1e-9 && cut[2] == 2.0, "{cut:?}");
    // A floor well under a level moves nothing.
    let plain = rough_with(&part, &settings());
    let low = rough_with(&part, &Rough3d { floors: vec![[-1.0, 0.0]], ..settings() });
    assert_eq!(plain.moves, low.moves);
}

#[test]
fn passes_round_a_part_in_a_bar_stay_in_the_stock() {
    // A round boss (radius 20) in square stock 25 either side: rounds sized to the bar's corners
    // would run in the air along its four sides. Nearly all the cutting is in the stock.
    let boss = ok(solidcraft_kernel::cylinder(Vec3::new(0.0, 0.0, -5.0), Vec3::new(0.0, 0.0, 1.0), 20.0, 30.0));
    let part = Part3d::read(&[boss.record()], &Frame::IDENTITY).unwrap();
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let stock = BoxStock { half: 25.0, top: 16.0 };
    let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
    let s = Rough3d { ae: 0.5, style: FrontStyle::Sharp, ..settings() };
    let got = rough_outside(&K, &part, &stack, cutter, &[square(40.0)], &s, &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap();
    for z in [12.0, 8.0, 4.0] {
        let cuts = cuts_at(&got.moves, z);
        let all = length(&cuts);
        // The tool touches no stock with its center a radius or more off the bar.
        let off = |v: f64| (v.abs() - 25.0).max(0.0);
        let air = length(&cuts.iter().copied().filter(|(p, q)| off((p[0] + q[0]) / 2.0).hypot(off((p[1] + q[1]) / 2.0)) > 5.0).collect::<Vec<_>>());
        assert!(all > 0.0 && air < 0.1 * all, "at {z}: {air:.0} of {all:.0} in the air");
    }
}

/// Under go-through a roughing that cuts nothing says why (Iggy, 2026-12-10): a boundary inside
/// the dome's foot leaves the tool no place to stand at any level.
#[test]
fn a_roughing_that_cuts_nothing_says_why() {
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let got = match rough(&K, &part, &stack, cutter, &[square(3.0)], &settings(), &feeds(), None, Stop::NEVER) {
        Ok(g) => g,
        Err(e) => panic!("{e}"),
    };
    assert!(!got.moves.iter().any(|m| matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })));
    let said: Vec<&str> = got
        .findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::Note { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(said.iter().any(|t| t.starts_with("Nothing was cut") && t.contains("of 3 levels")), "{said:?}");
}

fn facets_of(bodies: &[&solidcraft_kernel::Body], chord: f64) -> solidcraft_cam_surface::facets::Facets {
    let mut tris = Vec::new();
    for body in bodies {
        let m = ok(body.mesh(&solidcraft_kernel::MeshTolerance::chord(chord)));
        tris.extend(m.triangles.iter().map(|t| {
            (
                t.map(|i| {
                    let p = m.positions[i as usize];
                    [p.x, p.y, p.z]
                }),
                0usize,
            )
        }));
    }
    solidcraft_cam_surface::facets::Facets::new(tris, chord).unwrap()
}

fn cut_length(moves: &[solidcraft_cam_model::Move]) -> f64 {
    moves.windows(2).filter(|w| w[1].kind != MoveKind::Rapid).map(|w| (0..3).map(|k| (w[1].to[k] - w[0].to[k]).powi(2)).sum::<f64>().sqrt()).sum()
}

/// Roughing on facets takes each level's outline from every cell at once (the quick way); on the
/// exact part it is found place by place. The facets' path is proved clear of the exact part and
/// cuts about as far.
#[test]
fn roughing_a_dome_and_a_boss_on_facets_clears_the_exact_part_and_cuts_about_as_far() {
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -5.0), Vec3::new(40.0, 40.0, 0.0)));
    let sphere = ok(solidcraft_kernel::sphere(Vec3::ZERO, SPHERE));
    let boss = ok(solidcraft_kernel::box_solid(Vec3::new(-10.0, -10.0, 0.0), Vec3::new(10.0, 10.0, 16.0)));
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    for (name, exact, facets) in
        [("dome", dome_on_plate(), facets_of(&[&sphere, &plate], 0.0125)), ("boss", boss_on_plate(16.0), facets_of(&[&boss, &plate], 0.0125))]
    {
        let s = settings();
        let on_exact = rough(&K, &exact, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER).unwrap();
        let on_facets = rough(&K, &facets, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER).unwrap();
        if let Err(e) = verify(&exact, &stack, None, &on_facets.moves, None, s.tolerance, Stop::NEVER) {
            panic!("{name}: the path made on facets is not clear of the exact part: {e:?}");
        }
        let (a, b) = (cut_length(&on_exact.moves), cut_length(&on_facets.moves));
        assert!((a - b).abs() <= 0.1 * a, "{name}: {b} mm on facets, {a} mm on the exact part");
        let unreached =
            |r: &solidcraft_cam_toolpath::rough3d::Roughed| r.findings.iter().filter(|f| matches!(f.kind, FindingKind::Unreached)).count();
        assert_eq!(unreached(&on_facets), unreached(&on_exact), "{name}: as much left unreached");
    }
}

/// Where the deepest levels can't be cleared, a note beside the red finding says how much is left
/// (George's part 10, 2026-12-23: "unreached" with no amount).
#[test]
fn levels_that_could_not_be_cleared_say_how_much_is_left() {
    let part = boss_on_plate(16.0);
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let s = settings();
    let sliver = {
        let at = [Vec2::new(20.0, 0.0), Vec2::new(20.5, 0.0), Vec2::new(20.5, 0.5), Vec2::new(20.0, 0.5)];
        Region2 { outer: Loop2 { segs: (0..4).map(|i| Seg2::Line { a: at[i], b: at[(i + 1) % 4] }).collect() }, holes: vec![] }
    };
    let got = rough(&K, &part, &stack, cutter, &[sliver], &s, &feeds(), None, Stop::NEVER).unwrap();
    let left = |f: &solidcraft_cam_model::Finding| match &f.kind {
        FindingKind::Note { text, lengths } if text == BOTTOM_LEFT_NOTE => Some(lengths.clone()),
        _ => None,
    };
    assert!(got.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)), "{:?}", got.findings);
    let said: Vec<_> = got.findings.iter().filter_map(left).collect();
    assert_eq!(said.len(), 1, "{:?}", got.findings);
    assert!((said[0][0] - (s.top - said[0][1])).abs() < 1e-9 && said[0][0] > 1.0, "{said:?}");
    // Every level cleared: nothing said.
    let whole = rough(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER).unwrap();
    assert!(whole.findings.iter().all(|f| left(f).is_none()), "{:?}", whole.findings);
}

/// A block's top, a hair of stock on it, is cut from the air beside it (Bill's part, 2026-12-23:
/// "up to 0.0795 in left on the flat floor", a 30 x 12 in top never cut). Two faults, on a copy at
/// 0.4 of the size: beside a step the fronts came back to the same last sliver up to the most
/// there may be and the level was given up; on a plain top a spot in the middle the tool cut from
/// both sides was red.
#[test]
fn the_top_of_a_wide_part_is_cut_and_nothing_on_it_is_named() {
    const U: f64 = 0.4 * 25.4;
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| {
        let c = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(|p| Vec2::new(p[0], p[1]));
        Region2 { outer: Loop2 { segs: (0..4).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect() }, holes: vec![] }
    };
    struct Block(Region2);
    impl Remaining for Block {
        fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(if low >= 3.6 * U { vec![] } else { vec![self.0.clone()] })
        }
        fn top(&self) -> Option<f64> {
            Some(3.6 * U)
        }
    }
    let tool = flat_tool(2.0 * U);
    let (stack, cutter) = (Stack::of(&tool, 0.02 * U).unwrap(), Cutter::of(&tool).unwrap());
    // Long, how far the top runs, the stock on the sides.
    for (long, top, side) in [(30.0, 20.0, 0.0), (8.0, 8.0, 0.1)] {
        let low = ok(solidcraft_kernel::box_solid(Vec3::ZERO, Vec3::new(long * U, 12.0 * U, 2.0 * U)));
        let high = ok(solidcraft_kernel::box_solid(Vec3::ZERO, Vec3::new(top * U, 12.0 * U, 3.5 * U)));
        // An eighth of the tolerance, as the engine reads a part: the flat's level stands on that.
        let part = facets_of(&[&low, &high], 0.125 * 0.004 * U);
        let stock = Block(rect(-side * U, -side * U, (long + side) * U, (12.0 + side) * U));
        // The boundary "part": its outline a tool width out, as the engine reads it.
        let outline = solidcraft_cam_surface::silhouette::outline(&part, 2.02 * U, Stop::NEVER).unwrap().remove(0);
        let p: Vec<Vec2> = outline.iter().map(|q| Vec2::new(q[0], q[1])).collect();
        let segs = (0..p.len()).map(|k| Seg2::Line { a: p[k], b: p[(k + 1) % p.len()] }).collect();
        let area = Region2 { outer: Loop2 { segs }, holes: vec![] };
        let s = Rough3d {
            top: 3.6 * U,
            bottom: 3.1 * U,
            stepdown: 0.5 * U,
            ae: 0.2 * U,
            tolerance: 0.004 * U,
            ramp_angle: None,
            retract_height: 3.8 * U,
            clearance_height: 4.2 * U,
            style: FrontStyle::Sharp,
            flats: vec![3.52 * U],
            floors: vec![[3.5 * U, 3.52 * U]],
            ..settings()
        };
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
        let got = rough_outside(&K, &part, &stack, cutter, &[area], &s, &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap();
        assert!(!got.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)), "{long}: {:?}", got.findings);
        let over: Vec<[f64; 3]> = level_points(&got.moves).into_iter().filter(|p| p[2] > 3.5 * U && p[2] < 3.6 * U).collect();
        for i in 0..=(2.0 * top) as usize {
            for j in 0..=24 {
                let q = [0.5 * U * i as f64, 0.5 * U * j as f64];
                assert!(over.iter().any(|p| (p[0] - q[0]).hypot(p[1] - q[1]) <= 1.01 * cutter.radius), "{long}: the top at {q:?} is not cut");
            }
        }
    }
}

/// The boss's own body and, off its side, a fin `thick` across (x 22..22+thick, y -3..3), up to 16.
struct Finned {
    thick: f64,
    skin: f64,
}

impl Remaining for Finned {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        if low > 16.0 {
            return Ok(Vec::new());
        }
        let rect = |x0: f64, y0: f64, x1: f64, y1: f64| {
            let at = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
            let segs =
                (0..4).map(|i| Seg2::Line { a: Vec2::new(at[i][0], at[i][1]), b: Vec2::new(at[(i + 1) % 4][0], at[(i + 1) % 4][1]) }).collect();
            Region2 { outer: Loop2 { segs }, holes: vec![] }
        };
        Ok(vec![rect(-10.0, -10.0, 10.0, 10.0), rect(22.0, -3.0, 22.0 + self.thick, 3.0)])
    }
    fn top(&self) -> Option<f64> {
        Some(16.0)
    }
    fn wall_skin(&self) -> f64 {
        self.skin
    }
}

/// A fin thinner than the stock's wall skin is the skin alone (Sam, 2026-12-10: a sliver on his
/// plate's top level ended in "no room for an entry helix" and an Unreached): nothing is cut
/// round it and nothing is said. A fin well over the skin is cut.
#[test]
fn a_piece_of_material_thinner_than_the_wall_skin_is_left_quietly() {
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let run = |left: &Finned| {
        let outside = Outside { stock: left, standing: None, fixtures: None, past_boundary: true };
        match rough_outside(
            &K,
            &boss_on_plate(16.0),
            &stack,
            cutter,
            &[square(30.0)],
            &settings(),
            &feeds(),
            Some(left),
            Stop::NEVER,
            None,
            None,
            Some(outside),
        ) {
            Ok(g) => g,
            Err(e) => panic!("{e}"),
        }
    };
    let by_fin = |g: &solidcraft_cam_toolpath::rough3d::Roughed| level_cuts(&g.moves).iter().filter(|(p, q)| p[0] > 15.5 && q[0] > 15.5).count();
    let thin = run(&Finned { thick: 0.2, skin: 0.3 });
    assert_eq!(by_fin(&thin), 0, "a fin thinner than the skin was cut round");
    assert!(!thin.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)), "{:?}", thin.findings);
    let thick = run(&Finned { thick: 2.0, skin: 0.3 });
    assert!(by_fin(&thick) > 0, "a real fin is left: {:?}", thick.findings);
}

/// Vise jaws as boxes `[x0, y0, z0]..[x1, y1, z1]`, at the shop's default avoid distances.
struct Jaws(Vec<([f64; 3], [f64; 3])>);

impl solidcraft_cam_toolpath::fixtures::Fixtures for Jaws {
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<(String, Region2)>, String> {
        Ok(self
            .0
            .iter()
            .filter(|(a, b)| a[2] <= high && b[2] >= low)
            .map(|(a, b)| {
                let (p, q, r, s) = (
                    Vec2::new(a[0] - tol, a[1] - tol),
                    Vec2::new(b[0] + tol, a[1] - tol),
                    Vec2::new(b[0] + tol, b[1] + tol),
                    Vec2::new(a[0] - tol, b[1] + tol),
                );
                let segs = vec![Seg2::Line { a: p, b: q }, Seg2::Line { a: q, b: r }, Seg2::Line { a: r, b: s }, Seg2::Line { a: s, b: p }];
                ("vise".to_string(), Region2 { outer: Loop2 { segs }, holes: Vec::new() })
            })
            .collect())
    }
    fn top(&self) -> Option<f64> {
        self.0.iter().map(|(_, b)| b[2]).reduce(f64::max)
    }
    fn unchecked(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn names(&self) -> Vec<String> {
        vec!["vise".to_string()]
    }
}

/// No fixture to keep the cuts off, but one the operation ignores, and one not read when `unread`.
struct Ignoring {
    ignored: Jaws,
    unread: bool,
}

impl solidcraft_cam_toolpath::fixtures::Fixtures for Ignoring {
    fn section(&self, _: f64, _: f64, _: f64) -> Result<Vec<(String, Region2)>, String> {
        Ok(Vec::new())
    }
    fn top(&self) -> Option<f64> {
        None
    }
    fn unchecked(&self) -> Vec<(String, String)> {
        if self.unread { vec![("clamp".to_string(), "its model is missing".to_string())] } else { Vec::new() }
    }
    fn names(&self) -> Vec<String> {
        Vec::new()
    }
    fn ignored(&self) -> Option<&dyn solidcraft_cam_toolpath::fixtures::Fixtures> {
        Some(&self.ignored)
    }
}

/// A hop that stays low goes up to the link height where it would come near a fixture the
/// operation ignores, and always when a fixture could not be read (Verify Vera, 2026-12-23).
#[test]
fn a_low_hop_goes_over_a_fixture_the_passes_are_not_kept_off() {
    use solidcraft_cam_model::{Move, MoveRole};
    let tool = flat_tool(10.0);
    let hop = |to: [f64; 3]| Move { role: MoveRole::Link, ..Move::rapid(to) };
    // Two hops at z 8: one 60 across the jaw (y -40 to -25), one clear of it.
    let moves = vec![
        Move::rapid([0.0, 0.0, 20.0]),
        Move::linear([0.0, 0.0, 5.0], 300.0, MoveRole::Plunge),
        hop([0.0, 0.0, 8.0]),
        hop([5.0, 0.0, 8.0]),
        Move::linear([5.0, 0.0, 5.0], 300.0, MoveRole::Plunge),
        hop([5.0, 0.0, 8.0]),
        hop([5.0, -60.0, 8.0]),
        Move::linear([5.0, -60.0, 5.0], 300.0, MoveRole::Plunge),
    ];
    let low = |unread: bool, jaws: Vec<([f64; 3], [f64; 3])>| {
        let f = Ignoring { ignored: Jaws(jaws), unread };
        let got = solidcraft_cam_toolpath::keep_clear::raise_low_hops(&K, &f, &tool, moves.clone(), 15.0, KeepStop::NEVER).unwrap();
        // Same cuts, and what is taken up is no link to be fed.
        assert_eq!(got.iter().filter(|m| m.role == MoveRole::Plunge).count(), 3);
        let across = |w: &&[Move]| (w[0].to[0] - w[1].to[0]).hypot(w[0].to[1] - w[1].to[1]) > 1e-9;
        got.windows(2).filter(across).map(|w| (w[0].to[2].min(w[1].to[2]), w[1].role == MoveRole::Link)).collect::<Vec<_>>()
    };
    let jaw = || vec![([-45.0, -40.0, -20.0], [45.0, -25.0, 10.0])];
    assert_eq!(low(false, jaw()), [(8.0, true), (15.0, false)]);
    assert_eq!(low(true, jaw()), [(15.0, false), (15.0, false)]);
    assert_eq!(low(false, Vec::new()), [(8.0, true), (8.0, true)]);
}

/// The link height goes over a fixture the operation ignores by the axial avoid distance, as over
/// one it is kept off; the passes' depths stay (Verify Vera, 2026-12-23).
#[test]
fn links_go_over_a_fixture_the_operation_ignores() {
    use solidcraft_cam_toolpath::fixtures::KeepOut;
    let f = Ignoring { ignored: Jaws(vec![([-45.0, -40.0, -20.0], [45.0, -25.0, 60.0])]), unread: false };
    let over = 60.0 + solidcraft_cam_model::FixtureAvoid::DEFAULT.axial;
    assert!((KeepOut::clearance_over(&f, 15.0) - over).abs() < 1e-9);
    assert!((KeepOut::clearance_over(&f, over + 5.0) - (over + 5.0)).abs() < 1e-9);
    let passes = solidcraft_cam_model::Passes {
        top: 0.0,
        bottom: -10.0,
        stepdown: 5.0,
        stepover: 2.0,
        radial_stock_to_leave: 0.0,
        axial_stock_to_leave: 0.0,
        clearance_height: 25.0,
        retract_height: 15.0,
        ramp_angle: None,
        lead_radius: 0.0,
        helix_diameter: None,
        feed_height: None,
        height_refs: None,
        leads: None,
        overlap: 0.0,
    };
    let lifted = KeepOut::lift(&f, &passes);
    assert!((lifted.retract_height - over).abs() < 1e-9 && lifted.clearance_height >= over - 1e-9);
    assert_eq!((lifted.top, lifted.bottom, lifted.stepdown), (passes.top, passes.bottom, passes.stepdown));
}

#[test]
fn an_open_level_keeps_the_avoid_distance_off_the_vise_jaws() {
    // The open-level stock (50 x 50, top 16) held by jaws on its -Y and +Y sides up to z 10: the
    // levels at and below the jaws' top plus the axial avoid come in only from the open X sides,
    // and no cut or descent at those heights comes within the tool radius plus the radial avoid
    // of a jaw. One warning-free run: the jaws were checked.
    let stock = BoxStock { half: 25.0, top: 16.0 };
    let jaws = Jaws(vec![([-45.0, -40.0, -20.0], [45.0, -25.0, 10.0]), ([-45.0, 25.0, -20.0], [45.0, 40.0, 10.0])]);
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    let outside = Outside { stock: &stock, standing: None, fixtures: Some(&jaws), past_boundary: true };
    let got = match rough_outside(&K, &part, &stack, cutter, &[square(30.0)], &settings(), &feeds(), None, Stop::NEVER, None, None, Some(outside)) {
        Ok(g) => g,
        Err(e) => panic!("{e}"),
    };
    let avoid = solidcraft_cam_model::FixtureAvoid::DEFAULT;
    let keep = 5.0 + avoid.radial - 0.01;
    let off = |p: [f64; 3], (a, b): &([f64; 3], [f64; 3])| {
        let dx = (a[0] - p[0]).max(p[0] - b[0]).max(0.0);
        let dy = (a[1] - p[1]).max(p[1] - b[1]).max(0.0);
        (dx * dx + dy * dy).sqrt()
    };
    let mut low_cuts = 0;
    for m in &got.moves {
        if matches!(m.kind, MoveKind::Section { .. } | MoveKind::Rapid) || m.to[2] > 10.0 + avoid.axial {
            continue;
        }
        low_cuts += 1;
        for j in &jaws.0 {
            assert!(off(m.to, j) >= keep, "a move at {:?} is {:.3} off a jaw", m.to, off(m.to, j));
        }
    }
    assert!(low_cuts > 0, "the levels by the jaws are still cut");
    assert!(
        !got.findings.iter().any(|f| matches!(&f.kind, FindingKind::FixtureUnchecked { fixture, .. } if fixture == NO_WORKHOLDING)),
        "{:?}",
        got.findings
    );
}

/// Stock a level left standing beside a vise is still there for the steps above it: a flat just over
/// the jaws' reach cuts it, and nothing comes straight down into it (Vera, 2026-12-24).
#[test]
fn stock_left_beside_low_jaws_is_cut_by_the_flat_above_them() {
    let part = boss_on_plate(10.0);
    let jaws = Jaws(vec![([-45.0, -40.0, -20.0], [45.0, -25.0, 7.0]), ([-45.0, 25.0, -20.0], [45.0, 40.0, 7.0])]);
    let stock = BoxStock { half: 25.0, top: 16.0 };
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let outside = Outside { stock: &stock, standing: None, fixtures: Some(&jaws), past_boundary: true };
    let s = Rough3d { flats: vec![10.0], ..settings() };
    let got = rough_outside(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap();
    let step = 0.5;
    let n = (50.0 / step) as usize;
    let mid = |k: usize| (k as f64 + 0.5) * step - 25.0;
    let mut left = vec![16.0f64; n * n];
    let mut at = got.moves[0].to;
    for m in &got.moves {
        let straight = (m.to[0] - at[0]).hypot(m.to[1] - at[1]) < 1e-6 && m.to[2] < at[2];
        for p in samples(at, m, step) {
            for (k, h) in left.iter_mut().enumerate() {
                let d = (mid(k % n) - p[0]).hypot(mid(k / n) - p[1]);
                if d < 4.9 && *h > p[2] {
                    assert!(!straight || *h < p[2] + 0.6, "straight down {:.2} into stock at {p:?}", *h - p[2]);
                    *h = p[2];
                }
            }
        }
        at = m.to;
    }
    let over_jaws = (0..n * n).filter(|k| mid(k / n).abs() > 23.0).map(|k| left[k]).fold(0.0, f64::max);
    assert!(over_jaws < 10.3, "stock up to {over_jaws} left beside the jaws: {:?}", got.findings);
    // The strip under the jaws' top stays, and one line says why, over the levels it stays at.
    let beside: Vec<_> = got
        .findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::Note { text, lengths } if text.ends_with(BESIDE_FIXTURE_NOTE) => Some((text.as_str(), lengths.clone())),
            _ => None,
        })
        .collect();
    assert!(matches!(&beside[..], [(t, z)] if t.starts_with("vise") && z[0] > z[1] && z[0] < 10.0), "{beside:?}");
}

/// A toe clamp on a ledge between two levels: the ledge's own level and the finer steps up to it keep
/// off it as the levels do (Vera, 2026-12-24).
#[test]
fn a_clamp_on_a_ledge_between_two_levels_is_kept_off() {
    let part = boss_on_plate(10.0);
    let clamp = Jaws(vec![([3.0, -4.0, 10.0], [10.0, 4.0, 13.0]), ([10.0, -4.0, 0.0], [16.0, 4.0, 13.0])]);
    let stock = BoxStock { half: 25.0, top: 16.0 };
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let outside = Outside { stock: &stock, standing: None, fixtures: Some(&clamp), past_boundary: true };
    let avoid = solidcraft_cam_model::FixtureAvoid::DEFAULT;
    for fine_stepdown in [None, Some(1.0)] {
        let s = Rough3d { flats: vec![10.0], fine_stepdown, ..settings() };
        let got = rough_outside(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap();
        let (mut at, mut on_ledge) = (got.moves[0].to, 0);
        for m in &got.moves {
            for p in samples(at, m, 0.5) {
                on_ledge += usize::from(p[2] < 10.3 && p[2] > 9.9 && p[0].abs().max(p[1].abs()) < 10.0);
                for (a, b) in clamp.0.iter().filter(|_| !matches!(m.kind, MoveKind::Section { .. })) {
                    let dx = (a[0] - p[0]).max(p[0] - b[0]).max(0.0);
                    let dy = (a[1] - p[1]).max(p[1] - b[1]).max(0.0);
                    assert!(
                        p[2] > b[2] || dx.hypot(dy) >= 5.0 + avoid.radial - 0.01,
                        "steps {fine_stepdown:?}: the tool is {:.2} off the clamp at {p:?}",
                        dx.hypot(dy)
                    );
                }
            }
            at = m.to;
        }
        assert!(on_ledge > 0, "the rest of the ledge is still cut");
    }
    // All of it under a plate: nothing is cut, and the reason names the fixture.
    let plate = Jaws(vec![([-45.0, -45.0, 0.0], [45.0, 45.0, 18.0])]);
    let outside = Outside { fixtures: Some(&plate), ..outside };
    let got = rough_outside(&K, &part, &stack, cutter, &[square(30.0)], &settings(), &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap();
    assert!(level_cuts(&got.moves).is_empty());
    assert!(got.findings.iter().any(|f| format!("{:?}", f.kind).contains("a fixture stands in the way")), "{:?}", got.findings);
    // Once, by its name, with the heights it is in the way at.
    let named: Vec<_> = got
        .findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::Note { text, lengths } if text.ends_with(UNDER_FIXTURE_NOTE) => Some((text.as_str(), lengths.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(named, [(format!("vise{UNDER_FIXTURE_NOTE}").as_str(), vec![12.0, 4.0])]);
}

/// A clamp up in the stock with a short tool: the holder leaves stock under it, and the finer steps up
/// went after that below the clamp, the shank through it (Bill, small-31, 2026-12-24).
#[test]
fn finer_steps_do_not_go_under_a_clamp() {
    let i = 25.4;
    let floor = ok(solidcraft_kernel::box_solid(Vec3::new(-2.0 * i, -2.0 * i, -0.5 * i), Vec3::new(2.0 * i, 2.0 * i, 0.2 * i)));
    let part = Part3d::read(&[floor.record()], &Frame::IDENTITY).unwrap();
    let clamp = Jaws(vec![([1.0 * i, -0.3 * i, 0.8 * i], [2.0 * i, 0.3 * i, 1.2 * i])]);
    let stock = BoxStock { half: 2.0 * i, top: 2.0 * i };
    let tool = Tool { flute_length: 0.75 * i, shoulder_length: 0.75 * i, body_length: 0.95 * i, ..flat_tool(0.5 * i) };
    let (mut stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    stack.pieces.push(solidcraft_cam_surface::Piece::cylinder(0.6 * i, 0.95 * i, solidcraft_cam_surface::Part::Holder));
    let avoid = solidcraft_cam_model::FixtureAvoid::DEFAULT;
    let s = Rough3d {
        top: 2.0 * i,
        bottom: 0.2 * i,
        stepdown: 0.2 * i,
        ae: 0.08 * i,
        tolerance: 0.004 * i,
        retract_height: 2.2 * i,
        clearance_height: 2.6 * i,
        fine_stepdown: Some(0.05 * i),
        ..settings()
    };
    let outside = Outside { stock: &stock, standing: None, fixtures: Some(&clamp), past_boundary: true };
    let got =
        rough_outside(&K, &part, &stack, cutter, &[square(2.3 * i)], &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside)).unwrap();
    let (a, b) = clamp.0[0];
    let (mut at, mut low) = (got.moves[0].to, 0);
    for m in &got.moves {
        for p in samples(at, m, 0.5) {
            low += usize::from(p[2] < 0.6 * i);
            let off = (a[0] - p[0]).max(p[0] - b[0]).max(0.0).hypot((a[1] - p[1]).max(p[1] - b[1]).max(0.0));
            let clear = matches!(m.kind, MoveKind::Section { .. }) || p[2] > b[2] || off >= cutter.radius + avoid.radial - 0.01;
            assert!(clear, "the tool is {off:.2} off the clamp at {p:?}");
        }
        at = m.to;
    }
    assert!(low > 0, "the stock below the clamp is still cut");
    // Over the clamp the stock stands out to the boundary: no pass starts in the middle of it.
    assert!(!got.findings.iter().any(|f| matches!(f.kind, FindingKind::StraightIntoStock { .. })), "{:?}", got.findings);
}

#[test]
fn keeping_a_long_finish_off_the_vise_ends_soon_after_stop() {
    // George, 2026-12-24: "Stop still doesn't work." A finish at a small cusp is a great many
    // short moves, each looked at against the vise after the passes are made.
    use solidcraft_cam_model::{Move, MoveRole};
    let jaws = Jaws(vec![([-45.0, -40.0, -20.0], [45.0, -25.0, 10.0]), ([-45.0, 25.0, -20.0], [45.0, 40.0, 10.0])]);
    let tool = flat_tool(10.0);
    let moves: Vec<Move> =
        (0..400_000).map(|i| Move::linear([f64::from(i % 800) * 0.1 - 40.0, f64::from(i / 800) * 0.1 - 25.0, 5.0], 1000.0, MoveRole::Cut)).collect();
    let flag = AtomicBool::new(false);
    std::thread::scope(|s| {
        let stop = KeepStop::on(&flag);
        let (tool, jaws) = (&tool, &jaws);
        let work = s.spawn(move || {
            let made = solidcraft_cam_toolpath::keep_clear::keep_moves_clear(&K, jaws, tool, moves, 15.0, 2.0, 300.0, stop);
            (made.map(|(m, _)| m.len()), std::time::Instant::now())
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
        flag.store(true, Ordering::Relaxed);
        let pressed = std::time::Instant::now();
        let (made, ended) = work.join().unwrap();
        let wait = ended.saturating_duration_since(pressed);
        assert!(matches!(made, Err(solidcraft_cam_toolpath::ToolpathError::Cancelled)), "{made:?}");
        assert!(wait.as_secs_f64() < 1.0, "ended {wait:?} after Stop");
    });
}

#[test]
fn a_finishing_pass_is_cut_where_it_comes_near_the_vise_jaws_and_linked_over_them() {
    // One pass across the jaws at z 5 (under their top 10 plus the axial avoid), fed down at its
    // start and up off its end, then one over them at z 15. The low pass keeps only the stretch at
    // least the tool radius plus the radial avoid off each jaw, and is linked over the jaws; the
    // high one is kept whole. One finding names the vise with the cutting it took.
    use solidcraft_cam_model::{Move, MoveRole};
    let jaws = Jaws(vec![([-45.0, -40.0, -20.0], [45.0, -25.0, 10.0]), ([-45.0, 25.0, -20.0], [45.0, 40.0, 10.0])]);
    let tool = flat_tool(10.0);
    let moves = vec![
        Move::rapid([0.0, -30.0, 20.0]),
        Move::linear([0.0, -30.0, 5.0], 300.0, MoveRole::Plunge),
        Move::linear([0.0, 30.0, 5.0], 1000.0, MoveRole::Cut),
        Move::rapid([0.0, 30.0, 20.0]),
        Move::rapid([5.0, 30.0, 20.0]),
        Move::linear([5.0, 30.0, 15.0], 300.0, MoveRole::Plunge),
        Move::linear([5.0, -30.0, 15.0], 1000.0, MoveRole::Cut),
    ];
    let (kept, findings) = match solidcraft_cam_toolpath::keep_clear::keep_moves_clear(&K, &jaws, &tool, moves, 15.0, 2.0, 300.0, KeepStop::NEVER) {
        Ok(g) => g,
        Err(e) => panic!("{e}"),
    };
    let avoid = solidcraft_cam_model::FixtureAvoid::DEFAULT;
    let edge = 25.0 - 5.0 - avoid.radial - solidcraft_cam_toolpath::fixtures::FIXTURE_SECTION_TOL;
    let mut from = kept[0].to;
    for m in &kept[1..] {
        for k in 0..=20 {
            let t = f64::from(k) / 20.0;
            let p = [from[0] + (m.to[0] - from[0]) * t, from[1] + (m.to[1] - from[1]) * t, from[2] + (m.to[2] - from[2]) * t];
            if p[2] < 10.0 + avoid.axial {
                assert!(p[1].abs() <= edge + 1e-6, "{p:?} is inside the keep-out of a jaw");
            }
        }
        from = m.to;
    }
    // The low pass's kept stretch and the high pass whole.
    let cut: Vec<_> = kept.iter().filter(|m| m.role == MoveRole::Cut).collect();
    assert_eq!(cut.len(), 2, "{kept:#?}");
    assert!((cut[0].to[1] - edge).abs() < 1e-6 && (cut[1].to[1] + 30.0).abs() < 1e-9, "{cut:#?}");
    let blocked: Vec<_> = findings
        .iter()
        .filter_map(|f| match &f.kind {
            FindingKind::FixtureBlocked { fixture, length } => Some((fixture.clone(), *length)),
            _ => None,
        })
        .collect();
    // The plunge (15) and both ends of the low pass.
    assert_eq!(blocked.len(), 1, "{findings:?}");
    assert!((blocked[0].1 - (15.0 + 2.0 * (30.0 - edge))).abs() < 1e-6, "{blocked:?}");

    // A low hop across a jaw between two passes goes over it instead, and with no cutting taken
    // away nothing is said.
    let hop = vec![
        Move::rapid([0.0, 0.0, 20.0]),
        Move::linear([0.0, 0.0, 5.0], 300.0, MoveRole::Plunge),
        Move::rapid([0.0, 0.0, 8.0]),
        Move::rapid([0.0, -60.0, 8.0]),
        Move::linear([0.0, -60.0, 5.0], 300.0, MoveRole::Plunge),
    ];
    let (kept, findings) = solidcraft_cam_toolpath::keep_clear::keep_moves_clear(&K, &jaws, &tool, hop, 15.0, 2.0, 300.0, KeepStop::NEVER).unwrap();
    assert!(findings.is_empty(), "{findings:?}");
    for w in kept.windows(2) {
        let (a, b) = (w[0].to, w[1].to);
        assert!(
            a[2].min(b[2]) >= 10.0 + avoid.axial || a[1].min(b[1]) >= -edge - 1e-6 || a[1].max(b[1]) <= -40.0 - 5.0,
            "{a:?} to {b:?} crosses the jaw"
        );
    }
}

#[test]
fn a_move_through_a_vise_jaw_is_a_fixture_hit_and_one_beside_it_is_not() {
    // With no avoid distance: the tool (radius 5) touching the jaw at y -25 is a hit, at its
    // section's widening plus a hair off is not; above the jaws' top nothing is.
    use solidcraft_cam_model::{Move, MoveRole};
    use solidcraft_cam_toolpath::fixtures::ToolBody;
    struct Touching(Jaws);
    impl solidcraft_cam_toolpath::fixtures::Fixtures for Touching {
        fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<(String, Region2)>, String> {
            self.0.section(low, high, tol)
        }
        fn top(&self) -> Option<f64> {
            self.0.top()
        }
        fn unchecked(&self) -> Vec<(String, String)> {
            Vec::new()
        }
        fn names(&self) -> Vec<String> {
            self.0.names()
        }
        fn avoid(&self) -> solidcraft_cam_model::FixtureAvoid {
            solidcraft_cam_model::FixtureAvoid { radial: 0.0, axial: 0.0 }
        }
    }
    let jaws = Touching(Jaws(vec![([-45.0, -40.0, -20.0], [45.0, -25.0, 10.0])]));
    let tool = flat_tool(10.0);
    let clear = -25.0 + 5.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_SECTION_TOL + 0.01;
    let moves = vec![
        Move::rapid([0.0, clear, 30.0]),
        Move::linear([0.0, clear, 0.0], 300.0, MoveRole::Plunge),
        Move::linear([20.0, clear, 0.0], 1000.0, MoveRole::Cut),
        Move::linear([20.0, -22.0, 0.0], 1000.0, MoveRole::Cut),
        Move::rapid([20.0, -22.0, 30.0]),
        Move::rapid([0.0, -35.0, 30.0]),
    ];
    let (hits, more) = match solidcraft_cam_toolpath::keep_clear::fixture_hits(&K, &jaws, &tool, &moves, 10) {
        Ok(h) => h,
        Err(e) => panic!("{e}"),
    };
    assert!(!more);
    // The cut into the jaw and the climb out of it; the rapids over it are clear.
    assert_eq!(hits.iter().map(|h| h.move_index).collect::<Vec<_>>(), vec![3, 4], "{hits:?}");
    assert!(hits.iter().all(|h| h.fixture == "vise" && h.body == ToolBody::Flutes), "{hits:?}");
    // How far the tool's centre went into the jaw grown by the radius: 2 mm and the widening.
    assert!((hits[0].depth - (2.0 + solidcraft_cam_toolpath::fixtures::FIXTURE_SECTION_TOL)).abs() < 1e-6, "{hits:?}");

    // In a pocket well off the jaw, under its top: only a wide holder reaches over it, and then
    // it is the holder that is named, in by no more than it is under the jaw's top.
    let mut tool = tool;
    tool.body_length = 9.0;
    tool.flute_length = 6.0;
    tool.holder = Some(solidcraft_cam_model::Holder {
        description: String::new(),
        product_id: None,
        segments: vec![solidcraft_cam_model::HolderSegment { height: 40.0, lower_diameter: 66.0, upper_diameter: 66.0 }],
    });
    let moves = [
        Move::rapid([0.0, 0.0, 30.0]),
        Move::linear([0.0, 0.0, 0.0], 300.0, MoveRole::Plunge),
        Move::linear([20.0, 0.0, 0.0], 1000.0, MoveRole::Cut),
    ];
    let hits_of = |tool: &Tool| match solidcraft_cam_toolpath::keep_clear::fixture_hits(&K, &jaws, tool, &moves, 10) {
        Ok(h) => h.0,
        Err(e) => panic!("{e}"),
    };
    let hits = hits_of(&tool);
    assert_eq!(hits.iter().map(|h| (h.move_index, h.body)).collect::<Vec<_>>(), vec![(1, ToolBody::Holder), (2, ToolBody::Holder)], "{hits:?}");
    assert!(hits.iter().all(|h| (h.depth - 1.0).abs() < 1e-6), "{hits:?}");
    tool.body_length = 11.0;
    assert_eq!(hits_of(&tool), vec![]);
}

/// Two clamps, 10 and 30 tall: how far in a hit goes is over the clamp it is in, at the place on
/// the move where it is, whatever stands beside it and however low the move ends.
#[test]
fn a_fixture_hit_is_as_deep_as_the_tool_is_in_that_fixture() {
    use solidcraft_cam_model::{Move, MoveRole};
    use solidcraft_cam_toolpath::fixtures::ToolBody;
    fn block(a: [f64; 2], b: [f64; 2]) -> Region2 {
        let p = [Vec2::new(a[0], a[1]), Vec2::new(b[0], a[1]), Vec2::new(b[0], b[1]), Vec2::new(a[0], b[1])];
        Region2 { outer: Loop2 { segs: (0..4).map(|i| Seg2::Line { a: p[i], b: p[(i + 1) % 4] }).collect() }, holes: vec![] }
    }
    struct Clamps;
    const CLAMPS: [(&str, [f64; 2], [f64; 2], f64); 2] = [("low", [0.0, 0.0], [40.0, 40.0], 10.0), ("tall", [200.0, 0.0], [240.0, 40.0], 30.0)];
    impl solidcraft_cam_toolpath::fixtures::Fixtures for Clamps {
        fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<(String, Region2)>, String> {
            Ok(CLAMPS.iter().filter(|c| low < c.3).map(|(n, a, b, _)| (n.to_string(), block(*a, *b))).collect())
        }
        fn top(&self) -> Option<f64> {
            Some(30.0)
        }
        fn top_near(&self, name: &str, _at: Vec2, _reach: f64) -> Option<f64> {
            CLAMPS.iter().find(|c| c.0 == name).map(|c| c.3)
        }
        fn unchecked(&self) -> Vec<(String, String)> {
            Vec::new()
        }
        fn names(&self) -> Vec<String> {
            CLAMPS.iter().map(|c| c.0.to_string()).collect()
        }
        fn avoid(&self) -> solidcraft_cam_model::FixtureAvoid {
            solidcraft_cam_model::FixtureAvoid { radial: 0.0, axial: 0.0 }
        }
    }
    let hits = |moves: &[Move]| solidcraft_cam_toolpath::keep_clear::fixture_hits(&K, &Clamps, &flat_tool(10.0), moves, 10).map(|h| h.0).unwrap();
    // Level across the low clamp, 1.5 under its top and 21.5 under the other's; its sides are far off.
    let across = hits(&[Move::rapid([20.0, -60.0, 8.5]), Move::linear([20.0, 100.0, 8.5], 1000.0, MoveRole::Cut)]);
    assert_eq!(across.len(), 1, "{across:?}");
    assert!(across[0].fixture == "low" && (across[0].depth - 1.5).abs() < 1e-6, "{across:?}");
    // The same across the tall one.
    let across = hits(&[Move::rapid([220.0, -60.0, 28.0]), Move::linear([220.0, 100.0, 28.0], 1000.0, MoveRole::Cut)]);
    assert!(across.len() == 1 && across[0].fixture == "tall" && (across[0].depth - 2.0).abs() < 1e-6, "{across:?}");
    // Sloping down over the low clamp to 60 under its foot: deepest between where it goes in and
    // where the clamp's far side is nearer, read as low as the points beside it.
    let past = hits(&[Move::rapid([20.0, 20.0, 12.0]), Move::linear([20.0, 180.0, -60.0], 1000.0, MoveRole::Cut)]);
    assert_eq!(past.len(), 1, "{past:?}");
    assert!((past[0].at[1] - 37.5).abs() < 1e-6 && (past[0].depth - 7.0).abs() < 1e-6, "{past:?}");
    // A slope whose lowest point over the clamp (the tool's edge on the clamp's far side, y 45, or
    // coming up over its near side, y -5) is just over its top is no hit, however low the move
    // ends; .010 in lower it is.
    for (y0, y1, edge) in [(-60.0_f64, 180.0_f64, 45.0), (180.0, -60.0, -5.0)] {
        for (a, b) in [(y0, y1), (y1, y0)] {
            // Either way along the same line.
            let line = |z: f64| {
                let h = |y: f64| [20.0, y, z + 0.5 * (edge - y) * (y1 - y0).signum()];
                hits(&[Move::rapid(h(a)), Move::linear(h(b), 1000.0, MoveRole::Cut)])
            };
            assert_eq!(line(10.01), [], "from {a} to {b}");
            let low = line(10.01 - 0.254);
            assert!(low.len() == 1 && low[0].fixture == "low" && low[0].depth > 0.0 && low[0].depth < 0.25, "{low:?}");
        }
    }
    // The tool's center beside the clamp all the way, its edge 1 over it.
    let beside = hits(&[Move::rapid([44.0, -60.0, 8.5]), Move::linear([44.0, 100.0, 8.5], 1000.0, MoveRole::Cut)]);
    assert!(beside.len() == 1 && beside[0].fixture == "low" && (beside[0].depth - 1.0).abs() < 1e-6, "{beside:?}");
    // One move over both: the flutes pass over the low one and are in the tall one, 3 deep.
    let both = hits(&[Move::rapid([-60.0, 20.0, 27.0]), Move::linear([300.0, 20.0, 27.0], 1000.0, MoveRole::Cut)]);
    assert!(both.len() == 1 && both[0].fixture == "tall" && (both[0].depth - 3.0).abs() < 1e-6, "{both:?}");
    // The flutes pass beside the tall clamp; a holder 9 up and 66 wide is in it, and over the low.
    let mut held = flat_tool(10.0);
    (held.body_length, held.flute_length) = (9.0, 6.0);
    held.holder = Some(solidcraft_cam_model::Holder {
        description: String::new(),
        product_id: None,
        segments: vec![solidcraft_cam_model::HolderSegment { height: 40.0, lower_diameter: 66.0, upper_diameter: 66.0 }],
    });
    let along = |x: f64| {
        let moves = [Move::rapid([x, -60.0, 12.0]), Move::linear([x, 100.0, 12.0], 1000.0, MoveRole::Cut)];
        solidcraft_cam_toolpath::keep_clear::fixture_hits(&K, &Clamps, &held, &moves, 10).map(|h| h.0).unwrap()
    };
    assert_eq!(along(60.0), []);
    let wide = along(180.0);
    assert!(wide.len() == 1 && wide[0].fixture == "tall" && wide[0].body == ToolBody::Holder && (wide[0].depth - 9.0).abs() < 1e-6, "{wide:?}");
}

/// A vise in three boxes that run into one another, and a clamp beside it.
struct Pieces;

const PIECES: [(&str, [f64; 3], [f64; 3]); 4] = [
    ("vise", [0.0, 0.0, 0.0], [60.0, 40.0, 10.0]),
    ("vise", [0.0, 0.0, 0.0], [60.0, 12.0, 25.0]),
    ("vise", [50.0, -5.0, 0.0], [70.0, 45.0, 18.0]),
    ("clamp", [100.0, 10.0, 0.0], [130.0, 30.0, 31.0]),
];

impl solidcraft_cam_toolpath::fixtures::Fixtures for Pieces {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<(String, Region2)>, String> {
        let block = |a: &[f64; 3], b: &[f64; 3]| {
            let p = [Vec2::new(a[0], a[1]), Vec2::new(b[0], a[1]), Vec2::new(b[0], b[1]), Vec2::new(a[0], b[1])];
            Region2 { outer: Loop2 { segs: (0..4).map(|i| Seg2::Line { a: p[i], b: p[(i + 1) % 4] }).collect() }, holes: vec![] }
        };
        Ok(PIECES.iter().filter(|(_, _, b)| low < b[2]).map(|(n, a, b)| (n.to_string(), block(a, b))).collect())
    }
    fn top(&self) -> Option<f64> {
        Some(31.0)
    }
    fn top_near(&self, name: &str, at: Vec2, reach: f64) -> Option<f64> {
        let off = |v: f64, a: f64, b: f64| (a - v).max(v - b).max(0.0);
        let near = |a: &[f64; 3], b: &[f64; 3]| off(at.x, a[0], b[0]).hypot(off(at.y, a[1], b[1])) <= reach;
        PIECES.iter().filter(|(n, a, b)| *n == name && near(a, b)).map(|(_, _, b)| b[2]).reduce(f64::max)
    }
    fn unchecked(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn names(&self) -> Vec<String> {
        vec!["vise".into(), "clamp".into()]
    }
    fn avoid(&self) -> solidcraft_cam_model::FixtureAvoid {
        solidcraft_cam_model::FixtureAvoid { radial: 0.0, axial: 0.0 }
    }
}

/// Asked only whether the holder meets a fixture, the answer is the one the list of hits gives, at
/// every stick-out and on level, sloping, upright and round moves.
#[test]
fn whether_the_holder_meets_a_fixture_is_what_the_hits_say() {
    use solidcraft_cam_model::{HolderSegment, Move, MoveKind, MoveRole};
    use solidcraft_cam_toolpath::fixtures::ToolBody;
    use solidcraft_cam_toolpath::keep_clear::{fixture_hits, holder_meets};
    let mut tool = flat_tool(10.0);
    let seg = |height: f64, d: f64| HolderSegment { height, lower_diameter: d, upper_diameter: d };
    tool.holder =
        Some(solidcraft_cam_model::Holder { description: String::new(), product_id: None, segments: vec![seg(6.0, 24.0), seg(30.0, 50.0)] });
    let cut = |to: [f64; 3]| Move::linear(to, 1000.0, MoveRole::Cut);
    let mut paths: Vec<Vec<Move>> = Vec::new();
    for x in [-20.0, -11.0, 30.0, 85.0, 115.0, 150.0] {
        paths.push(vec![Move::rapid([x, -60.0, 6.0]), cut([x, 90.0, 6.0])]);
        paths.push(vec![Move::rapid([x, -60.0, 40.0]), cut([x, 90.0, -30.0])]);
        paths.push(vec![Move::rapid([x, 60.0, 50.0]), cut([x, 60.0, 2.0]), cut([x + 30.0, 20.0, 12.0])]);
        let mut round = cut([x + 20.0, 60.0, 3.0]);
        round.kind = MoveKind::Arc { center: [x + 10.0, 60.0, 3.0], normal: [0.0, 0.0, 1.0], ccw: true };
        paths.push(vec![Move::rapid([x, 60.0, 3.0]), round]);
    }
    let mut met = [0, 0];
    for moves in &paths {
        let mut before = true;
        for stick in (12..46).map(|k| f64::from(k) * 0.9) {
            (tool.body_length, tool.flute_length) = (stick, 8.0);
            let (hits, _) = fixture_hits(&K, &Pieces, &tool, moves, 100).unwrap_or_else(|e| panic!("{e}"));
            let now = holder_meets(&K, &Pieces, &tool, moves).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!(now, hits.iter().any(|h| h.body == ToolBody::Holder), "{stick} out on {moves:?}: {hits:?}");
            assert!(before || !now, "met again at {stick} on {moves:?}");
            before = now;
            met[usize::from(now)] += 1;
        }
    }
    assert!(met[0] > 200 && met[1] > 200, "{met:?}");
}

/// Round bar stock (`radius` about the axis) as the simulation leaves it: its section is made of
/// square columns `cell` wide, so its outline goes round in steps.
struct SteppedBar {
    radius: f64,
    cell: f64,
    top: f64,
}

impl Remaining for SteppedBar {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        if low > self.top {
            return Ok(Vec::new());
        }
        // Per row of columns, how far it reaches either side; the outline up the right side, then
        // down the left.
        let n = (self.radius / self.cell).ceil() as i32;
        let c = self.cell;
        let mut right: Vec<Vec2> = Vec::new();
        for j in -n..n {
            let y = (f64::from(j) + 0.5) * c;
            let half = ((self.radius * self.radius - y * y).max(0.0).sqrt() / c).ceil() * c;
            if half <= 0.0 {
                continue;
            }
            for y in [f64::from(j) * c, f64::from(j + 1) * c] {
                let p = Vec2::new(half, y);
                if right.last() != Some(&p) {
                    right.push(p);
                }
            }
        }
        let mut pts = right.clone();
        pts.extend(right.iter().rev().map(|p| Vec2::new(-p.x, p.y)));
        let segs = (0..pts.len()).map(|i| Seg2::Line { a: pts[i], b: pts[(i + 1) % pts.len()] }).collect();
        Ok(vec![Region2 { outer: Loop2 { segs }, holes: vec![] }])
    }
    fn top(&self) -> Option<f64> {
        Some(self.top)
    }
}

#[test]
fn rest_roughing_round_a_part_in_a_round_bar_ends() {
    // A stem of radius 10 in a 25.4 bar, a 19.05 flat at 0.762: rest roughing hung here
    // (George's 1.0 bar, 2026-12-22).
    let stem = ok(solidcraft_kernel::cylinder(Vec3::new(0.0, 0.0, -5.0), Vec3::new(0.0, 0.0, 1.0), 10.0, 30.0));
    let part = Part3d::read(&[stem.record()], &Frame::IDENTITY).unwrap();
    let tool = flat_tool(19.05);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    for cell in [0.1, 0.25] {
        let stock = SteppedBar { radius: 12.7, cell, top: 16.0 };
        // As the app cuts: fronts in from the air, rings round the stem once they fit.
        let s = Rough3d { ae: 0.762, style: FrontStyle::Sharp, ..settings() };
        let t0 = std::time::Instant::now();
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
        let got =
            rough_outside(&K, &part, &stack, cutter, &[square(45.0)], &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside)).unwrap();
        eprintln!("cell {cell}: {:.2} s, {} moves, {:.0} mm", t0.elapsed().as_secs_f64(), got.moves.len(), cut_length(&got.moves));
        for z in [12.0, 8.0, 4.0] {
            assert!(length(&cuts_at(&got.moves, z)) > 60.0, "the level at {z} goes round the stem");
        }
    }
}

/// A part in a box stock whose top was faced first: with rest on and stock to leave, its deep level
/// comes in from outside the stock and goes round it as with rest off. It was let down in one corner
/// on a helix and cleared in short arcs, 1,309 in for 232 (George's part 6, 2026-12-23).
#[test]
fn a_faced_stock_is_roughed_from_outside_with_rest_as_without() {
    struct Faced {
        skin: f64,
    }
    impl Remaining for Faced {
        fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            // As the stock reader gives it: up to its skin past the true edge.
            Ok(if low > 0.0 { vec![] } else { vec![sides(30.0 + self.skin, 18.0 + self.skin)] })
        }
        fn top(&self) -> Option<f64> {
            Some(0.0)
        }
        fn wall_skin(&self) -> f64 {
            self.skin
        }
        fn floor_skin(&self) -> f64 {
            self.skin
        }
        fn section_spread(&self, tol: f64) -> f64 {
            std::f64::consts::SQRT_2 * tol
        }
    }
    let body = ok(solidcraft_kernel::box_solid(Vec3::new(-26.0, -14.0, -20.0), Vec3::new(26.0, 14.0, 0.0)));
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let tool = flat_tool(12.7);
    let cutter = Cutter::of(&tool).unwrap();
    let s = Rough3d {
        top: 0.0,
        bottom: -15.0,
        stepdown: 20.0,
        ae: 1.0,
        tolerance: 0.1,
        style: FrontStyle::Sharp,
        retract_height: 5.0,
        clearance_height: 15.0,
        ..settings()
    };
    for (leave, skin) in [(0.0, 0.1), (0.508, 0.1), (0.508, 0.45), (0.508, 0.8)] {
        let stack = Stack::of(&tool, leave).unwrap();
        let stock = Faced { skin };
        let area = sides(30.0 + cutter.radius + s.tolerance, 18.0 + cutter.radius + s.tolerance);
        let run = |rest: Option<&dyn Remaining>| {
            let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
            rough_outside(&K, &part, &stack, cutter, std::slice::from_ref(&area), &s, &feeds(), rest, Stop::NEVER, None, None, Some(outside)).unwrap()
        };
        let feed = |r: &solidcraft_cam_toolpath::rough3d::Roughed| {
            let cuts = r.moves.windows(2).filter(|w| w[1].kind != MoveKind::Rapid && !w[1].kind.is_marker());
            cuts.map(|w| (w[1].to[0] - w[0].to[0]).hypot(w[1].to[1] - w[0].to[1])).sum::<f64>()
        };
        let (off, on) = (feed(&run(None)), feed(&run(Some(&stock))));
        // A skin over the most allowed counts as none, so its strip stays narrower: some more
        // inches (1.39 times, another lap or two at the stock's edge), still from outside.
        let most = if skin > MAX_WALL_SKIN { 1.45 } else { 1.1 };
        assert!(on < most * off, "{leave} to leave, skin {skin}: {on:.0} mm with rest, {off:.0} without");
    }
}

/// A floor left high is found from the moves and the part alone, whatever the reason: here its
/// level is taken out of a roughing that cut it, and one is made that never knew of the floor (a
/// picked floor missing from its list, Bill's run, 2026-12-23).
#[test]
fn a_floor_left_high_is_found_from_the_moves() {
    use solidcraft_cam_toolpath::floor_left::floor_left;
    struct Block(f64);
    impl Remaining for Block {
        fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(if low < self.0 { vec![square(40.0)] } else { Vec::new() })
        }
        fn top(&self) -> Option<f64> {
            Some(self.0)
        }
    }
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -5.0), Vec3::new(40.0, 40.0, 4.0)));
    let part = Part3d::read(&[plate.record()], &Frame::IDENTITY).unwrap();
    let stack = Stack::of(&flat_tool(10.0), 0.0).unwrap();
    let left = |s: &Rough3d, moves: &[solidcraft_cam_model::Move], stock: f64, flats: bool| {
        floor_left(&K, &part, &stack, 5.0, &[square(30.0)], &Block(stock), s, flats, moves, Stop::NEVER).unwrap()
    };
    let s = Rough3d { floors: vec![[4.0, 4.0]], ..settings() };
    let good = rough_with(&part, &s);
    assert_eq!(left(&s, &good.moves, s.top, true), None);
    // Its last level taken out: the level above (8) stands 4 over the floor.
    let high: Vec<_> = good.moves.iter().filter(|m| m.to[2] > 5.0).cloned().collect();
    let f = left(&s, &high, s.top, true).expect("the floor is left high");
    assert!((f.at[2] - 4.0).abs() < 0.02 && (f.left - 4.0).abs() < 0.02, "{f:?}");
    // At the bottom height it is said with flats off too, and not where no stock stands.
    assert!(left(&s, &high, s.top, false).is_some());
    assert_eq!(left(&s, &high, 4.1, true), None);
    // The floor missing from the list: its level is dropped, and that is found.
    let s = settings();
    let got = rough_with(&part, &s);
    assert!(left(&s, &got.moves, s.top, true).is_some());
    // Between two levels with flats off, up to a stepdown stays as asked.
    let s = Rough3d { bottom: 2.0, stepdown: 7.0, floors: vec![[4.0, 4.0]], ..settings() };
    let got = rough_with(&part, &s);
    assert_eq!(left(&s, &got.moves, s.top, false), None);
    assert!(left(&s, &got.moves, s.top, true).is_some());
}

/// A round recess with a boss in it, the ring between them narrower than the tool: its floor is told
/// of, with a place on the ring. Not with a tool that fits, with no stock over it, or for a small hole.
#[test]
fn a_floor_the_tool_does_not_fit_on_is_told_of() {
    use solidcraft_cam_toolpath::floor_left::floors_with_no_room;
    struct Block(f64);
    impl Remaining for Block {
        fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(if low < self.0 { vec![square(40.0)] } else { Vec::new() })
        }
        fn top(&self) -> Option<f64> {
            Some(self.0)
        }
    }
    let up = |x: f64, r: f64, z: [f64; 2]| ok(solidcraft_kernel::cylinder(Vec3::new(x, 0.0, z[0]), Vec3::new(0.0, 0.0, 1.0), r, z[1] - z[0]));
    let cut = |a: &solidcraft_kernel::Body, b: &solidcraft_kernel::Body, op: solidcraft_kernel::BoolOp| {
        ok(solidcraft_kernel::ops::boolean(a, b, op)).expect("one body")
    };
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -5.0), Vec3::new(40.0, 40.0, 10.0)));
    let recess = cut(&up(-10.0, 20.0, [2.0, 11.0]), &up(-10.0, 8.0, [1.0, 12.0]), solidcraft_kernel::BoolOp::Cut);
    let body = cut(&cut(&plate, &recess, solidcraft_kernel::BoolOp::Cut), &up(30.0, 2.0, [6.0, 11.0]), solidcraft_kernel::BoolOp::Cut);
    let part = facets_of(&[&body], 0.01);
    let s = Rough3d { top: 12.0, bottom: -5.0, floors: vec![[2.0, 2.0], [6.0, 6.0], [10.0, 10.0]], ..settings() };
    let told = |d: f64, stock: f64| {
        let stack = Stack::of(&flat_tool(d), 0.0).unwrap();
        floors_with_no_room(&K, &part, &stack, 0.5 * d, &[square(40.0)], &Block(stock), &s, &[], Stop::NEVER).unwrap()
    };
    let (n, at) = told(16.0, 12.0).expect("the ring is narrower than the tool");
    let off = (at[0] + 10.0).hypot(at[1]);
    assert!(n == 1 && at[2] == 2.0 && off > 8.0 && off < 20.0, "{n} {at:?}");
    assert_eq!(told(8.0, 12.0), None);
    assert_eq!(told(16.0, 2.0), None);
}

/// A slot the tool fits with a hair to spare, on a plate so big the places looked at stand far apart,
/// and a ledge narrower than the tool, open to one side: both are cut, so neither is told of. A slot too
/// narrow is, unless the moves go over it all the same.
#[test]
fn a_floor_the_tool_fits_snugly_or_hangs_over_is_not_told_of() {
    use solidcraft_cam_toolpath::floor_left::floors_with_no_room;
    let block = |a: [f64; 3], b: [f64; 3]| ok(solidcraft_kernel::box_solid(Vec3::new(a[0], a[1], a[2]), Vec3::new(b[0], b[1], b[2])));
    let plate = |half: f64, less: &solidcraft_kernel::Body| {
        ok(solidcraft_kernel::ops::boolean(&block([-half, -half, -5.0], [half, half, 10.0]), less, solidcraft_kernel::BoolOp::Cut)).expect("one body")
    };
    let slot = |half: f64, w: f64| plate(half, &block([-30.0, 3.1, 2.0], [30.0, 3.1 + w, 11.0]));
    let told = |body: &solidcraft_kernel::Body, half: f64, d: f64, moves: &[solidcraft_cam_model::Move]| {
        let part = facets_of(&[body], 0.01);
        let s = Rough3d { top: 12.0, bottom: -5.0, floors: vec![[2.0, 2.0], [10.0, 10.0]], ..settings() };
        let stack = Stack::of(&flat_tool(d), 0.0).unwrap();
        let stock = BoxStock { half, top: 12.0 };
        floors_with_no_room(&K, &part, &stack, 0.5 * d, &[square(half + d)], &stock, &s, moves, Stop::NEVER).unwrap()
    };
    for (half, d, w) in [(40.0, 12.7, 12.8), (40.0, 12.7, 14.2), (150.0, 12.7, 13.5), (400.0, 12.7, 15.9), (400.0, 6.35, 9.5)] {
        assert_eq!(told(&slot(half, w), half, d, &[]), None, "slot {w} in a plate of {half}, tool {d}");
    }
    let ledge = plate(40.0, &block([-41.0, 35.0, 2.0], [41.0, 41.0, 11.0]));
    assert_eq!(told(&ledge, 40.0, 25.4, &[]), None, "a ledge at the plate's side");
    let narrow = slot(40.0, 11.0);
    assert!(told(&narrow, 40.0, 12.7, &[]).is_some());
    let over = [[-25.0, 8.6, 2.0], [25.0, 8.6, 2.0]].map(|p| solidcraft_cam_model::Move::linear(p, 1000.0, solidcraft_cam_model::MoveRole::Cut));
    assert_eq!(told(&narrow, 40.0, 12.7, &over), None, "gone over");
}

/// More heights that only the cutter alone can stand at, the holder being over a wall beside them,
/// than are looked at: the floor the whole tool has room on, met after them, is still found.
#[test]
fn a_floor_left_high_is_found_past_many_that_only_the_cutter_reaches() {
    use solidcraft_cam_toolpath::floor_left::floor_left;
    struct Block;
    impl Remaining for Block {
        fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(vec![square(100.0)])
        }
        fn top(&self) -> Option<f64> {
            Some(14.0)
        }
    }
    let block = |x: [f64; 2], y: [f64; 2], z: f64| ok(solidcraft_kernel::box_solid(Vec3::new(x[0], y[0], -1.0), Vec3::new(x[1], y[1], z)));
    let mut blocks = vec![block([-10.0, -2.0], [0.0, 40.0], 12.0), block([0.0, 36.0], [32.0, 40.0], 8.5)];
    for k in 0..72 {
        let (x, y) = (4.0 * f64::from(k % 9), 4.0 * f64::from(k / 9));
        blocks.push(block([x, x + 4.0], [y, y + 4.0], 0.1 * f64::from(k)));
    }
    let part = facets_of(&blocks.iter().collect::<Vec<_>>(), 0.01);
    let mut stack = Stack::of(&flat_tool(2.0), 0.0).unwrap();
    stack.pieces.push(solidcraft_cam_surface::Piece::cylinder(40.0, 4.0, solidcraft_cam_surface::Part::Holder));
    let s = Rough3d { top: 14.0, bottom: 0.0, ..settings() };
    let at = [[0.0, 0.0], [36.0, 0.0], [36.0, 40.0], [0.0, 40.0]].map(|p: [f64; 2]| Vec2::new(p[0], p[1]));
    let area = Region2 { outer: Loop2 { segs: (0..4).map(|k| Seg2::Line { a: at[k], b: at[(k + 1) % 4] }).collect() }, holes: vec![] };
    let over = [solidcraft_cam_model::Move::rapid([18.0, 20.0, 14.0])];
    let f = floor_left(&K, &part, &stack, 1.0, &[area], &Block, &s, true, &over, Stop::NEVER);
    let f = f.unwrap().expect("the floor beside them is left high");
    assert!((f.at[2] - 8.5).abs() < 0.02, "{f:?}");
}

/// A slot drilled at both ends first: the roughing comes down a drilled hole it fits in, not
/// into solid stock in the middle of the slot (2026-12-22).
#[test]
fn roughing_comes_down_a_drilled_hole_the_tool_fits_in() {
    fn oblong(x: f64, y: f64) -> Region2 {
        let p = [Vec2::new(-x, -y), Vec2::new(x, -y), Vec2::new(x, y), Vec2::new(-x, y)];
        Region2 { outer: Loop2 { segs: (0..4).map(|i| Seg2::Line { a: p[i], b: p[(i + 1) % 4] }).collect() }, holes: vec![] }
    }
    /// Its hole as the simulation shows it with a cell above 0: the columns wholly in it.
    struct Drilled(f64, f64);
    impl Remaining for Drilled {
        fn wall_skin(&self) -> f64 {
            self.1 * 1.5
        }
        fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            let hole = |x: f64| {
                let Self(r, c) = *self;
                if c <= 0.0 {
                    return Loop2::circle(Vec2::new(x, 0.0), r).reversed();
                }
                let n = (r / c) as i32;
                let mut right = Vec::new();
                for j in -n..n {
                    let y = f64::from(j.max(-1 - j) + 1) * c;
                    let half = ((r * r - y * y).max(0.0).sqrt() / c).floor() * c;
                    if half > 0.0 {
                        right.extend([f64::from(j) * c, f64::from(j + 1) * c].map(|y| Vec2::new(half, y)));
                    }
                }
                right.dedup();
                let mut pts: Vec<[f64; 2]> = right.iter().map(|p| [x + p.x, p.y]).collect();
                pts.extend(right.iter().rev().map(|p| [x - p.x, p.y]));
                pts.reverse();
                solidcraft_cam_toolpath::outline::fit_band(&pts, 0.1, 0.0)
            };
            let holes = [-22.0, 22.0].map(hole).to_vec();
            Ok(if low < 16.0 { vec![Region2 { holes, ..oblong(47.0, 27.0) }] } else { Vec::new() })
        }
        fn top(&self) -> Option<f64> {
            Some(16.0)
        }
    }
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-45.0, -25.0, -5.0), Vec3::new(45.0, 25.0, 15.0)));
    let slot = ok(solidcraft_kernel::box_solid(Vec3::new(-30.0, -8.0, 4.0), Vec3::new(30.0, 8.0, 20.0)));
    let body = ok(solidcraft_kernel::boolean(&block, &slot, solidcraft_kernel::BoolOp::Cut)).expect("a body");
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    for (dia, hole, cell, past_boundary) in [(6.35, 4.5, 0.0, true), (6.35, 4.5, 0.0, false), (7.9375, 4.5, 0.0, true), (6.35, 4.5, 0.25, true)] {
        let tool = flat_tool(dia);
        let stack = Stack::of(&tool, 0.0).unwrap();
        let cutter = Cutter::of(&tool).unwrap();
        let stock = Drilled(hole, cell);
        let s = Rough3d { ae: 0.8, stepdown: 12.0, style: FrontStyle::Sharp, floors: vec![[4.0, 4.0]], ..settings() };
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary };
        let got = rough_outside(
            &K,
            &part,
            &stack,
            cutter,
            &[if cell > 0.0 { oblong(45.0, 25.0) } else { square(29.0) }],
            &s,
            &feeds(),
            Some(&stock),
            Stop::NEVER,
            None,
            None,
            Some(outside),
        )
        .unwrap();
        let mut at = [0.0, 0.0, f64::INFINITY];
        // The straight cuts so far: the finish ring may come down again where one of them ran.
        let mut ran: Vec<Seg2> = Vec::new();
        for m in &got.moves {
            let (a, b) = (Vec2::new(at[0], at[1]), Vec2::new(m.to[0], m.to[1]));
            if (at[2] - m.to[2]).abs() < 1e-9 && m.to[2] < 15.0 && matches!(m.kind, MoveKind::Linear) && a.dist(b) > 0.0 {
                ran.push(Seg2::Line { a, b });
            }
            if m.to[2] < at[2] - 1.0 && m.to[2] < 15.0 && ran.iter().all(|s| s.distance_to(b) > 1e-6) {
                let off = [-22.0, 22.0].map(|x| Vec2::new(x, 0.0).dist(Vec2::new(m.to[0], m.to[1]))).into_iter().fold(f64::INFINITY, f64::min);
                assert!(off <= hole - dia / 2.0, "a {dia} tool comes down at {:?}, {off:.2} from a hole's middle", m.to);
            }
            at = m.to;
        }
        assert!(got.moves.iter().any(|m| (m.to[2] - 4.0).abs() < 0.5), "the floor is cut");
    }
}

/// The stock cut away move by move: a feed move faster than any cut (a link, an easing arc, a way
/// down over cut floor) and a rapid take no metal, on a part with a dome, a round and a square
/// boss, in from outside at several levels (row 39 of the SurfCAM comparison: 16 of its 3,067 in
/// of links did, 2026-12-22).
#[test]
fn nothing_faster_than_a_cut_takes_metal_in_3d() {
    const CELL: f64 = 0.2;
    const HALF: f64 = 42.0;
    let bodies = [
        ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -5.0), Vec3::new(40.0, 40.0, 0.0))),
        ok(solidcraft_kernel::sphere(Vec3::new(-16.0, -2.0, 0.0), SPHERE)),
        ok(solidcraft_kernel::cylinder(Vec3::new(20.0, 16.0, 0.0), Vec3::new(0.0, 0.0, 1.0), 7.0, 13.0)),
        ok(solidcraft_kernel::box_solid(Vec3::new(8.0, -26.0, 0.0), Vec3::new(30.0, -12.0, 9.0))),
    ];
    let records: Vec<_> = bodies.iter().map(|b| b.record()).collect();
    let part = Part3d::read(&records, &Frame::IDENTITY).unwrap();
    let tool = flat_tool(10.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let cutter = Cutter::of(&tool).unwrap();
    struct Block;
    impl Remaining for Block {
        fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(if low < 16.0 { vec![square(HALF)] } else { Vec::new() })
        }
        fn top(&self) -> Option<f64> {
            Some(16.0)
        }
    }
    for ae in [0.8, 2.0] {
        let s = Rough3d { bottom: 0.0, stepdown: 5.0, ae, style: FrontStyle::Sharp, fine_stepdown: Some(1.0), ramp_angle: None, ..settings() };
        let outside = Outside { stock: &Block, standing: None, fixtures: None, past_boundary: true };
        let got = rough_outside(&K, &part, &stack, cutter, &[square(40.0)], &s, &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap();
        // The metal's top in every column.
        let n = (2.0 * HALF / CELL) as usize + 1;
        let mut top = vec![16.0; n * n];
        let mut bad = Vec::new();
        let mut at: Option<[f64; 3]> = None;
        for m in &got.moves {
            let rapid = m.kind == MoveKind::Rapid;
            if !rapid && !matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) {
                continue;
            }
            let from = at.unwrap_or(m.to);
            at = Some(m.to);
            let fast = rapid || m.feed > solidcraft_cam_toolpath::adaptive::FEED_UP_MAX * 1000.0 * (1.0 + 1e-9);
            let mut taken = 0;
            for q in samples(from, m, 0.4) {
                let index = |x: f64| ((x + HALF) / CELL).ceil().clamp(0.0, n as f64) as usize;
                for j in index(q[1] - 5.0)..index(q[1] + 5.0) {
                    let dy = j as f64 * CELL - HALF - q[1];
                    for (r, count) in [(5.0 - CELL, fast), (5.0, false)] {
                        let half = (r * r - dy * dy).max(0.0).sqrt();
                        for c in &mut top[j * n..][index(q[0] - half)..index(q[0] + half)] {
                            if *c > q[2] + 0.02 {
                                taken += usize::from(count);
                                *c = q[2];
                            }
                        }
                    }
                }
            }
            if taken > 0 {
                bad.push((from, m.to, m.role, m.feed, taken));
            }
        }
        bad.sort_by_key(|b| std::cmp::Reverse(b.4));
        assert!(bad.is_empty(), "side cut {ae}: {} moves take metal, {:?}", bad.len(), &bad[..bad.len().min(5)]);
    }
}

/// Points along a move from `from`, no more than `step` apart, its end included.
fn samples(from: [f64; 3], m: &solidcraft_cam_model::Move, step: f64) -> Vec<[f64; 3]> {
    let (a, b) = (Vec2::new(from[0], from[1]), Vec2::new(m.to[0], m.to[1]));
    let seg = match m.kind {
        MoveKind::Arc { center, ccw, .. } => {
            let center = Vec2::new(center[0], center[1]);
            let (s, e) = ((a - center).angle(), (b - center).angle());
            let turn = if ccw { (e - s).rem_euclid(std::f64::consts::TAU) } else { -(s - e).rem_euclid(std::f64::consts::TAU) };
            let sweep = if turn.abs() < 1e-9 { std::f64::consts::TAU } else { turn };
            Seg2::Arc { center, radius: a.dist(center), start: s, sweep }
        }
        _ => Seg2::Line { a, b },
    };
    let n = ((seg.length().max((m.to[2] - from[2]).abs()) / step).ceil() as usize).max(1);
    (1..=n)
        .map(|i| {
            let t = i as f64 / n as f64;
            let q = seg.point_at(t);
            [q.x, q.y, from[2] + t * (m.to[2] - from[2])]
        })
        .collect()
}

/// A side load over the tool's radius (George's .600 in on a .75 in tool is 1.6 of it) clears every
/// level as far as a light one does: no post of stock is left where passes meet. Both entered from
/// outside the stock and down a ramp in it.
#[test]
fn a_heavy_side_load_clears_every_level_like_a_light_one() {
    const CELL: f64 = 0.4;
    let stock = BoxStock { half: 30.0, top: 16.0 };
    let plate = ok(solidcraft_kernel::box_solid(Vec3::new(-40.0, -40.0, -5.0), Vec3::new(40.0, 40.0, 0.0)));
    let sphere = ok(solidcraft_kernel::sphere(Vec3::ZERO, SPHERE));
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-10.0, -10.0, 0.0), Vec3::new(10.0, 10.0, 10.0)));
    let (dome, boss) = (facets_of(&[&sphere, &plate], 0.0125), facets_of(&[&block, &plate], 0.0125));
    let run = |part: &solidcraft_cam_surface::facets::Facets, load: f64, outside: bool| {
        let tool = flat_tool(10.0);
        let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
        let s = Rough3d { style: FrontStyle::Sharp, ae: load * 5.0, ..settings() };
        let outside = outside.then_some(Outside { stock: &stock as &dyn Remaining, standing: None, fixtures: None, past_boundary: true });
        let got = match rough_outside(&K, part, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER, None, None, outside) {
            Ok(g) => g.moves,
            Err(e) => panic!("{load}: {e}"),
        };
        // No lap of its own, down and up again, for a crumb hardly wider than nothing.
        for lap in got.split(|m| matches!(m.kind, MoveKind::Rapid)).filter(|lap| lap.len() > 1) {
            let wide = |i: usize| {
                let along = lap.iter().map(|m| m.to[i]);
                along.clone().fold(f64::NEG_INFINITY, f64::max) - along.fold(f64::INFINITY, f64::min)
            };
            assert!(wide(0).max(wide(1)) > 0.5, "load {load}: a lap {:.3} by {:.3} at {:?}", wide(0), wide(1), lap[0].to);
        }
        // The cells of the square the tool covered whole or part, level by level.
        let n = (60.0 / CELL) as usize;
        let points = level_points(&got);
        [12.0, 8.0, 4.0].map(|z| {
            let mut cut = vec![f64::INFINITY; n * n];
            for q in points.iter().filter(|q| (q[2] - z).abs() < 0.3) {
                let cells = |c: f64| (((c - 5.5 + 30.0) / CELL).max(0.0) as usize)..(((c + 5.5 + 30.0) / CELL).max(0.0) as usize).min(n);
                for i in cells(q[0]) {
                    for j in cells(q[1]) {
                        let at = |k: usize| (k as f64 + 0.5) * CELL - 30.0;
                        cut[i * n + j] = cut[i * n + j].min((at(i) - q[0]).hypot(at(j) - q[1]));
                    }
                }
            }
            cut
        })
    };
    std::thread::scope(|scope| {
        for (name, part) in [("dome", &dome), ("boss", &boss)] {
            for outside in [true, false] {
                let run = &run;
                scope.spawn(move || {
                    let light = run(part, 0.4, outside);
                    for load in [1.0, 1.3, 1.6] {
                        for (level, (a, b)) in light.iter().zip(run(part, load, outside)).enumerate() {
                            let took = a.iter().filter(|d| **d < 5.0).count();
                            assert!(took > 1000, "{name}, level {level}: only {took} cells cut");
                            let left = a.iter().zip(&b).filter(|(x, y)| **x < 4.9 && **y > 5.1).count();
                            assert_eq!(left, 0, "{name}, outside {outside}, load {load} of the radius, level {level}: {left} cells left");
                        }
                    }
                });
            }
        }
    });
}

/// A 3/8 cutter facing the top off a block over a boss with a hole of diameter `hole` (in) through it, the levels
/// beside the boss cut first; and the length cut at the level that takes the top off.
fn faced_over_a_hole(hole: f64) -> (solidcraft_cam_toolpath::rough3d::Roughed, f64) {
    faced_with_a_corner(hole, 0.0)
}

/// [`faced_over_a_hole`] by a cutter with a corner radius of `corner` (in).
fn faced_with_a_corner(hole: f64, corner: f64) -> (solidcraft_cam_toolpath::rough3d::Roughed, f64) {
    let i = 25.4;
    faced_over(
        &ok(solidcraft_kernel::cylinder(Vec3::new(0.95 * i, 0.65 * i, -2.0 * i), Vec3::new(0.0, 0.0, 1.0), 0.5 * hole * i, 3.0 * i)),
        corner,
        0.1,
    )
}

/// [`faced_over_a_hole`], the opening `cutout` in place of the hole, to `tolerance` (mm).
fn faced_over(cutout: &solidcraft_kernel::Body, corner: f64, tolerance: f64) -> (solidcraft_cam_toolpath::rough3d::Roughed, f64) {
    let i = 25.4;
    let b =
        |a: [f64; 3], c: [f64; 3]| ok(solidcraft_kernel::box_solid(Vec3::new(a[0] * i, a[1] * i, a[2] * i), Vec3::new(c[0] * i, c[1] * i, c[2] * i)));
    let drilled = |body| ok(solidcraft_kernel::boolean(&body, cutout, solidcraft_kernel::BoolOp::Cut)).expect("a body");
    let (plate, boss) = (drilled(b([0.0, 0.0, -1.4], [1.9, 1.3, -0.55])), drilled(b([0.07, 0.0, -0.65], [1.83, 1.3, -0.12])));
    let facets = facets_of(&[&plate, &boss], 0.01);
    let flat = flat_tool(0.375 * i);
    let kind = if corner > 0.0 { ToolKind::BullNoseEndMill } else { flat.kind };
    let tool = Tool { flute_length: i, kind, corner_radius: corner * i, ..flat };
    let stack = Stack::of(&tool, 0.0).unwrap();
    let square = |g: f64| {
        let c = [[-0.06 - g, -0.2 - g], [1.96 + g, -0.2 - g], [1.96 + g, 1.5 + g], [-0.06 - g, 1.5 + g]].map(|q| Vec2::new(q[0] * i, q[1] * i));
        Region2 { outer: Loop2 { segs: (0..4).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect() }, holes: Vec::new() }
    };
    struct Block(Region2);
    impl Remaining for Block {
        fn section(&self, _low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(vec![self.0.clone()])
        }
        fn top(&self) -> Option<f64> {
            Some(0.0)
        }
    }
    let stock = Block(square(0.0));
    let s = Rough3d {
        top: 0.0,
        bottom: -0.95 * i,
        stepdown: 0.75 * i,
        ae: 0.04 * i,
        tolerance,
        fine_stepdown: Some(0.75 * i),
        flats: vec![-0.12 * i, -0.55 * i],
        ramp_angle: Some(2f64.to_radians()),
        retract_height: 5.0,
        clearance_height: 15.0,
        style: FrontStyle::Sharp,
        ..settings()
    };
    let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
    let got = rough_outside(
        &K,
        &facets,
        &stack,
        Cutter::of(&tool).unwrap(),
        &[square(0.19)],
        &s,
        &feeds(),
        Some(&stock),
        Stop::NEVER,
        None,
        None,
        Some(outside),
    )
    .unwrap();
    // The most at one height there: a helix into the hole goes by it too.
    let cut = |z: f64| -> f64 {
        got.moves
            .windows(2)
            .filter(|w| w[1].kind != MoveKind::Rapid && w[0].to[2] == z && w[1].to[2] == z)
            .map(|w| (w[1].to[0] - w[0].to[0]).hypot(w[1].to[1] - w[0].to[1]))
            .sum()
    };
    let cut = got.moves.iter().map(|m| m.to[2]).filter(|z| (z + 0.12 * i).abs() < 0.5).map(cut).fold(0.0, f64::max);
    (got, cut / i)
}

/// A block to face off over a boss with a hole the tool fits in with no room to ramp down: the hole is
/// left at the levels beside the boss, so the level that takes the top off, cut after them on the way
/// back up, may not come down over it as into cut floor. It went straight down .100 into solid
/// block there.
#[test]
fn a_pocket_left_uncut_is_not_a_way_down_for_the_levels_above() {
    let (got, cut) = faced_over_a_hole(0.5);
    let has = |f: fn(&FindingKind) -> bool| got.findings.iter().any(|x| f(&x.kind));
    assert!(has(|k| matches!(k, FindingKind::NoEntry { .. })), "the hole is left, and named: {:?}", got.findings);
    assert!(!has(|k| matches!(k, FindingKind::StraightIntoStock { .. })), "{:?}", got.findings);
    // The top is faced off all the same: at least the boss's own area over the width of cut.
    assert!(cut > 1.76 * 1.3 / 0.04, "{cut}");
}

/// A block faced off over a hole cut before it is cut from the outside in, not from the outside and
/// from the hole at once: that took twice the inches at the top that it took over no hole.
#[test]
fn a_block_over_an_open_hole_is_faced_from_one_side() {
    let ((whole, none), (_, open)) = (faced_over_a_hole(0.45), faced_over_a_hole(0.64));
    assert!(whole.findings.iter().any(|f| matches!(f.kind, FindingKind::NoEntry { .. })), "a hole too small to get into: {:?}", whole.findings);
    assert!(open > 1.76 * 1.3 / 0.04 - 0.64 * 0.64 / 0.04 && open < 1.1 * none, "{open} in over an open hole, {none} over none");
}

/// The rounds closing in on the middle of a face stop once the cutter, reaching its radius ahead of
/// its center, has cut it all: the last ones went round over cut floor, touching no metal.
/// Over an open hole they stop at the hole. The floor is cut all the same, by a bull nose too, whose
/// rounds go on as its corner cuts no flat.
#[test]
fn the_rounds_closing_in_on_a_middle_stop_when_nothing_is_left() {
    let i = 25.4;
    let reach = |corner: f64| if corner > 0.0 { (0.1875 - corner) * i + (2.0 * corner * i * 0.0254 - 0.0254f64.powi(2)).sqrt() } else { 0.1875 * i };
    for (hole, corner, most) in [(0.0001, 0.0, 82.0), (0.64, 0.0, 80.0), (0.64, 0.12, 85.5)] {
        let (got, cut) = faced_with_a_corner(hole, corner);
        // 86.6 in with the last rounds, each way; the block's own area over the width of cut is 85.9.
        assert!(cut < most, "{cut} in over a hole of {hole}");
        let near: Vec<f64> = got.moves.iter().map(|m| m.to[2]).filter(|z| (z + 0.12 * i).abs() < 0.5).collect();
        let z = near.iter().copied().max_by_key(|z| near.iter().filter(|q| *q == z).count()).unwrap();
        // Every place of the top is within the cutter's radius of a move there, or over the hole.
        let ways: Vec<Seg2> = got
            .moves
            .windows(2)
            .filter(|w| w[1].kind != MoveKind::Rapid && w[0].to[2] <= z + 1e-9 && w[1].to[2] <= z + 1e-9)
            .flat_map(|w| {
                let (a, b) = (Vec2::new(w[0].to[0], w[0].to[1]), Vec2::new(w[1].to[0], w[1].to[1]));
                match w[1].kind {
                    MoveKind::Arc { center, ccw, .. } => {
                        let c = Vec2::new(center[0], center[1]);
                        let start = (a.y - c.y).atan2(a.x - c.x);
                        let turn = ((b.y - c.y).atan2(b.x - c.x) - start).rem_euclid(std::f64::consts::TAU);
                        let sweep = if ccw { turn } else { turn - std::f64::consts::TAU };
                        vec![Seg2::Arc { center: c, radius: a.dist(c), start, sweep }]
                    }
                    _ => vec![Seg2::Line { a, b }],
                }
            })
            .collect();
        for x in 0..=95 {
            for y in 0..=65 {
                let p = Vec2::new(0.02 * x as f64 * i, 0.02 * y as f64 * i);
                let open = p.dist(Vec2::new(0.95 * i, 0.65 * i)) < 0.5 * hole * i + 0.2;
                assert!(open || ways.iter().any(|s| s.distance_to(p) <= reach(corner) + 0.02), "{p:?} is left at {z} by a corner of {corner}");
            }
        }
    }
}

/// An opening a hair wider than the tool, too narrow to get into: the level over the ledge has only a
/// sliver of it left to cut and leaves it, and told the level above it was cut. That one came
/// straight down .100 over it into solid block.
#[test]
fn an_opening_a_hair_wider_than_the_tool_is_not_a_way_down_for_the_levels_above() {
    let i = 25.4;
    let slot = |w: f64, l: f64| {
        ok(solidcraft_kernel::box_solid(
            Vec3::new((0.95 - 0.5 * l) * i, (0.65 - 0.5 * w) * i, -2.0 * i),
            Vec3::new((0.95 + 0.5 * l) * i, (0.65 + 0.5 * w) * i, i),
        ))
    };
    // No opening the tool could see: what every one of them comes out as.
    let (_, whole) = faced_over(&slot(0.1, 0.1), 0.0, 0.1016);
    for (w, l) in [(0.41, 0.7), (0.41, 0.9), (0.42, 0.42), (0.43, 0.9)] {
        let (got, cut) = faced_over(&slot(w, l), 0.0, 0.1016);
        assert!(!got.findings.iter().any(|f| matches!(f.kind, FindingKind::StraightIntoStock { .. })), "{w} x {l}: {:?}", got.findings);
        assert!((cut - whole).abs() < 0.01 * whole, "{w} x {l}: {cut} in, {whole} with none");
    }
}

/// A blank with rounded corners, `half` its size each way from zero, as the simulation reads it:
/// every one of its `cell`s that touches the blank taken whole.
struct RoundCornered {
    half: [f64; 2],
    corner: f64,
    top: f64,
    cell: f64,
}

impl Remaining for RoundCornered {
    fn floor_skin(&self) -> f64 {
        0.72 * self.cell
    }
    fn wall_skin(&self) -> f64 {
        1.43 * self.cell
    }
    fn section_spread(&self, tol: f64) -> f64 {
        1.5 * tol
    }
    fn section(&self, low: f64, _high: f64, tol: f64) -> Result<Vec<Region2>, String> {
        let ([x, y], c) = (self.half, self.cell);
        let mut right = Vec::new();
        let rows = (y / c).ceil() as i32;
        for j in -rows..rows {
            let inner = f64::from(j.max(-1 - j)) * c;
            let into = (inner - (y - self.corner)).max(0.0);
            let wide = x - self.corner + (self.corner * self.corner - into * into).max(0.0).sqrt();
            right.extend([j, j + 1].map(|j| [(wide / c).ceil() * c, f64::from(j) * c]));
        }
        let round: Vec<[f64; 2]> = right.iter().copied().chain(right.iter().map(|p| [-p[0], -p[1]])).collect();
        let outer = solidcraft_cam_toolpath::outline::fit_band(&round, tol, 0.0);
        Ok(if low < self.top { vec![Region2 { outer, holes: vec![] }] } else { Vec::new() })
    }
    fn top(&self) -> Option<f64> {
        Some(self.top)
    }
}

/// A blank that reads a hair bigger than it is (a stock body does, up to a cell) is still open to
/// the air beside it: an 8 x 5 in plate in a blank .15 bigger a side with .4 rounded corners. Its
/// walls were cut as closed slots, in little circles with a lift for each: 164 lifts for 1 here,
/// 2,083 fast moves on small-24 (2026-12-24).
#[test]
fn a_blank_with_rounded_corners_is_cut_round_without_a_lift_every_step() {
    let i = 25.4;
    let part = ok(solidcraft_kernel::box_solid(Vec3::new(-4.0 * i, -2.5 * i, 0.0), Vec3::new(4.0 * i, 2.5 * i, 1.5 * i)));
    let part = Part3d::read(&[part.record()], &Frame::IDENTITY).unwrap();
    let tool = flat_tool(0.5 * i);
    let (stack, cutter) = (Stack::of(&tool, 0.02 * i).unwrap(), Cutter::of(&tool).unwrap());
    let (half, tolerance) = ([4.15 * i, 2.65 * i], 0.004 * i);
    let past = cutter.radius + tolerance;
    for (cell, ae) in [(0.337, 0.1), (0.6, 0.1)] {
        let stock = RoundCornered { half, corner: 0.4 * i, top: 1.65 * i, cell };
        let s = Rough3d {
            top: 1.65 * i,
            bottom: 1.15 * i,
            stepdown: 0.5 * i,
            ae: ae * i,
            tolerance,
            ramp_angle: None,
            retract_height: 1.85 * i,
            clearance_height: 2.25 * i,
            style: FrontStyle::Sharp,
            ..settings()
        };
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
        let area = [sides(half[0] + past, half[1] + past)];
        let got = rough_outside(&K, &part, &stack, cutter, &area, &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside)).unwrap();
        let lifts = got.moves.windows(2).filter(|m| m[0].to[2] < 1.2 * i && m[1].to[2] > 1.65 * i).count();
        assert!(lifts <= 3, "{lifts} lifts at one depth, stock cells of {cell} and a load of {ae}");
        let wall = 4.02 * i + cutter.radius;
        let along: f64 = got
            .moves
            .windows(2)
            .filter(|m| [m[0].to, m[1].to].iter().all(|p| (p[0] - wall).abs() < 0.3 && p[2] < 1.2 * i))
            .map(|m| (m[1].to[1] - m[0].to[1]).abs())
            .sum();
        assert!(along > 4.9 * i, "its wall is cut to the stock to leave for {along:.1} mm of 127");
    }
}

/// The tool rolls into the stock on an arc: at the way in it never takes more than the load and the
/// half more a thin wall may add. Fed straight at an 8 x 5 in block and turned along it, it took .282
/// for a load of .100 at a rounded corner (Bill, 2026-12-24).
#[test]
fn the_way_in_from_the_air_never_takes_more_than_the_load_allows() {
    let i = 25.4;
    let part = ok(solidcraft_kernel::box_solid(Vec3::new(-4.0 * i, -2.5 * i, 0.0), Vec3::new(4.0 * i, 2.5 * i, 1.5 * i)));
    let part = Part3d::read(&[part.record()], &Frame::IDENTITY).unwrap();
    let tool = flat_tool(0.5 * i);
    let (stack, cutter) = (Stack::of(&tool, 0.02 * i).unwrap(), Cutter::of(&tool).unwrap());
    let tolerance = 0.004 * i;
    // (rounded corners, stock past the part): in at a corner, and in along a straight wall.
    for (corner, extra, ae) in [(0.4, 0.15, 0.1), (0.01, 0.15, 0.1)] {
        let half = [(4.0 + extra) * i, (2.5 + extra) * i];
        let stock = RoundCornered { half, corner: corner * i, top: 1.65 * i, cell: 0.337 };
        let s = Rough3d {
            top: 1.65 * i,
            bottom: 1.15 * i,
            stepdown: 0.5 * i,
            ae: ae * i,
            tolerance,
            ramp_angle: None,
            retract_height: 1.85 * i,
            clearance_height: 2.25 * i,
            style: FrontStyle::Sharp,
            flats: vec![1.52 * i],
            floors: vec![[1.5 * i, 1.52 * i]],
            fine_stepdown: Some(0.1 * i),
            ..settings()
        };
        let past = cutter.radius + tolerance;
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
        let area = [sides(half[0] + past, half[1] + past)];
        let got = rough_outside(&K, &part, &stack, cutter, &area, &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside)).unwrap();
        // The blank as it is, in squares of `c`, each cut once by the tool's circle.
        let c = 0.2;
        let (nx, ny) = ((2.0 * half[0] / c) as usize, (2.0 * half[1] / c) as usize);
        let mid = |k: usize, h: f64| -h + (k as f64 + 0.5) * c;
        let round = |x: f64, y: f64| (x.abs() - half[0] + corner * i).max(0.0).hypot((y.abs() - half[1] + corner * i).max(0.0)) <= corner * i;
        let mut left: Vec<bool> = (0..nx * ny).map(|k| round(mid(k % nx, half[0]), mid(k / nx, half[1]))).collect();
        let (step, mut at, mut run, mut worst) = (0.25, got.moves[0].to, Vec::new(), (0.0f64, [0.0; 3]));
        for m in &got.moves {
            for p in samples(at, m, step) {
                if p[2] > 1.53 * i {
                    continue;
                }
                let span = |v: f64, h: f64, n: usize| {
                    (((v - cutter.radius + h) / c).max(0.0) as usize)..(((v + cutter.radius + h) / c + 1.0).max(0.0) as usize).min(n)
                };
                let mut took = 0;
                for y in span(p[1], half[1], ny) {
                    for x in span(p[0], half[0], nx) {
                        let cell = &mut left[y * nx + x];
                        if *cell && (mid(x, half[0]) - p[0]).hypot(mid(y, half[1]) - p[1]) < cutter.radius {
                            *cell = false;
                            took += 1;
                        }
                    }
                }
                let flat = p[2] > 1.52 * i && (run.len() as f64) * step < 2.0 * i;
                if flat && (took > 0 || !run.is_empty()) {
                    run.push(f64::from(took) * c * c);
                }
                if flat && run.len() >= 10 {
                    let wide = run[run.len() - 10..].iter().sum::<f64>() / (10.0 * step);
                    if wide > worst.0 {
                        worst = (wide, p);
                    }
                }
            }
            at = m.to;
        }
        let (x, y) = (worst.1[0] / i, worst.1[1] / i);
        assert!(worst.0 > 0.5 * ae * i, "nothing was cut at the way in, corners of {corner}");
        assert!(worst.0 < 1.5 * ae * i + 0.1, "{:.3} in at the way in, X{x:.2} Y{y:.2}, for a load of {ae}, corners of {corner}", worst.0 / i);
    }
}

/// The first pass in from the air takes stock: the air stands off a bar by the stock to leave and a
/// link's clearance more, so at a load under that the tool went once round beside it first, 3.3 in at
/// the cutting feed (the 3/8 rougher on George's part 8, 2026-12-24).
#[test]
fn the_first_pass_in_from_the_air_takes_stock() {
    let i = 25.4;
    let body = ok(solidcraft_kernel::box_solid(Vec3::new(-0.36 * i, -0.36 * i, -0.5 * i), Vec3::new(0.36 * i, 0.36 * i, 0.0)));
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let tool = flat_tool(0.375 * i);
    let (stack, cutter) = (Stack::of(&tool, 0.02 * i).unwrap(), Cutter::of(&tool).unwrap());
    struct Bar(f64, f64);
    impl Remaining for Bar {
        fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            let round = Region2 { outer: Loop2::circle(Vec2::new(0.0, 0.0), self.0), holes: vec![] };
            Ok(if low < self.1 { vec![round] } else { Vec::new() })
        }
        fn top(&self) -> Option<f64> {
            Some(self.1)
        }
    }
    let stock = Bar(0.5 * i, 0.02 * i);
    for (ae, rest) in [(0.015, true), (0.015, false), (0.05, true)] {
        let s = Rough3d {
            top: 0.02 * i,
            bottom: -0.5 * i,
            stepdown: 0.75 * i,
            ae: ae * i,
            tolerance: 0.004 * i,
            ramp_angle: None,
            retract_height: 0.2 * i,
            clearance_height: 0.6 * i,
            style: FrontStyle::Sharp,
            ..settings()
        };
        let past = 0.5 * i + cutter.radius + 0.1;
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
        let rest = rest.then_some(&stock as &dyn Remaining);
        let got = rough_outside(&K, &part, &stack, cutter, &[sides(past, past)], &s, &feeds(), rest, Stop::NEVER, None, None, Some(outside)).unwrap();
        // Round about the bar's middle a pass bulges out: its ends are nearest, its middle farthest.
        let (mut at, mut beside) = (got.moves[0].to, 0.0);
        for m in &got.moves {
            let d = (m.to[0] - at[0]).hypot(m.to[1] - at[1]);
            let cuts = !matches!(m.kind, MoveKind::Rapid | MoveKind::Section { .. }) && m.feed <= 1.5 * feeds().cutting && m.to[2] < 0.0;
            let most = match &m.kind {
                MoveKind::Arc { center, .. } => {
                    let (mid, c) = ([(at[0] + m.to[0]) / 2.0 - center[0], (at[1] + m.to[1]) / 2.0 - center[1]], center);
                    let (r, to) = ((at[0] - c[0]).hypot(at[1] - c[1]), mid[0].hypot(mid[1]).max(1e-9));
                    (c[0] + mid[0] * r / to).hypot(c[1] + mid[1] * r / to)
                }
                _ => ((at[0] + m.to[0]) / 2.0).hypot((at[1] + m.to[1]) / 2.0),
            };
            if cuts && most < stock.0 + cutter.radius - 0.1 * ae * i {
                break;
            }
            beside += if cuts { d } else { 0.0 };
            at = m.to;
        }
        assert!(beside < 0.3 * i, "{:.2} in fed beside the bar before the first cut at a load of {ae}", beside / i);
    }
}

/// A round blank on a square boss, read in the simulation's cells: the last pass along each wall
/// takes the hair left with it, and no bit of the last lap out past the blank is gone to and cut
/// (Bill's round blank, 2026-12-24: two passes a wall, .015 in apart, and 40 in of links to cuts of
/// .02 in and less).
#[test]
fn a_round_blank_gets_one_last_pass_a_wall_and_none_out_in_the_air() {
    use solidcraft_cam_model::MoveRole;
    let (i, blank, boss) = (25.4, 1.5 * 25.4, 1.1 * 25.4);
    let body = ok(solidcraft_kernel::box_solid(Vec3::new(-boss, -boss, 0.0), Vec3::new(boss, boss, 0.5 * i)));
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let tool = flat_tool(0.5 * i);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let stock = RoundCornered { half: [blank; 2], corner: blank - 1e-6, top: 0.5 * i, cell: 0.264 };
    let s = Rough3d {
        top: 0.5 * i,
        bottom: 0.0,
        stepdown: 0.5 * i,
        ae: 0.1 * i,
        tolerance: 0.002 * i,
        retract_height: 0.7 * i,
        clearance_height: 1.1 * i,
        style: FrontStyle::Sharp,
        ..settings()
    };
    let past = blank + cutter.radius + s.tolerance;
    let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
    let got =
        rough_outside(&K, &part, &stack, cutter, &[sides(past, past)], &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside)).unwrap();
    // The passes over the middle of the wall at +x, from the outside in.
    let mut over = Vec::new();
    // A way back over cut floor runs there too and is none of them.
    for w in got.moves.windows(2) {
        let (a, b, m) = (w[0].to, w[1].to, &w[1]);
        let cuts = matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && (a[2] - b[2]).abs() < 1e-9 && m.role != MoveRole::Link;
        if cuts && a[0] > 0.0 && b[0] > 0.0 && (a[1] > 0.0) != (b[1] > 0.0) && a[2] < 0.4 * i {
            over.push(a[0].min(b[0]) - boss - cutter.radius);
        }
    }
    // The cuts between the links, by length: a cut of its own is worth going to.
    let (mut cuts, mut run) = (Vec::new(), 0.0);
    for w in got.moves.windows(2) {
        let (p, q, m) = (w[0].to, w[1].to, &w[1]);
        let level = matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. }) && (p[2] - q[2]).abs() < 1e-9;
        if level && !matches!(m.role, MoveRole::Link | MoveRole::LeadIn | MoveRole::LeadOut) {
            run += (q[0] - p[0]).hypot(q[1] - p[1]);
        } else if run > 0.0 {
            cuts.push(std::mem::take(&mut run));
        }
    }
    let tiny = cuts.iter().filter(|l| **l < 0.05 * i).count();
    assert_eq!(over.iter().filter(|g| **g < 0.05 * i).count(), 1, "one pass within half a load of the wall: {over:?}");
    assert_eq!(tiny, 0, "bits of a cut out in the air: {cuts:.2?}");
}

/// The passes along the sides of a square boss in a round blank run one way: back to the next one the
/// tool stays down over the floor it has cut, not lifted over (Bill's round blank, 2026-12-24: 16
/// lifts, 66 in of rapid for 51 in of cutting).
#[test]
fn between_the_passes_along_a_side_of_a_round_blank_the_tool_stays_down() {
    let (i, blank, boss) = (25.4, 2.6 * 25.4, 2.1 * 25.4);
    let body = ok(solidcraft_kernel::box_solid(Vec3::new(-boss, -boss, 0.0), Vec3::new(boss, boss, 0.5 * i)));
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let tool = flat_tool(0.5 * i);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let stock = RoundCornered { half: [blank; 2], corner: blank - 1e-6, top: 0.5 * i, cell: 0.264 };
    let s = Rough3d {
        top: 0.5 * i,
        bottom: 0.0,
        stepdown: 0.5 * i,
        ae: 0.1 * i,
        tolerance: 0.002 * i,
        ramp_angle: None,
        retract_height: 0.7 * i,
        clearance_height: 1.1 * i,
        style: FrontStyle::Sharp,
        ..settings()
    };
    let past = blank + cutter.radius + s.tolerance;
    let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
    let got =
        rough_outside(&K, &part, &stack, cutter, &[sides(past, past)], &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside)).unwrap();
    // Up from a side's last pass for the next side, and up at the end.
    let lifts = got.moves.windows(2).filter(|w| w[1].kind == MoveKind::Rapid && w[1].to[2] > w[0].to[2] + 1.0).count();
    assert!(lifts <= 5, "{lifts} lifts");
}

/// How far a holder (`lift` over the tip, `radius`) reaches into stock still standing, the worst
/// over every move: a grid of heights cut in the order of the moves by a cutter with a rounded `corner`.
fn holder_in_stock(moves: &[solidcraft_cam_model::Move], (half, top): (f64, f64), (cutter, corner): (f64, f64), (lift, radius): (f64, f64)) -> f64 {
    let step = 0.5;
    let n = (2.0 * half / step) as usize + 1;
    let mut heights = vec![top; n * n];
    let mut under = |p: [f64; 3], r: f64, seen: &mut dyn FnMut(&mut f64, f64)| {
        let span = |c: f64| {
            let to = |v: f64| ((v + half) / step).clamp(0.0, n as f64);
            to(c - r) as usize..(to(c + r) as usize + 1).min(n)
        };
        for i in span(p[0]) {
            for j in span(p[1]) {
                let (x, y) = (i as f64 * step - half - p[0], j as f64 * step - half - p[1]);
                if x * x + y * y < r * r {
                    seen(&mut heights[i * n + j], (x * x + y * y).sqrt());
                }
            }
        }
    };
    let mut worst: f64 = 0.0;
    let mut last: Option<[f64; 3]> = None;
    for m in moves {
        if matches!(m.kind, MoveKind::Section { .. }) {
            continue;
        }
        if let Some(a) = last {
            let points: Vec<[f64; 3]> = match &m.kind {
                MoveKind::Arc { center, ccw, normal, .. } => {
                    let r = (a[0] - center[0]).hypot(a[1] - center[1]);
                    let from = (a[1] - center[1]).atan2(a[0] - center[0]);
                    let turn = std::f64::consts::TAU;
                    let mut sweep = (m.to[1] - center[1]).atan2(m.to[0] - center[0]) - from;
                    let ccw = *ccw == (normal[2] > 0.0);
                    if ccw && sweep <= 1e-9 {
                        sweep += turn;
                    } else if !ccw && sweep >= -1e-9 {
                        sweep -= turn;
                    }
                    let k = (sweep.abs() * r / 0.5).ceil().max(1.0) as usize;
                    (1..=k)
                        .map(|i| {
                            let t = i as f64 / k as f64;
                            [center[0] + r * (from + sweep * t).cos(), center[1] + r * (from + sweep * t).sin(), a[2] + (m.to[2] - a[2]) * t]
                        })
                        .collect()
                }
                _ => {
                    let d = (m.to[0] - a[0]).hypot(m.to[1] - a[1]).hypot(m.to[2] - a[2]);
                    let k = (d / 0.5).ceil().max(1.0) as usize;
                    (1..=k).map(|i| std::array::from_fn(|c| a[c] + (m.to[c] - a[c]) * i as f64 / k as f64)).collect()
                }
            };
            for p in points {
                under(p, cutter, &mut |h, d| {
                    let e = (d - (cutter - corner)).max(0.0);
                    *h = h.min(p[2] + corner - (corner * corner - e * e).max(0.0).sqrt());
                });
                under(p, radius, &mut |h, _| worst = worst.max(*h - (p[2] + lift)));
            }
        }
        last = Some(m.to);
    }
    worst
}

fn holder_red(got: &solidcraft_cam_toolpath::rough3d::Roughed) -> Option<&Vec<f64>> {
    got.findings.iter().find_map(|f| match &f.kind {
        FindingKind::LeftUncut { why, lengths } if why == HOLDER_STOCK_LEFT => Some(lengths),
        _ => None,
    })
}

/// A deep hole to rough in box stock 100 wide, with a short tool.
struct Deep<'a> {
    tool: Tool,
    /// The holder's height over the tip and its radius.
    holder: (f64, f64),
    /// Half the width of the square the tool's center may go in.
    half: f64,
    stock_top: f64,
    /// The machine's spindle there instead of the holder.
    spindle: bool,
    /// Half the width of the part's own square hole; none, the part is only the floor.
    walls: Option<f64>,
    fixtures: Option<&'a (dyn solidcraft_cam_toolpath::fixtures::Fixtures + Sync)>,
}

impl Deep<'_> {
    fn new(lift: f64) -> Self {
        Deep { tool: flat_tool(10.0), holder: (lift, 15.0), half: 20.0, stock_top: 50.0, spindle: false, walls: None, fixtures: None }
    }

    /// 50 deep from height 50, over a flat floor 1 below it.
    fn rough(&self, width: Option<Spread>) -> solidcraft_cam_toolpath::rough3d::Roughed {
        let floor = ok(solidcraft_kernel::box_solid(Vec3::new(-50.0, -50.0, -5.0), Vec3::new(50.0, 50.0, -1.0)));
        let wall = |lo: [f64; 2], hi: [f64; 2]| ok(solidcraft_kernel::box_solid(Vec3::new(lo[0], lo[1], -5.0), Vec3::new(hi[0], hi[1], 50.0)));
        let walls: Vec<_> = self
            .walls
            .map(|h| {
                [wall([-50.0, h], [50.0, 50.0]), wall([-50.0, -50.0], [50.0, -h]), wall([h, -50.0], [50.0, 50.0]), wall([-50.0, -50.0], [-h, 50.0])]
            })
            .into_iter()
            .flatten()
            .collect();
        let bodies: Vec<_> = std::iter::once(&floor).chain(&walls).map(|b| b.record()).collect();
        let part = Part3d::read(&bodies, &Frame::IDENTITY).unwrap();
        let stock = BoxStock { half: 50.0, top: self.stock_top };
        let s = Rough3d { top: 50.0, bottom: 0.0, stepdown: 5.0, retract_height: 65.0, clearance_height: 70.0, ..settings() };
        let mut stack = Stack::of(&self.tool, 0.0).unwrap();
        if self.spindle {
            stack = stack.under_spindle(&[self.holder], &[]);
        } else {
            stack.pieces.push(solidcraft_cam_surface::Piece::cylinder(self.holder.1, self.holder.0, solidcraft_cam_surface::Part::Holder));
        }
        let outside = Outside { stock: &stock, standing: None, fixtures: self.fixtures, past_boundary: self.fixtures.is_some() };
        let cutter = Cutter::of(&self.tool).unwrap();
        rough_outside(&K, &part, &stack, cutter, &[square(self.half)], &s, &feeds(), None, Stop::NEVER, width, None, Some(outside)).unwrap()
    }

    /// How far the holder, `wider` all round, reaches into what stands.
    fn hit(&self, got: &solidcraft_cam_toolpath::rough3d::Roughed, wider: f64) -> f64 {
        let cutter = (self.tool.diameter / 2.0, self.tool.corner_radius);
        holder_in_stock(&got.moves, (50.0, self.stock_top), cutter, (self.holder.0, self.holder.1 + wider))
    }
}

/// George, 2026-12-24: "The holder is clear of the model but not the stock." A 50 mm wide hole 50
/// deep with a holder 30 across 20 up the tool.
#[test]
fn the_holder_stays_off_stock_still_standing_and_what_it_leaves_is_said() {
    let deep = Deep::new(20.0);
    let short = deep.rough(None);
    let hit = deep.hit(&short, 0.0);
    assert!(hit < 0.2, "{hit}");
    let said = holder_red(&short).expect("the stock left for the holder's sake is named in red");
    assert!(
        (said[0] - 30.0).abs() < 1e-6 && (said[1] - 50.508).abs() < 1e-6,
        "left from 30 down, the last depth cut, 50 and the .5 kept clear of clears it: {said:?}"
    );
    // The same toolpath with the levels worked out many at a time.
    assert_eq!(short.moves, deep.rough(Some(&on_threads)).moves);
    // Long enough, it goes all the way down and nothing is said; the holder is never looked at.
    let long = Deep::new(50.0).rough(None);
    assert!(holder_red(&long).is_none(), "{:?}", long.findings);
    assert_eq!(long.moves, Deep::new(500.0).rough(None).moves);
    assert!(cut_length(&long.moves) > cut_length(&short.moves));
}

/// Where the part itself is in the way, not stock, that is said too: the stock left round the foot
/// of a deep pocket, or all of it where there is no room at all, used to go unsaid.
#[test]
fn stock_left_because_the_holder_or_the_spindle_would_hit_the_part_is_said() {
    // The holder, 30 across, has room in a hole 51 wide but not at its walls; the spindle, as wide, has
    // none in one 28 wide.
    for (walls, spindle, line) in [(25.5, false, "The holder would hit the part"), (14.0, true, "The spindle would hit the part")] {
        let said = |lift: f64| {
            let got = Deep { spindle, walls: Some(walls), half: walls - 5.2, ..Deep::new(lift) }.rough(None);
            got.findings.iter().find_map(|f| match &f.kind {
                // Red: nothing at all is cut down there, or stock left standing is in the way as well.
                FindingKind::LeftUncut { why, lengths } if why.starts_with(line) => Some(lengths.clone()),
                _ => None,
            })
        };
        let short = said(20.0).expect("the part is named");
        assert!((30.0..=35.0).contains(&short[0]) && (short[1] - 30.508).abs() < 1e-6, "{walls}: {short:?}");
        assert_eq!(said(20.0 + short[1]), None, "that much more clears it");
    }
}

/// Bill, 2026-12-25: a pocket deeper than the tool and its thin holder reach under the spindle stopped
/// 1.5 in short with only a gray note, half an inch too little in it; and the red line for the
/// holder asked for a tool that would not have reached the bottom either.
#[test]
fn a_pocket_the_spindle_keeps_the_tool_out_of_is_said_in_red_down_to_its_floor() {
    let block = |lo: [f64; 3], hi: [f64; 3]| ok(solidcraft_kernel::box_solid(Vec3::new(lo[0], lo[1], lo[2]), Vec3::new(hi[0], hi[1], hi[2])));
    // A pocket 60 wide and 50 deep, its floor at 0.
    let bodies = [
        block([-50.0, -50.0, -5.0], [50.0, 50.0, 0.0]),
        block([-50.0, 30.0, 0.0], [50.0, 50.0, 50.0]),
        block([-50.0, -50.0, 0.0], [50.0, -30.0, 50.0]),
        block([30.0, -30.0, 0.0], [50.0, 30.0, 50.0]),
        block([-50.0, -30.0, 0.0], [-30.0, 30.0, 50.0]),
    ];
    let part = Part3d::read(&bodies.iter().map(|b| b.record()).collect::<Vec<_>>(), &Frame::IDENTITY).unwrap();
    let stock = BoxStock { half: 50.0, top: 50.0 };
    let tool = flat_tool(10.0);
    let red = |out: f64| {
        let s = Rough3d { top: 50.0, bottom: 0.0, stepdown: 5.0, retract_height: 65.0, clearance_height: 70.0, ..settings() };
        let mut stack = Stack::of(&tool, 0.0).unwrap();
        stack.pieces.push(solidcraft_cam_surface::Piece::cylinder(12.0, out, solidcraft_cam_surface::Part::Holder));
        let stack = stack.under_spindle(&[(out + 20.0, 100.0)], &[]);
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: false };
        let cutter = Cutter::of(&tool).unwrap();
        let got = rough_outside(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap();
        let lines = got.findings.iter().filter_map(|f| match &f.kind {
            FindingKind::LeftUncut { why, lengths } | FindingKind::Note { text: why, lengths } if why.contains("would hit") => {
                Some((matches!(f.kind, FindingKind::LeftUncut { .. }), why.clone(), lengths.clone()))
            }
            _ => None,
        });
        lines.collect::<Vec<_>>()
    };
    // One line for the holder and the spindle, with the stick-out that clears both (Vera).
    let said = red(15.0);
    let [(true, line, lengths)] = said.as_slice() else { panic!("one line, in red: {said:?}") };
    assert!(line.starts_with("The holder and spindle would hit the part"), "{line}");
    assert!(lengths.len() == 2 && (lengths[1] - 35.508).abs() < 1e-6, "what brings the holder too to the floor: {lengths:?}");
    // The spindle alone would want 15.508.
    let enough = red(15.0 + lengths[1]);
    assert!(enough.is_empty(), "that much more clears both: {enough:?}");
}

/// A pocket a hair deeper than the tool reaches under its holder: the bottom level has room only in the
/// middle. The finer steps are cut out to the walls down to where the holder comes over the part, and the
/// line says that height, not the last full level's.
#[test]
fn a_pocket_a_hair_deeper_than_the_holder_reaches_is_cut_down_to_where_it_clears() {
    // Walls 35 high round a floor at 0, 24 from the middle.
    let block = |l: [f64; 3], h: [f64; 3]| -> Vec<[[f64; 3]; 3]> {
        let p = |k: usize| [if k & 1 == 0 { l[0] } else { h[0] }, if k & 2 == 0 { l[1] } else { h[1] }, if k & 4 == 0 { l[2] } else { h[2] }];
        [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]]
            .iter()
            .flat_map(|q| [[p(q[0]), p(q[1]), p(q[2])], [p(q[0]), p(q[2]), p(q[3])]])
            .collect()
    };
    let blocks = [
        block([-50.0, -50.0, -5.0], [50.0, 50.0, 0.0]),
        block([-50.0, 24.0, 0.0], [50.0, 50.0, 35.0]),
        block([-50.0, -50.0, 0.0], [50.0, -24.0, 35.0]),
        block([24.0, -24.0, 0.0], [50.0, 24.0, 35.0]),
        block([-50.0, -24.0, 0.0], [-24.0, 24.0, 35.0]),
    ];
    let part = solidcraft_cam_surface::facets::Facets::new(blocks.into_iter().flatten().map(|t| (t, 0usize)).collect::<Vec<_>>(), 0.01).unwrap();
    let stock = BoxStock { half: 50.0, top: 35.0 };
    let tool = flat_tool(8.0);
    // The holder, 20 across, sits 33 up the tool: it clears the walls with the tip at 2 and over.
    let mut stack = Stack::of(&tool, 0.0).unwrap();
    stack.pieces.push(solidcraft_cam_surface::Piece::cylinder(10.0, 33.0, solidcraft_cam_surface::Part::Holder));
    let s = Rough3d {
        top: 35.0,
        bottom: 0.0,
        stepdown: 12.0,
        fine_stepdown: Some(1.2),
        ae: 3.0,
        retract_height: 45.0,
        clearance_height: 50.0,
        ..settings()
    };
    let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: false };
    let cutter = Cutter::of(&tool).unwrap();
    let got = rough_outside(&K, &part, &stack, cutter, &[square(24.0)], &s, &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap();
    let reach = |z: f64| level_cuts(&got.moves).iter().filter(|(_, q)| q[2] <= z).map(|(_, q)| q[0].abs().max(q[1].abs())).fold(0.0, f64::max);
    assert!(reach(3.0) > 19.5, "at 3 it goes out to {}", reach(3.0));
    assert!(reach(1.9) < 14.1, "with the holder beside the walls it goes out to {}", reach(1.9));
    let from = got.findings.iter().find_map(|f| match &f.kind {
        FindingKind::LeftUncut { why, lengths } | FindingKind::Note { text: why, lengths } if why.starts_with("The holder would hit") => {
            Some(lengths[0])
        }
        _ => None,
    });
    assert!(from.is_some_and(|z| z > 2.0 && z < 3.5), "{from:?}");
}

/// Vera, 2026-12-24: a tall boss with floor round it at 10 and a ledge down to 0 far from it. The lowest
/// level is only the ledge, clear of the boss; the floor over it is where the holder has no room.
#[test]
fn a_boss_the_holder_would_hit_over_a_clear_ledge_is_said() {
    let block = |lo: [f64; 3], hi: [f64; 3]| ok(solidcraft_kernel::box_solid(Vec3::new(lo[0], lo[1], lo[2]), Vec3::new(hi[0], hi[1], hi[2])));
    let bodies = [
        block([-50.0, -50.0, -5.0], [50.0, 50.0, 0.0]),
        block([-50.0, -50.0, 0.0], [20.0, 50.0, 10.0]),
        block([-40.0, -10.0, 10.0], [-20.0, 10.0, 50.0]),
    ];
    let [floor, step, boss] = &bodies;
    let part = facets_of(&[floor, step, boss], 0.01);
    let stock = BoxStock { half: 50.0, top: 50.0 };
    let tool = flat_tool(10.0);
    let said = |lift: f64, threads: Option<Spread>| {
        let s = Rough3d { top: 50.0, bottom: 0.0, stepdown: 5.0, retract_height: 65.0, clearance_height: 70.0, ae: 4.5, ..settings() };
        let mut stack = Stack::of(&tool, 0.0).unwrap();
        stack.pieces.push(solidcraft_cam_surface::Piece::cylinder(15.0, lift, solidcraft_cam_surface::Part::Holder));
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: false };
        let cutter = Cutter::of(&tool).unwrap();
        let got = rough_outside(&K, &part, &stack, cutter, &[square(60.0)], &s, &feeds(), None, Stop::NEVER, threads, None, Some(outside)).unwrap();
        got.findings.iter().find_map(|f| match &f.kind {
            // Stock left round the boss is in its way too: one line for both.
            FindingKind::LeftUncut { why, lengths } if why.starts_with("The holder would hit the part") => Some((f.at, lengths.clone())),
            _ => None,
        })
    };
    let (at, short) = said(20.0, None).expect("the boss is named");
    assert!(at[0] < -10.0, "beside the boss: {at:?}");
    assert!((30.0..=35.0).contains(&short[0]), "the last floor cut over the first one kept off: {short:?}");
    assert!((15.0..=20.6).contains(&short[1]), "what clears it over the floor at 10, not over the ledge: {short:?}");
    assert_eq!(said(20.0 + short[1], None), None, "that much more clears it");
}

/// A bull nose leaves more at the foot of each level: the holder stays off that too, and what that
/// alone leaves uncut is said as well.
#[test]
fn the_holder_stays_off_what_a_bull_nose_leaves_at_the_foot_of_a_level() {
    for lift in [20.1, 20.5, 45.1] {
        let bull = Tool { kind: ToolKind::BullNoseEndMill, corner_radius: 2.0, ..flat_tool(10.0) };
        let deep = Deep { tool: bull, ..Deep::new(lift) };
        let got = deep.rough(None);
        let hit = deep.hit(&got, 0.0);
        assert!(hit < 0.1 && holder_red(&got).is_some(), "holder at {lift}: {hit}: {:?}", got.findings);
    }
}

/// George's 1 in cutter, .300 of flute and a .079 corner, at .300 a level: what the corner leaves over
/// each floor stands beside the shank at the next one, and nothing said so (2026-12-24).
#[test]
fn a_stepdown_as_deep_as_the_flutes_with_a_rounded_corner_is_named() {
    use solidcraft_cam_toolpath::rough3d::{SHANK_ON_FOOT_NOTE, shank_on_foot};
    let tool = |flutes: f64, shank: f64, corner: f64| Tool { corner_radius: corner, flute_length: flutes, shaft_diameter: shank, ..flat_tool(10.0) };
    let said = |tool: &Tool, levels: &[f64]| match shank_on_foot(tool, levels) {
        Some(FindingKind::Note { text, lengths }) if text == SHANK_ON_FOOT_NOTE => Some([lengths[0], lengths[1]]),
        None => None,
        other => panic!("{other:?}"),
    };
    let near = |got: Option<[f64; 2]>, want: [f64; 2]| got.is_some_and(|g| g.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6));
    // 5 a level, a corner of 2: a shank as wide as the cutter meets all 2 of the foot, one .5 slimmer
    // each side could clear the rest of it by nothing, so it asks for the same; one 2 slimmer meets none.
    let down = [10.0, 5.0, 0.0];
    assert!(near(said(&tool(5.0, 10.0, 2.0), &down), [2.0, 3.0]));
    assert!(near(said(&tool(5.0, 9.0, 2.0), &down), [2.0, 3.0]));
    assert_eq!(said(&tool(5.0, 6.0, 2.0), &down), None);
    // With the flutes over the foot, a sharp corner, the stepdown it asks for, or one level alone: nothing.
    assert_eq!(said(&tool(7.0, 10.0, 2.0), &down), None);
    assert_eq!(said(&tool(5.0, 10.0, 0.0), &down), None);
    assert_eq!(said(&tool(5.0, 10.0, 2.0), &[6.0, 3.0, 0.0]), None);
    assert_eq!(said(&tool(5.0, 10.0, 2.0), &[5.0]), None);
    // A neck clears it; the shank over the neck is out of reach. Past the flutes too no foot is met:
    // that is `DeeperThanFlutes`' to say.
    let necked = Tool { neck_diameter: Some(6.0), shoulder_length: 20.0, ..tool(5.0, 10.0, 2.0) };
    assert_eq!(said(&necked, &down), None);
    assert_eq!(said(&necked, &[14.0, 7.0, 0.0]), None);
    // A ball leaves the most of all, all its radius, also where its record gives no corner radius.
    let ball = |flutes: f64| Tool { kind: solidcraft_cam_model::ToolKind::BallEndMill, ..tool(flutes, 10.0, 0.0) };
    assert!(near(said(&ball(8.0), &down), [2.0, 3.0]));
    assert_eq!(said(&ball(10.0), &down), None);
    // The stepdown filled in is held to that, but not to a sliver where the flutes are just over the
    // radius (.2 a level): there it is the flutes', and the note says that the shank rubs.
    assert!((ball(8.0).hold_stepdown(20.0, true) - 3.0).abs() < 1e-9);
    assert_eq!((ball(8.0).hold_stepdown(20.0, false), ball(8.0).hold_stepdown(1.0, true)), (8.0, 1.0));
    assert_eq!(ball(5.2).hold_stepdown(20.0, true), 5.2);
}

/// A stepdown as deep as the flutes leaves a foot of stock along a straight wall at every depth that no
/// flute reaches again, and the shank rubs it from the next depth on. Held under the flutes by it
/// (`Tool::hold_stepdown`) the shank clears them all (Vera, 2026-12-25).
#[test]
fn a_stepdown_held_under_the_flutes_keeps_the_shank_off_the_foot_along_a_wall() {
    let part = boss_on_plate(16.0);
    // How deep the shank goes through stock beside the wall at X 10, seen in the plane Y 0.
    let rubs = |held: bool| {
        let tool = Tool { corner_radius: 1.0, flute_length: 4.0, shoulder_length: 4.0, ..flat_tool(10.0) };
        let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
        let stepdown = tool.hold_stepdown(4.0, held);
        assert_eq!(stepdown, if held { 3.0 } else { 4.0 });
        let s = Rough3d {
            stepdown,
            style: FrontStyle::Rounded,
            body_over: tool.stepdown_over_foot(),
            foot_cut: tool.stepdown_cutting_foot(),
            ..settings()
        };
        let got = rough(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER).unwrap();
        let (across, tall) = (0.05, 0.02);
        let (nx, nz) = (60, 800);
        let mut solid = vec![true; nx * nz];
        let (mut at, mut worst, mut depths) = (got.moves[0].to, 0usize, std::collections::BTreeSet::new());
        for m in got.moves.iter().filter(|m| !m.kind.is_marker()) {
            for p in samples(at, m, 0.1).into_iter().filter(|p| p[0] > 0.0 && p[1].abs() < 5.0) {
                depths.insert((p[2] * 1e3).round() as i64);
                for i in 0..nx {
                    let d = (10.0 + (i as f64 + 0.5) * across - p[0]).hypot(p[1]);
                    if d >= 5.0 {
                        continue;
                    }
                    let end = 1.0 - (1.0 - (d - 4.0).max(0.0).powi(2)).max(0.0).sqrt();
                    let cell = |z: f64| ((z / tall).round().max(0.0) as usize).min(nz);
                    let (from, to) = (cell(p[2] + end), cell(p[2] + 4.0));
                    let column = &mut solid[i * nz..(i + 1) * nz];
                    worst = worst.max(column[to..].iter().filter(|s| **s).count());
                    column[from..to].fill(false);
                }
            }
            at = m.to;
        }
        assert!(depths.len() >= 3, "three depths or more: {depths:?}");
        worst as f64 * tall
    };
    let (flutes, held) = (rubs(false), rubs(true));
    assert!(flutes > 0.5, "the shank rubs the feet above: {flutes}");
    // A cell of the grid.
    assert!(held < 0.03, "held, it clears them: {held}");
}

/// Between cuts too the shank meets that foot along the walls: there the tool goes at the cutting feed,
/// not at a link's (84 moves of George's plate at 200 in/min; Vera, 2026-12-25). The foot stays for
/// every level below, a shallow last one too.
#[test]
fn moves_between_cuts_along_a_wall_with_a_foot_on_it_run_at_the_cutting_feed() {
    let part = boss_on_plate(12.0);
    let made = |flutes: f64| {
        let tool = Tool { corner_radius: 2.0, flute_length: flutes, shoulder_length: flutes, ..flat_tool(10.0) };
        let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
        let stock = BoxStock { half: 25.0, top: 16.0 };
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
        let got = rough_outside(
            &K,
            &part,
            &stack,
            cutter,
            &[square(30.0)],
            &Rough3d {
                bottom: 2.5,
                style: FrontStyle::Rounded,
                ae: 1.0,
                body_over: tool.stepdown_over_foot(),
                foot_cut: tool.stepdown_cutting_foot(),
                ..settings()
            },
            &feeds(),
            None,
            Stop::NEVER,
            None,
            None,
            Some(outside),
        )
        .unwrap();
        let (mut at, mut fast, mut last, mut far) = (got.moves[0].to, 0, 0, 0);
        for m in got.moves.iter().filter(|m| !m.kind.is_marker()) {
            let between = !matches!(m.kind, MoveKind::Rapid) && m.role != MoveRole::Cut && m.feed > feeds().cutting;
            if between && (m.to[2] - at[2]).abs() < 1e-9 && m.to[2] < 11.0 {
                // Off the boss's 20 square, where the tool's center may be 5 from its wall.
                let near = samples(at, m, 0.2).iter().any(|p| (p[0].abs() - 10.0).max(0.0).hypot((p[1].abs() - 10.0).max(0.0)) < 6.5);
                match near {
                    true if m.to[2] < 3.0 => last += 1,
                    true => fast += 1,
                    false => far += 1,
                }
            }
            at = m.to;
        }
        (fast, last, far, cut_length(&got.moves))
    };
    let (long, short) = (made(12.0), made(4.0));
    assert!(long.0 > 0 && long.1 > 0, "flutes over the foot: links along the wall as fast as any {long:?}");
    assert!(short.0 == 0 && short.1 == 0 && short.2 > 0, "only the ones by the wall are slowed: {short:?}");
    assert!((0.0..20.0).contains(&(short.3 - long.3)), "the same way, but for the steps off the wall before a lift: {long:?} {short:?}");
}

/// The lift out of a level steps off a wall with feet of stock standing on it first, over floor already
/// cut: straight up beside it the flutes went through seven of them at a fast move (Bill on George's
/// casting, 2026-12-25). Where there's no room to step off, in a slot, it goes up at the cutting feed.
/// With flutes long enough no foot is left, and the ways up stay as they were.
#[test]
fn a_lift_beside_a_wall_with_feet_on_it_steps_off_it_first() {
    // The cutter goes round the boss, with its corner's foot 2 wide on the boss's sides, and in a slot.
    let boss = boss_on_plate(16.0);
    let block = |from: [f64; 3], to: [f64; 3]| ok(solidcraft_kernel::box_solid(Vec3::new(from[0], from[1], from[2]), Vec3::new(to[0], to[1], to[2])));
    let walls = [
        block([-40.0, -40.0, 0.0], [40.0, -7.0, 16.0]),
        block([-40.0, 7.0, 0.0], [40.0, 40.0, 16.0]),
        block([-40.0, -40.0, -5.0], [40.0, 40.0, 0.0]),
    ];
    let slot = Part3d::read(&[walls[0].record(), walls[1].record(), walls[2].record()], &Frame::IDENTITY).unwrap();
    // The fast ways up closer to a wall than the foot is wide, those off it, and those at a feed.
    let made = |part: &Part3d, wall: &dyn Fn([f64; 3]) -> f64, half: f64, flutes: f64| {
        let tool = Tool { corner_radius: 2.0, flute_length: flutes, shoulder_length: flutes, ..flat_tool(10.0) };
        let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
        let s = Rough3d {
            bottom: 2.5,
            style: FrontStyle::Rounded,
            ae: 1.0,
            body_over: tool.stepdown_over_foot(),
            foot_cut: tool.stepdown_cutting_foot(),
            ..settings()
        };
        let stock = BoxStock { half, top: 16.0 };
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
        let got = rough_outside(&K, part, &stack, cutter, &[square(half + 5.0)], &s, &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap();
        assert!(!got.moves.is_empty(), "{:?}", got.findings);
        let (mut at, mut by, mut off, mut fed, mut down) = (got.moves[0].to, 0, 0, 0, 0);
        for m in got.moves.iter().filter(|m| !m.kind.is_marker()) {
            if m.to[0] == at[0] && m.to[1] == at[1] && at[2] < 11.0 && m.to[2] > at[2] + 2.0 {
                match matches!(m.kind, MoveKind::Rapid) {
                    true if wall(at) < 7.0 - 0.01 => by += 1,
                    true => off += 1,
                    false if m.feed <= feeds().cutting => fed += 1,
                    false => {}
                }
            }
            // A rapid down there, through the height of a foot.
            if m.to[0] == at[0]
                && m.to[1] == at[1]
                && matches!(m.kind, MoveKind::Rapid)
                && m.to[2] < at[2]
                && m.to[2] < 11.0
                && wall(at) < 7.0 - 0.01
                && at[0].abs() < half + 5.0
            {
                down += 1;
            }
            at = m.to;
        }
        assert!(flutes > 6.0 || down == 0, "{down} rapids down through the feet");
        (by, off, fed, down)
    };
    let round = |p: [f64; 3]| (p[0].abs() - 10.0).max(0.0).hypot((p[1].abs() - 10.0).max(0.0));
    let within = |p: [f64; 3]| 7.0 - p[1].abs();
    let (long, short) = (made(&boss, &round, 25.0, 12.0), made(&boss, &round, 25.0, 4.0));
    let (slot_long, slot_short) = (made(&slot, &within, 25.0, 12.0), made(&slot, &within, 25.0, 4.0));
    println!("{long:?} {short:?} {slot_long:?} {slot_short:?}");
    assert!(long.0 > 0, "flutes over the foot: straight up beside the wall {long:?}");
    assert!(short.0 == 0 && short.1 + short.2 > 0, "off the wall first: {short:?}");
    assert!(slot_long.0 > 0 && slot_short.0 == 0 && slot_short.2 > 0, "no room in the slot: {slot_long:?} {slot_short:?}");
}

/// The stock over a clamp, up to the lowest level that may go over it, still stands: a holder high
/// enough to go over the clamp stays off that too. And below the height the holder is in the stock
/// all round, with no air left to come in from, the passes still keep off the clamp.
#[test]
fn the_holder_stays_off_the_stock_left_over_a_clamp() {
    let jaw = ([25.0, -8.0, 20.0], [50.0, 8.0, 30.0]);
    let clamp = Jaws(vec![jaw]);
    let deep = Deep { half: 50.0, fixtures: Some(&clamp), ..Deep::new(24.0) };
    let got = deep.rough(None);
    let hit = deep.hit(&got, 0.0);
    assert!(hit < 0.2, "{hit}");
    let keep = 5.0 + solidcraft_cam_model::FixtureAvoid::DEFAULT.radial - 0.01;
    let mut low = 0;
    for (p, q) in level_cuts(&got.moves).iter().filter(|(_, q)| q[2] < 30.0) {
        for m in [p, q] {
            let (dx, dy) = ((jaw.0[0] - m[0]).max(m[0] - jaw.1[0]).max(0.0), (m[1].abs() - 8.0).max(0.0));
            assert!(dx.hypot(dy) >= keep, "a pass at {m:?} is {:.3} off the clamp", dx.hypot(dy));
        }
        low += 1;
    }
    assert!(low > 0, "the levels beside the clamp are cut");
}

/// The setup's plain stock stands a little over the toolpath's top (a facing first, rest off). The
/// first level cuts through that, so a short tool still reaches the floor in a wide hole.
#[test]
fn stock_a_little_over_the_top_does_not_keep_the_holder_out_of_a_wide_hole() {
    let deep = Deep { half: 40.0, stock_top: 52.5, ..Deep::new(20.0) };
    let got = deep.rough(None);
    let hit = deep.hit(&got, 0.0);
    assert!(hit < 0.2, "{hit}");
    assert!(!level_cuts(&got.moves).iter().all(|(_, q)| q[2] > 1.0), "the floor is not cut: {:?}", got.findings);
}

/// George, 2026-12-24: "When I added a machine to the setup, the spindle straight up collides and
/// doesn't even show that it's colliding." The spindle is kept off standing stock as a holder is,
/// and named, with how much more the tool must stick out.
#[test]
fn the_spindle_stays_off_stock_still_standing_and_is_named() {
    let deep = Deep { spindle: true, ..Deep::new(20.0) };
    let got = deep.rough(None);
    assert_eq!(got.moves, Deep::new(20.0).rough(None).moves);
    assert!(holder_red(&got).is_none());
    let more = got.findings.iter().find_map(|f| match &f.kind {
        FindingKind::LeftUncut { why, lengths } if why == SPINDLE_STOCK_LEFT => Some(lengths.clone()),
        _ => None,
    });
    let more = more.expect("the spindle is named in red");
    assert!((more[0] - 30.0).abs() < 1e-6 && (more[1] - 30.508).abs() < 1e-6, "{more:?}");
}

/// More tool below the holder does not help a shank wider than the cutter: it is named itself.
#[test]
fn a_shank_wider_than_the_cutter_is_named_for_the_stock_it_leaves() {
    let mut deep = Deep::new(45.0);
    deep.tool.shaft_diameter = 14.0;
    deep.tool.shoulder_length = 20.0;
    let got = deep.rough(None);
    let shank = got.findings.iter().any(|f| matches!(&f.kind, FindingKind::LeftUncut { why, .. } if why == SHANK_STOCK_LEFT));
    assert!(shank, "{:?}", got.findings);
}

/// A blank that is the part's own shape, with a lump standing on one side, read .3 bigger all round.
struct Wrapped;

impl Remaining for Wrapped {
    fn wall_skin(&self) -> f64 {
        0.3
    }
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        if low > 30.0 {
            return Ok(Vec::new());
        }
        let at = [[-50.3, -30.3], [50.3, -30.3], [50.3, -10.3], [56.3, -10.3], [56.3, 10.3], [50.3, 10.3], [50.3, 30.3], [-50.3, 30.3]];
        let v = |i: usize| Vec2::new(at[i % 8][0], at[i % 8][1]);
        Ok(vec![Region2 { outer: Loop2 { segs: (0..8).map(|i| Seg2::Line { a: v(i), b: v(i + 1) }).collect() }, holes: vec![] }])
    }
    fn top(&self) -> Option<f64> {
        Some(30.0)
    }
}

/// George, 2026-12-24: "this stock box is shrink wrapped to the part, and it's still going all the
/// way around even though there's zero stock to cut there."
#[test]
fn passes_stay_beside_the_stock_that_is_left_and_do_not_go_round_the_part() {
    let part = ok(solidcraft_kernel::box_solid(Vec3::new(-50.0, -30.0, 0.0), Vec3::new(50.0, 30.0, 30.0)));
    let part = Part3d::read(&[part.record()], &Frame::IDENTITY).unwrap();
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let s = Rough3d { top: 30.0, bottom: 5.0, stepdown: 5.0, retract_height: 40.0, clearance_height: 45.0, ..settings() };
    let outside = Outside { stock: &Wrapped, standing: None, fixtures: None, past_boundary: true };
    let got =
        rough_outside(&K, &part, &stack, cutter, &[sides(62.0, 36.0)], &s, &feeds(), Some(&Wrapped), Stop::NEVER, None, None, Some(outside)).unwrap();
    let cuts = level_cuts(&got.moves);
    assert!(cuts.iter().any(|(p, _)| p[0] > 50.0 && p[1].abs() < 10.0), "the lump is left: {:?}", got.findings);
    let far = cuts.iter().map(|(p, q)| p[0].min(q[0])).fold(f64::INFINITY, f64::min);
    assert!(far > 30.0, "the lump's passes go out to x {far}");
    // Five levels of a lump 6 by 20: 1,721 when all the open air round the part was joined to it.
    let long = cut_length(&got.moves);
    assert!(long < 1350.0, "{long:.0} of cutting moves for the lump");
}

/// Whether `got` says `line`, in however many places.
fn says(got: &solidcraft_cam_toolpath::rough3d::Roughed, line: &str) -> usize {
    got.findings.iter().filter(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text == line)).count()
}

/// The trial switch: every level is cut by the new passes, nothing is left over that today's reach,
/// the part's last check passes, and no worker count changes a move.
#[test]
fn the_new_passes_cut_every_level_and_stay_off_the_part() {
    let (tool, stock) = (flat_tool(10.0), BoxStock { half: 25.0, top: 16.0 });
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    for part in [dome_on_plate(), boss_on_plate(14.0)] {
        let go = |steered: bool, outside: bool, spread: Option<Spread>| {
            let s = Rough3d { steered, style: FrontStyle::Sharp, ..settings() };
            let outside = outside.then_some(Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true });
            rough_outside(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER, spread, None, outside).unwrap()
        };
        for outside in [false, true] {
            let (new, today) = (go(true, outside, None), go(false, outside, None));
            assert_ne!(new.moves, today.moves, "the switch does something");
            assert_eq!(new, go(true, outside, Some(&on_threads)));
            assert_eq!((says(&new, STEERED_LEVELS_NOTE), says(&new, STEERED_OFF_NOTE)), (0, 0), "{:?}", new.findings);
            assert!(!new.findings.iter().any(|f| matches!(f.kind, FindingKind::Unreached)), "{:?}", new.findings);
            assert!(verify(&part, &stack, None, &new.moves, None, 0.1, Stop::NEVER).is_ok());
            // Every place today's passes come to is within the tool of a new one: no stock is left.
            let at = |got: &solidcraft_cam_toolpath::rough3d::Roughed, z: f64| -> Vec<(Vec2, Vec2)> {
                let flat = |p: [f64; 3]| Vec2::new(p[0], p[1]);
                level_cuts(&got.moves).into_iter().filter(|c| (c.1[2] - z).abs() < 1e-9).map(|(a, b)| (flat(a), flat(b))).collect()
            };
            for z in [12.0, 8.0, 4.0] {
                let (new, today) = (at(&new, z), at(&today, z));
                assert!(!new.is_empty() && !today.is_empty(), "both cut at {z}");
                for (_, p) in today.iter().filter(|c| c.1.x.abs() < 24.0 && c.1.y.abs() < 24.0) {
                    let off = new.iter().map(|&(a, b)| Seg2::Line { a, b }.distance_to(*p)).fold(f64::INFINITY, f64::min);
                    assert!(off < 5.0, "at {z} nothing comes nearer to {p:?} than {off}");
                }
            }
        }
    }
}

/// The new passes clear, name and keep off what today's do. A test with a number set for today's
/// passes has one of its own for the new ones ([`limit`]).
#[test]
fn the_new_passes_do_rest_roughing_as_todays_do() {
    with_the_trial_on(&[
        rest_roughing_cuts_only_where_material_is_left,
        a_ledge_left_between_two_levels_is_cleared_at_the_lower_one,
        a_wall_skin_is_not_cut_again_and_a_real_layer_on_a_wall_still_is,
    ]);
}

#[test]
fn the_new_passes_come_as_near_a_wall_as_todays_do() {
    with_the_trial_on(&[
        every_level_round_a_dome_stays_off_it_and_passes_the_last_check,
        a_level_round_a_dome_is_cut_all_the_way_round_close_to_it,
        a_round_blank_gets_one_last_pass_a_wall_and_none_out_in_the_air,
        a_drawn_region_holds_the_tool_s_center,
    ]);
}

/// A face mill at three quarters of its width: held to that load, a level came out as many short
/// passes with ways back three times as long as the laps'.
#[test]
fn at_a_load_near_the_whole_tool_the_new_passes_go_no_longer_way_than_todays() {
    let i = 0.25 * 25.4;
    let body = ok(solidcraft_kernel::box_solid(Vec3::new(-4.0 * i, -2.0 * i, 0.0), Vec3::new(4.0 * i, 2.0 * i, i)));
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let tool = flat_tool(2.0 * i);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let stock = RoundCornered { half: [6.8 * i, 4.8 * i], corner: 0.1, top: i, cell: 0.2 };
    let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
    let fed = |steered: bool| {
        let s = Rough3d {
            top: i,
            bottom: 0.0,
            stepdown: i,
            ae: 1.5 * i,
            tolerance: 0.016 * i,
            retract_height: 1.2 * i,
            clearance_height: 1.5 * i,
            style: FrontStyle::Sharp,
            steered,
            ..settings()
        };
        let area = [sides(7.9 * i, 5.9 * i)];
        let got = rough_outside(&K, &part, &stack, cutter, &area, &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside)).unwrap();
        let fed = |w: &[solidcraft_cam_model::Move]| {
            if matches!(w[1].kind, MoveKind::Rapid) { 0.0 } else { (w[1].to[0] - w[0].to[0]).hypot(w[1].to[1] - w[0].to[1]) }
        };
        got.moves.windows(2).map(fed).sum::<f64>()
    };
    let (new, laps) = (fed(true), fed(false));
    assert!(laps > 60.0 * i && new < 1.1 * laps, "{:.0} in at a feed, {:.0} today", new / i, laps / i);
}

#[test]
fn the_new_passes_come_down_over_a_bore_or_say_so_as_todays_do() {
    with_the_trial_on(&[
        with_no_ramp_the_tool_comes_down_over_a_bore_or_says_it_goes_into_stock,
        an_area_the_part_closes_off_is_gone_straight_into_and_the_open_one_beside_it_is_not,
    ]);
}

#[test]
fn the_new_passes_go_round_a_blank_as_todays_do() {
    with_the_trial_on(&[between_the_passes_along_a_side_of_a_round_blank_the_tool_stays_down]);
}

#[test]
fn the_new_passes_name_what_they_have_no_room_for_as_todays_do() {
    with_the_trial_on(&[
        stock_left_where_there_is_no_room_to_get_in_is_said_by_how_far_it_stands,
        levels_that_could_not_be_cleared_say_how_much_is_left,
        a_pocket_left_uncut_is_not_a_way_down_for_the_levels_above,
        a_block_over_an_open_hole_is_faced_from_one_side,
    ]);
}

#[test]
fn the_new_passes_clear_the_floor_by_a_corner_radius_as_todays_do() {
    with_the_trial_on(&[the_rounds_closing_in_on_a_middle_stop_when_nothing_is_left]);
}

#[test]
fn the_new_passes_keep_the_holder_and_the_shank_off_as_todays_do() {
    with_the_trial_on(&[
        the_holder_stays_off_stock_still_standing_and_what_it_leaves_is_said,
        a_low_hop_goes_over_a_fixture_the_passes_are_not_kept_off,
    ]);
}

/// What the new passes don't do is cut as before the switch, with one line said.
#[test]
fn both_ways_is_cut_by_todays_passes_and_said_once() {
    let part = boss_on_plate(14.0);
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let both = Feeds { both_ways: true, ..feeds() };
    let go = |steered: bool| {
        let s = Rough3d { steered, ..settings() };
        rough(&K, &part, &stack, cutter, &[square(30.0)], &s, &both, None, Stop::NEVER).unwrap()
    };
    let (on, off) = (go(true), go(false));
    assert_eq!(on.moves, off.moves);
    assert_eq!((says(&on, STEERED_OFF_NOTE), says(&off, STEERED_OFF_NOTE)), (1, 0));
}

/// Stop is heard inside a level the new passes are on.
#[test]
fn a_stop_is_heard_while_the_new_passes_are_worked_out() {
    let part = boss_on_plate(14.0);
    let tool = flat_tool(4.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let s = Rough3d { steered: true, ae: 0.2, stepdown: 12.0, ..settings() };
    let stop = AtomicBool::new(false);
    std::thread::scope(|t| {
        let worker = t.spawn(|| rough(&K, &part, &stack, cutter, &[square(38.0)], &s, &feeds(), None, Stop::on(&stop)));
        std::thread::sleep(std::time::Duration::from_millis(300));
        let asked = std::time::Instant::now();
        stop.store(true, Ordering::Relaxed);
        let got = worker.join().unwrap();
        assert!(matches!(got, Err(Rough3dError::Toolpath(ToolpathError::Cancelled)) | Err(Rough3dError::Surface(_))), "it ended before the stop");
        assert!(asked.elapsed().as_secs_f64() < 1.0, "{:?}", asked.elapsed());
    });
}

/// A round post up to height 10, `foot` wide on its radius at the bottom and `top` at the top, on a plate.
fn taper(foot: f64, top: f64) -> solidcraft_cam_surface::facets::Facets {
    let n = 180;
    let ring = |r: f64, z: f64, k: usize| {
        let (s, c) = (std::f64::consts::TAU * (k % n) as f64 / n as f64).det_sin_cos();
        [r * c, r * s, z]
    };
    let mut tris = Vec::new();
    for k in 0..n {
        let (a, b, c, d) = (ring(foot, 0.0, k), ring(foot, 0.0, k + 1), ring(top, 10.0, k), ring(top, 10.0, k + 1));
        let (e, f) = (ring(60.0, 0.0, k), ring(60.0, 0.0, k + 1));
        tris.extend([[a, b, d], [a, d, c], [[0.0, 0.0, 10.0], c, d], [e, f, b], [e, b, a]].map(|t| (t, 0usize)));
    }
    solidcraft_cam_surface::facets::Facets::new(tris, 0.01).unwrap()
}

/// Every step up a slope is cut, a steep one too, where a step takes no more off the wall than the
/// outlines of two levels of an upright wall may differ; an upright wall is still left alone.
#[test]
fn every_step_up_a_steep_slope_is_cut_and_none_up_a_wall() {
    let i = 25.4;
    let tool = flat_tool(0.75 * i);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let ring = |degrees: f64| {
        let run = 10.0 / degrees.to_radians().det_tan();
        let part = taper(8.0 + run, 8.0);
        let fine = Some(0.025 * i);
        let s = Rough3d { top: 10.0, bottom: 1.0, stepdown: 4.5, fine_stepdown: fine, tolerance: 0.004 * i, ramp_angle: None, ..settings() };
        let got = rough(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), None, Stop::NEVER).unwrap();
        // How near the middle the tool came at each height.
        let mut at: std::collections::BTreeMap<i64, f64> = std::collections::BTreeMap::new();
        for (p, q) in level_cuts(&got.moves) {
            let e = at.entry((q[2] * 1000.0).round() as i64).or_insert(f64::INFINITY);
            *e = e.min(p[0].hypot(p[1])).min(q[0].hypot(q[1]));
        }
        // The most stock left on the wall, sideways.
        let mut left = 0.0_f64;
        for k in 100..990 {
            let z = f64::from(k) * 0.01;
            let near = at.iter().filter(|(h, _)| **h as f64 * 0.001 <= z).map(|(_, r)| *r).fold(f64::INFINITY, f64::min);
            left = left.max(near - cutter.radius - (8.0 + run * (1.0 - z / 10.0)));
        }
        (at.len(), left / i)
    };
    for degrees in [45.0, 60.0, 70.0] {
        let (heights, left) = ring(degrees);
        assert_eq!(heights, 16, "at {degrees} degrees");
        // One step's own width, and what the outlines stand off the part.
        let step = 0.025 / degrees.to_radians().det_tan();
        assert!(left < step + 0.022, "{left:.4} in left at {degrees} degrees, {step:.4} in a step");
    }
    assert_eq!(ring(90.0).0, 2, "an upright wall needs the two levels alone");
}

/// With no ramp set the tool goes straight down: over a bore it fits in where there is one in the
/// pocket, and where there is none it says so in red, once. It said nothing, and stood partly on the
/// ledge beside the bore (2026-12-26).
#[test]
fn with_no_ramp_the_tool_comes_down_over_a_bore_or_says_it_goes_into_stock() {
    struct Bored(Option<f64>);
    impl Remaining for Bored {
        fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            let holes = self.0.map(|r| Loop2::circle(Vec2::new(17.0, -6.0), r).reversed()).into_iter().collect();
            Ok(if low < 16.0 { vec![Region2 { holes, ..square(45.0) }] } else { Vec::new() })
        }
        fn top(&self) -> Option<f64> {
            Some(16.0)
        }
    }
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-45.0, -45.0, -5.0), Vec3::new(45.0, 45.0, 16.0)));
    let pocket = ok(solidcraft_kernel::box_solid(Vec3::new(-29.0, -17.0, 7.0), Vec3::new(29.0, 17.0, 20.0)));
    let body = ok(solidcraft_kernel::boolean(&block, &pocket, solidcraft_kernel::BoolOp::Cut)).expect("a body");
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    for (bore, ramp, into) in
        [(Some(5.2), None, false), (Some(7.0), None, false), (Some(3.0), None, true), (None, None, true), (None, Some(0.05), false)]
    {
        for beside in [true, false] {
            let stock = Bored(bore);
            let s = Rough3d { top: 16.0, bottom: 7.0, stepdown: 4.5, ae: 1.5, ramp_angle: ramp, ..settings() };
            let outside = beside.then_some(Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true });
            let got =
                rough_outside(&K, &part, &stack, cutter, &[square(40.0)], &s, &feeds(), Some(&stock), Stop::NEVER, None, None, outside).unwrap();
            let said: Vec<_> = got
                .findings
                .iter()
                .filter_map(|f| match f.kind {
                    FindingKind::StraightIntoStock { depth, no_ramp } => Some((depth, no_ramp)),
                    _ => None,
                })
                .collect();
            assert_eq!(said.len(), usize::from(into), "bore {bore:?}, ramp {ramp:?}, from outside {beside}: {:?}", got.findings);
            assert!(said.iter().all(|(depth, no_ramp)| *no_ramp && (4.0..5.0).contains(depth)), "{said:?}");
            assert!(!level_cuts(&got.moves).is_empty());
        }
    }
}

/// A pocket closed off from the open side by its walls is an area of its own: with no ramp set the tool
/// goes straight into it, said once, whichever is cut first, while the outside is come into clear of the stock.
#[test]
fn an_area_the_part_closes_off_is_gone_straight_into_and_the_open_one_beside_it_is_not() {
    let block = ok(solidcraft_kernel::box_solid(Vec3::new(-24.0, -24.0, -5.0), Vec3::new(24.0, 24.0, 16.0)));
    let pocket = ok(solidcraft_kernel::box_solid(Vec3::new(-16.0, -16.0, 6.0), Vec3::new(16.0, 16.0, 20.0)));
    let body = ok(solidcraft_kernel::boolean(&block, &pocket, solidcraft_kernel::BoolOp::Cut)).expect("a body");
    let part = Part3d::read(&[body.record()], &Frame::IDENTITY).unwrap();
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let stock = BoxStock { half: 45.0, top: 16.0 };
    for stepdown in [9.0, 4.5] {
        let s = Rough3d { top: 16.0, bottom: 7.0, stepdown, ae: 1.5, ramp_angle: None, ..settings() };
        let outside = Some(Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true });
        let got = rough_outside(&K, &part, &stack, cutter, &[square(52.0)], &s, &feeds(), None, Stop::NEVER, None, None, outside).unwrap();
        let said: Vec<_> =
            got.findings.iter().filter(|f| matches!(f.kind, FindingKind::StraightIntoStock { no_ramp: true, .. })).map(|f| f.at).collect();
        assert_eq!(said.len(), 1, "stepdown {stepdown}: {:?}", got.findings);
        assert!(said.iter().all(|at| at[0].abs().max(at[1].abs()) < 16.0), "{said:?}");
        let cuts = level_cuts(&got.moves);
        assert!(cuts.iter().any(|(p, _)| p[0].abs().max(p[1].abs()) > 24.0), "the outside is cut too");
    }
}

/// A floor cut before all round the part at `floor`, and stock still standing 2 off the boss on it.
struct OnFloor {
    floor: f64,
}

impl Remaining for OnFloor {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(vec![square(if low <= self.floor { 40.0 } else { 12.0 })])
    }
    fn top(&self) -> Option<f64> {
        Some(16.0)
    }
    fn floor_skin(&self) -> f64 {
        0.05
    }
}

/// A level at the very height of a floor cut before comes down onto that floor beside the stock: the
/// floor itself was taken for stock in the way, no way in was found, and the stock stayed.
#[test]
fn a_level_at_the_height_of_a_floor_cut_before_finds_its_way_in() {
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let part = boss_on_plate(16.0);
    let s = Rough3d { ramp_angle: None, ..settings() };
    let cut = |floor: f64| {
        let stock = OnFloor { floor };
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
        let got =
            rough_outside(&K, &part, &stack, cutter, &[square(18.0)], &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside)).unwrap();
        length(&cuts_at(&got.moves, 4.0))
    };
    let (under, at) = (cut(3.0), cut(4.0));
    assert!(under > 80.0 && (at - under).abs() < 0.05 * under, "{at:.0} at the floor, {under:.0} over it");
}

/// Posts on a plate: the tool goes back to the next pass round them many times. With "lift when
/// quicker" the long ways back are lifts, the same is cut, it takes less time, and no rapid comes
/// down into what stands; down at depth nothing changes.
#[test]
fn ways_back_round_posts_are_lifted_over_where_that_is_quicker() {
    use solidcraft_cam_model::BetweenPasses;
    struct Whole;
    impl Remaining for Whole {
        fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
            Ok(if low < 16.0 { vec![square(28.0)] } else { Vec::new() })
        }
        fn top(&self) -> Option<f64> {
            Some(16.0)
        }
    }
    let b = |lo: [f64; 3], hi: [f64; 3]| ok(solidcraft_kernel::box_solid(Vec3::new(lo[0], lo[1], lo[2]), Vec3::new(hi[0], hi[1], hi[2])));
    let mut bodies = vec![b([-28.0, -28.0, -5.0], [28.0, 28.0, 4.0])];
    for (x, y) in [(-12.0, -14.0), (13.0, -12.0), (-14.0, 11.0), (11.0, 14.0)] {
        bodies.push(b([x - 4.0, y - 4.0, 0.0], [x + 4.0, y + 4.0, 16.0]));
    }
    let part = Part3d::read(&bodies.iter().map(solidcraft_kernel::Body::record).collect::<Vec<_>>(), &Frame::IDENTITY).unwrap();
    let tool = flat_tool(6.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let made = |between: BetweenPasses| {
        let s = Rough3d { ae: 1.2, stepdown: 6.0, bottom: 4.1, between, ..settings() };
        let outside = Outside { stock: &Whole, standing: None, fixtures: None, past_boundary: true };
        rough_outside(&K, &part, &stack, cutter, &[square(33.0)], &s, &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap()
    };
    // How far (mm) it feeds in cuts, in links and straight down, the minutes, and the lifts.
    let told = |moves: &[solidcraft_cam_model::Move]| {
        let (mut cut, mut link, mut down, mut minutes, mut ups) = (0.0, 0.0, 0.0, 0.0, 0);
        for w in moves.windows(2) {
            if w[1].kind.is_marker() || w[0].kind.is_marker() {
                continue;
            }
            let (a, b) = (w[0].to, w[1].to);
            let len = (b[0] - a[0]).det_hypot(b[1] - a[1]).det_hypot(b[2] - a[2]);
            if w[1].kind == MoveKind::Rapid {
                minutes += solidcraft_cam_surface::hop::move_time(len, solidcraft_cam_surface::hop::LIFT_RAPID);
                ups += usize::from(b[2] > a[2]);
                continue;
            }
            minutes += len / w[1].feed;
            if b[2] < a[2] && a[0] == b[0] && a[1] == b[1] {
                down += len;
            } else if w[1].role == MoveRole::Link {
                link += len;
            } else {
                cut += len;
            }
        }
        (cut, link, down, minutes, ups)
    };
    let (stay, quick) = (made(BetweenPasses::StayDown), made(BetweenPasses::Quicker));
    let (a, z) = (told(&stay.moves), told(&quick.moves));
    assert!((a.0 - z.0).abs() < 1e-6 * a.0, "the same is cut: {a:?} {z:?}");
    assert!(z.4 > a.4 && z.1 < a.1 && z.3 < a.3, "{a:?} {z:?}");
    verify(&part, &stack, None, &quick.moves, None, 0.1, Stop::NEVER).unwrap();
}

/// A block 60 by 40 by 20 with a pocket 36 by 16 in it, its floor sloping up from 6 at one end to 8 at the
/// other.
fn sloping_pocket() -> solidcraft_cam_surface::facets::Facets {
    let (out, top) = ([[-30.0, -20.0], [30.0, -20.0], [30.0, 20.0], [-30.0, 20.0]], 20.0);
    let inner = [[-18.0, -8.0, 6.0], [18.0, -8.0, 8.0], [18.0, 8.0, 8.0], [-18.0, 8.0, 6.0]];
    let mut tris = vec![[inner[0], inner[1], inner[2]], [inner[0], inner[2], inner[3]]];
    for k in 0..4 {
        let (a, b, p, q) = (out[k], out[(k + 1) % 4], inner[k], inner[(k + 1) % 4]);
        let at = |p: [f64; 2], z: f64| [p[0], p[1], z];
        let up = |p: [f64; 3]| [p[0], p[1], top];
        tris.extend([[at(a, 0.0), at(b, 0.0), at(b, top)], [at(a, 0.0), at(b, top), at(a, top)]]);
        tris.extend([[at(a, top), at(b, top), up(q)], [at(a, top), up(q), up(p)], [up(p), up(q), q], [up(p), q, p]]);
    }
    tris.extend([[0, 2, 1], [0, 3, 2]].map(|t| t.map(|k: usize| [out[k][0], out[k][1], 0.0])));
    solidcraft_cam_surface::facets::Facets::new(tris.into_iter().map(|t| (t, 0usize)).collect::<Vec<_>>(), 0.01).unwrap()
}

/// The lowest full level has no room over a pocket's sloping floor: the finer steps are cut all the
/// same, down to where the tool still has room, with rest roughing and without, and where the levels
/// go on beside the part and where they don't.
#[test]
fn finer_steps_go_on_down_to_a_floor_the_next_level_has_no_room_at() {
    let part = sloping_pocket();
    let tool = flat_tool(6.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let s = Rough3d { top: 20.0, bottom: 5.0, stepdown: 5.0, fine_stepdown: Some(0.5), retract_height: 24.0, clearance_height: 28.0, ..settings() };
    for wide in [0.0, 6.0] {
        let stock = RoundCornered { half: [30.0 + wide, 20.0 + wide], corner: 0.1, top: 20.0, cell: 0.2 };
        for rest in [false, true] {
            let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
            let area = [if wide > 0.0 { sides(41.0, 31.0) } else { sides(30.0, 20.0) }];
            let left = rest.then_some(&stock as &dyn Remaining);
            let got = rough_outside(&K, &part, &stack, cutter, &area, &s, &feeds(), left, Stop::NEVER, None, None, Some(outside)).unwrap();
            let low =
                level_cuts(&got.moves).iter().filter(|(p, _)| p[0].abs() < 18.0 && p[1].abs() < 8.0).map(|(_, q)| q[2]).fold(f64::INFINITY, f64::min);
            // The floor under the tool at the low end is 6 to 6.33 high.
            assert!(low < 7.1, "{wide} beside the part, rest {rest}: the pocket is cut down to {low}");
        }
    }
}

/// The block of [`sloping_pocket`] after a bigger tool took everything down to 10, the pocket too; as a
/// stock reader does, its floors show up to a skin over where they are.
struct RoughedToTen;

impl Remaining for RoughedToTen {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        let block = sides(30.0, 20.0);
        Ok(if low < 10.0 + self.floor_skin() {
            vec![block]
        } else if low < 20.0 {
            // A hole runs the other way round.
            vec![Region2 { outer: block.outer, holes: vec![sides(-18.0, 8.0).outer] }]
        } else {
            Vec::new()
        })
    }
    fn top(&self) -> Option<f64> {
        Some(20.0)
    }
    fn floor_skin(&self) -> f64 {
        0.1
    }
    fn wall_skin(&self) -> f64 {
        0.1
    }
}

/// The same floor met by a smaller second tool: the level above it has nothing left to cut and the one
/// under it no room. The finer steps are cut, coming down from just over the first tool's floor; with
/// none, what is left is said.
#[test]
fn a_pocket_floor_an_earlier_tool_stopped_over_is_cut_or_said() {
    let part = sloping_pocket();
    let tool = flat_tool(6.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let stock = RoughedToTen;
    for area in [sides(30.0, 20.0), sides(41.0, 31.0)] {
        for fine_stepdown in [Some(0.5), None] {
            let s = Rough3d { top: 20.0, bottom: 5.0, stepdown: 5.0, fine_stepdown, retract_height: 24.0, clearance_height: 28.0, ..settings() };
            let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
            let got = rough_outside(&K, &part, &stack, cutter, &[area.clone()], &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside))
                .unwrap();
            let inside = |p: &[f64; 3]| p[0].abs() < 18.0 && p[1].abs() < 8.0;
            let low = level_cuts(&got.moves).iter().filter(|(p, _)| inside(p)).map(|(_, q)| q[2]).fold(f64::INFINITY, f64::min);
            let said = got.findings.iter().find_map(|f| match &f.kind {
                FindingKind::Note { text, lengths, .. } if text == solidcraft_cam_toolpath::rough3d::POCKET_FLOOR_LEFT_NOTE => Some(lengths.clone()),
                _ => None,
            });
            if fine_stepdown.is_some() {
                assert!(low < 7.1, "the pocket is cut down to {low}: {:?}", got.findings);
                assert_eq!(said, None);
                // The way down comes to just over the first tool's floor before it goes into stock.
                assert!(got.moves.iter().any(|m| inside(&m.to) && m.to[2] > 10.1 && m.to[2] < 10.3), "it comes down from elsewhere");
            } else {
                let left = said.expect("nothing is said");
                assert!(left[0] > 3.2 && left[0] < 3.7 && left[1] == 10.0, "{left:?}");
            }
        }
    }
}

/// With no fine stepdown that floor is left, and it is said by how much; with one it isn't said.
#[test]
fn a_pocket_floor_left_under_the_last_level_with_room_is_said() {
    let part = sloping_pocket();
    let tool = flat_tool(6.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let said = |fine_stepdown: Option<f64>, bottom: f64, area: Region2| {
        let s = Rough3d { top: 20.0, bottom, stepdown: 5.0, fine_stepdown, retract_height: 24.0, clearance_height: 28.0, ..settings() };
        let got = rough(&K, &part, &stack, cutter, &[area], &s, &feeds(), None, Stop::NEVER).unwrap();
        got.findings.into_iter().find_map(|f| match f.kind {
            FindingKind::Note { text, lengths, .. } if text == solidcraft_cam_toolpath::rough3d::POCKET_FLOOR_LEFT_NOTE => Some(lengths),
            _ => None,
        })
    };
    for area in [sides(30.0, 20.0), sides(41.0, 31.0)] {
        let left = said(None, 5.0, area.clone()).expect("nothing is said");
        assert!(left[0] > 3.2 && left[0] < 3.7 && left[1] == 10.0, "{left:?}");
        assert_eq!(said(Some(0.5), 5.0, area.clone()), None);
        // A bottom height over the floor asks for no more.
        assert_eq!(said(None, 10.0, area), None);
    }
}

/// Round bar stock, its outline one arc.
struct Bar {
    radius: f64,
    top: f64,
}

impl Remaining for Bar {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        let round = Seg2::Arc { center: Vec2::new(0.0, 0.0), radius: self.radius, start: 0.0, sweep: std::f64::consts::TAU };
        Ok(if low < self.top { vec![Region2 { outer: Loop2 { segs: vec![round] }, holes: Vec::new() }] } else { Vec::new() })
    }
    fn top(&self) -> Option<f64> {
        Some(self.top)
    }
}

/// A boss with a bore in it, turned out of bar stock with less round it than the load: one lap a level. The
/// bore was cut too, though the boundary's inner loop keeps the tool out of it, the lap went in little
/// circles, and then half way round again for a hundredth of a mm or so of wall.
#[test]
fn a_boss_in_a_little_more_bar_takes_one_lap_a_level() {
    use std::f64::consts::TAU;
    let (boss, bar, n) = (142.0, Bar { radius: 161.3, top: 20.0 }, 120_u32);
    let at = |r: f64, k: u32, z: f64| {
        let (y, x) = (TAU * f64::from(k % n) / f64::from(n)).det_sin_cos();
        [r * x, r * y, z]
    };
    let mut facets: Vec<([[f64; 3]; 3], usize)> = Vec::new();
    for k in 0..n {
        let mut four = |a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]| facets.extend([([a, b, c], 0), ([a, c, d], 0)]);
        four(at(boss, k, 0.0), at(boss, k + 1, 0.0), at(boss, k + 1, 20.0), at(boss, k, 20.0));
        four(at(100.0, k, 20.0), at(boss, k, 20.0), at(boss, k + 1, 20.0), at(100.0, k + 1, 20.0));
        four(at(100.0, k + 1, 0.0), at(100.0, k, 0.0), at(100.0, k, 20.0), at(100.0, k + 1, 20.0));
        four(at(1.0, k, 0.0), at(230.0, k, 0.0), at(230.0, k + 1, 0.0), at(1.0, k + 1, 0.0));
    }
    let part = solidcraft_cam_surface::facets::Facets::new(facets, 0.01).unwrap();
    let tool = flat_tool(50.8);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let round = |r: f64| (0..180).map(|k| (TAU * f64::from(k) / 180.0).det_sin_cos()).map(|(y, x)| [r * x, r * y]).collect::<Vec<_>>();
    let ring = solidcraft_cam_toolpath::remaining::nested_loops(&[round(248.0), round(boss + 24.1)]);
    let s = Rough3d {
        top: 20.0,
        bottom: 18.75,
        stepdown: 1.25,
        ae: 38.1,
        style: FrontStyle::Sharp,
        retract_height: 30.0,
        clearance_height: 35.0,
        ..settings()
    };
    let outside = Outside { stock: &bar, standing: None, fixtures: None, past_boundary: false };
    let got = rough_outside(&K, &part, &stack, cutter, &ring, &s, &feeds(), Some(&bar), Stop::NEVER, None, None, Some(outside)).unwrap();
    let (mut went, mut last) = (0.0, None::<[f64; 3]>);
    for m in &got.moves {
        if let Some(a) = last
            && m.kind != MoveKind::Rapid
            && !m.kind.is_marker()
            && m.to[2] < 18.8
        {
            assert!(m.to[0].det_hypot(m.to[1]) > boss + 24.0, "it goes into the bore at {:?}", m.to);
            went += (m.to[0] - a[0]).det_hypot(m.to[1] - a[1]);
        }
        last = Some(m.to);
    }
    let lap = TAU * (boss + 25.4);
    assert!(went > lap && went < 1.1 * lap, "{went:.0} mm, one lap is {lap:.0}");
    verify(&part, &stack, None, &got.moves, None, 0.1, Stop::NEVER).unwrap();
}

/// A loop drawn inside another is a place to stay out of, whichever way round either runs; one inside that
/// is an area again, and one beside them stands alone.
#[test]
fn a_loop_inside_another_is_kept_out_of() {
    let sq = |c: f64, h: f64| vec![[c - h, -h], [c + h, -h], [c + h, h], [c - h, h]];
    for turned in 0..16 {
        let mut loops = [sq(0.0, 5.0), sq(0.0, 30.0), sq(50.0, 8.0), sq(0.0, 10.0)];
        for (k, l) in loops.iter_mut().enumerate() {
            if turned >> k & 1 == 1 {
                l.reverse();
            }
        }
        let got = solidcraft_cam_toolpath::remaining::nested_loops(&loops);
        let mut holes: Vec<usize> = got.iter().map(|r| r.holes.len()).collect();
        holes.sort_unstable();
        assert_eq!(holes, [0, 0, 1], "{turned}");
        let area = |l: &Loop2| 0.5 * l.segs.iter().map(|s| s.start().x * s.end().y - s.end().x * s.start().y).sum::<f64>();
        let all: f64 = got.iter().flat_map(Region2::loops).map(area).sum();
        assert!((all - (3600.0 - 400.0 + 100.0 + 256.0)).abs() < 1e-9, "{turned}: {all}");
    }
}

/// Two loops along the same edge: the space between them, whichever way round they run, and hairs apart
/// along it as two readings of one edge are.
#[test]
fn loops_that_share_an_edge_leave_the_space_between_them() {
    use solidcraft_cam_toolpath::remaining::{between_loops, loops_share_an_edge};
    let sq = |x0: f64, y0: f64, x1: f64, y1: f64| vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    let back = |mut l: Vec<[f64; 2]>| {
        l.reverse();
        l
    };
    let pocket = sq(0.0, 0.0, 40.0, 20.0);
    let cases = [
        ("an island against one wall", sq(10.0, 0.0, 20.0, 8.0), 720.0, 1),
        ("an island against one wall, a hair in", sq(10.0, 3e-8, 20.0, 8.0), 720.0, 1),
        ("an island against one wall, a hair out", sq(10.0, -3e-8, 20.0, 8.0), 720.0, 1),
        ("an island across it", sq(10.0, 0.0, 20.0, 20.0), 600.0, 2),
        ("an island in a corner", sq(0.0, 0.0, 10.0, 10.0), 700.0, 1),
        ("one beside it", sq(40.0, 0.0, 50.0, 20.0), 1000.0, 1),
    ];
    for (what, island, area, pieces) in cases {
        for island in [island.clone(), back(island)] {
            let loops = [pocket.clone(), island];
            assert!(loops_share_an_edge(&loops, 1e-4), "{what}");
            let got = between_loops(&K, &loops).unwrap();
            let of = |l: &Loop2| 0.5 * l.segs.iter().map(|s| s.start().x * s.end().y - s.end().x * s.start().y).sum::<f64>().abs();
            let is: f64 = got.iter().map(|r| of(&r.outer) - r.holes.iter().map(of).sum::<f64>()).sum();
            assert!((is - area).abs() < 1e-3 && got.len() == pieces, "{what}: {is} in {} pieces", got.len());
        }
    }
    assert!(!loops_share_an_edge(&[pocket, sq(10.0, 5.0, 20.0, 15.0)], 1e-4));
}

/// [`Jaws`] with a clearance of its own.
struct KeptOff(Jaws, solidcraft_cam_model::FixtureAvoid);

impl solidcraft_cam_toolpath::fixtures::Fixtures for KeptOff {
    fn section(&self, low: f64, high: f64, tol: f64) -> Result<Vec<(String, Region2)>, String> {
        self.0.section(low, high, tol)
    }
    fn top(&self) -> Option<f64> {
        self.0.top()
    }
    fn unchecked(&self) -> Vec<(String, String)> {
        Vec::new()
    }
    fn names(&self) -> Vec<String> {
        self.0.names()
    }
    fn avoid(&self) -> solidcraft_cam_model::FixtureAvoid {
        self.1
    }
}

/// George, 2026-12-29: separate Wall and Floor clearances. A cut less than Floor over a jaw is held
/// Wall off its side; one that much over it runs across it. In 3D Adaptive, and in a finishing pass
/// kept clear after it is made (Parallel and the like).
#[test]
fn wall_and_floor_clearances_are_kept_apart_in_3d() {
    use solidcraft_cam_model::{FixtureAvoid, Move, MoveRole};
    let low_jaws = || Jaws(vec![([-45.0, -40.0, -20.0], [45.0, -18.0, 7.0]), ([-45.0, 18.0, -20.0], [45.0, 40.0, 7.0])]);
    let tool = flat_tool(10.0);
    // How near the tool's center comes to a jaw at height `z`, seen from above; negative over it.
    let nearest = |moves: &[Move], z: f64| {
        let mut at = moves[0].to;
        let mut near = f64::INFINITY;
        for m in moves {
            if m.role == MoveRole::Cut {
                near = samples(at, m, 0.25).into_iter().filter(|p| (p[2] - z).abs() < 0.05).map(|p| 18.0 - p[1].abs()).fold(near, f64::min);
            }
            at = m.to;
        }
        near
    };
    let part = boss_on_plate(10.0);
    let stock = BoxStock { half: 25.0, top: 16.0 };
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    for (radial, axial) in [(0.5, 5.0), (5.0, 0.5)] {
        let fixtures = KeptOff(low_jaws(), FixtureAvoid { radial, axial });
        let outside = Outside { stock: &stock, standing: None, fixtures: Some(&fixtures), past_boundary: true };
        let got =
            rough_outside(&K, &part, &stack, cutter, &[square(30.0)], &settings(), &feeds(), None, Stop::NEVER, None, None, Some(outside)).unwrap();
        // The level at 8 is 1 over the jaws, the one at 4 is 3 under their tops.
        let (over, beside) = (nearest(&got.moves, 8.0), nearest(&got.moves, 4.0));
        assert!(beside >= 5.0 + radial - 0.02 && beside < 5.0 + radial + 2.0, "wall {radial}, floor {axial}: {beside} beside");
        assert_eq!(over >= 5.0 + radial - 0.02, axial > 1.0, "wall {radial}, floor {axial}: {over} at 1 over the jaws");

        let pass = |z: f64| {
            let moves = vec![
                Move::rapid([0.0, 0.0, 20.0]),
                Move::linear([0.0, 0.0, z], 300.0, MoveRole::Plunge),
                Move::linear([0.0, 30.0, z], 1000.0, MoveRole::Cut),
            ];
            let made = solidcraft_cam_toolpath::keep_clear::keep_moves_clear(&K, &fixtures, &tool, moves, 15.0, 2.0, 300.0, KeepStop::NEVER);
            nearest(&made.unwrap().0, z)
        };
        assert!((pass(4.0) - (5.0 + radial)).abs() < 0.3, "wall {radial}, floor {axial}: {}", pass(4.0));
        let over = pass(8.0);
        assert!(if axial > 1.0 { (over - (5.0 + radial)).abs() < 0.3 } else { (over + 12.0).abs() < 1e-6 }, "wall {radial}, floor {axial}: {over}");
    }
}

/// A tall blank already cut in part above 24: one side of it gone (0), or roughed inside (1), so that
/// the levels up there don't need a lane, or cut nothing.
struct Shelf(u8);
impl Remaining for Shelf {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        let rect = |a: [f64; 2], b: [f64; 2]| {
            let c = [[a[0], a[1]], [b[0], a[1]], [b[0], b[1]], [a[0], b[1]]].map(|p| Vec2::new(p[0], p[1]));
            Loop2 { segs: (0..4).map(|k| Seg2::Line { a: c[k], b: c[(k + 1) % 4] }).collect() }
        };
        if low >= 40.0 - 1e-9 {
            return Ok(Vec::new());
        }
        let outer = match self.0 {
            // One side already cut away above 24.
            0 if low >= 24.0 - 1e-9 => rect([-45.0, -45.0], [24.0, 45.0]),
            _ => rect([-45.0, -45.0], [45.0, 45.0]),
        };
        // The inside roughed down to 24 before, the outside stands.
        let holes = if self.0 == 1 && low >= 24.0 - 1e-9 { vec![rect([-34.0, -34.0], [34.0, 34.0]).reversed()] } else { Vec::new() };
        Ok(vec![Region2 { outer, holes }])
    }
    fn top(&self) -> Option<f64> {
        Some(40.0)
    }
}

/// A level takes a lane only where the levels above left no more than its own step over it: with a side
/// already cut away it comes in there, and roughed out inside a wall still standing it ramps as before.
#[test]
fn a_lane_is_no_deeper_than_a_step() {
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    for kind in [0u8, 1] {
        for steered in [false, true] {
            let stock = Shelf(kind);
            let s = Rough3d { steered, top: 40.0, retract_height: 45.0, clearance_height: 50.0, ramp_angle: Some(3f64.to_radians()), ..settings() };
            let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
            let got = rough_outside(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), Some(&stock), Stop::NEVER, None, None, Some(outside))
                .unwrap();
            // The lowest pass over each place past the boundary, in the order cut.
            let mut seen: std::collections::BTreeMap<(i64, i64), f64> = Default::default();
            let mut worst = (0.0, [0.0; 3]);
            let mut from: Option<[f64; 3]> = None;
            for m in &got.moves {
                if let Some(a) = from
                    && matches!(m.kind, MoveKind::Linear | MoveKind::Arc { .. })
                    && (a[2] - m.to[2]).abs() < 1e-6
                {
                    let p = m.to;
                    // The place itself, under the tool's middle.
                    if p[0].abs().max(p[1].abs()) > 36.0 && p[0].abs().max(p[1].abs()) < 44.0 {
                        let top =
                            if stock.section(24.0, 40.0, 0.1).unwrap().iter().any(|g| g.outer.contains(Vec2::new(p[0], p[1]))) { 40.0 } else { 24.0 };
                        let near =
                            seen.iter().filter(|(k, _)| ((k.0 as f64 - p[0]).hypot(k.1 as f64 - p[1])) < 5.0).map(|(_, z)| *z).fold(top, f64::min);
                        if near - p[2] > worst.0 {
                            worst = (near - p[2], p);
                        }
                        let e = seen.entry((p[0].round() as i64, p[1].round() as i64)).or_insert(p[2]);
                        *e = e.min(p[2]);
                    }
                }
                from = Some(m.to);
            }
            assert!(worst.0 <= s.stepdown + 0.05, "{} deep past the boundary at {:?}, stock {kind}, new passes {steered}", worst.0, worst.1);
            let lanes: Vec<_> =
                got.findings.iter().filter(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text == LANE_NOTE)).map(|f| f.at).collect();
            let ramps = descents(&got.moves).iter().filter(|(p, q)| p[2] - q[2] > 0.01 && (p[0] - q[0]).hypot(p[1] - q[1]) > 1e-6).count();
            println!("stock {kind}, new passes {steered}: lanes {lanes:?}, {ramps} ramps, deepest {}", worst.0);
            if kind == 0 {
                assert!(ramps == 0 && !lanes.is_empty() && lanes.iter().all(|p| p[0] > 29.0), "{lanes:?}, {ramps} ramps");
            } else {
                assert!(ramps > 0 && lanes.is_empty(), "{lanes:?}, {ramps} ramps");
            }
        }
    }
}

/// With its top set over the stock, the first ramp starts just over the stock and not up there; what it
/// cuts is the same, and with the top at the stock nothing changes.
#[test]
fn the_first_ramp_starts_at_the_stock_whatever_the_top() {
    let part = dome_on_plate();
    let tool = flat_tool(10.0);
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let stock = BoxStock { half: 45.0, top: 16.0 };
    for (left, steered) in [(None, false), (Some(&stock as &dyn Remaining), false), (Some(&stock as &dyn Remaining), true)] {
        let run = |top: f64| {
            let s = Rough3d { steered, top, retract_height: 35.0, clearance_height: 40.0, ramp_angle: Some(3f64.to_radians()), ..settings() };
            // A boundary somebody drew inside the stock: the only way down is a ramp.
            let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: false };
            rough_outside(&K, &part, &stack, cutter, &[square(30.0)], &s, &feeds(), left, Stop::NEVER, None, None, Some(outside)).unwrap()
        };
        // Where the first ramp starts, and how low and how far it all cuts.
        let starts = |got: &solidcraft_cam_toolpath::rough3d::Roughed| {
            let k = got.moves.iter().position(|m| m.role == MoveRole::Ramp).expect("ramps");
            got.moves[k - 1].to
        };
        let high = run(30.0);
        let from = starts(&high);
        assert!(from[2] >= 16.0 && from[2] < 16.0 + 1.5, "the first ramp starts at {from:?}, new passes {steered}");
        assert!(verify(&part, &stack, None, &high.moves, None, 0.1, Stop::NEVER).is_ok());
        let ends = |got: &solidcraft_cam_toolpath::rough3d::Roughed| {
            got.moves.iter().filter(|m| m.role == MoveRole::Cut).map(|m| m.to[2]).fold(f64::INFINITY, f64::min)
        };
        assert!((ends(&high) - ends(&run(16.0))).abs() < 1e-9);
        assert!(!high.findings.iter().any(|f| matches!(f.kind, FindingKind::StraightIntoStock { .. })), "{:?}", high.findings);
    }
}

/// Held to the part's own lower edge, stock wider than a tool beside the part is cut as without it
/// down to where the part ends on its highest side. Under that only stock near the lower part is
/// cut, and one line says that wider stock stays.
#[test]
fn wide_stock_beside_a_part_held_to_its_lower_edge_is_cut_or_told_of() {
    use solidcraft_cam_surface::{past::PastPart, picked::TouchedWithin};
    let block = |lo: [f64; 3], hi: [f64; 3]| ok(solidcraft_kernel::box_solid(Vec3::new(lo[0], lo[1], lo[2]), Vec3::new(hi[0], hi[1], hi[2])));
    let level = [block([-10.0, -10.0, 0.0], [10.0, 10.0, 12.0])];
    let higher = [block([-10.0, -10.0, 0.0], [0.0, 10.0, 12.0]), block([0.0, -10.0, 5.0], [10.0, 10.0, 12.0])];
    let (tool, half) = (flat_tool(6.0), 40.0);
    let stack = Stack::of(&tool, 0.0).unwrap();
    let stock = BoxStock { half, top: 16.0 };
    for (bodies, up_to, told) in [(&level[..], 0.0, false), (&higher[..], 5.0, true)] {
        let facets = facets_of(&bodies.iter().collect::<Vec<_>>(), 0.0125);
        let made = |past: Option<PastPart<'_>>, foot: Vec<f64>| {
            let part = TouchedWithin { whole: &facets, region: None, slopes: None, past };
            let s = Rough3d { top: 16.0, bottom: -4.0, foot, ..settings() };
            let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
            rough_outside(
                &K,
                &part,
                &stack,
                Cutter::of(&tool).unwrap(),
                &[square(half + 3.5)],
                &s,
                &feeds(),
                None,
                Stop::NEVER,
                None,
                None,
                Some(outside),
            )
            .unwrap()
        };
        let past = PastPart { part: &facets, past: 0.0, off: 0.0 };
        // Both with the same levels, the part's own ends among them.
        let (all, held) = (made(None, past.stops(Stop::NEVER).unwrap()), made(Some(past), past.stops(Stop::NEVER).unwrap()));
        let farthest = |moves: &[solidcraft_cam_model::Move]| {
            let mut far: std::collections::BTreeMap<i64, f64> = std::collections::BTreeMap::new();
            for (a, b) in level_cuts(moves) {
                let out = far.entry((b[2] * 100.0).round() as i64).or_insert(0.0);
                *out = [a, b].iter().fold(*out, |m, p| m.max(p[0].abs()).max(p[1].abs()));
            }
            far
        };
        let (all, near) = (farthest(&all.moves), farthest(&held.moves));
        let at = (up_to * 100.0_f64).round() as i64;
        assert!(near.contains_key(&at) && all.range(..0).next().is_some(), "{all:?} {near:?}");
        for (z, far) in all.range(at..) {
            assert!(near.get(z).is_some_and(|n| (n - far).abs() < 0.5), "at {z}: {:?} against {far}", near.get(z));
        }
        assert!(near.range(..0).next().is_none(), "under the part: {near:?}");
        let lines: Vec<f64> = held
            .findings
            .iter()
            .filter_map(|f| match &f.kind {
                FindingKind::Note { text, lengths } if text == FARTHER_OUT_NOTE => lengths.first().copied(),
                _ => None,
            })
            .collect();
        assert_eq!(lines.len(), usize::from(told), "{:?}", held.findings);
        assert!(lines.iter().all(|z| *z < up_to && *z >= 0.0), "{lines:?}");
    }
}

/// A block whose stock stands hardly past its sides, with a shallow shelf open at one end. The deep level
/// has only a closed pocket to cut, so the shelf's own level, between it and the top, finds nothing cleared
/// under it to come down in: the tool comes in from outside the stock there, not down a ramp in the shelf.
#[test]
fn a_shelf_with_nothing_to_cut_under_it_is_come_into_from_outside() {
    let block = |a: [f64; 3], b: [f64; 3]| ok(solidcraft_kernel::box_solid(Vec3::new(a[0], a[1], a[2]), Vec3::new(b[0], b[1], b[2])));
    let less = |a, b| ok(solidcraft_kernel::ops::boolean(&a, &b, solidcraft_kernel::BoolOp::Cut)).expect("one body");
    let tool = flat_tool(10.0);
    // More is left on the walls than stock stands past them.
    let (stack, cutter) = (Stack::of(&tool, 0.25).unwrap(), Cutter::of(&tool).unwrap());
    // The shelf, and the pocket that is ramped into all the same.
    let body = less(block([-28.0, -50.0, 0.0], [28.0, 50.0, 16.0]), block([-40.0, 25.0, 13.0], [40.0, 60.0, 20.0]));
    let part = facets_of(&[&less(body, block([-15.0, -30.0, 2.0], [15.0, 5.0, 20.0]))], 0.01);
    for rest in [true, false] {
        let stock = Tight { skin: if rest { 0.2 } else { 0.0 } };
        let s = Rough3d { bottom: 4.0, stepdown: 6.0, flats: vec![13.3], ramp_angle: Some(3f64.to_radians()), ..settings() };
        let outside = Outside { stock: &stock, standing: None, fixtures: None, past_boundary: true };
        let area = [sides(33.1, 55.1)];
        let left: Option<&dyn Remaining> = if rest { Some(&stock) } else { None };
        let got = rough_outside(&K, &part, &stack, cutter, &area, &s, &feeds(), left, Stop::NEVER, None, None, Some(outside)).unwrap();
        let on_shelf = |p: [f64; 3]| p[1] > 24.0;
        let cut = level_cuts(&got.moves).into_iter().filter(|c| on_shelf(c.1)).count();
        assert!(cut > 4, "rest {rest}: the shelf isn't cut: {:?}", got.findings);
        assert!(!got.moves.iter().any(|m| m.role == MoveRole::Ramp && on_shelf(m.to)), "rest {rest}: it ramps down in the shelf");
        assert!(got.moves.iter().any(|m| m.role == MoveRole::Ramp), "rest {rest}: the pocket is not ramped into");
        // The first cut there starts off the stock, the whole tool clear of it.
        let first = got.moves.iter().filter(|m| !matches!(m.kind, MoveKind::Section { .. })).find(|m| m.to[2] < 16.0 && on_shelf(m.to)).unwrap().to;
        let off = (first[0].abs() - 28.1).max(0.0).hypot((first[1].abs() - 50.1).max(0.0));
        assert!(off >= 5.0 - 1e-6, "rest {rest}: down {off} from the stock at {first:?}");
        // All of the shelf's stock is passed over by the tool.
        let cuts = level_cuts(&got.moves);
        for (x, y) in (-27..=27).step_by(3).flat_map(|x| (27..=49).step_by(3).map(move |y| (f64::from(x), f64::from(y)))) {
            let near = cuts.iter().map(|(a, b)| off_line(Vec2::new(x, y), *a, *b)).fold(f64::INFINITY, f64::min);
            assert!(near <= 5.0, "rest {rest}: at {x}, {y} the nearest pass is {near} away");
        }
    }
}

/// Stock .1 past a block 56 x 100 x 16, as a coarse reading shows it: `skin` wider.
struct Tight {
    skin: f64,
}

impl Remaining for Tight {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(if low < 16.0 - 1e-9 { vec![sides(28.1 + 0.5 * self.skin, 50.1 + 0.5 * self.skin)] } else { Vec::new() })
    }
    fn top(&self) -> Option<f64> {
        Some(16.0)
    }
    fn wall_skin(&self) -> f64 {
        self.skin
    }
}

/// What an earlier tool left: a channel with a layer .49 thick on its walls down to its floor,
/// open at one end into a wide pocket still solid from 28 down.
struct ChannelIntoPocket;

impl Remaining for ChannelIntoPocket {
    fn section(&self, low: f64, _high: f64, _tol: f64) -> Result<Vec<Region2>, String> {
        Ok(match low {
            z if z >= 40.0 => Vec::new(),
            z if z >= 28.0 => vec![block([-40.0, -30.0], [-5.11, 20.0]), block([5.11, -30.0], [40.0, 20.0])],
            z if z >= 8.0 => vec![block([-40.0, -30.0], [-5.11, 20.0]), block([5.11, -30.0], [40.0, 20.0]), block([-40.0, 20.0], [40.0, 70.0])],
            z if z >= 0.0 => vec![
                block([-40.0, -30.0], [-5.11, 20.0]),
                block([5.11, -30.0], [40.0, 20.0]),
                block([-5.11, -30.0], [5.11, 2.0]),
                block([-40.0, 20.0], [40.0, 70.0]),
            ],
            _ => vec![block([-40.0, -30.0], [40.0, 70.0])],
        })
    }
    fn top(&self) -> Option<f64> {
        Some(40.0)
    }
    fn wall_skin(&self) -> f64 {
        0.5
    }
}

#[test]
fn a_channel_open_into_a_wide_pocket_is_not_rubbed_on_without_a_word() {
    let tool = Tool { flute_length: 12.0, shoulder_length: 12.0, ..flat_tool(10.0) };
    let s = Rough3d { top: 40.0, bottom: 0.0, retract_height: 45.0, clearance_height: 50.0, tolerance: 0.05, flutes: 12.0, ..settings() };
    let (stack, cutter) = (Stack::of(&tool, 0.0).unwrap(), Cutter::of(&tool).unwrap());
    let b = |a: [f64; 3], b: [f64; 3]| ok(solidcraft_kernel::box_solid(Vec3::new(a[0], a[1], a[2]), Vec3::new(b[0], b[1], b[2])));
    // Channel 11.2 wide, y -30 to 20, floor 0; pocket y 20 to 70, floor 15.
    let solids = [
        b([-40.0, -30.0, -5.0], [-5.6, 20.0, 40.0]),
        b([5.6, -30.0, -5.0], [40.0, 20.0, 40.0]),
        b([-5.6, -30.0, -5.0], [5.6, 20.0, 0.0]),
        b([-40.0, 20.0, -5.0], [40.0, 70.0, 15.0]),
    ];
    let records: Vec<_> = solids.iter().map(|b| b.record()).collect();
    let part = Part3d::read(&records, &Frame::IDENTITY).unwrap_or_else(|e| panic!("{e}"));
    let left = ChannelIntoPocket;
    let outside = Outside { stock: &left, standing: None, fixtures: None, past_boundary: true };
    let got = rough_outside(
        &K,
        &part,
        &stack,
        cutter,
        &[block([-40.0, -30.0], [40.0, 70.0])],
        &s,
        &feeds(),
        Some(&left),
        Stop::NEVER,
        None,
        None,
        Some(outside),
    )
    .unwrap();
    let rubs = got.findings.iter().any(|f| matches!(&f.kind, FindingKind::Note { text, .. } if text == MAY_RUB_NOTE));
    let cuts = level_cuts(&got.moves);
    // How far the tool's center goes to each side of the channel's middle at a level.
    let reach = |z: f64| {
        let here = cuts.iter().filter(|(p, _)| (p[2] - z).abs() < 1e-6).flat_map(|(p, q)| {
            let (p, q) = (*p, *q);
            (0..=50).map(move |k| f64::from(k) / 50.0).map(move |t| [0, 1].map(|i| p[i] + t * (q[i] - p[i])))
        });
        here.filter(|p| p[1] > -15.0 && p[1] < 10.0).map(|p| p[0].abs()).fold(0.0, f64::max)
    };
    // At 4 the shank starts at 16. Where that level goes out to the wall, the layer from 16 up was taken by the
    // flutes of a level before it, or the note says the shank may rub.
    let levels = [36.0, 32.0, 28.0, 24.0, 20.0, 16.0];
    let taken = |h: f64| levels.iter().any(|&y| y < h && h < y + 12.0 && reach(y) > 0.45);
    let rub: Vec<f64> = (16..40).map(|h| f64::from(h) + 0.5).filter(|&h| !taken(h)).collect();
    assert!(reach(4.0) < 0.2 || rub.is_empty() || rubs, "the shank rubs at {rub:?} and nothing says so");
    // The flutes of the levels above do take it, so there is nothing to say and the channel is cut from wall to wall.
    assert!(reach(4.0) > 0.45 && rub.is_empty() && !rubs, "{} {rub:?} {rubs}", reach(4.0));
}
