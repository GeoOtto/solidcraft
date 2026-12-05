use solidcraft_math::prelude::*;
use solidcraft_cam_model::FindingKind;
use solidcraft_cam_toolpath::{Cutter, Loop2, Region2, Seg2, Stop, Vec2, adaptive};
use solidcraft_kernel::backend::Solidcore;
use solidcraft_kernel_api::regions::Regions;
const K: Solidcore = Solidcore;
fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Loop2 {
    let v = Vec2::new;
    let (a, b, c, d) = (v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y1));
    Loop2 { segs: vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] }
}
#[test]
fn wall_open() {
    let v = Vec2::new;
    let l = K.region_boolean(&[Region2 { outer: rect(0.0, 0.0, 50.0, 20.0), holes: vec![] }], &[Region2 { outer: rect(0.0, 0.0, 20.0, 50.0), holes: vec![] }], solidcraft_kernel_api::BoolOp::Union, 1e-6).unwrap();
    let parts: Vec<(&str, Vec<Region2>)> = vec![
        ("square", vec![Region2 { outer: rect(0.0, 0.0, 40.0, 40.0), holes: vec![] }]),
        ("rect", vec![Region2 { outer: rect(0.0, 0.0, 100.0, 50.0), holes: vec![] }]),
        ("L", l),
        ("island", vec![Region2 { outer: rect(0.0, 0.0, 60.0, 40.0), holes: vec![Loop2::circle(v(30.0, 20.0), 6.0).reversed()] }]),
    ];
    let open = std::env::var("ADAPTIVE_OPEN").unwrap_or_default();
    for (name, floor) in &parts {
        let t = std::time::Instant::now();
        let plan = match adaptive::plan(&K, floor, Cutter { radius: 5.0 }, 0.0, 1.0, None, Stop::NEVER) { Ok(p) => p, Err(e) => { eprintln!("open {open} {name}: plan error {e:?}"); continue; } };
        let tp = t.elapsed();
        let found = adaptive::findings(&K, floor, &plan, 5.0, 1.0, 0.0, Stop::NEVER).unwrap();
        let mut worst = 0.0f64; let mut n = 0; let mut corner = 0.0f64; let mut len = 0.0;
        for f in &found { match f.kind { FindingKind::EngagementOverLimit { angle, length, .. } => { worst = worst.max(angle); n += 1; len += length; } FindingKind::CornerEngagement { angle, .. } => corner = corner.max(angle), _ => {} } }
        let fronts: usize = plan.pieces.iter().map(|p| p.fronts.len()).sum();
        let pathlen: f64 = plan.pieces.iter().flat_map(|p| p.fronts.iter()).flat_map(|f| f.chains.iter()).flat_map(|c| c.segs.iter()).map(|s| s.length()).sum();
        eprintln!("open {open} {name}: plan {:.1}s, {fronts} fronts, path {pathlen:.0} mm; walls worst {:.1} deg, {n} stretches {len:.1} mm; corners {:.1} deg; unreached {}", tp.as_secs_f64(), worst.to_degrees(), corner.to_degrees(), plan.pieces.iter().filter(|p| p.unreached.is_some()).count());
    }
}
