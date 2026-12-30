//! The tool form's picture: a side view of the tool in its holder, drawn for its kind, with each
//! size the form asks for dimensioned on it. The dimension of the field under the pointer or
//! with the keyboard lights up, so a programmer sees which length a box means (George,
//! 2026-12-06). Our own drawing, in the Hole dialog's figure style (`ui_kit::hole_figure`).

use cad_geom::det::DetMath;
use egui::{Color32, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};
use solidcraft_engine::doc::manufacture::model::ToolKind;
use solidcraft_theme::Tokens;

/// A size the tool form asks for, as dimensioned on the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolDim {
    Diameter,
    CornerRadius,
    TipAngle,
    TipDiameter,
    ThreadPitch,
    FluteLength,
    StickOut,
    ShankDiameter,
}

/// The tool's sizes as typed so far (mm, radians); 0 or not finite is not known yet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ToolSize {
    pub diameter: f64,
    pub corner_radius: f64,
    pub tip_angle: f64,
    pub tip_diameter: f64,
    pub flute_length: f64,
    pub stick_out: f64,
    pub shank_diameter: f64,
}

/// How the cutting end is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Square, or with small corner radii (a bull nose).
    Square {
        corners: bool,
    },
    Ball,
    /// A point of a chamfer mill, countersink or spot drill: the cone starts at the diameter.
    Cone {
        flat: bool,
    },
    /// A drill's point under a straight body.
    DrillPoint,
    /// A tap or thread mill: teeth along the sides.
    Thread,
}

/// The end drawn for a kind.
pub fn end_of(kind: ToolKind) -> End {
    match kind {
        ToolKind::BullNoseEndMill => End::Square { corners: true },
        ToolKind::BallEndMill | ToolKind::LollipopMill => End::Ball,
        ToolKind::ChamferMill | ToolKind::CounterSink => End::Cone { flat: true },
        ToolKind::SpotDrill | ToolKind::CenterDrill => End::Cone { flat: false },
        ToolKind::Drill | ToolKind::Reamer => End::DrillPoint,
        ToolKind::Tap | ToolKind::ThreadMill => End::Thread,
        _ => End::Square { corners: false },
    }
}

/// A small filled arrowhead at `tip`, pointing away from `from`.
fn head(p: &egui::Painter, tip: Pos2, from: Pos2, col: Color32) {
    let d = (tip - from).normalized();
    let n = vec2(-d.y, d.x);
    p.add(Shape::convex_polygon(vec![tip, tip - d * 6.0 + n * 2.5, tip - d * 6.0 - n * 2.5], col, Stroke::NONE));
}

/// A dimension line from `a` to `b` with arrowheads at both ends; returns its middle.
pub(crate) fn dimension(p: &egui::Painter, a: Pos2, b: Pos2, stroke: Stroke) -> Pos2 {
    p.line_segment([a, b], stroke);
    let d = (b - a).normalized();
    if a.distance(b) < 14.0 {
        head(p, a, a - d * 8.0, stroke.color);
        head(p, b, b + d * 8.0, stroke.color);
    } else {
        head(p, a, b, stroke.color);
        head(p, b, a, stroke.color);
    }
    a + (b - a) * 0.5
}

/// Draw the tool into `pic`; `slots` are the form's fields (which size, where, whether hot).
pub fn paint(p: &egui::Painter, pic: Rect, end: End, size: &ToolSize, slots: &[(ToolDim, Rect, bool)]) {
    let t = Tokens::get();
    let field = |d: ToolDim| slots.iter().find(|x| x.0 == d).map(|x| (x.1, x.2));
    let ink = |d: ToolDim| {
        let hot = field(d).is_some_and(|(_, h)| h);
        if hot { Stroke::new(1.8, t.form_primary) } else { Stroke::new(1.0, t.form_dim) }
    };
    // A leader from the lit dimension's point to its field's left edge (only that one: leaders
    // for every size would cross the picture).
    let leader = |d: ToolDim, from: Pos2| {
        if let Some((r, true)) = field(d) {
            let st = ink(d);
            p.line_segment([from, pos2(r.left() - 3.0, r.center().y)], Stroke::new(st.width.min(1.2), st.color));
            p.circle_filled(from, 2.2, st.color);
        }
    };
    let dim = |d: ToolDim, a: Pos2, b: Pos2| {
        if field(d).is_some() {
            let mid = dimension(p, a, b, ink(d));
            leader(d, mid);
        }
    };

    // Across: the axis and the half widths. Down: the holder face, the end of the flutes, the
    // start of the point, the tip. Drawn to the tool's own sizes where they are known, scaled to
    // fit; a size not known takes a usual proportion.
    let w = pic.width();
    let cx = pic.left() + w * 0.40;
    let face = pic.top() + pic.height() * 0.16;
    let room = (pic.bottom() - 16.0 - face).max(1.0);
    let known = |v: f64| (v.is_finite() && v > 0.0).then_some(v);
    let dia = known(size.diameter).unwrap_or(12.7);
    let shank = known(size.shank_diameter).unwrap_or(dia);
    let length = known(size.stick_out).unwrap_or(dia * 3.0).max(dia * 0.5);
    let flutes = known(size.flute_length).unwrap_or(length * 0.6).min(length);
    let widest = dia.max(shank) / 2.0;
    let scale = ((room as f64) / length).min((w as f64 * 0.20) / widest) as f32;
    let px = |mm: f64| (mm as f32 * scale).max(0.0);
    let rd = px(dia / 2.0).max(2.0);
    let rs = px(shank / 2.0).max(1.0);
    let tip = face + px(length);
    let reach = tip - face;
    let flute_top = tip - px(flutes).max(4.0).min(reach);
    let tan = |angle: f32| f64::from(angle).det_tan() as f32;
    let half_angle = |default: f64| (known(size.tip_angle).unwrap_or(default.to_radians()) / 2.0).clamp(0.05, 1.52) as f32;
    let tip_r = match end {
        End::Cone { flat: true } => px(known(size.tip_diameter).unwrap_or(0.0) / 2.0).min(rd * 0.9),
        _ => 0.0,
    };
    let point_h = match end {
        End::Cone { .. } => (rd - tip_r) / tan(half_angle(90.0)),
        End::DrillPoint => rd / tan(half_angle(118.0)),
        End::Ball => rd,
        _ => 0.0,
    }
    .min(tip - flute_top);
    let body_end = tip - point_h;
    let rc = match end {
        End::Square { corners } => match known(size.corner_radius) {
            Some(r) => px(r).min(rd),
            None if corners => rd * 0.35,
            None => 0.0,
        },
        _ => 0.0,
    };

    // The holder above its face, cut short.
    let holder = Rect::from_min_max(pos2(cx - w * 0.30, pic.top() + 2.0), pos2(cx + w * 0.30, face));
    let fill = t.form_dim.gamma_multiply(0.16);
    p.rect_filled(holder, 2.0, t.form_dim.gamma_multiply(0.30));
    p.rect_stroke(holder, 2.0, Stroke::new(1.0, t.form_dim), egui::StrokeKind::Inside);

    // The tool's outline, its right half top to bottom, then mirrored.
    let edge = Stroke::new(1.4, t.form_ink);
    let mut half: Vec<Pos2> = vec![pos2(rs, face), pos2(rs, flute_top - 4.0), pos2(rd, flute_top)];
    match end {
        End::Square { .. } => {
            half.push(pos2(rd, tip - rc));
            for k in 1..=6 {
                let a = std::f32::consts::FRAC_PI_2 * k as f32 / 6.0;
                half.push(pos2(rd - rc, tip - rc) + Vec2::angled(a) * rc);
            }
            half.push(pos2(0.0, tip));
        }
        End::Ball => {
            half.push(pos2(rd, body_end));
            for k in 1..=10 {
                let a = std::f32::consts::FRAC_PI_2 * k as f32 / 10.0;
                half.push(pos2(0.0, body_end) + Vec2::angled(a) * rd);
            }
        }
        End::Cone { .. } => {
            half.push(pos2(rd, body_end));
            half.push(pos2(tip_r, tip));
            half.push(pos2(0.0, tip));
        }
        End::DrillPoint => {
            half.push(pos2(rd, body_end));
            half.push(pos2(0.0, tip));
        }
        End::Thread => {
            // Teeth from the end of the shank to the end: a zigzag at the diameter.
            let teeth = 7;
            let (y0, y1) = (flute_top + 4.0, tip);
            for k in 0..=teeth * 2 {
                let y = y0 + (y1 - y0) * k as f32 / (teeth * 2) as f32;
                half.push(pos2(if k % 2 == 0 { rd } else { rd * 0.82 }, y));
            }
            half.push(pos2(0.0, tip));
        }
    }
    let right: Vec<Pos2> = half.iter().map(|q| pos2(cx + q.x, q.y)).collect();
    let left: Vec<Pos2> = half.iter().map(|q| pos2(cx - q.x, q.y)).collect();
    // Fill as horizontal bands between the two sides.
    for (a, b) in right.windows(2).zip(left.windows(2)) {
        let (&[ra, rb], &[la, lb]) = (a, b) else { continue };
        if rb.y > ra.y {
            p.add(Shape::convex_polygon(vec![la, ra, rb, lb], fill, Stroke::NONE));
        }
    }
    // The flutes: a few slanted lines over the fluted length.
    let flute_end = if matches!(end, End::Thread) { flute_top } else { body_end.min(tip - 2.0) };
    let mut y = flute_top + 6.0;
    while y + rd * 0.7 < flute_end {
        p.line_segment([pos2(cx - rd * 0.85, y + rd * 0.7), pos2(cx + rd * 0.85, y)], Stroke::new(0.8, t.form_dim));
        y += rd * 0.75;
    }
    p.add(Shape::line(right.clone(), edge));
    p.add(Shape::line(left.clone(), edge));
    p.line_segment([pos2(cx - rs, face), pos2(cx + rs, face)], Stroke::new(1.0, t.form_dim));
    // The axis.
    p.extend(Shape::dashed_line(&[pos2(cx, face - 6.0), pos2(cx, tip + 6.0)], Stroke::new(0.7, t.form_dim), 5.0, 3.0));

    // Dimensions. Across: the shank near the holder, the diameter under the tip. Down: the
    // flute length left of the tool, the stick-out right of it.
    dim(ToolDim::ShankDiameter, pos2(cx - rs, face + reach * 0.18), pos2(cx + rs, face + reach * 0.18));
    // Just under the tip (under the tip diameter's line when there is one), never off the picture.
    let dia_y = (tip + if tip_r > 0.0 { 16.0 } else { 10.0 }).min(pic.bottom() - 4.0);
    if field(ToolDim::Diameter).is_some() {
        for x in [cx - rd, cx + rd] {
            p.line_segment([pos2(x, flute_top + 2.0), pos2(x, dia_y + 2.0)], Stroke::new(0.6, t.form_dim.gamma_multiply(0.6)));
        }
    }
    dim(ToolDim::Diameter, pos2(cx - rd, dia_y), pos2(cx + rd, dia_y));
    let fx = cx - rd - 9.0;
    dim(ToolDim::FluteLength, pos2(fx, flute_top), pos2(fx, tip));
    let sx = cx + rd + 9.0;
    if field(ToolDim::StickOut).is_some() {
        p.line_segment([pos2(cx + rd, tip), pos2(sx + 3.0, tip)], Stroke::new(0.6, t.form_dim.gamma_multiply(0.6)));
    }
    dim(ToolDim::StickOut, pos2(sx, face), pos2(sx, tip));

    // The end's own sizes.
    if field(ToolDim::CornerRadius).is_some() {
        let st = ink(ToolDim::CornerRadius);
        let (c, r) = match end {
            End::Ball => (pos2(cx, body_end), rd),
            _ => (pos2(cx + rd - rc, tip - rc), rc.max(2.0)),
        };
        let at = |a: f32| c + Vec2::angled(a) * r;
        let arc: Vec<Pos2> = (0..=8).map(|k| at(std::f32::consts::FRAC_PI_2 * k as f32 / 8.0)).collect();
        p.add(Shape::line(arc, Stroke::new(st.width + 0.8, st.color)));
        let on = at(std::f32::consts::FRAC_PI_4);
        p.line_segment([c, on], st);
        head(p, on, c, st.color);
        leader(ToolDim::CornerRadius, on);
    }
    if field(ToolDim::TipAngle).is_some() && point_h > 0.0 {
        let st = ink(ToolDim::TipAngle);
        // The two flanks carried on past the tip as thin lines, the angle between them.
        let apex = match end {
            End::Cone { flat: true } => pos2(cx, tip + tip_r * point_h / (rd - tip_r).max(1.0)),
            _ => pos2(cx, tip),
        };
        let r = (point_h * 0.9).max(8.0);
        let flank = vec2(point_h.max(0.5), rd - tip_r).angle();
        let down = std::f32::consts::FRAC_PI_2;
        let a0 = down + std::f32::consts::PI - flank;
        let a1 = down + std::f32::consts::PI + flank;
        let at = |a: f32| apex + Vec2::angled(a) * r;
        let arc: Vec<Pos2> = (0..=12).map(|k| at(a0 + (a1 - a0) * k as f32 / 12.0)).collect();
        if let (Some(a), Some(b)) = (arc.first(), arc.last()) {
            head(p, *a, arc[2], st.color);
            head(p, *b, arc[10], st.color);
        }
        p.add(Shape::line(arc, st));
        leader(ToolDim::TipAngle, at(down + std::f32::consts::PI));
    }
    if tip_r > 0.0 {
        dim(ToolDim::TipDiameter, pos2(cx - tip_r, tip + 6.0), pos2(cx + tip_r, tip + 6.0));
    }
    if field(ToolDim::ThreadPitch).is_some() && matches!(end, End::Thread) {
        let st = ink(ToolDim::ThreadPitch);
        let step = (tip - flute_top - 4.0) / 7.0;
        let x = cx - rd - 6.0;
        let y0 = flute_top + 4.0 + step * 2.0;
        for y in [y0, y0 + step] {
            p.line_segment([pos2(cx - rd, y), pos2(x - 4.0, y)], Stroke::new(0.6, st.color));
        }
        let mid = dimension(p, pos2(x, y0), pos2(x, y0 + step), st);
        leader(ToolDim::ThreadPitch, mid);
    }
}

#[cfg(test)]
#[path = "manufacture_tool_figure_tests.rs"]
mod tests;
