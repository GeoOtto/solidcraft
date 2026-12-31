//! The hover pictures of New Setup, the fixtures, the Tools panel, Simulate and Post. The ones of
//! the toolpath forms, and the pen that draws them all, are in [`crate::manufacture_hover_pictures`].

use egui::Color32;

use crate::manufacture_hover_pictures::{End, HALF, OFF, ON, Pen, Picture, SAME_SIZE, WIDTH, drill_down, plate, stylus};

// ---- The stock and the part ----

/// A block on the slant: its three faces, `w` by `d` by `h`, its near bottom corner at (`x`, `y`).
pub(crate) fn slab(p: &Pen<'_>, x: f32, y: f32, [w, d, h]: [f32; 3], fill: Color32, edge: Color32) {
    let at = |u: f32, v: f32, z: f32| (x + (u - v) * 0.87, y - (u + v) * 0.5 - z);
    let dark = fill.lerp_to_gamma(p.c.ground, 0.35);
    p.convex(&[at(0.0, 0.0, 0.0), at(w, 0.0, 0.0), at(w, 0.0, h), at(0.0, 0.0, h)], dark, Some(edge));
    p.convex(&[at(0.0, 0.0, 0.0), at(0.0, d, 0.0), at(0.0, d, h), at(0.0, 0.0, h)], fill.lerp_to_gamma(p.c.ground, 0.18), Some(edge));
    p.convex(&[at(0.0, 0.0, h), at(w, 0.0, h), at(w, d, h), at(0.0, d, h)], fill, Some(edge));
}

fn shape_box(p: &Pen<'_>) {
    slab(p, 134.0, 118.0, [80.0, 60.0, 34.0], p.c.stock, p.c.stock_edge);
}

fn shape_round(p: &Pen<'_>, tube: bool) {
    let (x, top, bottom, r) = (140.0, 42.0, 98.0, 44.0);
    let ring = |y: f32, r: f32, a: f32, b: f32| Pen::arc(x, 0.0, r, a, b).into_iter().map(|(x, k)| (x, y + k * 0.42)).collect::<Vec<_>>();
    let dark = p.c.stock.lerp_to_gamma(p.c.ground, 0.25);
    p.band(&ring(top, r, 180.0, 0.0), &ring(bottom, r, 180.0, 0.0), dark);
    p.convex(&ring(top, r, 0.0, 354.0), p.c.stock, Some(p.c.stock_edge));
    if tube {
        p.convex(&ring(top, r * 0.5, 0.0, 354.0), p.c.ground, Some(p.c.stock_edge));
    }
    p.arrow((210.0, 98.0), (210.0, 34.0), p.c.mark);
}

fn shape_dovetail(p: &Pen<'_>) {
    p.stock(88.0, 24.0, 104.0, 58.0);
    p.convex(&[(116.0, 82.0), (164.0, 82.0), (174.0, 104.0), (106.0, 104.0)], p.c.stock, Some(p.c.stock_edge));
    p.line(&[(116.0, 82.0), (106.0, 104.0), (174.0, 104.0), (164.0, 82.0)], 3.0, p.c.mark);
    p.convex(&[(60.0, 82.0), (112.0, 82.0), (100.0, 110.0), (60.0, 110.0)], p.c.vise, Some(p.c.vise_edge));
    p.convex(&[(168.0, 82.0), (220.0, 82.0), (220.0, 110.0), (180.0, 110.0)], p.c.vise, Some(p.c.vise_edge));
}

fn shape_last(p: &Pen<'_>, after: bool) {
    if after {
        for (x, y, w, h) in [(24.0, 76.0, 90.0, 34.0), (24.0, 50.0, 28.0, 27.0), (86.0, 50.0, 28.0, 27.0)] {
            p.rect(x, y, w, h, p.c.stock);
        }
        p.line(
            &[(24.0, 50.0), (52.0, 50.0), (52.0, 77.0), (86.0, 77.0), (86.0, 50.0), (114.0, 50.0), (114.0, 110.0), (24.0, 110.0), (24.0, 50.0)],
            1.3,
            p.c.stock_edge,
        );
    } else {
        p.stock(24.0, 50.0, 90.0, 60.0);
        p.tool(End::Flat, 69.0, 50.0, 17.0, 34.0);
    }
}

fn shape_other(p: &Pen<'_>) {
    p.convex(
        &[(66.0, 66.0), (78.0, 30.0), (128.0, 18.0), (196.0, 26.0), (216.0, 70.0), (204.0, 112.0), (92.0, 118.0)],
        p.c.stock,
        Some(p.c.stock_edge),
    );
    p.part(98.0, 42.0, 88.0, 58.0);
    p.part_word(142.0, 71.0);
}

/// Stock over and under the part, the asked ends lit.
fn extra(p: &Pen<'_>, top: bool, bottom: bool) {
    let (l, r) = (70.0, 210.0);
    p.stock(l, 24.0, r - l, 92.0);
    p.part(l + 14.0, 44.0, r - l - 28.0, 52.0);
    p.part_word(140.0, 70.0);
    for (on, a, b) in [(top, 24.0, 44.0), (bottom, 96.0, 116.0)] {
        if on {
            p.dashed((l, a), (240.0, a), p.c.mark);
            p.dashed((l, b), (240.0, b), p.c.mark);
            p.size((230.0, a), (230.0, b));
        }
    }
}

fn saw(p: &Pen<'_>, cut: bool) {
    p.stock(14.0, 52.0, if cut { 62.0 } else { 110.0 }, 52.0);
    if cut {
        p.block(92.0, 60.0, 34.0, 52.0, p.c.stock.gamma_multiply(0.4), p.c.stock_edge);
        p.cross(109.0, 86.0);
    }
    p.dashed((82.0, 26.0), (82.0, 126.0), p.c.mark);
}

fn through_it(p: &Pen<'_>, fill: Color32, edge: Color32, solid: bool) {
    p.part(34.0, 40.0, 60.0, 50.0);
    let shade = if solid { fill } else { fill.gamma_multiply(0.35) };
    p.block(52.0, 58.0, 72.0, 58.0, shade, edge);
}

// ---- Zero and the axes ----

/// The three axes from (`x`, `y`), the lit one orange: 0 X, 1 Y, 2 Z, anything else none.
fn axes(p: &Pen<'_>, x: f32, y: f32, lit: u8) {
    let c = |i: u8, own: Color32| if lit == i { p.c.mark } else { own };
    p.arrow((x, y), (x + 45.0, y - 26.0), c(0, p.c.bad));
    p.arrow((x, y), (x - 40.0, y - 23.0), c(1, p.c.good));
    p.arrow((x, y), (x, y - 52.0), c(2, p.c.tool_light));
    p.disc(x, y, 4.5, p.c.path, Some((1.6, p.c.on_light)));
}

fn zero_pick(p: &Pen<'_>, picked: bool) {
    slab(p, 66.0, 128.0, [56.0, 50.0, 30.0], p.c.part, p.c.part_edge);
    if picked {
        axes(p, 66.0, 98.0, 9);
    } else {
        p.disc(66.0, 98.0, 5.0, p.c.mark, Some((1.6, p.c.path)));
        p.pointer(66.0, 98.0);
    }
}

pub(crate) fn axis_pick(p: &Pen<'_>, lit: u8) {
    slab(p, 134.0, 130.0, [66.0, 52.0, 26.0], p.c.part, p.c.part_edge);
    axes(p, 134.0, 104.0, lit);
}

pub(crate) fn flipped(p: &Pen<'_>, back: bool) {
    p.part(29.0, 64.0, 80.0, 40.0);
    let (a, b) = if back { (109.0, 29.0) } else { (29.0, 109.0) };
    p.arrow((a, 46.0), (b, 46.0), p.c.mark);
    p.disc(a, 46.0, 4.5, p.c.path, None);
}

fn zero_meets(p: &Pen<'_>, step: usize) {
    let (x, y) = (69.0, 74.0);
    slab(p, x, y + 44.0, [56.0, 50.0, 44.0], p.c.part, p.c.part_edge);
    let at = |u: f32, v: f32, z: f32| (x + (u - v) * 0.87, y + 44.0 - (u + v) * 0.5 - z);
    let lit = p.c.mark.gamma_multiply(0.75);
    if step == 0 {
        p.convex(&[at(0.0, 0.0, 44.0), at(56.0, 0.0, 44.0), at(56.0, 50.0, 44.0), at(0.0, 50.0, 44.0)], lit, None);
        p.convex(&[at(0.0, 0.0, 0.0), at(56.0, 0.0, 0.0), at(56.0, 0.0, 44.0), at(0.0, 0.0, 44.0)], lit, None);
        p.convex(&[at(0.0, 0.0, 0.0), at(0.0, 50.0, 0.0), at(0.0, 50.0, 44.0), at(0.0, 0.0, 44.0)], lit, None);
    }
    p.disc(x, y, 6.0, p.c.mark, Some((2.0, p.c.path)));
}

fn zero_away(p: &Pen<'_>, up: bool) {
    p.part(20.0, 78.0, 70.0, 44.0);
    p.disc(20.0, 78.0, 4.0, p.c.shank_dark, None);
    let y = if up { 44.0 } else { 110.0 };
    p.dashed((20.0, 78.0), (126.0, 78.0), p.c.path);
    p.dashed((20.0, y), (126.0, y), p.c.mark);
    p.disc(20.0, y, 5.0, p.c.mark, Some((1.6, p.c.path)));
    p.size((110.0, 78.0), (110.0, y));
}

// ---- Vises, seen from the end of the jaws ----

/// A vise: its bed and two jaws, `open` apart around the middle of a wide picture.
pub(crate) fn jaws(p: &Pen<'_>, open: f32, high: f32) {
    let (mid, bed) = (140.0, 104.0);
    p.vise(mid - open / 2.0 - 58.0, bed, open + 116.0, 22.0);
    p.vise(mid - open / 2.0 - 40.0, bed - high, 40.0, high);
    p.vise(mid + open / 2.0, bed - high, 40.0, high);
}

fn on_parallels(p: &Pen<'_>, sizes: bool) {
    jaws(p, 84.0, 44.0);
    p.block(100.0, 80.0, 9.0, 24.0, p.c.shank, p.c.shank_dark);
    p.block(171.0, 80.0, 9.0, 24.0, p.c.shank, p.c.shank_dark);
    p.stock(98.0, 30.0, 84.0, 50.0);
    p.size((140.0, 80.0), (140.0, 104.0));
    if sizes {
        p.size((100.0, 92.0), (109.0, 92.0));
    }
}

fn gripper(p: &Pen<'_>) {
    jaws(p, 84.0, 44.0);
    p.stock(98.0, 24.0, 84.0, 56.0);
    for (x, s) in [(98.0, 1.0), (182.0, -1.0)] {
        for k in 0..3 {
            let y = 62.0 + k as f32 * 6.0;
            p.convex(&[(x, y), (x + 6.0 * s, y + 3.0), (x, y + 6.0)], p.c.mark, None);
        }
        p.rect(if s > 0.0 { x } else { x - 10.0 }, 80.0, 10.0, 24.0, p.c.mark);
    }
}

pub(crate) fn soft_jaws(p: &Pen<'_>, cut: bool) {
    // Seen from above.
    let (top, low) = (14.0, 78.0);
    p.vise(16.0, top, 106.0, 44.0);
    p.vise(16.0, low, 106.0, 44.0);
    if cut {
        p.disc(69.0, 68.0, 34.0, p.c.part, Some((2.6, p.c.mark)));
        p.part_word(69.0, 68.0);
    } else {
        p.dashed((16.0, 58.0), (122.0, 58.0), p.c.path);
        p.dashed((16.0, 78.0), (122.0, 78.0), p.c.path);
    }
}

fn reversed(p: &Pen<'_>, turned: bool) {
    p.vise(4.0, 104.0, 130.0, 22.0);
    let open: f32 = if turned { 92.0 } else { 44.0 };
    for s in [-1.0_f32, 1.0] {
        let bolt = 69.0 + s * 39.0;
        // The jaw's tall side stands toward the part, on the same bolt either way.
        let near = 69.0 + s * open / 2.0;
        let far = bolt + (bolt - near);
        let (l, r) = (near.min(far), near.max(far));
        p.vise(l, 86.0, r - l, 18.0);
        let tall = if s < 0.0 { near - 12.0 } else { near };
        p.block(tall, 62.0, 12.0, 42.0, if turned { p.c.mark } else { p.c.vise }, p.c.vise_edge);
        p.disc(bolt, 95.0, 4.0, p.c.shank, Some((1.2, p.c.shank_dark)));
    }
    p.stock(69.0 - open / 2.0, 46.0, open, 40.0);
}

/// Three vises from above, each with a part in it.
fn three_vises(p: &Pen<'_>, words: [&str; 3], lit: bool) {
    for (k, word) in words.into_iter().enumerate() {
        let x = 16.0 + k as f32 * 86.0;
        p.vise(x, 14.0, 76.0, 26.0);
        p.vise(x, 88.0, 76.0, 26.0);
        p.part(x + 12.0, 40.0, 52.0, 48.0);
        p.word(x + 38.0, 64.0, word, p.c.on_light);
        if lit || k == 0 {
            p.line(&[(x + 12.0, 40.0), (x + 64.0, 40.0), (x + 64.0, 88.0), (x + 12.0, 88.0), (x + 12.0, 40.0)], 2.6, p.c.mark);
        }
    }
}

fn run_order(p: &Pen<'_>, by_part: bool) {
    for k in 0..3 {
        let x = 9.0 + k as f32 * 42.0;
        p.part(x, 78.0, 36.0, 36.0);
        for (i, r) in [9.0, 5.0].into_iter().enumerate() {
            let y = 30.0 + i as f32 * 26.0;
            let step = if by_part { k * 2 + i + 1 } else { i * 3 + k + 1 };
            p.disc(x + 18.0, y, 11.0, if i == 0 { p.c.tool } else { p.c.mark }, Some((1.2, p.c.path)));
            let _ = r;
            p.word(x + 18.0, y, &step.to_string(), if i == 0 { p.c.path } else { p.c.on_light });
        }
    }
}

/// Where a vise stands to the part, from above: moved along its jaws or across them.
fn joined(p: &Pen<'_>, along: f32, across: f32) {
    let (x, y) = (69.0 + along, 69.0 + across);
    // The jaws open as far as the part needs from the middle of the vise.
    let half = 22.0 + across;
    p.vise(x - 40.0, y - half - 26.0, 80.0, 26.0);
    p.vise(x - 40.0, y + half, 80.0, 26.0);
    p.part(39.0, 47.0, 60.0, 44.0);
    p.disc(69.0, 69.0, 4.5, p.c.path, None);
    if along != 0.0 {
        p.dashed((69.0, 6.0), (69.0, 132.0), p.c.path);
        p.dashed((x, 6.0), (x, 132.0), p.c.mark);
        p.size((69.0, 34.0), (x, 34.0));
    }
    if across != 0.0 {
        p.dashed((6.0, 69.0), (132.0, 69.0), p.c.path);
        p.dashed((6.0, y), (132.0, y), p.c.mark);
        p.size((124.0, 69.0), (124.0, y));
    }
}

pub(crate) fn join_pick(p: &Pen<'_>, done: bool) {
    let y = if done { 73.0 } else { 98.0 };
    p.vise(24.0, y, 90.0, 26.0);
    p.part(39.0, 28.0, 60.0, 45.0);
    p.disc(69.0, 73.0, 5.0, p.c.mark, Some((1.6, p.c.path)));
    if !done {
        p.disc(69.0, y, 5.0, p.c.mark, Some((1.6, p.c.path)));
        p.arrow((82.0, y - 3.0), (82.0, 77.0), p.c.mark);
    }
}

fn grip(p: &Pen<'_>) {
    jaws(p, 84.0, 44.0);
    p.stock(98.0, 26.0, 84.0, 58.0);
    p.dashed((98.0, 60.0), (246.0, 60.0), p.c.mark);
    p.dashed((98.0, 84.0), (246.0, 84.0), p.c.mark);
    p.size((234.0, 60.0), (234.0, 84.0));
}

fn beside_on_table(p: &Pen<'_>) {
    p.rect(0.0, 112.0, WIDTH, 26.0, p.c.holder);
    p.part(24.0, 74.0, 70.0, 38.0);
    p.tool(End::Flat, 60.0, 74.0, 13.0, 36.0);
    p.vise(180.0, 60.0, 60.0, 52.0);
    p.line(&[(170.0, 112.0), (170.0, 50.0), (250.0, 50.0), (250.0, 112.0)], 2.4, p.c.mark);
}

fn fixed_side(p: &Pen<'_>, back: bool) {
    p.vise(24.0, 16.0, 90.0, 28.0);
    p.vise(24.0, 86.0, 90.0, 28.0);
    p.stock(38.0, 44.0, 62.0, 42.0);
    let y = if back { 16.0 } else { 86.0 };
    p.block(24.0, y, 90.0, 28.0, p.c.mark, p.c.vise_edge);
    // Where the operator stands.
    p.disc(69.0, 128.0, 5.0, p.c.path, None);
}

fn zero_in_vise(p: &Pen<'_>, bed: bool) {
    jaws(p, 84.0, 44.0);
    p.stock(98.0, 30.0, 84.0, 74.0);
    if bed {
        p.line(&[(80.0, 104.0), (200.0, 104.0)], 3.2, p.c.mark);
        p.arrow((140.0, 104.0), (140.0, 44.0), p.c.tool_dark);
        p.disc(140.0, 104.0, 5.5, p.c.mark, Some((1.8, p.c.path)));
    } else {
        p.line(&[(98.0, 56.0), (98.0, 104.0), (150.0, 104.0)], 3.2, p.c.mark);
        p.disc(98.0, 104.0, 5.5, p.c.mark, Some((1.8, p.c.path)));
    }
}

// ---- Tools ----

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Size {
    Diameter,
    Corner,
    Flutes,
    Shank,
    StickOut,
    Pitch,
    TipAngle,
    TipFlat,
}

pub(crate) fn tool_size(p: &Pen<'_>, what: Size) {
    let (x, tip, r, flutes) = (140.0, 118.0, 24.0, 50.0);
    match what {
        Size::TipAngle | Size::TipFlat => p.tool(End::Point, x, tip, r, flutes),
        _ => p.tool(End::Flat, x, tip, r, flutes),
    }
    match what {
        Size::Diameter => {
            p.dashed((x - r, 60.0), (x - r, 134.0), p.c.mark);
            p.dashed((x + r, 60.0), (x + r, 134.0), p.c.mark);
            p.size((x - r, 129.0), (x + r, 129.0));
        }
        Size::Corner => {
            let c = 11.0;
            p.convex(&[(x + r - c, tip + 1.0), (x + r + 1.0, tip + 1.0), (x + r + 1.0, tip - c)], p.c.ground, None);
            p.convex(
                &{
                    let mut pts = vec![(x + r - c, tip - c)];
                    pts.extend(Pen::arc(x + r - c, tip - c, c, 0.0, 90.0));
                    pts
                },
                p.c.tool,
                None,
            );
            p.line(&Pen::arc(x + r - c, tip - c, c, 0.0, 90.0), 3.4, p.c.mark);
            p.arrow((x + 62.0, tip - 34.0), (x + r + 1.0, tip - 5.0), p.c.mark);
        }
        Size::Flutes => {
            p.dashed((x, tip - flutes), (212.0, tip - flutes), p.c.mark);
            p.dashed((x, tip), (212.0, tip), p.c.mark);
            p.size((202.0, tip - flutes), (202.0, tip));
        }
        Size::Shank => p.size((x - r, 34.0), (x + r, 34.0)),
        Size::StickOut => {
            p.holder(x, 26.0, 44.0);
            p.dashed((x, 26.0), (222.0, 26.0), p.c.mark);
            p.dashed((x, tip), (222.0, tip), p.c.mark);
            p.size((212.0, 26.0), (212.0, tip));
        }
        Size::Pitch => {
            for k in 0..4 {
                let y = tip - 6.0 - k as f32 * 12.0;
                p.convex(&[(x + r - 1.0, y - 5.0), (x + r + 9.0, y), (x + r - 1.0, y + 5.0)], p.c.tool, Some(p.c.tool_light));
            }
            p.dashed((x + r + 9.0, 100.0), (212.0, 100.0), p.c.mark);
            p.dashed((x + r + 9.0, 88.0), (212.0, 88.0), p.c.mark);
            p.size((204.0, 88.0), (204.0, 100.0));
        }
        Size::TipAngle => {
            p.line(&[(x - 34.0, tip - 34.0), (x, tip), (x + 34.0, tip - 34.0)], 2.2, p.c.mark);
            p.line(&Pen::arc(x, tip, 42.0, -135.0, -45.0), 2.8, p.c.mark);
        }
        Size::TipFlat => {
            p.rect(x - 12.0, tip - 9.0, 24.0, 12.0, p.c.ground);
            p.size((x - 9.0, tip + 2.0), (x + 9.0, tip + 2.0));
        }
    }
}

pub(crate) fn one_tool(p: &Pen<'_>, end: End) {
    p.tool(end, 140.0, 118.0, 20.0, 74.0);
}

pub(crate) fn two_mills(p: &Pen<'_>) {
    p.tool(End::Flat, 110.0, 118.0, 20.0, 56.0);
    p.tool(End::Flat, 172.0, 118.0, 13.0, 40.0);
}

fn spot(p: &Pen<'_>) {
    p.rect(0.0, 108.0, WIDTH, 30.0, p.c.part);
    p.tool(End::Point, 140.0, 118.0, 22.0, 40.0);
}

pub(crate) fn tap(p: &Pen<'_>, reamer: bool) {
    let (x, tip) = (140.0, 122.0);
    p.rect(x - 9.0, -4.0, 18.0, 60.0, p.c.shank);
    p.rect(x - 16.0, 50.0, 32.0, tip - 50.0, p.c.tool);
    for k in 0..9 {
        let y = 54.0 + k as f32 * 7.5;
        if reamer {
            let x = x - 13.0 + k as f32 * 3.4;
            p.line(&[(x, 52.0), (x, tip)], 1.5, if k % 2 == 0 { p.c.tool_dark } else { p.c.tool_light });
        } else {
            p.line(&[(x - 18.0, y + 2.0), (x + 18.0, y - 2.0)], 2.6, if k % 2 == 0 { p.c.tool_light } else { p.c.tool_dark });
        }
    }
}

pub(crate) fn corner_fit(p: &Pen<'_>, fits: bool) {
    let r = 26.0;
    p.rect(0.0, 0.0, HALF, HALF, p.c.part);
    p.rect(20.0 + r, 20.0, HALF, HALF, p.c.ground);
    p.rect(20.0, 20.0 + r, HALF, HALF, p.c.ground);
    p.disc(20.0 + r, 20.0 + r, r, p.c.ground, None);
    p.line(&Pen::arc(20.0 + r, 20.0 + r, r, 180.0, 270.0), 3.0, p.c.mark);
    if fits {
        p.mill(20.0 + 22.0, 20.0 + 22.0, 20.0);
        p.tick(100.0, 100.0);
    } else {
        p.mill(20.0 + 44.0, 20.0 + 44.0, 44.0);
        p.cross(30.0, 30.0);
    }
}

// ---- Simulate ----

/// The bar along the bottom of the view, played to `at` of its length, with a red mark or two.
fn bar(p: &Pen<'_>, y: f32, at: f32, marks: bool) {
    let (l, r) = (16.0, WIDTH - 16.0);
    p.line(&[(l, y), (r, y)], 5.0, p.c.holder);
    p.line(&[(l, y), (l + (r - l) * at, y)], 5.0, p.c.tool);
    if marks {
        for k in [0.34, 0.78] {
            p.line(&[(l + (r - l) * k, y - 8.0), (l + (r - l) * k, y + 8.0)], 4.0, p.c.bad);
        }
    }
    p.disc(l + (r - l) * at, y, 8.0, p.c.path, None);
}

fn cutting(p: &Pen<'_>, at: f32) {
    let x = 30.0 + 200.0 * at;
    p.stock(30.0, 52.0, 220.0, 44.0);
    p.rect(29.0, 51.0, x - 13.0, 16.0, p.c.ground);
    p.tool(End::Flat, x, 67.0, 14.0, 32.0);
}

fn watch(p: &Pen<'_>, marks: bool, at: f32) {
    cutting(p, at);
    bar(p, 120.0, at, marks);
}

fn click_mark(p: &Pen<'_>) {
    watch(p, true, 0.34);
    p.pointer(16.0 + 248.0 * 0.34, 121.0);
}

fn drag_bar(p: &Pen<'_>) {
    watch(p, false, 0.55);
    let x = 16.0 + 248.0 * 0.55;
    p.arrow((x + 12.0, 106.0), (x + 46.0, 106.0), p.c.mark);
    p.arrow((x - 12.0, 106.0), (x - 46.0, 106.0), p.c.mark);
}

fn play(p: &Pen<'_>, pause: bool) {
    cutting(p, 0.5);
    if pause {
        p.rect(126.0, 106.0, 10.0, 26.0, p.c.mark);
        p.rect(144.0, 106.0, 10.0, 26.0, p.c.mark);
    } else {
        p.convex(&[(128.0, 104.0), (156.0, 119.0), (128.0, 134.0)], p.c.mark, None);
    }
}

fn speed(p: &Pen<'_>, fast: bool) {
    p.stock(10.0, 72.0, 118.0, 36.0);
    p.tool(End::Flat, 50.0, 72.0, 13.0, 34.0);
    for k in 0..if fast { 4 } else { 1 } {
        let x = 74.0 + k as f32 * 13.0;
        p.line(&[(x, 44.0), (x + 8.0, 53.0), (x, 62.0)], 4.0, p.c.mark);
    }
}

fn plays(p: &Pen<'_>, code: bool) {
    if code {
        for (k, line) in ["G00 X1. Y.5", "Z.1", "G01 Z-.25 F20.", "X3.5 F60.", "Y2."].into_iter().enumerate() {
            let y = 26.0 + k as f32 * 21.0;
            if k == 3 {
                p.rect(6.0, y - 10.0, 126.0, 20.0, p.c.mark);
            }
            p.word(69.0, y, line, if k == 3 { p.c.on_light } else { p.c.path });
        }
    } else {
        p.stock(14.0, 60.0, 110.0, 56.0);
        p.line(&[(24.0, 20.0), (24.0, 74.0), (112.0, 74.0), (112.0, 100.0), (44.0, 100.0)], 2.8, p.c.mark);
        p.disc(44.0, 100.0, 5.0, p.c.path, None);
    }
}

fn lines_shown(p: &Pen<'_>, tail: bool) {
    p.stock(8.0, 8.0, 122.0, 122.0);
    let rows = 6;
    for k in 0..rows {
        let y = 20.0 + k as f32 * 19.0;
        if !tail || k == 3 {
            let end = if tail { 82.0 } else { 122.0 };
            p.line(&[(if tail { 34.0 } else { 16.0 }, y), (end, y)], 2.8, p.c.tool_dark);
        }
    }
    p.mill(82.0, 77.0, 13.0);
}

pub(crate) fn machine(p: &Pen<'_>, shown: bool) {
    if shown {
        p.block(46.0, 4.0, 46.0, 40.0, p.c.holder, p.c.shank_dark);
        p.block(14.0, 4.0, 18.0, 122.0, p.c.holder, p.c.shank_dark);
        p.rect(30.0, 14.0, 18.0, 16.0, p.c.holder);
        p.block(32.0, 112.0, 102.0, 16.0, p.c.holder, p.c.shank_dark);
    }
    p.vise(48.0, 100.0, 42.0, 12.0);
    p.part(52.0, 82.0, 34.0, 18.0);
    let (x, tip) = (69.0, 82.0);
    p.rect(x - 7.0, tip - 38.0, 14.0, 20.0, p.c.shank);
    p.rect(x - 7.0, tip - 20.0, 14.0, 20.0, p.c.tool);
}

// ---- Post ----

pub(crate) fn folder(p: &Pen<'_>, x: f32, y: f32, c: Color32) {
    p.convex(&[(x, y), (x + 20.0, y), (x + 26.0, y + 7.0), (x, y + 7.0)], c, None);
    p.rect(x, y + 6.0, 56.0, 34.0, c);
}

fn sheet(p: &Pen<'_>, x: f32, y: f32, name: &str) {
    p.convex(&[(x, y), (x + 60.0, y), (x + 72.0, y + 12.0), (x + 72.0, y + 34.0), (x, y + 34.0)], p.c.path, None);
    p.word(x + 36.0, y + 20.0, name, p.c.on_light);
}

/// A toolpath on its stock, and what Post writes of it: the program and the setup sheet.
fn posts(p: &Pen<'_>) {
    p.stock(10.0, 58.0, 92.0, 48.0);
    p.line(&[(20.0, 24.0), (20.0, 70.0), (92.0, 70.0), (92.0, 92.0), (40.0, 92.0)], 2.8, p.c.tool_dark);
    p.disc(40.0, 92.0, 5.0, p.c.path, None);
    p.arrow((112.0, 69.0), (146.0, 69.0), p.c.mark);
    p.rect(156.0, 14.0, 112.0, 62.0, p.c.path);
    for (k, line) in ["G54", "G01 X2.5 F60."].into_iter().enumerate() {
        p.word(212.0, 32.0 + k as f32 * 24.0, line, p.c.on_light);
    }
    p.rect(156.0, 86.0, 112.0, 42.0, p.c.path);
    p.vise(166.0, 108.0, 36.0, 14.0);
    p.part(174.0, 96.0, 20.0, 14.0);
    for y in [98.0, 107.0, 116.0] {
        p.line(&[(212.0, y), (258.0, y)], 2.4, p.c.holder);
    }
}

fn to_folder(p: &Pen<'_>, at_machine: bool) {
    sheet(p, 14.0, 52.0, "OP50");
    p.arrow((96.0, 69.0), (134.0, 69.0), p.c.mark);
    if at_machine {
        p.block(146.0, 20.0, 116.0, 100.0, p.c.holder, p.c.shank_dark);
        p.rect(158.0, 34.0, 58.0, 60.0, p.c.ground);
        p.rect(226.0, 34.0, 24.0, 30.0, p.c.tool_light);
        folder(p, 160.0, 50.0, p.c.stock);
    } else {
        folder(p, 156.0, 46.0, p.c.stock);
        p.part_word(184.0, 74.0);
    }
}

pub(crate) fn names(p: &Pen<'_>, which: u8) {
    p.part(24.0, 18.0, 90.0, 40.0);
    if which == 0 {
        p.rect(24.0, 18.0, 90.0, 18.0, p.c.mark);
    }
    if which == 1 {
        p.tick(69.0, 38.0);
    }
    sheet(
        p,
        33.0,
        82.0,
        match which {
            0 => "OP50R1",
            1 => "OP50",
            2 => "OP50B",
            _ => "1234_OP50",
        },
    );
}

fn number(p: &Pen<'_>, text: &str) {
    p.rect(40.0, 18.0, 200.0, 104.0, p.c.path);
    p.word(140.0, 38.0, "%", p.c.on_light);
    p.rect(70.0, 52.0, 140.0, 26.0, p.c.mark);
    p.word(140.0, 65.0, text, p.c.on_light);
    p.word(140.0, 96.0, "G20 G17 G90", p.c.on_light);
}

// ---- The kinds of move ----

/// A path from the side: across, down, down a ramp, along the floor and up. The lit piece is orange.
fn move_down(p: &Pen<'_>, lit: usize) {
    p.stock(20.0, 56.0, 240.0, 82.0);
    let at = [(28.0, 22.0), (84.0, 22.0), (84.0, 66.0), (128.0, 100.0), (206.0, 100.0), (206.0, 22.0)];
    p.convex(&[(76.0, 55.0), (76.0, 72.0), (120.0, 108.0), (214.0, 108.0), (214.0, 55.0)], p.c.ground, None);
    for (k, ends) in at.windows(2).enumerate() {
        let (from, to) = (ends[0], ends[1]);
        if k == lit {
            p.arrow(from, to, p.c.mark);
        } else if k == 0 {
            p.dashed(from, to, p.c.path);
        } else {
            p.line(&[from, to], 1.8, p.c.path);
        }
    }
}

/// A path from above: curving onto a wall, along it, curving off, and over to the next pass.
fn move_across(p: &Pen<'_>, lit: usize) {
    p.rect(0.0, 0.0, WIDTH, 34.0, p.c.part);
    let lead_in = Pen::arc(84.0, 82.0, 32.0, 180.0, 270.0);
    let lead_out = Pen::arc(188.0, 82.0, 32.0, 270.0, 360.0);
    let pieces: [Vec<(f32, f32)>; 4] =
        [lead_in, vec![(84.0, 50.0), (188.0, 50.0)], lead_out, vec![(220.0, 82.0), (220.0, 116.0), (52.0, 116.0), (52.0, 82.0)]];
    // Climb cutting: the wall is on the right of the way the tool goes.
    let pieces = pieces.map(|piece| piece.into_iter().map(|(x, y)| (WIDTH - x, y)).collect::<Vec<_>>());
    for (k, piece) in pieces.iter().enumerate() {
        let on = k == lit;
        p.line(piece, if on { 3.4 } else { 1.8 }, if on { p.c.mark } else { p.c.path });
    }
    if let Some(&(x, y)) = pieces.get(lit).and_then(|piece| piece.first()) {
        p.mill(x, y, 13.0);
    }
}

fn behind(p: &Pen<'_>, faint: bool) {
    p.part(40.0, 12.0, 58.0, 114.0);
    for k in 0..4 {
        let y = 26.0 + k as f32 * 20.0;
        p.line(&[(4.0, y), (39.0, y)], 4.0, p.c.mark);
        p.line(&[(99.0, y), (134.0, y)], 4.0, p.c.mark);
        if faint {
            p.line(&[(40.0, y), (98.0, y)], 4.0, p.c.mark.gamma_multiply(0.55));
        }
    }
    // One in front of the wall is drawn whole either way.
    p.line(&[(4.0, 110.0), (134.0, 110.0)], 4.0, p.c.mark);
}

// ---- Castings and the stock's place ----

pub(crate) fn casting_fill(p: &Pen<'_>, filled: bool) {
    p.stock(14.0, 40.0, 110.0, 66.0);
    if filled {
        p.rect(48.0, 41.0, 42.0, 34.0, p.c.mark);
    } else {
        p.rect(48.0, 39.0, 42.0, 36.0, p.c.ground);
        p.pointer(69.0, 75.0);
    }
}

pub(crate) fn casting_face(p: &Pen<'_>, moved: bool) {
    let r = if moved { 112.0 } else { 88.0 };
    p.stock(16.0, 38.0, r - 16.0, 70.0);
    p.line(&[(r, 38.0), (r, 108.0)], 3.4, p.c.mark);
    if moved {
        p.dashed((88.0, 20.0), (88.0, 126.0), p.c.path);
        p.size((88.0, 26.0), (112.0, 26.0));
    } else {
        p.pointer(88.0, 74.0);
    }
}

/// The part in its stock from above, the stock `off` to one side.
fn stock_off(p: &Pen<'_>, off: f32) {
    p.stock(20.0 + off, 30.0, 98.0, 78.0);
    p.part(38.0, 44.0, 62.0, 50.0);
    if off != 0.0 {
        p.dashed((69.0, 16.0), (69.0, 124.0), p.c.path);
        p.dashed((69.0 + off, 16.0), (69.0 + off, 124.0), p.c.mark);
        p.size((69.0, 20.0), (69.0 + off, 20.0));
    }
}

fn stock_one_side(p: &Pen<'_>, right: bool) {
    let x = if right { 28.0 } else { 6.0 };
    p.stock(x, 34.0, 104.0, 74.0);
    p.part(38.0, 44.0, 62.0, 54.0);
    let (a, b) = if right { (100.0, 132.0) } else { (6.0, 38.0) };
    p.size((a, 122.0), (b, 122.0));
}

fn sharp_corner(p: &Pen<'_>) {
    let m = p.middle();
    m.rect(-70.0, 0.0, 280.0, HALF, p.c.part);
    m.rect(26.0, 26.0, 200.0, HALF, p.c.ground);
    m.rect(26.0, 26.0, 26.0, 26.0, p.c.mark);
    m.disc(62.0, 62.0, 36.0, p.c.ground, None);
    m.mill(62.0, 62.0, 34.0);
}

fn on_the_table(p: &Pen<'_>) {
    p.block(20.0, 14.0, 240.0, 110.0, p.c.holder, p.c.shank_dark);
    for y in [40.0, 69.0, 98.0] {
        p.line(&[(20.0, y), (260.0, y)], 3.0, p.c.ground);
    }
    p.vise(150.0, 34.0, 70.0, 20.0);
    p.vise(150.0, 84.0, 70.0, 20.0);
    p.part(160.0, 54.0, 50.0, 30.0);
    p.dashed((20.0, 54.0), (160.0, 54.0), p.c.mark);
    p.dashed((160.0, 14.0), (160.0, 54.0), p.c.mark);
    p.disc(160.0, 54.0, 5.5, p.c.mark, Some((1.6, p.c.path)));
}

fn other_tools(p: &Pen<'_>) {
    // A face mill, a dovetail cutter and a probe.
    p.rect(40.0, -4.0, 20.0, 66.0, p.c.shank);
    p.convex(&[(22.0, 60.0), (78.0, 60.0), (84.0, 98.0), (16.0, 98.0)], p.c.tool, Some(p.c.tool_dark));
    for x in [24.0, 44.0, 64.0] {
        p.rect(x, 90.0, 12.0, 14.0, p.c.stock);
    }
    p.rect(132.0, -4.0, 16.0, 76.0, p.c.shank);
    p.convex(&[(132.0, 72.0), (148.0, 72.0), (164.0, 104.0), (116.0, 104.0)], p.c.tool, Some(p.c.tool_dark));
    stylus(p, 226.0, 106.0);
}

/// The table of these pictures, as the forms' one: by message key, sorted.
pub(crate) const PICTURES: &[(&str, Picture)] = &[
    ("help.cam.behind_faint", Picture::One(|p| behind(&p.middle(), true))),
    ("help.cam.behind_hidden", Picture::One(|p| behind(&p.middle(), false))),
    ("help.cam.move.cut", Picture::One(|p| move_down(p, 3))),
    ("help.cam.move.cycle", Picture::One(|p| drill_down(&p.middle()))),
    ("help.cam.move.lead_in", Picture::One(|p| move_across(p, 0))),
    ("help.cam.move.lead_out", Picture::One(|p| move_across(p, 2))),
    ("help.cam.move.link", Picture::One(|p| move_across(p, 3))),
    ("help.cam.move.plunge", Picture::One(|p| move_down(p, 1))),
    ("help.cam.move.probe", Picture::One(probe_move)),
    ("help.cam.move.ramp", Picture::One(|p| move_down(p, 2))),
    ("help.cam.move.rapid", Picture::One(|p| move_down(p, 0))),
    ("help.cam.move.retract", Picture::One(|p| move_down(p, 4))),
    ("help.cam.playback_lines", Picture::Two([("ui.cam_pic.all_lines", |p| lines_shown(p, false)), ("ui.cam_pic.tail", |p| lines_shown(p, true))])),
    ("help.cam.playback_mark", Picture::One(click_mark)),
    ("help.cam.playback_pause", Picture::One(|p| play(p, true))),
    ("help.cam.playback_play", Picture::One(|p| play(p, false))),
    ("help.cam.playback_plays", Picture::Two([("ui.cam_pic.toolpath", |p| plays(p, false)), ("ui.cam_pic.gcode", |p| plays(p, true))])),
    ("help.cam.playback_show_machine", Picture::Two([(OFF, |p| machine(p, false)), (ON, |p| machine(p, true))])),
    ("help.cam.playback_slider", Picture::One(drag_bar)),
    ("help.cam.playback_speed", Picture::Two([("ui.cam_pic.slow", |p| speed(p, false)), ("ui.cam_pic.fast", |p| speed(p, true))])),
    ("help.cam.show_stock", Picture::Two([(OFF, |p| shape_last(p, false)), (ON, |p| shape_last(p, true))])),
    ("help.cam.stock_extra", Picture::Two([("-", |p| stock_one_side(p, false)), ("+", |p| stock_one_side(p, true))])),
    ("help.cam.stock_off_center", Picture::Two([("0", |p| stock_off(p, 0.0)), ("ui.cam_pic.moved", |p| stock_off(p, 14.0))])),
    ("manufacture.output.check_background_hover", Picture::One(|p| watch(p, true, 0.62))),
    ("manufacture.output.post_hover", Picture::One(posts)),
    ("manufacture.output.simulate_hover", Picture::One(|p| watch(p, true, 0.62))),
    (
        "manufacture.post_as.tip",
        Picture::Three([
            ("ui.cam_pic.a_try", |p| names(&p.narrow(), 0)),
            ("ui.cam_pic.proven", |p| names(&p.narrow(), 1)),
            ("ui.cam_pic.new_rev", |p| names(&p.narrow(), 2)),
        ]),
    ),
    ("ui.cam.casting_extra_tip", CASTING_FACE),
    ("ui.cam.casting_fill_tip", Picture::Two([("ui.cam_pic.before", |p| casting_fill(p, false)), ("ui.cam_pic.filled", |p| casting_fill(p, true))])),
    ("ui.cam.casting_move_tip", CASTING_FACE),
    ("ui.cam.casting_same_size_tip", SAME_SIZE),
    ("ui.cam.fix_above_bed_tip", Picture::One(|p| on_parallels(p, false))),
    ("ui.cam.fix_clearance_tip", crate::manufacture_hover_pictures::FIXTURES),
    ("ui.cam.fix_cut_tip", Picture::Two([("ui.cam_pic.blank", |p| soft_jaws(p, false)), ("ui.cam_pic.cut_to_part", |p| soft_jaws(p, true))])),
    ("ui.cam.fix_jaws_gripper_tip", Picture::One(gripper)),
    ("ui.cam.fix_jaws_step_tip", Picture::One(gripper)),
    ("ui.cam.fix_join_across_tip", Picture::Two([("0", |p| joined(p, 0.0, 0.0)), ("ui.cam_pic.moved", |p| joined(p, 0.0, 12.0))])),
    ("ui.cam.fix_join_along_tip", Picture::Two([("0", |p| joined(p, 0.0, 0.0)), ("ui.cam_pic.moved", |p| joined(p, 24.0, 0.0))])),
    ("ui.cam.fix_join_grip_tip", Picture::One(grip)),
    ("ui.cam.fix_join_tip", Picture::Two([("ui.cam_pic.click_both", |p| join_pick(p, false)), ("ui.cam_pic.joined", |p| join_pick(p, true))])),
    ("ui.cam.fix_offset_tip", Picture::One(|p| three_vises(p, ["G54", "G55", "G56"], false))),
    (
        "ui.cam.fix_on_step_tip",
        Picture::One(|p| {
            let p = p.middle();
            reversed(&p, true);
            p.size((69.0, 86.0), (69.0, 104.0));
        }),
    ),
    ("ui.cam.fix_parallels_tip", Picture::One(|p| on_parallels(p, true))),
    ("ui.cam.fix_reversed_tip", Picture::Two([(OFF, |p| reversed(p, false)), (ON, |p| reversed(p, true))])),
    ("ui.cam.fix_run_order_tip", Picture::Two([("ui.cam_pic.by_tool", |p| run_order(p, false)), ("ui.cam_pic.by_part", |p| run_order(p, true))])),
    ("ui.cam.fix_same_part_tip", Picture::One(|p| three_vises(p, ["1", "2", "3"], true))),
    ("ui.cam.fix_table_tip", Picture::One(beside_on_table)),
    (
        "ui.cam.fix_view_opacity",
        Picture::Two([
            ("ui.cam_pic.solid", |p| through_it(p, p.c.vise, p.c.vise_edge, true)),
            ("ui.cam_pic.see_through", |p| through_it(p, p.c.vise, p.c.vise_edge, false)),
        ]),
    ),
    (
        "ui.cam.fix_view_solid_tip",
        Picture::Two([
            ("ui.cam_pic.solid", |p| through_it(p, p.c.vise, p.c.vise_edge, true)),
            ("ui.cam_pic.see_through", |p| through_it(p, p.c.vise, p.c.vise_edge, false)),
        ]),
    ),
    (
        "ui.cam.fixlib_fixed_side_tip",
        Picture::Two([("ui.cam_pic.at_back", |p| fixed_side(p, true)), ("ui.cam_pic.at_front", |p| fixed_side(p, false))]),
    ),
    ("ui.cam.flip_tip", Picture::Two([(OFF, |p| flipped(p, false)), (ON, |p| flipped(p, true))])),
    ("ui.cam.manual.dwell_tip", Picture::One(|p| crate::manufacture_hover_pictures::dwell(&p.middle()))),
    ("ui.cam.min_radius.corners_tip", Picture::One(sharp_corner)),
    (
        "ui.cam.min_radius.smallest_tip",
        Picture::Two([("ui.cam_pic.too_big", |p| corner_fit(p, false)), ("ui.cam_pic.fits", |p| corner_fit(p, true))]),
    ),
    ("ui.cam.nc.folder_tip", Picture::One(|p| to_folder(p, false))),
    ("ui.cam.nc.machine_folder_tip", Picture::One(|p| to_folder(p, true))),
    ("ui.cam.nc.number_tip", Picture::One(|p| number(p, "O05001"))),
    ("ui.cam.offset_place_tip", Picture::One(on_the_table)),
    ("ui.cam.pick_axis_tip", ZERO),
    ("ui.cam.pick_origin_tip", ZERO),
    ("ui.cam.pick_spot_tip", ZERO),
    ("ui.cam.pick_tool_axis_tip", Picture::One(|p| axis_pick(p, 2))),
    ("ui.cam.pick_x_tip", Picture::One(|p| axis_pick(p, 0))),
    ("ui.cam.pick_zero_tip", Picture::Two([("ui.cam_pic.three_faces", |p| zero_meets(p, 0)), ("ui.cam_pic.one_corner", |p| zero_meets(p, 1))])),
    ("ui.cam.saw_cuts_tip", Picture::Two([(OFF, |p| saw(p, false)), (ON, |p| saw(p, true))])),
    ("ui.cam.shape_box_tip", Picture::One(shape_box)),
    ("ui.cam.shape_dovetail_tip", Picture::One(shape_dovetail)),
    ("ui.cam.shape_last_tip", Picture::Two([("ui.cam_pic.before", |p| shape_last(p, false)), ("ui.cam_pic.what_is_left", |p| shape_last(p, true))])),
    ("ui.cam.shape_other_tip", Picture::One(shape_other)),
    ("ui.cam.shape_round_tip", Picture::One(|p| shape_round(p, false))),
    ("ui.cam.shape_tube_tip", Picture::One(|p| shape_round(p, true))),
    ("ui.cam.stock_bottom_help", Picture::One(|p| extra(p, false, true))),
    ("ui.cam.stock_height_help", Picture::One(|p| extra(p, true, true))),
    (
        "ui.cam.stock_opacity",
        Picture::Two([
            ("ui.cam_pic.solid", |p| through_it(p, p.c.stock, p.c.stock_edge, true)),
            ("ui.cam_pic.see_through", |p| through_it(p, p.c.stock, p.c.stock_edge, false)),
        ]),
    ),
    (
        "ui.cam.stock_solid_tip",
        Picture::Two([
            ("ui.cam_pic.solid", |p| through_it(p, p.c.stock, p.c.stock_edge, true)),
            ("ui.cam_pic.see_through", |p| through_it(p, p.c.stock, p.c.stock_edge, false)),
        ]),
    ),
    ("ui.cam.stock_top_help", Picture::One(|p| extra(p, true, false))),
    ("ui.cam.zero_away_tip", Picture::Two([("+", |p| zero_away(p, true)), ("-", |p| zero_away(p, false))])),
    ("ui.cam.zero_on_fixture_tip", Picture::One(|p| zero_in_vise(p, false))),
    ("ui.cam.zero_z_on_bed_tip", Picture::One(|p| zero_in_vise(p, true))),
    ("ui.cam_op_tip_tap_size", Picture::One(|p| plate(&p.middle(), [true, true, true, true, false], None))),
    ("ui.cam_tool_help_corner_radius", Picture::One(|p| tool_size(p, Size::Corner))),
    ("ui.cam_tool_help_diameter", Picture::One(|p| tool_size(p, Size::Diameter))),
    ("ui.cam_tool_help_flute_length", Picture::One(|p| tool_size(p, Size::Flutes))),
    ("ui.cam_tool_help_shank_diameter", Picture::One(|p| tool_size(p, Size::Shank))),
    ("ui.cam_tool_help_stick_out", Picture::One(|p| tool_size(p, Size::StickOut))),
    ("ui.cam_tool_help_thread_pitch", Picture::One(|p| tool_size(p, Size::Pitch))),
    ("ui.cam_tool_help_tip_angle", Picture::One(|p| tool_size(p, Size::TipAngle))),
    ("ui.cam_tool_help_tip_diameter", Picture::One(|p| tool_size(p, Size::TipFlat))),
    ("ui.cam_tools_group_ball_help", Picture::One(|p| one_tool(p, End::Ball))),
    ("ui.cam_tools_group_chamfer_help", Picture::One(|p| one_tool(p, End::Point))),
    ("ui.cam_tools_group_drill_help", Picture::One(|p| one_tool(p, End::Drill))),
    ("ui.cam_tools_group_end_mill_help", Picture::One(two_mills)),
    ("ui.cam_tools_group_other_help", Picture::One(other_tools)),
    ("ui.cam_tools_group_reamer_help", Picture::One(|p| tap(p, true))),
    ("ui.cam_tools_group_spot_help", Picture::One(spot)),
    ("ui.cam_tools_group_tap_help", Picture::One(|p| tap(p, false))),
];

pub(crate) const ZERO: Picture =
    Picture::Two([("ui.cam_pic.click_a_spot", |p| zero_pick(p, false)), ("ui.cam_pic.zero_there", |p| zero_pick(p, true))]);

const CASTING_FACE: Picture = Picture::Two([("ui.cam_pic.before", |p| casting_face(p, false)), ("ui.cam_pic.moved", |p| casting_face(p, true))]);

fn probe_move(p: &Pen<'_>) {
    let m = p.middle();
    m.part(80.0, 60.0, 90.0, 90.0);
    stylus(&m, 40.0, 98.0);
    m.arrow((50.0, 92.0), (78.0, 92.0), p.c.mark);
}
