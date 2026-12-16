use solidcraft_cam_model::{Move, MoveKind, ShownMove};
use solidcraft_cam_toolpath::adaptive::{self, Area, Entry, FrontStyle};
use solidcraft_cam_toolpath::{Loop2, Region2, Seg2, Vec2};
use solidcraft_cam_toolpath::{Cutter, Feeds, Stop};
use solidcraft_kernel::backend::Solidcore;
use solidcraft_math::prelude::*;
const K: Solidcore = Solidcore;
fn v(x: f64, y: f64) -> Vec2 { Vec2::new(x, y) }
fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Loop2 {
    let (a, b, c, d) = (v(x0, y0), v(x1, y0), v(x1, y1), v(x0, y1));
    Loop2 { segs: vec![Seg2::Line { a, b }, Seg2::Line { a: b, b: c }, Seg2::Line { a: c, b: d }, Seg2::Line { a: d, b: a }] }
}
fn region(outer: Loop2, holes: Vec<Loop2>) -> Region2 { Region2 { outer, holes: holes.into_iter().map(|h| h.reversed()).collect() } }
fn svg(moves: &[Move], stock: &Loop2, holes: &[Loop2], z: f64, title: &str) -> String {
    let sc = 6.0;
    let mut out = String::new();
    let (w, h) = (100.0, 60.0);
    out += &format!("<svg xmlns='http://www.w3.org/2000/svg' width='{}' height='{}' viewBox='-12 -19 {} {}'><rect x='-12' y='-19' width='{}' height='{}' fill='white'/>", (w+24.0)*sc, (h+31.0)*sc, w+24.0, h+31.0, w+24.0, h+31.0);
    out += &format!("<text x='-8' y='-12' font-size='4' font-family='sans-serif'>{title}</text><g transform='translate(0 {h}) scale(1 -1)'>");
    for (lp, fill) in std::iter::once((stock, "#eee")).chain(holes.iter().map(|h| (h, "#bbb"))) { let pts = lp.polyline(0.05); let d: Vec<String> = pts.iter().map(|p| format!("{:.3},{:.3}", p.x, p.y)).collect(); out += &format!("<polygon points='{}' fill='{fill}' stroke='black' stroke-width='0.3'/>", d.join(" ")); }
    let mut at = [f64::NAN; 3];
    for m in moves {
        if matches!(m.kind, MoveKind::Section { .. }) { continue; }
        if at[0].is_nan() { at = m.to; continue; }
        let flat = (at[2] - m.to[2]).abs() < 1e-9;
        let (col, w, dash) = match m.shown_role(at) {
            ShownMove::Rapid => ("#d32f2f", 0.25, " stroke-dasharray='1 0.7'"),
            ShownMove::Link => { if std::env::var_os("HIDELINKS").is_some() { at = m.to; continue; } ("#2e7d32", 0.25, "") }
            ShownMove::Ramp | ShownMove::Plunge | ShownMove::Retract => ("#ef6c00", 0.4, ""),
            ShownMove::LeadIn | ShownMove::LeadOut => ("#8e24aa", 0.3, ""),
            _ => ("#1565c0", 0.25, ""),
        };
        let on_level = (m.to[2] - z).abs() < 1e-9 || !flat || matches!(m.kind, MoveKind::Rapid);
        if on_level && ((m.to[0]-at[0]).abs() + (m.to[1]-at[1]).abs()) > 1e-9 {
            match &m.kind {
                MoveKind::Arc { center, ccw, .. } if flat => { let r = ((at[0]-center[0]).powi(2)+(at[1]-center[1]).powi(2)).sqrt(); out += &format!("<path d='M {:.3} {:.3} A {r:.3} {r:.3} 0 0 {} {:.3} {:.3}' fill='none' stroke='{col}' stroke-width='{w}'{dash}/>", at[0], at[1], if *ccw {1} else {0}, m.to[0], m.to[1]); }
                _ => out += &format!("<line x1='{:.3}' y1='{:.3}' x2='{:.3}' y2='{:.3}' stroke='{col}' stroke-width='{w}'{dash}/>", at[0], at[1], m.to[0], m.to[1]),
            }
        }
        at = m.to;
    }
    out += "</g><g font-size='3.2' font-family='sans-serif'><rect x='60' y='-17' width='4' height='1.2' fill='#1565c0'/><text x='65' y='-15.8'>cutting</text><rect x='78' y='-17' width='4' height='1.2' fill='#2e7d32'/><text x='83' y='-15.8'>link (tool down)</text><rect x='60' y='-14' width='4' height='1.2' fill='#d32f2f'/><text x='65' y='-12.8'>rapid</text><rect x='78' y='-14' width='4' height='1.2' fill='#ef6c00'/><text x='83' y='-12.8'>plunge / ramp</text></g>";
    out += "</svg>";
    out
}
#[test]
#[ignore]
fn adaptive_pictures() {
    let f = Feeds { spindle_rpm: 8000.0, cutting: 1000.0, plunge: 300.0, ramp: 500.0, coolant: solidcraft_cam_model::Coolant::Flood };
    let r = 3.0;
    let c = Cutter { radius: r, centre_cutting: None };
    let ae = std::env::var("AE").ok().and_then(|s| s.parse().ok()).unwrap_or(1.2);
    let stock = rect(0.0, 0.0, 100.0, 60.0);
    let shapes: Vec<(&str, Vec<Loop2>)> = vec![
        ("boss", vec![Loop2::circle(v(62.0, 28.0), 10.0)]),
        ("corner", vec![Loop2::circle(v(16.0, 15.0), 6.0)]),
        ("square-boss", vec![rect(40.0, 20.0, 60.0, 40.0)]),
    ];
    let tag = std::env::var("TAG").unwrap_or_else(|_| "now".into());
    for (name, bosses) in shapes {
        // Tool centre: up to r + 4 outside the stock, out of every boss by r.
        let floor = vec![region(rect(-r - 4.0, -r - 4.0, 100.0 + r + 4.0, 60.0 + r + 4.0), bosses.clone())];
        let tc = solidcraft_cam_toolpath::offset::offset_regions(&K, &floor, -r).unwrap();
        let air = vec![region(rect(-r - 4.0 + r, -r - 4.0 + r, 100.0 + 4.0, 60.0 + 4.0), vec![rect(-r - 0.01, -r - 0.01, 100.0 + r + 0.01, 60.0 + r + 0.01)])];
        let air = solidcraft_cam_toolpath::offset::offset_regions(&K, &air, -0.001).unwrap_or(air);
        let material = vec![region(stock.clone(), bosses.clone())];
        let entry = Entry { from: 0.0, ramp_angle: None, helix_diameter: None, retract_height: 5.0, clearance_height: 15.0, radial_stock: 0.0 };
        let t0 = std::time::Instant::now();
        let (m, found) = adaptive::clear_level_air(&K, Area::ToolCentre(&tc), Some(&material), c, -2.0, ae, &f, &entry, FrontStyle::default(), Stop::NEVER, &|_| {}, None, Some(&air)).unwrap();
        let secs = t0.elapsed().as_secs_f64();
        let len: f64 = { let mut at = [f64::NAN; 3]; let mut l = 0.0; for mv in &m { if matches!(mv.kind, MoveKind::Linear | MoveKind::Arc { .. }) && mv.shown_role(at) == ShownMove::Cut && (at[2] + 2.0).abs() < 1e-9 && (mv.to[2] + 2.0).abs() < 1e-9 { l += ((mv.to[0]-at[0]).powi(2)+(mv.to[1]-at[1]).powi(2)).sqrt(); } if !matches!(mv.kind, MoveKind::Section { .. }) { at = mv.to; } } l };
        let link: f64 = { let mut at = [f64::NAN; 3]; let mut l = 0.0; for mv in &m { if matches!(mv.kind, MoveKind::Linear | MoveKind::Arc { .. }) && mv.shown_role(at) == ShownMove::Link { l += ((mv.to[0]-at[0]).powi(2)+(mv.to[1]-at[1]).powi(2)).sqrt(); } if !matches!(mv.kind, MoveKind::Section { .. }) { at = mv.to; } } l };
        let mins: f64 = { let mut at = [f64::NAN; 3]; let mut t = 0.0; for mv in &m { if !at[0].is_nan() && matches!(mv.kind, MoveKind::Linear | MoveKind::Arc { .. }) && mv.feed > 0.0 { let d = ((mv.to[0]-at[0]).powi(2)+(mv.to[1]-at[1]).powi(2)+(mv.to[2]-at[2]).powi(2)).sqrt(); t += d / mv.feed; } if !matches!(mv.kind, MoveKind::Section { .. }) { at = mv.to; } } t };
        let lifts = m.windows(2).filter(|w| matches!(w[1].kind, MoveKind::Rapid) && w[1].to[2] > w[0].to[2] + 1e-6 && !matches!(w[0].kind, MoveKind::Rapid)).count();
        let title = format!("{name} ({tag}): {len:.0} mm cut, {link:.0} mm links, {lifts} lifts, {mins:.2} min feed, {} findings, {secs:.1} s", found.len());
        for fd in &found { eprintln!("FINDING {name}: {fd:?}"); }
        eprintln!("{title}");
        std::fs::write(format!("/tmp/adpics/{name}-{tag}.svg"), svg(&m, &stock, &bosses, -2.0, &title)).unwrap();
    }
}
