//! The steered core ([`solidcraft_cam_toolpath::steer`]) beside today's adaptive on the same level:
//! the finished moves are judged here by their own stock, in small squares, for both alike.

use std::f64::consts::TAU;

use solidcraft_cam_model::{Coolant, Finding, FindingKind, Move, MoveKind, MoveRole};
use solidcraft_cam_toolpath::offset::offset_regions;
use solidcraft_cam_toolpath::{Cutter, Feeds, Loop2, Region2, Seg2, Stop, Vec2, adaptive, steer};
use solidcraft_kernel::backend::Solidcore;
use solidcraft_math::prelude::*;

const K: Solidcore = Solidcore;
const IN: f64 = 25.4;

fn v(x: f64, y: f64) -> Vec2 {
    Vec2::new(x, y)
}

/// The cutting feed in in/min, for the comparisons: `STEER_CUT`.
fn cut() -> f64 {
    std::env::var("STEER_CUT").ok().and_then(|f| f.parse().ok()).unwrap_or(100.0) * IN
}

fn feeds() -> Feeds {
    Feeds {
        spindle_rpm: 8000.0,
        cutting: cut(),
        plunge: 20.0 * IN,
        ramp: 50.0 * IN,
        coolant: Coolant::Flood,
        feed_plane: None,
        light_cuts: 1.0,
        both_ways: false,
        link: None,
    }
}

fn poly(p: &[(f64, f64)]) -> Loop2 {
    let p: Vec<Vec2> = p.iter().map(|q| v(q.0 * IN, q.1 * IN)).collect();
    Loop2 { segs: (0..p.len()).map(|i| Seg2::Line { a: p[i], b: p[(i + 1) % p.len()] }).collect() }
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Loop2 {
    poly(&[(x0, y0), (x1, y0), (x1, y1), (x0, y1)])
}

fn circle(x: f64, y: f64, r: f64) -> Loop2 {
    Loop2 { segs: vec![Seg2::Arc { center: v(x * IN, y * IN), radius: r * IN, start: 0.0, sweep: TAU }] }
}

fn region(outer: Loop2, holes: Vec<Loop2>) -> Region2 {
    Region2 { outer, holes }
}

/// A level as a machinist would draw it, inches: the floor to clear (run out past open sides), the
/// stock, the tool's radius and load, and a way down into a closed one.
struct Case {
    name: &'static str,
    floor: Vec<Region2>,
    stock: Vec<Region2>,
    radius: f64,
    load: f64,
}

/// What a finished path did, inches and minutes.
#[derive(Debug, Default)]
struct Judged {
    minutes: f64,
    cut: f64,
    idle: f64,
    link: f64,
    lifts: usize,
    over: f64,
    worst: f64,
    rise: f64,
    left: f64,
    /// Of that, what the tool could have reached with .001 in to spare.
    missed: f64,
    moves: usize,
    shortest: f64,
    /// Lines and arcs under .010 in.
    tiny: usize,
}

/// Points along `m` from `from`, `step` apart, the end one last.
fn along(from: [f64; 3], m: &Move, step: f64) -> (f64, Vec<Vec2>) {
    let (a, b) = (v(from[0], from[1]), v(m.to[0], m.to[1]));
    match m.kind {
        MoveKind::Arc { center, ccw, .. } => {
            let c = v(center[0], center[1]);
            let (s, e) = ((a - c).angle(), (b - c).angle());
            let mut turn = (e - s).rem_euclid(TAU);
            if turn < 1e-9 {
                turn = TAU;
            }
            let turn = if ccw { turn } else { turn - TAU };
            let len = turn.abs() * (a - c).length();
            let n = (len / step).ceil().max(1.0) as usize;
            (len, (1..=n).map(|i| c + Vec2::from_angle(s + turn * i as f64 / n as f64) * (a - c).length()).collect())
        }
        _ => {
            let n = (a.dist(b) / step).ceil().max(1.0) as usize;
            (a.dist(b), (1..=n).map(|i| a + (b - a) * (i as f64 / n as f64)).collect())
        }
    }
}

/// The box round `regions`.
fn corners(regions: &[Region2]) -> (Vec2, Vec2) {
    let mut b = regions.iter().flat_map(|g| &g.outer.segs).map(|s| s.bounds());
    let first = b.next().unwrap();
    b.fold((first.min, first.max), |(a, c), s| (v(a.x.min(s.min.x), a.y.min(s.min.y)), v(c.x.max(s.max.x), c.y.max(s.max.y))))
}

/// Whether `p` is in `g`, its arcs read as short lines.
fn holds(g: &Region2, p: Vec2) -> bool {
    let mut inside = false;
    for s in g.loops().flat_map(|l| &l.segs) {
        let n = if matches!(s, Seg2::Arc { .. }) { 90 } else { 1 };
        for i in 0..n {
            let (a, b) = (s.point_at(i as f64 / n as f64), s.point_at((i + 1) as f64 / n as f64));
            if (a.y > p.y) != (b.y > p.y) && p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) {
                inside = !inside;
            }
        }
    }
    inside
}

fn judge(case: &Case, moves: &[Move], z: f64) -> Judged {
    let r = case.radius * IN;
    let load = case.load * IN;
    let px = (load / 12.0).min(0.2);
    let (area, _) = area_and_air(case);
    let (low, high) = corners(&case.stock);
    let (nx, ny) = (((high.x - low.x) / px) as usize + 1, ((high.y - low.y) / px) as usize + 1);
    let mid = |i: usize, j: usize| v(low.x + (i as f64 + 0.5) * px, low.y + (j as f64 + 0.5) * px);
    let mut stands: Vec<bool> = (0..nx * ny).map(|k| case.stock.iter().any(|g| holds(g, mid(k % nx, k / nx)))).collect();
    let mut out = Judged { shortest: f64::INFINITY, ..Judged::default() };
    let mut from = [0.0; 3];
    let step = 0.1 * r;
    // The bites over the last tenth of the tool's diameter, as (inches gone, bite).
    let mut last: Vec<(f64, f64)> = Vec::new();
    let mut gone = 0.0;
    let mut hole: Option<Vec2> = None;
    for (i, m) in moves.iter().enumerate() {
        let flat = (m.to[2] - z).abs() < 1e-6 && (from[2] - z).abs() < 1e-6;
        let down = m.to[2] - from[2];
        let len3 = |l: f64| (l * l + down * down).sqrt();
        match m.kind {
            MoveKind::Rapid | MoveKind::Linear | MoveKind::Arc { .. } if i > 0 => {
                // The stock is taken every eightieth of the radius, so none is left between two looks.
                let steps = (along(from, m, step).1.len()) as f64;
                let len = along(from, m, step).0;
                let points = along(from, m, (len / (8.0 * steps)).max(1e-9) * (1.0 + 1e-9)).1;
                let feed = if m.kind == MoveKind::Rapid { 1000.0 * IN } else { m.feed };
                out.minutes += len3(len) / feed;
                if !flat {
                    last.clear();
                }
                // The turn that finishes the hole of a way down is no bite of the passes.
                let round = match m.kind {
                    MoveKind::Arc { center, .. } => Some(v(center[0], center[1])),
                    _ => None,
                };
                if !flat && let Some(c) = round {
                    hole = Some(c);
                }
                let is_entry = flat && round.zip(hole).is_some_and(|(a, b)| a.dist(b) < 1e-6);
                if flat {
                    out.moves += 1;
                    out.shortest = out.shortest.min(len / IN);
                    out.tiny += usize::from(len < 0.01 * IN);
                    if len < 0.01 * IN && std::env::var("TINY").is_ok() {
                        println!("TINY {i} {:.4} {:?} {:.3} {:.3} feed {:.0}", len / IN, m.role, m.to[0] / IN, m.to[1] / IN, m.feed / IN);
                    }
                    let each = len / steps;
                    for points in points.chunks(8) {
                        let span = |c: f64, l: f64, n: usize| {
                            ((c - r - l) / px).floor().max(0.0) as usize..((c + r - l) / px).ceil().clamp(0.0, n as f64) as usize
                        };
                        let mut took = 0;
                        for &p in points {
                            for j in span(p.y, low.y, ny) {
                                for i in span(p.x, low.x, nx) {
                                    if stands[j * nx + i] && mid(i, j).dist(p) <= r {
                                        stands[j * nx + i] = false;
                                        took += 1;
                                    }
                                }
                            }
                        }
                        if is_entry {
                            continue;
                        }
                        let wide = took as f64 * px * px / each.max(0.5 * step);
                        out.worst = out.worst.max(wide / load);
                        gone += each;
                        last.retain(|(at, _)| gone - at <= 0.2 * r + 1e-9);
                        let least = last.iter().map(|l| l.1).fold(if last.is_empty() { 0.0 } else { f64::INFINITY }, f64::min);
                        out.rise = out.rise.max((wide - least) / load);
                        last.push((gone, wide));
                        if wide > 1.25 * load {
                            out.over += each / IN;
                        }
                        if took > 0 {
                            out.cut += each / IN;
                        } else if m.feed > feeds().cutting * 1.01 {
                            out.link += each / IN;
                        } else {
                            out.idle += each / IN;
                        }
                    }
                }
            }
            _ => {}
        }
        if m.kind == MoveKind::Rapid && m.to[2] > from[2] + 1e-6 && (from[2] - z).abs() < 1e-6 {
            out.lifts += 1;
        }
        if matches!(m.kind, MoveKind::Rapid | MoveKind::Linear | MoveKind::Arc { .. }) {
            from = m.to;
        }
    }
    let say = std::env::var("STEER_LEFT").is_ok();
    for (k, _) in stands.iter().enumerate().filter(|s| *s.1) {
        let p = mid(k % nx, k / nx);
        if case.floor.iter().any(|g| holds(g, p)) {
            if say {
                println!("LEFT {:.3} {:.3}", p.x / IN, p.y / IN);
            }
            out.left += px * px / IN / IN;
            let reach = r - 0.001 * IN;
            let near = |g: &Region2| holds(g, p) || g.loops().flat_map(|l| &l.segs).any(|s| s.distance_to(p) <= reach);
            out.missed += if area.iter().any(near) { px * px / IN / IN } else { 0.0 };
        }
    }
    out
}

fn cases() -> Vec<Case> {
    let block = || vec![region(rect(-1.0, -1.0, 3.0, 3.0), vec![])];
    let open = poly(&[(0.0, 0.0), (4.0, 0.0), (4.0, 2.0), (0.0, 2.0)]);
    vec![
        Case { name: "open pocket", floor: vec![region(open.clone(), vec![])], stock: block(), radius: 0.25, load: 0.1 },
        Case { name: "open, island", floor: vec![region(open.clone(), vec![circle(1.6, 1.0, 0.3)])], stock: block(), radius: 0.25, load: 0.1 },
        Case {
            name: "boss on a block",
            floor: vec![region(rect(-1.0, -1.0, 7.0, 5.0), vec![rect(2.0, 1.0, 4.5, 3.0)])],
            stock: vec![region(rect(0.0, 0.0, 6.0, 4.0), vec![])],
            radius: 0.25,
            load: 0.1,
        },
        Case { name: "slot .7 for a .5 tool", floor: vec![region(rect(0.0, 0.0, 4.0, 0.7), vec![])], stock: block(), radius: 0.25, load: 0.05 },
        Case { name: "slot .55 for a .5 tool", floor: vec![region(rect(0.0, 0.0, 4.0, 0.55), vec![])], stock: block(), radius: 0.25, load: 0.05 },
        Case {
            name: "closed pocket, island",
            floor: vec![region(rect(0.0, 0.0, 3.0, 2.0), vec![circle(1.7, 1.1, 0.4)])],
            stock: vec![region(rect(-1.0, -1.0, 4.0, 3.0), vec![])],
            radius: 0.25,
            load: 0.1,
        },
        Case {
            name: "uneven casting",
            floor: vec![region(rect(-2.0, -2.0, 8.0, 6.0), vec![rect(1.0, 1.0, 5.0, 3.0)])],
            stock: vec![region(
                poly(&[
                    (0.8, 0.9),
                    (1.5, 0.72),
                    (2.1, 0.88),
                    (2.6, 0.6),
                    (3.3, 0.7),
                    (4.0, 0.5),
                    (4.6, 0.85),
                    (5.3, 0.8),
                    (5.15, 1.4),
                    (5.6, 1.9),
                    (5.2, 2.4),
                    (5.35, 3.1),
                    (4.7, 3.4),
                    (4.1, 3.12),
                    (3.2, 3.5),
                    (2.5, 3.15),
                    (1.6, 3.3),
                    (0.9, 3.2),
                    (0.6, 2.6),
                    (0.85, 2.1),
                    (0.5, 1.5),
                ]),
                vec![],
            )],
            radius: 0.25,
            load: 0.1,
        },
        Case {
            name: "big plate, two bosses",
            floor: vec![region(rect(-2.0, -2.0, 32.0, 14.0), vec![rect(4.0, 3.0, 12.0, 9.0), circle(22.0, 6.0, 3.0)])],
            stock: vec![region(rect(0.0, 0.0, 30.0, 12.0), vec![])],
            radius: 0.25,
            load: 0.05,
        },
        Case {
            // More than the longest link round: it lifts while the walls still have stock to cut on them.
            name: "wide frame",
            floor: vec![region(rect(0.0, 0.0, 5.0, 5.0), vec![rect(0.4, 0.4, 4.0, 4.3)])],
            stock: vec![region(rect(-1.0, -1.0, 6.0, 6.0), vec![])],
            radius: 0.125,
            load: 0.0625,
        },
        Case { name: "75% load", floor: vec![region(open, vec![])], stock: block(), radius: 0.25, load: 0.375 },
    ]
}

fn area_and_air(case: &Case) -> (Vec<Region2>, Vec<Region2>) {
    let r = case.radius * IN;
    let area = offset_regions(&K, &case.floor, -r).unwrap();
    // Where the tool stands clear of the stock.
    let grown = offset_regions(&K, &case.stock, r + 0.01).unwrap();
    let round = rect(-60.0, -60.0, 60.0, 60.0);
    if case.name.starts_with("closed") {
        return (area, Vec::new());
    }
    (area, vec![region(round, grown.into_iter().map(|g| Loop2 { segs: g.outer.segs.iter().rev().map(|s| s.reversed()).collect() }).collect())])
}

/// Both cores on every case: `cargo test --test steer -- --ignored --nocapture side_by_side`.
#[test]
#[ignore = "a comparison to read, not a check"]
fn side_by_side() {
    let only = std::env::var("STEER_CASE").unwrap_or_default();
    for case in cases().into_iter().filter(|c| c.name.contains(&only)) {
        let (area, air) = area_and_air(&case);
        let entry = adaptive::Entry {
            from: 0.0,
            ramp_angle: Some(0.035),
            helix_diameter: None,
            retract_height: 5.0,
            clearance_height: 15.0,
            radial_stock: 0.0,
        };
        let cutter = Cutter { radius: case.radius * IN, centre_cutting: None, corner: 0.0 };
        let z = -0.25 * IN;
        let held = most_memory();
        let t = std::time::Instant::now();
        let old = if std::env::var("STEER_NEW").is_ok() {
            Err(solidcraft_cam_toolpath::ToolpathError::Cancelled)
        } else {
            adaptive::clear_level_air(
                &K,
                adaptive::Area::ToolCentre(&area),
                Some(&case.stock),
                cutter,
                z,
                case.load * IN,
                &feeds(),
                &entry,
                adaptive::FrontStyle::default(),
                Stop::NEVER,
                &|_| {},
                None,
                Some(&air),
            )
        };
        let old_took = t.elapsed().as_secs_f64();
        let old_held = most_memory();
        let t = std::time::Instant::now();
        let new = if std::env::var("STEER_TODAY").is_ok() {
            Err(solidcraft_cam_toolpath::ToolpathError::Cancelled)
        } else {
            steer::clear_level(&K, &area, &case.stock, cutter, z, case.load * IN, &feeds(), &entry, Stop::NEVER, &air)
        };
        let new_took = t.elapsed().as_secs_f64();
        println!("most memory {held} MB before, {old_held} after today's, {} after the new", most_memory());
        println!("== {}", case.name);
        match old {
            Ok((moves, found)) => {
                println!("today {old_took:.2} s, {} findings: {:.3?}", found.len(), judge(&case, &moves, z));
                svg(&case, &moves, z, &format!("{} today", case.name));
            }
            Err(e) => println!("today: {e:?}"),
        }
        match new {
            Ok((made, told)) => {
                arcs_close(case.name, &made.moves);
                println!("new   {new_took:.2} s, {} findings: {:.3?}", made.findings.len(), judge(&case, &made.moves, z));
                for f in made.findings.iter().filter(|_| std::env::var("TINY").is_ok()) {
                    println!("FIND {:.4} {:.4} {:?}", f.at[0] / IN, f.at[1] / IN, f.kind);
                }
                println!("      {} passes, {} links, {} lifts, link bite {:.4}", told.passes, told.links, told.lifts, told.link_bite);
                svg(&case, &made.moves, z, &format!("{} new", case.name));
            }
            Err(e) => println!("new: {e:?}"),
        }
    }
}

/// `g` turned round the origin by `by` radians.
fn turned(g: &Region2, by: f64) -> Region2 {
    let spin = |p: Vec2| Vec2::from_angle(p.angle() + by) * p.length();
    let seg = |s: &Seg2| match *s {
        Seg2::Line { a, b } => Seg2::Line { a: spin(a), b: spin(b) },
        Seg2::Arc { center, radius, start, sweep } => Seg2::Arc { center: spin(center), radius, start: start + by, sweep },
        ref other => panic!("no case has {other:?}"),
    };
    let round = |l: &Loop2| Loop2 { segs: l.segs.iter().map(seg).collect() };
    region(round(&g.outer), g.holes.iter().map(round).collect())
}

/// A control stops at an arc whose two ends aren't equally far from its centre: neither as worked
/// out nor as posted, in inches to four places.
fn arcs_close(name: &str, moves: &[Move]) {
    let posted = |x: f64| (x / IN * 1e4).round() / 1e4;
    for w in moves.windows(2) {
        if let MoveKind::Arc { center, .. } = w[1].kind {
            let apart = |put: &dyn Fn(f64) -> f64| {
                let c = v(put(center[0]), put(center[1]));
                let [from, to] = [w[0].to, w[1].to].map(|p| v(put(p[0]), put(p[1])).dist(c));
                (from - to).abs()
            };
            assert!(apart(&|x| x) < 1e-6, "{name}: an arc's ends are {} mm apart to {:?}", apart(&|x| x), w[1].to);
            // Four roundings of up to .00005 in each.
            assert!(apart(&posted) < 0.00021, "{name}: an arc's posted ends are {} in apart to {:?}", apart(&posted), w[1].to);
        }
    }
}

/// What the steered core makes of `case`, turned by `degrees`.
fn steered(case: &Case, degrees: f64) -> (Case, steer::Told, Vec<Move>) {
    let (case, told, made) = steered_with_findings(case, degrees);
    (case, told, made.moves)
}

/// [`steered`] with all it says.
fn steered_with_findings(case: &Case, degrees: f64) -> (Case, steer::Told, adaptive::Cleared) {
    let turn = |r: &[Region2]| r.iter().map(|g| turned(g, degrees.to_radians())).collect::<Vec<_>>();
    let case = Case { name: case.name, floor: turn(&case.floor), stock: turn(&case.stock), radius: case.radius, load: case.load };
    let (area, air) = area_and_air(&case);
    let entry =
        adaptive::Entry { from: 0.0, ramp_angle: Some(0.035), helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
    let cutter = Cutter { radius: case.radius * IN, centre_cutting: None, corner: 0.0 };
    let (made, told) =
        steer::clear_level(&K, &area, &case.stock, cutter, -0.25 * IN, case.load * IN, &feeds(), &entry, Stop::NEVER, &air).expect(case.name);
    assert!(made.uncut.is_empty(), "{} at {degrees}: {} places left uncut", case.name, made.uncut.len());
    arcs_close(&format!("{} at {degrees}", case.name), &made.moves);
    (case, told, made)
}

/// How far (inches) the steered core's own warnings say it cuts over the load, and how far it goes
/// at the cutting feed or under.
fn over_and_cut(case: &Case, degrees: f64) -> (f64, f64) {
    let (_, _, made) = steered_with_findings(case, degrees);
    let over = |f: &Finding| if let FindingKind::EngagementOverLimit { length, .. } = f.kind { length } else { 0.0 };
    (
        made.findings.iter().map(over).sum::<f64>() / IN,
        made.moves.windows(2).filter(|w| w[1].feed <= cut()).map(|w| along(w[0].to, &w[1], IN).0).sum::<f64>() / IN,
    )
}

/// A block all round at 70 to 90% of the tool: a pass straight at a long side turned back before it
/// had the load, and where it could not begin it looked nowhere else, so the whole block was left.
#[test]
fn a_heavy_load_clears_a_block_all_round() {
    for (load, skin, [w, h]) in
        [(0.35, 0.4, [2.0, 1.5]), (0.35, 0.5, [3.0, 1.0]), (0.4, 0.6, [3.0, 1.0]), (0.4, 0.8, [2.0, 1.5]), (0.45, 0.5, [2.0, 1.5])]
    {
        let case = Case {
            name: "block all round",
            floor: vec![region(rect(-2.0, -2.0, w + 2.0, h + 2.0), vec![rect(0.0, 0.0, w, h)])],
            stock: vec![region(rect(-skin, -skin, w + skin, h + skin), vec![])],
            radius: 0.25,
            load,
        };
        let (_, _, made) = steered_with_findings(&case, 0.0);
        let j = judge(&case, &made.moves, -0.25 * IN);
        assert!(j.missed < 1e-3, "{load} on {skin}: {j:.3?}");
        assert!(j.worst < 1.3 && over_and_cut(&case, 0.0).0 < 0.03, "{load} on {skin}: {j:.3?}, {:?}", made.findings);
    }
}

/// Every small shape, straight and turned: the load holds, no more is left than the tool can't
/// reach, it stays down, and next to no move is under .010 in.
#[test]
fn small_shapes_hold_the_load_and_are_cleared_at_any_angle() {
    // Inches over 1.25 times the load, and lifts.
    let most = [
        ("open pocket", 0.35, 1),
        ("open, island", 0.6, 1),
        ("boss on a block", 0.3, 1),
        // One pass down the middle, full width, then its sides at the load. Turned 9 degrees a hair of
        // stock stands in the way back to one of its sides: a lift there is quicker than another way.
        ("slot .7 for a .5 tool", 3.5, 2),
        ("slot .55 for a .5 tool", 3.5, 1),
        ("closed pocket, island", 0.8, 4),
        ("uneven casting", 0.4, 1),
        ("75% load", 0.05, 1),
    ];
    for case in cases() {
        let Some(&(_, over, lifts)) = most.iter().find(|m| m.0 == case.name) else { continue };
        for degrees in [0.0, 9.0, 31.0, 77.0] {
            let (case, _, moves) = steered(&case, degrees);
            let j = judge(&case, &moves, -0.25 * IN);
            assert!(j.over <= over && j.missed == 0.0 && j.lifts <= lifts && j.tiny * 50 <= j.moves.max(100), "{} at {degrees}: {j:?}", case.name);
        }
    }
}

/// A block hardly longer than the part on it, but wider: the tool goes back along the finished ends
/// between passes. It keeps a hair off them and off the stock, so nearly all of that goes at the
/// links' feed; pulled tight against them, half of it ran at the cutting feed.
#[test]
fn moves_between_passes_keep_far_enough_off_to_go_at_the_links_feed() {
    let case = Case {
        name: "block beside its part",
        floor: vec![region(rect(-0.43, -0.6, 2.63, 2.0), vec![rect(-0.01, -0.01, 2.21, 1.41)])],
        stock: vec![region(rect(-0.04, -0.22, 2.24, 1.62), vec![])],
        radius: 0.1875,
        load: 0.04,
    };
    for degrees in [0.0, 9.0, 45.0] {
        let (_, _, moves) = steered(&case, degrees);
        let links = || moves.windows(2).filter(|w| w[1].role == MoveRole::Link && w[0].to[2] == w[1].to[2]);
        let long: f64 = links().map(|w| along(w[0].to, &w[1], IN).0).sum();
        let takes: f64 = links().map(|w| along(w[0].to, &w[1], IN).0 / w[1].feed).sum();
        let least = long / adaptive::link_feed(cut());
        assert!(long > 8.0 * IN, "at {degrees}: only {} in between passes", long / IN);
        assert!(takes < 1.2 * least, "at {degrees}: {takes} min for the {} in between passes, {least} at the links' feed", long / IN);
    }
}

/// Round and round a plain block at a light load the passes curve all the way: the bite is along the
/// curve, not along each step, or a seventh of the cut runs over the load.
#[test]
fn a_light_load_holds_where_the_passes_curve() {
    let (w, h) = (1.5, 1.0);
    let past = 0.8;
    let case = Case {
        name: "open block, light load",
        floor: vec![region(rect(-past, -past, w + past, h + past), vec![])],
        stock: vec![region(rect(0.0, 0.0, w, h), vec![])],
        radius: 0.375,
        load: 0.007,
    };
    for degrees in [0.0, 9.0] {
        let (over, cut) = over_and_cut(&case, degrees);
        assert!(over < 0.01 * cut, "{over:.2} in over the load of {cut:.1} at {degrees}");
    }
}

/// Down into a small closed pocket at a light load: it went back hundreds of times for next to nothing.
#[test]
fn a_small_pocket_at_a_light_load_is_not_gone_back_into_for_nothing() {
    let floor = vec![region(rect(0.0, 0.0, 1.3, 1.0), vec![])];
    let case = Case { name: "small pocket", floor, stock: vec![region(rect(-1.0, -1.0, 2.3, 2.0), vec![])], radius: 0.375, load: 0.01 };
    for degrees in [0.0, 31.0] {
        let (_, told, _) = steered(&case, degrees);
        assert!(told.passes < 350, "{} passes at {degrees}", told.passes);
        let (over, cut) = over_and_cut(&case, degrees);
        assert!(over < 0.02 * cut, "{over:.2} in over the load of {cut:.1} at {degrees}");
    }
}

/// A strip of stock along a wall, with hardly more room beside it than the tool needs, as over a vise's
/// jaws: passes at the load run along it. It was taken in one, full width, as a narrow slot is.
#[test]
fn a_strip_along_a_wall_in_a_narrow_place_is_cut_at_the_load() {
    for (thick, load) in [(0.05, 0.007), (0.04, 0.01)] {
        let floor = vec![region(rect(-1.0, 0.0, 5.0, thick + 0.505), vec![])];
        let case = Case { name: "strip", floor, stock: vec![region(rect(0.0, -1.0, 4.0, thick), vec![])], radius: 0.25, load };
        for degrees in [0.0, 31.0] {
            let (case, told, moves) = steered(&case, degrees);
            let j = judge(&case, &moves, -0.25 * IN);
            assert!(j.over < 0.3 && j.missed == 0.0 && j.lifts <= 2, "{thick} at a load of {load}, {degrees} degrees: {j:?}");
            assert!(told.passes as f64 * load >= thick, "{} passes", told.passes);
        }
    }
}

/// A slot up to twice the tool's width is opened with one pass down it and no more, whatever its sides
/// have left: over the load for its length alone, and said so once.
#[test]
fn a_narrow_slot_gets_one_pass_full_width_and_its_sides_at_the_load() {
    for (wide, load) in [(0.6, 0.1), (0.7, 0.03), (0.8, 0.05), (1.0, 0.1)] {
        let floor = vec![region(rect(0.0, 0.0, 4.0, wide), vec![])];
        let stock = vec![region(rect(-1.0, -1.0, 3.0, 3.0), vec![])];
        let case = Case { name: "slot", floor, stock, radius: 0.25, load };
        for degrees in [0.0, 31.0] {
            let (case, _, moves) = steered(&case, degrees);
            let j = judge(&case, &moves, -0.25 * IN);
            assert!(j.over < 3.4 && j.missed == 0.0 && j.lifts == 1, "{wide} at a load of {load}, {degrees} degrees: {j:?}");
        }
    }
}

/// A level is worked out several ways and the quickest kept: which one may not hang on the feeds, as
/// a toolpath made before they were changed would no longer be the one made after.
#[test]
fn the_feeds_do_not_change_which_way_a_level_is_cut() {
    for case in cases().iter().filter(|c| ["open pocket", "open, island", "slot .7 for a .5 tool", "75% load"].contains(&c.name)) {
        let (area, air) = area_and_air(case);
        let entry = adaptive::Entry {
            from: 0.0,
            ramp_angle: Some(0.035),
            helix_diameter: None,
            retract_height: 5.0,
            clearance_height: 15.0,
            radial_stock: 0.0,
        };
        let cutter = Cutter { radius: case.radius * IN, centre_cutting: None, corner: 0.0 };
        let made_with = |feeds: Feeds| {
            let (made, told) =
                steer::clear_level(&K, &area, &case.stock, cutter, -0.25 * IN, case.load * IN, &feeds, &entry, Stop::NEVER, &air).expect(case.name);
            let long: f64 = made.moves.windows(2).map(|w| along(w[0].to, &w[1], 0.05).0).sum();
            let notes: Vec<String> = made
                .findings
                .iter()
                .filter_map(|f| match &f.kind {
                    FindingKind::Note { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect();
            (told, long, notes)
        };
        let made = |cutting: f64, plunge: f64| made_with(Feeds { cutting: cutting * IN, plunge: plunge * IN, ..feeds() });
        let (told, long, notes) = made(100.0, 20.0);
        for (cutting, plunge) in [(20.0, 2.0), (200.0, 50.0), (300.0, 300.0)] {
            let other = made(cutting, plunge);
            assert!(other.0.passes == told.passes && other.0.lifts == told.lifts, "{} at {cutting}: {:?} for {told:?}", case.name, other.0);
            assert!((other.1 - long).abs() < 1e-3 * long && other.2 == notes, "{} at {cutting}: {} mm for {long}", case.name, other.1);
        }
        // Nor on a feed typed for what doesn't cut, one that is a light cut's to the last digit too.
        let sped_up = |link: Option<f64>| made_with(Feeds { light_cuts: adaptive::FEED_UP_MAX, link: link.map(|l| l * cut()), ..feeds() });
        let (told, long, _) = sped_up(None);
        for typed in [0.5, 1.0, 1.2, 1.5, 5.0] {
            let other = sped_up(Some(typed));
            assert!(other.0.passes == told.passes && other.0.lifts == told.lifts, "{} at {typed} times: {:?} for {told:?}", case.name, other.0);
            assert!((other.1 - long).abs() < 1e-3 * long, "{} at {typed} times: {} mm for {long}", case.name, other.1);
        }
        // Said where the tool runs full width, and nowhere else.
        assert!(notes.len() == usize::from(case.name.starts_with("slot")), "{}: {notes:?}", case.name);
        assert!(notes.iter().all(|n| n.starts_with(steer::FULL_WIDTH_NOTE) && n.ends_with('%')), "{notes:?}");
        notes.iter().for_each(|n| println!("{n}"));
    }
}

#[test]
fn a_level_comes_out_the_same_on_one_core() {
    for case in cases().iter().filter(|c| ["open, island", "uneven casting"].contains(&c.name)) {
        let many = steered(case, 9.0).2;
        let one = solidcraft_cam_par::with_threads(1, || steered(case, 9.0).2);
        assert!(format!("{many:?}") == format!("{one:?}"), "{}", case.name);
    }
}

/// Hairs that a pass leaves along a wall are cut in one go at the end, not one short pass each: at
/// 9 degrees that took 42 passes and a third longer.
#[test]
fn hairs_along_a_wall_are_no_passes_of_their_own() {
    let cases = cases();
    let casting = cases.iter().find(|c| c.name == "uneven casting").unwrap();
    for degrees in [0.0, 9.0, 13.0, 22.5] {
        let (case, told, moves) = steered(casting, degrees);
        let j = judge(&case, &moves, -0.25 * IN);
        assert!(told.passes <= 22, "{} passes at {degrees} degrees", told.passes);
        assert!(j.tiny <= 2, "{} moves under .010 in at {degrees} degrees", j.tiny);
    }
}

/// Before it lifts away it runs only along walls whose passes are done, never along those with their
/// stock still on them: 21 in over the load here, and it said it couldn't cut the rest of the level.
#[test]
fn walls_not_done_yet_are_not_run_along_before_a_lift() {
    let cases = cases();
    let frame = cases.iter().find(|c| c.name == "wide frame").unwrap();
    for degrees in [0.0, 22.5] {
        let (case, _, moves) = steered(frame, degrees);
        let j = judge(&case, &moves, -0.25 * IN);
        assert!(j.over < 0.4 && j.missed == 0.0 && j.lifts <= 3, "at {degrees}: {j:?}");
    }
}

/// The new core on every small case turned by many angles: none may come out far worse than the
/// rest, as the squares it is laid out in lie otherwise each time.
/// `cargo test --test steer -- --ignored --nocapture at_every_angle`.
#[test]
#[ignore = "a comparison to read, not a check"]
fn at_every_angle() {
    let only = std::env::var("STEER_CASE").unwrap_or_default();
    for case in cases().into_iter().filter(|c| c.name.contains(&only) && !c.name.starts_with("big")) {
        println!("== {}", case.name);
        for degrees in [0.0_f64, 1.0, 4.0, 9.0, 16.0, 22.5, 31.0, 38.0, 45.0, 63.0, 77.0, 90.0] {
            let by = degrees.to_radians();
            let turn = |r: &[Region2]| r.iter().map(|g| turned(g, by)).collect::<Vec<_>>();
            let case = Case { name: case.name, floor: turn(&case.floor), stock: turn(&case.stock), radius: case.radius, load: case.load };
            let (area, air) = area_and_air(&case);
            let entry = adaptive::Entry {
                from: 0.0,
                ramp_angle: Some(0.035),
                helix_diameter: None,
                retract_height: 5.0,
                clearance_height: 15.0,
                radial_stock: 0.0,
            };
            let cutter = Cutter { radius: case.radius * IN, centre_cutting: None, corner: 0.0 };
            let z = -0.25 * IN;
            match steer::clear_level(&K, &area, &case.stock, cutter, z, case.load * IN, &feeds(), &entry, Stop::NEVER, &air) {
                Ok((made, told)) => {
                    let j = judge(&case, &made.moves, z);
                    println!(
                        "{degrees:5.1}  {:.3} min  {:3} passes  over {:.2}  rise {:.2}  left {:.4}  lifts {}  tiny {}  findings {}",
                        j.minutes,
                        told.passes,
                        j.over,
                        j.rise,
                        j.left,
                        j.lifts,
                        j.tiny,
                        made.findings.len()
                    );
                }
                Err(e) => println!("{degrees:5.1}  {e:?}"),
            }
        }
    }
}

/// The most memory the test has held so far, MB, where the system tells it.
fn most_memory() -> u64 {
    let told = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = told.lines().find_map(|l| l.strip_prefix("VmHWM:")).and_then(|l| l.trim().split(' ').next().and_then(|n| n.parse::<u64>().ok()));
    line.unwrap_or(0) / 1024
}

/// A picture of the level, where `STEER_PICTURES` names a folder for them.
fn svg(case: &Case, moves: &[Move], z: f64, name: &str) {
    use std::fmt::Write;
    let Ok(dir) = std::env::var("STEER_PICTURES") else { return };
    let mut s =
        String::from("<svg xmlns='http://www.w3.org/2000/svg' width='900' height='900' viewBox='-30 -130 220 170'><g transform='scale(1,-1)'>");
    let mut draw = |segs: &[Seg2], fill: &str| {
        let _ = write!(s, "<polygon fill='{fill}' stroke='#555' stroke-width='.2' points='");
        for g in segs {
            for i in 0..24 {
                let p = g.point_at(i as f64 / 24.0);
                let _ = write!(s, "{:.2},{:.2} ", p.x, p.y);
            }
        }
        s.push_str("'/>");
    };
    case.stock.iter().for_each(|g| draw(&g.outer.segs, "#fd8"));
    case.floor.iter().flat_map(|g| g.loops()).for_each(|l| draw(&l.segs, "none"));
    let mut from = [0.0; 3];
    for m in moves {
        if !matches!(m.kind, MoveKind::Rapid | MoveKind::Linear | MoveKind::Arc { .. }) {
            continue;
        }
        if (from[2] - z).abs() < 1e-6 && (m.to[2] - z).abs() < 1e-6 {
            let color = if m.feed > feeds().cutting * 1.01 {
                "#2a2"
            } else if m.feed < feeds().cutting * 0.99 {
                "#d00"
            } else {
                "#06c"
            };
            let _ = write!(s, "<polyline fill='none' stroke='{color}' stroke-width='.25' points='{:.3},{:.3} ", from[0], from[1]);
            for p in along(from, m, 0.5).1 {
                let _ = write!(s, "{:.3},{:.3} ", p.x, p.y);
            }
            s.push_str("'/>");
        }
        from = m.to;
    }
    s.push_str("</g></svg>");
    std::fs::write(format!("{dir}/{name}.svg"), s).unwrap();
}

/// In a hole hardly wider than the tool the passes can leave a hair all along the wall. The pass that
/// takes it began at the wall's first corner only, and with no clear floor beside that one the hole
/// was given up, in one of five places it can stand on the squares.
#[test]
fn a_tight_holes_wall_is_cut_from_wherever_the_tool_gets_to_it() {
    // Where the tool's center may go in the hole, mm: two arcs and four lines.
    let hole = |x: f64, y: f64| {
        let arc = |cx: f64, cy: f64, radius: f64, start: f64, sweep: f64| Seg2::Arc { center: v(x + cx, y + cy), radius, start, sweep };
        let mut segs = vec![
            arc(-1.29349, -0.6371, 0.4095626936, 1.6951513213, -2.2142974356),
            arc(-0.012412, 0.007258, 1.2549348556, -2.4001128063, 2.1261193208),
        ];
        let first = segs[0].start();
        let mut at = segs[1].end();
        for to in [v(x + 0.99251, y + 0.78531), v(x + 0.38291, y + 1.1917), v(x - 0.73469, y + 0.9885), first] {
            segs.push(Seg2::Line { a: at, b: to });
            at = to;
        }
        region(Loop2 { segs }, vec![])
    };
    let mm = |x0: f64, y0: f64, x1: f64, y1: f64| region(rect(x0 / IN, y0 / IN, x1 / IN, y1 / IN), vec![]);
    let entry = adaptive::Entry {
        from: 12.7,
        ramp_angle: Some(3f64.to_radians()),
        helix_diameter: None,
        retract_height: 25.0,
        clearance_height: 30.0,
        radial_stock: 0.0,
    };
    let cutter = Cutter { radius: 3.175, corner: 0.762, centre_cutting: None };
    for i in 16..32 {
        // The open strip keeps the squares where they are as the hole moves by an eighth of one.
        let area = [mm(0.0, -2.0, 1.0, 2.0), hole(20.0 + (i % 8) as f64 * 0.0106, (i / 8) as f64 * 0.0106)];
        let (c, _) = steer::clear_level(&K, &area, &[mm(8.0, -15.0, 40.0, 15.0)], cutter, 0.0, 0.508, &feeds(), &entry, Stop::NEVER, &[]).unwrap();
        assert!(c.uncut.is_empty(), "{i}: {:?}", c.findings);
    }
}
