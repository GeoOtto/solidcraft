//! The hover pictures of picks and lists: what a click takes, what a button in the Tools panel
//! does, the hand-typed program entries. The pen is in [`crate::manufacture_hover_pictures`].

use egui::Color32;

use crate::manufacture_hover_pictures::{
    self as forms, End, HALF, Height, Pen, Picture, below_edge, cycle, dwell, heights, leave, plate, spin, stylus, thread, tip_through,
    tolerance_zone,
};
use crate::manufacture_hover_pictures_setup::{
    Size, ZERO, axis_pick, casting_face, casting_fill, corner_fit, flipped, folder, jaws, join_pick, machine, names, one_tool, slab, soft_jaws, tap,
    tool_size, two_mills,
};

// ---- What a click takes ----

/// A step on the slant: its top, its shelf and its front, the picked ones orange.
fn faces(p: &Pen<'_>, lit: [bool; 3], pointer: bool) {
    let at = |u: f32, v: f32, z: f32| (69.0 + (u - v) * 0.87, 128.0 - (u + v) * 0.5 - z);
    let c = |on: bool, dark: f32| if on { p.c.mark } else { p.c.part.lerp_to_gamma(p.c.ground, dark) };
    let edge = Some(p.c.part_edge);
    // The left side, seen as one step, in its two halves.
    p.convex(&[at(0.0, 0.0, 0.0), at(0.0, 60.0, 0.0), at(0.0, 60.0, 24.0), at(0.0, 0.0, 24.0)], c(false, 0.18), edge);
    p.convex(&[at(0.0, 30.0, 24.0), at(0.0, 60.0, 24.0), at(0.0, 60.0, 54.0), at(0.0, 30.0, 54.0)], c(false, 0.18), edge);
    p.convex(&[at(0.0, 0.0, 0.0), at(60.0, 0.0, 0.0), at(60.0, 0.0, 24.0), at(0.0, 0.0, 24.0)], c(lit[2], 0.35), edge);
    p.convex(&[at(0.0, 0.0, 24.0), at(60.0, 0.0, 24.0), at(60.0, 30.0, 24.0), at(0.0, 30.0, 24.0)], c(lit[1], 0.0), edge);
    p.convex(&[at(0.0, 30.0, 24.0), at(60.0, 30.0, 24.0), at(60.0, 30.0, 54.0), at(0.0, 30.0, 54.0)], c(false, 0.35), edge);
    p.convex(&[at(0.0, 30.0, 54.0), at(60.0, 30.0, 54.0), at(60.0, 60.0, 54.0), at(0.0, 60.0, 54.0)], c(lit[0], 0.0), edge);
    if pointer {
        let (x, y) = at(34.0, 14.0, 24.0);
        p.pointer(x, y);
    }
}

/// Pads of two colors on a part: picking by color takes every one of the same.
fn by_colour(p: &Pen<'_>, picked: bool) {
    p.part(8.0, 14.0, 122.0, 110.0);
    for (k, (x, y)) in [(22.0, 26.0), (80.0, 26.0), (22.0, 76.0), (80.0, 76.0)].into_iter().enumerate() {
        let same = k != 1;
        p.block(x, y, 36.0, 34.0, if same { p.c.good } else { p.c.vise }, p.c.on_light);
        if picked && same {
            p.line(&[(x, y), (x + 36.0, y), (x + 36.0, y + 34.0), (x, y + 34.0), (x, y - 1.5)], 3.4, p.c.mark);
        }
    }
    if !picked {
        p.pointer(40.0, 44.0);
    }
}

/// A pocket on the slant, its floor or its top edge picked.
fn floor_or_edge(p: &Pen<'_>, floor: bool) {
    let at = |u: f32, v: f32, z: f32| (69.0 + (u - v) * 0.87, 122.0 - (u + v) * 0.5 - z);
    slab(p, 69.0, 122.0, [70.0, 70.0, 30.0], p.c.part, p.c.part_edge);
    let ring = |lo: f32, hi: f32, z: f32| [at(lo, lo, z), at(hi, lo, z), at(hi, hi, z), at(lo, hi, z)];
    let (top, low) = (ring(12.0, 58.0, 30.0), ring(18.0, 52.0, 20.0));
    p.convex(&top, p.c.part_deep, None);
    p.convex(&low, if floor { p.c.mark } else { p.c.ground }, None);
    let mut closed = top.to_vec();
    closed.push(top[0]);
    closed.push(top[1]);
    p.line(&closed, if floor { 1.4 } else { 3.6 }, if floor { p.c.part_edge } else { p.c.mark });
    let (x, y) = if floor { at(35.0, 35.0, 20.0) } else { at(35.0, 12.0, 30.0) };
    p.pointer(x, y);
}

/// Two bodies, the clicked one taken.
fn bodies(p: &Pen<'_>, stock: bool, taken: bool) {
    let (own, own_edge) = if stock { (p.c.stock, p.c.stock_edge) } else { (p.c.part, p.c.part_edge) };
    slab(p, 98.0, 82.0, [30.0, 30.0, 24.0], p.c.vise, p.c.vise_edge);
    slab(p, 54.0, 124.0, [44.0, 40.0, 30.0], if taken { p.c.mark } else { own }, own_edge);
    if !taken {
        p.pointer(56.0, 78.0);
    }
}

fn edges(p: &Pen<'_>, n: usize) {
    p.part(24.0, 30.0, 90.0, 78.0);
    let at = [(24.0, 108.0), (24.0, 30.0), (114.0, 30.0), (114.0, 108.0)];
    p.line(&at[..=n], 4.0, p.c.mark);
    let (a, b) = (at[n - 1], at[n]);
    p.pointer((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
}

/// A height measured from the top of the part.
fn height_from(p: &Pen<'_>, up: f32) {
    p.part(-4.0, 90.0, 150.0, 60.0);
    p.dashed((0.0, 90.0 - up), (HALF, 90.0 - up), p.c.mark);
    p.line(&[(0.0, 90.0), (HALF, 90.0)], 2.4, p.c.path);
    p.size((104.0, 90.0), (104.0, 90.0 - up));
}

/// The faces a fixture's jaws hold the stock by, one jaw's or the seat's lit.
fn jaw_faces(p: &Pen<'_>, seat: bool) {
    jaws(p, 84.0, 44.0);
    if seat {
        p.line(&[(98.0, 60.0), (98.0, 104.0)], 4.0, p.c.mark);
        p.line(&[(98.0, 104.0), (182.0, 104.0)], 4.0, p.c.mark);
        p.pointer(98.0, 78.0);
    } else {
        p.block(58.0, 60.0, 40.0, 44.0, p.c.mark, p.c.vise_edge);
        p.pointer(80.0, 80.0);
    }
}

/// A plate with a pattern of holes from above, and its middle.
fn station(p: &Pen<'_>, under: bool) {
    p.vise(60.0, 14.0, 160.0, 108.0);
    for (x, y) in [(96.0, 40.0), (184.0, 40.0), (96.0, 96.0), (184.0, 96.0)] {
        p.disc(x, y, 9.0, p.c.ground, Some((2.6, p.c.mark)));
    }
    if under {
        p.dashed((96.0, 68.0), (184.0, 68.0), p.c.mark);
        p.size((96.0, 68.0), (184.0, 68.0));
    } else {
        p.disc(140.0, 68.0, 6.0, p.c.mark, Some((1.8, p.c.path)));
    }
}

/// A fixture kept in a folder others read.
fn to_library(p: &Pen<'_>) {
    p.vise(16.0, 84.0, 84.0, 18.0);
    p.vise(20.0, 48.0, 22.0, 36.0);
    p.vise(74.0, 48.0, 22.0, 36.0);
    p.arrow((112.0, 76.0), (160.0, 76.0), p.c.mark);
    folder(p, 184.0, 52.0, p.c.stock);
}

/// The three kinds of jaw a vise can have, the clicked one lit: flat, gripper and dovetail.
fn jaw_kinds(p: &Pen<'_>) {
    for k in 0..3 {
        let x = 26.0 + k as f32 * 84.0;
        let (fill, edge) = (if k == 1 { p.c.mark } else { p.c.vise }, p.c.vise_edge);
        if k == 2 {
            // The slanted side the stock's tenon sits under.
            p.convex(&[(x, 26.0), (x + 56.0, 26.0), (x + 36.0, 58.0), (x, 58.0)], fill, None);
            p.rect(x, 57.0, 36.0, 1.6, fill);
            p.rect(x, 58.0, 56.0, 56.0, fill);
            p.line(&[(x + 56.0, 26.0), (x, 26.0), (x, 114.0), (x + 56.0, 114.0), (x + 56.0, 58.0), (x + 36.0, 58.0), (x + 56.0, 26.0)], 1.3, edge);
        } else {
            p.block(x, 26.0, 48.0, 88.0, fill, edge);
        }
        if k == 1 {
            for i in 0..3 {
                let y = 30.0 + i as f32 * 8.0;
                p.convex(&[(x + 48.0, y), (x + 57.0, y + 4.0), (x + 48.0, y + 8.0)], fill, Some(edge));
            }
            p.pointer(x + 22.0, 74.0);
        }
    }
}

/// One jaw changed, or both the same.
fn jaw_sides(p: &Pen<'_>, both: bool) {
    p.vise(4.0, 104.0, 130.0, 22.0);
    p.stock(41.0, 40.0, 56.0, 44.0);
    p.block(9.0, 58.0, 32.0, 46.0, p.c.mark, p.c.vise_edge);
    p.block(97.0, 58.0, 32.0, 46.0, if both { p.c.mark } else { p.c.vise }, p.c.vise_edge);
    p.pointer(22.0, 74.0);
}

/// A vise from the end, `x` over: its own flat jaws, or its dovetail ones on stock with a tenon.
fn own_jaws(p: &Pen<'_>, x: f32, dovetail: bool, fill: Color32) {
    p.vise(x + 4.0, 104.0, 130.0, 22.0);
    if !dovetail {
        p.stock(x + 41.0, 40.0, 56.0, 44.0);
        p.block(x + 9.0, 58.0, 32.0, 46.0, fill, p.c.vise_edge);
        p.block(x + 97.0, 58.0, 32.0, 46.0, fill, p.c.vise_edge);
        return;
    }
    let mid = x + 69.0;
    p.stock(mid - 36.0, 32.0, 72.0, 34.0);
    p.convex(&[(mid - 14.0, 66.0), (mid + 14.0, 66.0), (mid + 28.0, 86.0), (mid - 28.0, 86.0)], p.c.stock, None);
    for s in [-1.0_f32, 1.0] {
        let at = |d: f32| mid + s * d;
        p.convex(&[(at(15.4), 68.0), (at(60.0), 68.0), (at(60.0), 86.0), (at(28.0), 86.0)], fill, None);
        let (l, r) = (at(28.0).min(at(60.0)), at(28.0).max(at(60.0)));
        p.rect(l, 85.5, r - l, 18.5, fill);
        p.line(&[(at(15.4), 68.0), (at(60.0), 68.0), (at(60.0), 104.0), (at(28.0), 104.0), (at(28.0), 86.0), (at(15.4), 68.0)], 1.3, p.c.vise_edge);
    }
}

/// One jaw turned end for end, so that the stock sits on its step, and a parallel at the other.
fn on_one_step(p: &Pen<'_>) {
    p.vise(4.0, 104.0, 130.0, 22.0);
    p.vise(23.0, 86.0, 24.0, 18.0);
    p.block(11.0, 62.0, 12.0, 42.0, p.c.mark, p.c.vise_edge);
    p.vise(101.0, 62.0, 28.0, 42.0);
    p.block(89.0, 86.0, 9.0, 18.0, p.c.shank, p.c.shank_dark);
    p.stock(23.0, 46.0, 78.0, 40.0);
    p.size((68.0, 86.0), (68.0, 104.0));
}

/// A vise and its stock from above: centered along the jaws, or held where a corner was joined.
fn placed(p: &Pen<'_>, joined: bool) {
    p.vise(14.0, 16.0, 110.0, 30.0);
    p.vise(14.0, 92.0, 110.0, 30.0);
    let x = if joined { 14.0 } else { 39.0 };
    p.stock(x, 46.0, 60.0, 46.0);
    if joined {
        p.disc(14.0, 46.0, 6.0, p.c.mark, Some((1.6, p.c.path)));
    } else {
        p.dashed((69.0, 6.0), (69.0, 132.0), p.c.path);
        p.size((14.0, 69.0), (39.0, 69.0));
        p.size((99.0, 69.0), (124.0, 69.0));
    }
}

/// A stop beside the part: before its joint, or joined and then `away` from the face.
fn stop_joins(p: &Pen<'_>, joined: bool, away: f32) {
    let x = if joined { 74.0 + away } else { 98.0 };
    p.part(6.0, 34.0, 68.0, 82.0);
    p.vise(x, 56.0, 38.0, 60.0);
    if !joined {
        p.disc(x, 78.0, 5.0, p.c.mark, Some((1.6, p.c.path)));
        p.arrow((x - 3.0, 98.0), (77.0, 98.0), p.c.mark);
    }
    p.disc(74.0, 78.0, 5.0, p.c.mark, Some((1.6, p.c.path)));
    if away > 0.0 {
        p.size((74.0, 46.0), (x, 46.0));
    }
}

/// The same stop from above, slid along the face.
fn stop_slides(p: &Pen<'_>, by: f32) {
    p.part(6.0, 10.0, 68.0, 118.0);
    p.vise(74.0, 28.0 + by, 40.0, 34.0);
    p.disc(74.0, 45.0, 4.5, p.c.path, None);
    if by > 0.0 {
        p.dashed((74.0, 45.0), (HALF, 45.0), p.c.path);
        p.dashed((74.0, 45.0 + by), (HALF, 45.0 + by), p.c.mark);
        p.size((126.0, 45.0), (126.0, 45.0 + by));
    }
}

/// A stepped piece on the point it is joined at, or turned over there.
fn turned_over(p: &Pen<'_>, over: bool) {
    let y = 78.0;
    p.part(0.0, y, HALF, 60.0);
    let c = if over { p.c.mark } else { p.c.vise };
    let (wide, thin) = if over { (y - 54.0, y - 30.0) } else { (y - 24.0, y - 54.0) };
    p.block(29.0, wide, 80.0, 24.0, c, p.c.vise_edge);
    p.block(29.0, thin, 30.0, 30.0, c, p.c.vise_edge);
    p.disc(44.0, y, 5.0, p.c.path, None);
}

/// The radius left at the foot of a wall drawn sharp.
fn foot_radius(p: &Pen<'_>, r: f32) {
    let (x, y) = (40.0, 112.0);
    p.rect(0.0, 26.0, x, HALF, p.c.part);
    p.rect(0.0, y, HALF, HALF, p.c.part);
    p.line(&[(0.0, 26.0), (x, 26.0), (x, y), (HALF, y)], 1.4, p.c.part_edge);
    let round = Pen::arc(x + r, y - r, r, 180.0, 90.0);
    p.band(&round, &vec![(x, y); round.len()], p.c.stock);
    p.line(&round, 3.4, p.c.mark);
    p.tool(End::Flat, x + r + 22.0, y, 18.0, 56.0);
}

/// A part whose bottom ends above the setup's: beside it the tool goes to the bottom, or stops.
fn lower_edge(p: &Pen<'_>, stops: bool) {
    let (edge, bottom) = (74.0, 122.0);
    p.rect(0.0, edge, 66.0, bottom - edge, p.c.stock);
    p.part(-4.0, 30.0, 70.0, edge - 30.0);
    p.part_word(32.0, 52.0);
    p.rect(66.0, if stops { edge } else { bottom }, 80.0, HALF, p.c.stock);
    p.rect(0.0, bottom, HALF, 30.0, p.c.stock);
    p.tool(End::Flat, 85.0, if stops { edge } else { bottom }, 18.0, 46.0);
    p.dashed((0.0, edge), (HALF, edge), p.c.mark);
    p.dashed((0.0, bottom), (HALF, bottom), p.c.path);
}

// ---- The Tools panel ----

/// A tool on its way into a folder (`way` 1) or out of it (-1), or copied, with one left behind.
fn tool_moves(p: &Pen<'_>, out: bool, stays: bool) {
    let small = |x: f32, c: Color32| {
        p.rect(x - 9.0, 24.0, 18.0, 46.0, c);
        p.block(x - 9.0, 70.0, 18.0, 36.0, if c == p.c.shank { p.c.tool } else { c }, p.c.tool_light);
    };
    let (from, to) = if out { (200.0, 44.0) } else { (44.0, 200.0) };
    folder(p, if out { 176.0 } else { 188.0 }, 50.0, p.c.stock);
    if out {
        small(to, p.c.shank);
        p.arrow((from - 34.0, 70.0), (to + 40.0, 70.0), p.c.mark);
    } else {
        small(from, if stays { p.c.shank } else { p.c.shank.gamma_multiply(0.25) });
        p.arrow((from + 40.0, 70.0), (to - 34.0, 70.0), p.c.mark);
    }
}

fn taken_out(p: &Pen<'_>) {
    one_tool(p, End::Flat);
    p.line(&[(104.0, 46.0), (176.0, 112.0)], 5.0, p.c.bad);
    p.line(&[(176.0, 46.0), (104.0, 112.0)], 5.0, p.c.bad);
}

/// The tool carousel, one pocket lit.
fn pocket(p: &Pen<'_>) {
    p.disc(140.0, 69.0, 58.0, p.c.holder, Some((1.5, p.c.shank_dark)));
    for k in 0..8 {
        let a = (k as f32 * 45.0 - 90.0).to_radians();
        let (x, y) = (140.0 + 41.0 * a.cos(), 69.0 + 41.0 * a.sin());
        let on = k == 0;
        p.disc(x, y, 13.0, if on { p.c.mark } else { p.c.shank }, Some((1.4, p.c.shank_dark)));
        p.word(x, y, &format!("T{}", k + 1), p.c.on_light);
    }
}

fn hole_tools(p: &Pen<'_>) {
    p.tool(End::Drill, 90.0, 108.0, 14.0, 66.0);
    p.rect(182.0, -4.0, 14.0, 60.0, p.c.shank);
    p.block(176.0, 50.0, 26.0, 56.0, p.c.tool, p.c.tool_dark);
    for k in 0..6 {
        let y = 58.0 + k as f32 * 8.0;
        p.line(&[(173.0, y + 3.0), (205.0, y - 3.0)], 2.6, p.c.tool_light);
    }
}

// ---- Lines typed by hand ----

/// The program with one line lit, and what it says to the machine.
fn block(p: &Pen<'_>, text: &str) {
    p.rect(40.0, 18.0, 200.0, 104.0, p.c.path);
    p.word(140.0, 36.0, "G0 G90 X0. Y0.", p.c.on_light);
    p.rect(56.0, 52.0, 168.0, 28.0, p.c.mark);
    p.word(140.0, 66.0, text, p.c.on_light);
    p.word(140.0, 100.0, "T2 M06", p.c.on_light);
}

/// The two buttons at the machine: it waits until the green one is pressed.
fn stops(p: &Pen<'_>, code: &str) {
    p.rect(20.0, 34.0, 84.0, 70.0, p.c.path);
    p.word(62.0, 69.0, code, p.c.on_light);
    p.arrow((116.0, 69.0), (150.0, 69.0), p.c.path);
    p.disc(178.0, 69.0, 22.0, p.c.bad, Some((3.0, p.c.path)));
    p.rect(167.0, 58.0, 8.0, 22.0, p.c.path);
    p.rect(181.0, 58.0, 8.0, 22.0, p.c.path);
    p.disc(240.0, 69.0, 22.0, p.c.good, Some((3.0, p.c.path)));
    p.convex(&[(233.0, 57.0), (233.0, 81.0), (253.0, 69.0)], p.c.path, None);
    p.pointer(246.0, 76.0);
}

/// A tool set on the tool setter: whole, or its end broken off.
fn setter(p: &Pen<'_>, broken: bool) {
    p.rect(30.0, 112.0, 78.0, 26.0, p.c.holder);
    p.block(48.0, 92.0, 42.0, 22.0, p.c.shank, p.c.shank_dark);
    p.dashed((8.0, 92.0), (130.0, 92.0), p.c.mark);
    if broken {
        p.tool(End::Flat, 69.0, 66.0, 13.0, 26.0);
        p.convex(&[(55.0, 60.0), (62.0, 68.0), (69.0, 61.0), (76.0, 69.0), (83.0, 60.0), (83.0, 70.0), (55.0, 70.0)], p.c.ground, None);
        p.size((112.0, 63.0), (112.0, 92.0));
    } else {
        p.tool(End::Flat, 69.0, 92.0, 13.0, 50.0);
        p.tick(114.0, 72.0);
    }
}

// ---- Text and threads ----

fn text(p: &Pen<'_>, words: &str) {
    p.part(8.0, 34.0, 122.0, 70.0);
    p.big_word(69.0, 69.0, words, p.c.on_light);
}

/// A tapped hole with the name of its thread.
fn thread_name(p: &Pen<'_>) {
    let m = p.middle();
    thread(&m, 18.0, 12.0, 3);
    p.word(236.0, 70.0, "1/2-13", p.c.mark);
    p.arrow((210.0, 70.0), (180.0, 70.0), p.c.mark);
}

/// Rows as the main panel lists them, one line or two each.
fn rows(p: &Pen<'_>, two: bool) {
    let step = if two { 40.0 } else { 26.0 };
    for k in 0..3 {
        let y = 14.0 + k as f32 * step;
        p.rect(12.0, y, 14.0, 14.0, p.c.tool);
        p.rect(34.0, y + 3.0, 62.0, 7.0, p.c.path);
        if two {
            p.rect(34.0, y + 18.0, 34.0, 6.0, p.c.mark);
            p.rect(76.0, y + 18.0, 26.0, 6.0, p.c.shank_dark);
        }
    }
}

const FACES: Picture =
    Picture::Two([("ui.cam_pic.click_face", |p| faces(p, [false; 3], true)), ("ui.cam_pic.picked", |p| faces(p, [false, true, false], false))]);
const COLOUR: Picture = Picture::Two([("ui.cam_pic.click_face", |p| by_colour(p, false)), ("ui.cam_pic.picked", |p| by_colour(p, true))]);
const CLEARED: Picture =
    Picture::Two([("ui.cam_pic.before", |p| faces(p, [true, true, false], false)), ("ui.cam_pic.none", |p| faces(p, [false; 3], false))]);
const BROKEN: Picture = Picture::Two([("ui.cam_pic.goes_on", |p| setter(p, false)), ("ui.cam_pic.stops", |p| setter(p, true))]);
const CORRECTS: Picture =
    Picture::Two([("ui.cam_pic.corrects", |p| tolerance_zone(p, true)), ("ui.cam_pic.left_alone", |p| tolerance_zone(p, false))]);
const CORRECTS_OR_STOPS: Picture =
    Picture::Two([("ui.cam_pic.corrects", |p| tolerance_zone(p, true)), ("ui.cam_pic.stops", |p| tolerance_zone(p, false))]);
const HEIGHT: Picture = Picture::Two([(forms::SMALL, |p| height_from(p, 16.0)), (forms::BIG, |p| height_from(p, 58.0))]);
const JOINS: Picture = Picture::Two([("ui.cam_pic.click_both", |p| join_pick(p, false)), ("ui.cam_pic.joined", |p| join_pick(p, true))]);

/// The table of these pictures, as the forms' one: by message key, sorted.
pub(crate) const PICTURES: &[(&str, Picture)] = &[
    ("help.cam.two_lines", Picture::Two([(forms::OFF, |p| rows(p, false)), (forms::ON, |p| rows(p, true))])),
    ("ui.cam.casting_apply_tip", Picture::One(|p| casting_face(&p.middle(), true))),
    (
        "ui.cam.casting_by_hand_tip",
        Picture::Two([("ui.cam_pic.before", |p| casting_fill(p, false)), ("ui.cam_pic.filled", |p| casting_fill(p, true))]),
    ),
    ("ui.cam.casting_measured_diameter_tip", Picture::One(|p| tool_size_of_hole(&p.middle()))),
    ("ui.cam.casting_measured_tip", Picture::One(|p| casting_face(&p.middle(), true))),
    (
        "ui.cam.casting_remove_picked_tip",
        Picture::Two([("ui.cam_pic.before", |p| casting_fill(p, false)), ("ui.cam_pic.filled", |p| casting_fill(p, true))]),
    ),
    ("ui.cam.fix_jaw_each_tip", Picture::Two([(forms::OFF, |p| jaw_sides(p, true)), (forms::ON, |p| jaw_sides(p, false))])),
    ("ui.cam.fix_jaw_tip", Picture::One(jaw_kinds)),
    ("ui.cam.fix_jaws_again_tip", Picture::Two([("ui.cam_pic.blank", |p| soft_jaws(p, false)), ("ui.cam_pic.cut_to_part", |p| soft_jaws(p, true))])),
    (
        "ui.cam.fix_jaws_auto_tip",
        Picture::One(|p| {
            own_jaws(p, 0.0, false, p.c.vise);
            own_jaws(p, 142.0, true, p.c.vise);
        }),
    ),
    ("ui.cam.fix_jaws_own_tip", Picture::One(|p| own_jaws(&p.middle(), 0.0, false, p.c.vise))),
    ("ui.cam.fix_jaws_set_tip", Picture::One(|p| own_jaws(&p.middle(), 0.0, false, p.c.mark))),
    ("ui.cam.fix_joint_tip", JOINS),
    ("ui.cam.fix_move_tip", JOINS),
    ("ui.cam.fix_on_one_step_tip", Picture::One(|p| on_one_step(&p.middle()))),
    ("ui.cam.fix_pj_away_tip", Picture::Two([("0", |p| stop_joins(p, true, 0.0)), ("ui.cam_pic.moved", |p| stop_joins(p, true, 24.0))])),
    ("ui.cam.fix_pj_flip_tip", Picture::Two([(forms::OFF, |p| turned_over(p, false)), (forms::ON, |p| turned_over(p, true))])),
    ("ui.cam.fix_pj_slide_tip", Picture::Two([("0", |p| stop_slides(p, 0.0)), ("ui.cam_pic.moved", |p| stop_slides(p, 40.0))])),
    (
        "ui.cam.fix_pj_tip",
        Picture::Two([("ui.cam_pic.click_both", |p| stop_joins(p, false, 0.0)), ("ui.cam_pic.joined", |p| stop_joins(p, true, 0.0))]),
    ),
    ("ui.cam.fix_place_tip", Picture::Two([("ui.cam.fix_place_auto", |p| placed(p, false)), ("ui.cam_pic.joined", |p| placed(p, true))])),
    ("ui.cam.fix_plate_keep_tip", Picture::One(to_library)),
    ("ui.cam.fix_plate_tip", Picture::One(|p| station(p, true))),
    ("ui.cam.fix_to_library_tip", Picture::One(to_library)),
    ("ui.cam.fixlib_jaws_tip", Picture::One(|p| jaw_faces(p, false))),
    ("ui.cam.fixlib_seat_tip", Picture::One(|p| jaw_faces(p, true))),
    ("ui.cam.fixlib_station_tip", Picture::One(|p| station(p, false))),
    ("ui.cam.machine_tip", Picture::One(|p| machine(&p.middle(), true))),
    ("ui.cam.manual.break_check_tip", BROKEN),
    ("ui.cam.manual.comment_tip", Picture::One(|p| block(p, "( CHECK CLAMPS )"))),
    ("ui.cam.manual.lines_tip", Picture::One(|p| block(p, "G4 P2."))),
    ("ui.cam.manual.note_tip", Picture::One(|p| block(p, "( FLIP PART )"))),
    ("ui.cam.manual.optional_stop_tip", Picture::One(|p| stops(p, "M01"))),
    ("ui.cam.manual.seconds_tip", Picture::One(|p| dwell(&p.middle()))),
    ("ui.cam.manual.stop_tip", Picture::One(|p| stops(p, "M00"))),
    ("ui.cam.manual.tolerance_tip", BROKEN),
    ("ui.cam.manual.typed_tip", Picture::One(|p| block(p, "G4 P2."))),
    (
        "ui.cam.min_radius.show_tip",
        Picture::Two([(forms::OFF, |p| faces(p, [false; 3], false)), (forms::ON, |p| faces(p, [false, true, true], false))]),
    ),
    ("ui.cam.min_radius.size_tip", Picture::One(|p| corner_fit(&p.middle(), true))),
    ("ui.cam.nc.name_tip", Picture::One(|p| names(&p.middle(), 3))),
    ("ui.cam.pick_part_tip", Picture::Two([("ui.cam_pic.click_it", |p| bodies(p, false, false)), ("ui.cam_pic.picked", |p| bodies(p, false, true))])),
    ("ui.cam.pick_stock_tip", Picture::Two([("ui.cam_pic.click_it", |p| bodies(p, true, false)), ("ui.cam_pic.picked", |p| bodies(p, true, true))])),
    ("ui.cam.spot_for_tip", Picture::One(|p| axis_pick(p, 0))),
    ("ui.cam.zero_again_tip", ZERO),
    ("ui.cam_op_tip_by_colour", COLOUR),
    ("ui.cam_op_tip_clear", CLEARED),
    ("ui.cam_op_tip_colour_only", COLOUR),
    ("ui.cam_op_tip_corner_to_leave", Picture::Two([(forms::SMALL, |p| foot_radius(p, 12.0)), (forms::BIG, |p| foot_radius(p, 38.0))])),
    ("ui.cam_op_tip_digits", Picture::Two([("3", |p| text(p, "001")), ("5", |p| text(p, "00001"))])),
    ("ui.cam_op_tip_drill_set_tap", Picture::One(|p| cycle(&p.middle(), 2))),
    ("ui.cam_op_tip_engrave_text", Picture::One(|p| text(&p.middle(), "OP50"))),
    ("ui.cam_op_tip_engrave_what", Picture::Two([("ui.cam_pic.fixed_text", |p| text(p, "OP50")), ("ui.cam_pic.counts_up", |p| text(p, "001, 002"))])),
    ("ui.cam_op_tip_face_ends_cutter", Picture::One(|p| forms::face_ends(&p.middle(), 24.0))),
    ("ui.cam_op_tip_face_height", Picture::One(|p| heights(p, Height::Top, End::Point))),
    (
        "ui.cam_op_tip_floors_or_edges",
        Picture::Two([("ui.cam_pic.click_floor", |p| floor_or_edge(p, true)), ("ui.cam_pic.click_edge", |p| floor_or_edge(p, false))]),
    ),
    ("ui.cam_op_tip_free_feed", Picture::One(|p| forms::between(&p.middle(), true))),
    ("ui.cam_op_tip_free_feed_typed", Picture::One(|p| forms::between(&p.middle(), true))),
    ("ui.cam_op_tip_geometry", FACES),
    ("ui.cam_op_tip_height_from", HEIGHT),
    ("ui.cam_op_tip_height_offset", HEIGHT),
    ("ui.cam_op_tip_leave_on", Picture::Two([("ui.cam_pic.to_size", |p| leave(p, 0.0, 0.0)), ("ui.cam_pic.stock_left", |p| leave(p, 12.0, 0.0))])),
    (
        "ui.cam_op_tip_limit_bodies",
        Picture::Two([("ui.cam_pic.click_it", |p| bodies(p, false, false)), ("ui.cam_pic.picked", |p| bodies(p, false, true))]),
    ),
    ("ui.cam_op_tip_limit_faces", FACES),
    ("ui.cam_op_tip_part_number", Picture::One(|p| text(&p.middle(), "1234"))),
    ("ui.cam_op_tip_past_part", Picture::Two([("ui.cam_pic.to_the_edge", |p| below_edge(p, 0.0)), ("ui.cam_pic.below_it", |p| below_edge(p, 30.0))])),
    ("ui.cam_op_tip_pick_curve", Picture::Two([("1", |p| edges(p, 1)), ("2", |p| edges(p, 2))])),
    ("ui.cam_op_tip_pick_faces", FACES),
    ("ui.cam_op_tip_plane_flip", Picture::Two([(forms::OFF, |p| flipped(p, false)), (forms::ON, |p| flipped(p, true))])),
    ("ui.cam_op_tip_plane_x", Picture::One(|p| axis_pick(p, 0))),
    ("ui.cam_op_tip_probe_feed", Picture::One(|p| forms::probe_past(&p.middle()))),
    (
        "ui.cam_op_tip_probe_kind",
        Picture::Two([("ui.cam_pic.hole", |p| forms::probe_kinds(p, true)), ("ui.cam_pic.boss", |p| forms::probe_kinds(p, false))]),
    ),
    ("ui.cam_op_tip_probe_limit", CORRECTS_OR_STOPS),
    ("ui.cam_op_tip_probe_stock_left", Picture::One(probe_stock)),
    ("ui.cam_op_tip_probe_update_tool", Picture::One(|p| tool_size(p, Size::Diameter))),
    ("ui.cam_op_tip_rigid", Picture::One(|p| tap(p, false))),
    (
        "ui.cam_op_tip_same_diameter_left_out",
        Picture::Two([
            ("ui.cam_pic.before", |p| plate(p, [true, true, true, false, false], None)),
            ("ui.cam_pic.all_that_size", |p| plate(p, [true, true, true, true, false], None)),
        ]),
    ),
    ("ui.cam_op_tip_stop_at_part", Picture::Two([(forms::OFF, |p| lower_edge(p, false)), (forms::ON, |p| lower_edge(p, true))])),
    ("ui.cam_op_tip_thread", Picture::One(thread_name)),
    ("ui.cam_op_tip_thread_series", Picture::Two([("UNC", |p| thread(p, 25.0, 14.0, 3)), ("UNF", |p| thread(p, 13.0, 8.0, 3))])),
    ("ui.cam_op_tip_thread_size", Picture::One(thread_name)),
    ("ui.cam_op_tip_through_held", Picture::One(|p| tip_through(&p.middle(), true))),
    ("ui.cam_op_tip_tool", Picture::One(|p| one_tool(p, End::Flat))),
    ("ui.cam_several_tip_speed", Picture::Two([("rpm", |p| spin(p, false)), ("SFM", |p| spin(p, true))])),
    ("ui.cam_tools_copy_to_library_help", Picture::One(|p| tool_moves(p, false, true))),
    ("ui.cam_tools_import_help", Picture::One(|p| tool_moves(p, true, false))),
    ("ui.cam_tools_move_to_library_help", Picture::One(|p| tool_moves(p, false, false))),
    ("ui.cam_tools_pick_add_help", Picture::One(|p| tool_moves(p, true, false))),
    ("ui.cam_tools_pick_from_help", Picture::One(two_mills)),
    ("ui.cam_tools_pick_pocket_help", Picture::One(pocket)),
    ("ui.cam_tools_pick_to_help", Picture::One(two_mills)),
    ("ui.cam_tools_remove_help", Picture::One(taken_out)),
    ("ui.cam_tools_save_help", Picture::One(|p| tool_moves(p, false, true))),
    ("ui.cam_tools_show_holes_help", Picture::One(hole_tools)),
    ("ui.cam_tools_show_mills_help", Picture::One(two_mills)),
];

/// A hole and the size across it.
fn tool_size_of_hole(p: &Pen<'_>) {
    p.stock(4.0, 14.0, 130.0, 110.0);
    p.disc(69.0, 69.0, 36.0, p.c.ground, Some((1.6, p.c.stock_edge)));
    p.size((33.0, 69.0), (105.0, 69.0));
}

/// A probe against a wall that still has stock on it.
fn probe_stock(p: &Pen<'_>) {
    let m = p.middle();
    m.part(84.0, 50.0, 90.0, 100.0);
    m.stock(66.0, 50.0, 18.0, 100.0);
    stylus(&m, 60.0, 98.0);
    m.size((66.0, 34.0), (84.0, 34.0));
}
