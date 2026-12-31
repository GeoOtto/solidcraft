//! The hover pictures of the machine library, templates, versions, casting changes and the last
//! words-only hovers. The pen is in [`crate::manufacture_hover_pictures`].

use egui::Color32;

use crate::manufacture_hover_pictures::{self as forms, End, Pen, Picture, WIDTH};
use crate::manufacture_hover_pictures_setup::{casting_face, folder, jaws, machine, one_tool, slab};

// ---- A machine of the library ----

/// A mill from the front, `k` times as big: its frame, its head with the spindle, its table.
fn mill(p: &Pen<'_>, x: f32, y: f32, k: f32) {
    let c = p.c;
    let q = |a: f32, b: f32, w: f32, h: f32, fill| p.block(x + a * k, y + b * k, w * k, h * k, fill, c.shank_dark);
    q(0.0, 0.0, 88.0, 100.0, c.holder);
    p.rect(x + 8.0 * k, y + 14.0 * k, 72.0 * k, 64.0 * k, c.ground);
    q(32.0, 6.0, 24.0, 30.0, c.shank);
    q(40.0, 36.0, 8.0, 14.0, c.tool);
    q(12.0, 66.0, 64.0, 12.0, c.vise);
}

/// The head and the table alone, wide.
fn head_and_table(p: &Pen<'_>) {
    let c = p.c;
    p.block(104.0, 0.0, 72.0, 30.0, c.holder, c.shank_dark);
    p.block(122.0, 30.0, 36.0, 14.0, c.shank, c.shank_dark);
    p.block(46.0, 104.0, 188.0, 16.0, c.vise, c.vise_edge);
}

fn below_the_spindle(p: &Pen<'_>) {
    head_and_table(p);
    p.size((140.0, 44.0), (140.0, 104.0));
}

fn table_size(p: &Pen<'_>) {
    // The table's top, seen at a slant.
    p.convex(&[(54.0, 100.0), (206.0, 100.0), (240.0, 50.0), (88.0, 50.0)], p.c.vise, Some(p.c.vise_edge));
    for k in 1..4 {
        let t = k as f32 / 4.0;
        let (x, y) = (54.0 + 34.0 * t, 100.0 - 50.0 * t);
        p.line(&[(x, y), (x + 152.0, y)], 2.4, p.c.ground);
    }
    p.size((54.0, 114.0), (206.0, 114.0));
    p.size((218.0, 104.0), (252.0, 54.0));
    p.word(130.0, 128.0, "X", p.c.path);
    p.word(250.0, 86.0, "Y", p.c.path);
}

/// How far each axis moves.
fn travels(p: &Pen<'_>) {
    head_and_table(p);
    p.size((46.0, 90.0), (234.0, 90.0));
    p.word(66.0, 78.0, "X", p.c.path);
    p.size((196.0, 8.0), (196.0, 66.0));
    p.word(210.0, 38.0, "Z", p.c.path);
    p.size((22.0, 122.0), (44.0, 92.0));
    p.word(20.0, 98.0, "Y", p.c.path);
}

/// A tool turning at the machine's top speed.
fn turning(p: &Pen<'_>) {
    p.tool(End::Flat, 140.0, 112.0, 18.0, 50.0);
    p.curve_arrow(&flat_ring(140.0, 40.0, 44.0, 12.0, 150.0, -150.0), 2.8, p.c.mark);
    p.word(222.0, 40.0, "RPM", p.c.path);
}

fn flat_ring(x: f32, y: f32, rx: f32, ry: f32, a: f32, b: f32) -> Vec<(f32, f32)> {
    Pen::arc(0.0, 0.0, 1.0, a, b).into_iter().map(|(u, v)| (x + u * rx, y + v * ry)).collect()
}

/// The tool in the metal with an arrow as long as it is fast, or over it.
fn going(p: &Pen<'_>, cutting: bool) {
    p.stock(0.0, 84.0, WIDTH, 54.0);
    if cutting {
        p.rect(0.0, 83.0, 96.0, 20.0, p.c.ground);
        p.tool(End::Flat, 84.0, 103.0, 16.0, 46.0);
        p.arrow((112.0, 66.0), (166.0, 66.0), p.c.mark);
    } else {
        p.tool(End::Flat, 60.0, 62.0, 16.0, 40.0);
        p.dashed((88.0, 54.0), (232.0, 54.0), p.c.path);
        for x in [216.0, 232.0, 248.0] {
            p.head((x, 54.0), (x - 20.0, 54.0), p.c.mark);
        }
    }
}

/// A tool over the machine's tool setter.
fn setter(p: &Pen<'_>) {
    p.vise(20.0, 116.0, 240.0, 14.0);
    p.block(122.0, 84.0, 36.0, 32.0, p.c.holder, p.c.shank_dark);
    p.block(114.0, 74.0, 52.0, 10.0, p.c.mark, p.c.shank_dark);
    p.tool(End::Flat, 140.0, 72.0, 15.0, 42.0);
}

/// A machine and another made from it.
fn made_from(p: &Pen<'_>) {
    mill(p, 24.0, 22.0, 0.9);
    p.arrow((114.0, 68.0), (164.0, 68.0), p.c.mark);
    mill(p, 176.0, 22.0, 0.9);
    p.line(&[(176.0, 124.0), (255.0, 124.0)], 3.6, p.c.mark);
}

/// The machine and the program its control reads.
fn control(p: &Pen<'_>) {
    code(p, 22.0);
    p.arrow((112.0, 68.0), (158.0, 68.0), p.c.mark);
    mill(p, 170.0, 18.0, 0.98);
}

/// A page of a program.
fn code(p: &Pen<'_>, x: f32) {
    p.block(x, 20.0, 78.0, 98.0, p.c.path, p.c.shank_dark);
    for (k, line) in ["O05001", "G54", "X1. Y2.", "G01 Z-.5", "M30"].into_iter().enumerate() {
        p.word(x + 39.0, 34.0 + k as f32 * 18.0, line, p.c.on_light);
    }
}

fn proved(p: &Pen<'_>) {
    mill(p, 40.0, 18.0, 0.98);
    p.arrow((136.0, 68.0), (164.0, 68.0), p.c.mark);
    p.part(180.0, 62.0, 62.0, 44.0);
    p.tick(211.0, 42.0);
}

/// The machine's tools in their library.
fn machine_tools(p: &Pen<'_>) {
    mill(p, 22.0, 18.0, 0.98);
    folder(p, 178.0, 78.0, p.c.stock);
    for (k, end) in [End::Flat, End::Ball, End::Drill].into_iter().enumerate() {
        tool_at(p, end, 186.0 + k as f32 * 20.0, 22.0);
    }
    p.arrow((168.0, 68.0), (120.0, 68.0), p.c.mark);
}

/// A small whole tool, its top at `y`.
fn tool_at(p: &Pen<'_>, end: End, x: f32, y: f32) {
    p.rect(x - 5.0, y, 10.0, 20.0, p.c.shank);
    let low = y + 46.0;
    match end {
        End::Flat => p.rect(x - 5.0, y + 20.0, 10.0, 26.0, p.c.tool),
        End::Ball => {
            p.rect(x - 5.0, y + 20.0, 10.0, 21.0, p.c.tool);
            p.disc(x, low - 5.0, 5.0, p.c.tool, None);
        }
        _ => p.convex(&[(x - 5.0, y + 20.0), (x + 5.0, y + 20.0), (x + 5.0, low - 5.0), (x, low), (x - 5.0, low - 5.0)], p.c.tool, None),
    }
}

/// The name a machine has on the Work Order.
fn on_the_order(p: &Pen<'_>) {
    p.block(20.0, 14.0, 92.0, 110.0, p.c.path, p.c.shank_dark);
    for k in 0..4 {
        let y = 32.0 + k as f32 * 24.0;
        p.rect(30.0, y - 3.0, 26.0, 6.0, p.c.shank_dark);
        p.rect(64.0, y - 3.0, 36.0, 6.0, if k == 2 { p.c.mark } else { p.c.shank_dark });
    }
    p.arrow((112.0, 80.0), (160.0, 70.0), p.c.mark);
    mill(p, 170.0, 18.0, 0.98);
}

// ---- Setup: templates, stock, material, fixtures ----

fn held(p: &Pen<'_>) {
    jaws(p, 84.0, 44.0);
    p.stock(98.0, 44.0, 84.0, 60.0);
}

/// A saved setup laid out on the machine.
fn template(p: &Pen<'_>, with_machine: bool) {
    if with_machine {
        mill(p, 14.0, 22.0, 0.9);
    } else {
        folder(p, 26.0, 48.0, p.c.stock);
    }
    p.arrow((104.0, 68.0), (138.0, 68.0), p.c.mark);
    small_vise(p, 150.0, 1.0);
}

/// Stock in a vise, small, from `x` on; `k` of its size.
fn small_vise(p: &Pen<'_>, x: f32, k: f32) {
    p.vise(x, 100.0, 116.0 * k, 16.0);
    p.vise(x + 6.0 * k, 66.0, 26.0 * k, 34.0);
    p.vise(x + 84.0 * k, 66.0, 26.0 * k, 34.0);
    p.stock(x + 32.0 * k, 46.0, 52.0 * k, 54.0);
}

fn stock_back(p: &Pen<'_>) {
    p.convex(&[(14.0, 104.0), (14.0, 64.0), (40.0, 40.0), (100.0, 40.0), (100.0, 104.0)], p.c.stock, Some(p.c.stock_edge));
    p.disc(62.0, 78.0, 13.0, p.c.ground, Some((1.3, p.c.stock_edge)));
    p.arrow((112.0, 74.0), (156.0, 74.0), p.c.mark);
    p.stock(170.0, 40.0, 92.0, 64.0);
    p.size((170.0, 118.0), (262.0, 118.0));
}

/// Three bars, one of them picked, and the tool whose speeds follow it.
fn material(p: &Pen<'_>) {
    for (k, (word, fill)) in [("6061", p.c.part_edge), ("17-4", p.c.mark), ("4140", p.c.shank)].into_iter().enumerate() {
        let y = 18.0 + k as f32 * 36.0;
        p.block(20.0, y, 104.0, 28.0, fill, p.c.shank_dark);
        p.word(72.0, y + 14.0, word, p.c.on_light);
    }
    p.arrow((132.0, 68.0), (176.0, 68.0), p.c.mark);
    p.tool(End::Flat, 220.0, 112.0, 17.0, 48.0);
}

fn material_typed(p: &Pen<'_>) {
    p.block(12.0, 48.0, 118.0, 40.0, p.c.path, p.c.shank_dark);
    p.word(71.0, 68.0, "AL 6061-T6", p.c.on_light);
    p.arrow((136.0, 68.0), (170.0, 68.0), p.c.mark);
    p.block(178.0, 48.0, 90.0, 40.0, p.c.part_edge, p.c.shank_dark);
    p.word(223.0, 68.0, "6061", p.c.on_light);
    p.tick(256.0, 40.0);
}

/// The vise taken into the design to be measured or changed.
fn into_design(p: &Pen<'_>) {
    held(p);
    p.size((98.0, 26.0), (182.0, 26.0));
    p.pointer(200.0, 78.0);
}

/// The library's own put back in the setup.
fn from_library(p: &Pen<'_>) {
    folder(p, 20.0, 48.0, p.c.stock);
    p.arrow((86.0, 68.0), (134.0, 68.0), p.c.mark);
    small_vise(p, 146.0, 1.0);
}

/// Pieces to build a fixture of, one of them picked.
fn pieces(p: &Pen<'_>) {
    p.vise(24.0, 80.0, 62.0, 20.0);
    p.vise(24.0, 56.0, 16.0, 24.0);
    p.vise(70.0, 56.0, 16.0, 24.0);
    p.block(108.0, 86.0, 66.0, 14.0, p.c.mark, p.c.path);
    p.vise(200.0, 76.0, 52.0, 24.0);
    p.disc(226.0, 88.0, 6.0, p.c.ground, None);
    p.pointer(146.0, 92.0);
}

/// Jaws close on the stock, or the fixed one stands at the picked point.
fn across(p: &Pen<'_>, at_point: bool) {
    let edge = if at_point { 52.0 } else { 34.0 };
    p.vise(6.0, 104.0, 126.0, 18.0);
    if at_point {
        // A step in the stock's side, and the jaw in it.
        p.rect(34.0, 36.0, 70.0, 40.0, p.c.stock);
        p.rect(52.0, 75.0, 52.0, 23.0, p.c.stock);
    } else {
        p.rect(34.0, 36.0, 70.0, 62.0, p.c.stock);
    }
    p.vise(edge - 22.0, 78.0, 22.0, 26.0);
    p.vise(104.0, 78.0, 22.0, 26.0);
    p.line(&[(edge, 74.0), (edge, 104.0)], 3.4, p.c.mark);
    if at_point {
        p.disc(edge, 78.0, 4.4, p.c.mark, Some((1.2, p.c.path)));
    }
}

fn number_asked(p: &Pen<'_>) {
    small_vise(p, 14.0, 0.96);
    p.arrow((136.0, 74.0), (170.0, 74.0), p.c.mark);
    p.block(180.0, 54.0, 82.0, 40.0, p.c.path, p.c.shank_dark);
    p.word(221.0, 74.0, "05-0123", p.c.on_light);
}

// ---- Versions of a setup ----

/// Two setups side by side, the lines that differ in color.
fn two_versions(p: &Pen<'_>) {
    for (x, name) in [(16.0, "A"), (152.0, "B")] {
        p.block(x, 14.0, 112.0, 110.0, p.c.shank_dark, p.c.shank);
        p.word(x + 56.0, 28.0, name, p.c.path);
        for k in 0..3 {
            let y = 50.0 + k as f32 * 24.0;
            p.disc(x + 14.0, y, 5.0, p.c.tool, None);
            p.rect(x + 26.0, y - 4.0, 70.0, 8.0, if k == 1 { p.c.mark } else { p.c.path });
        }
    }
}

/// The stock each version leaves, not alike.
fn other_stock(p: &Pen<'_>) {
    for (x, name, low) in [(16.0, "A", 30.0), (152.0, "B", 52.0)] {
        p.stock(x, 44.0, 112.0, 76.0);
        p.rect(x + 56.0, 43.0, 58.0, low, p.c.ground);
        p.line(&[(x + 56.0, 44.0), (x + 56.0, 43.0 + low), (x + 112.0, 43.0 + low)], 3.0, p.c.mark);
        p.word(x + 28.0, 28.0, name, p.c.path);
    }
}

/// The imported toolpath and its new one: `on` says which cuts.
fn original_and_new(p: &Pen<'_>, equal: bool) {
    for (x, new) in [(20.0, false), (170.0, true)] {
        p.stock(x, 74.0, 90.0, 46.0);
        p.line(&[(x + 8.0, 62.0), (x + 82.0, 62.0)], 2.0, if new { p.c.mark } else { p.c.path });
        p.mill(x + 45.0, 42.0, 15.0);
    }
    if equal {
        p.big_word(140.0, 69.0, "=", p.c.path);
    } else {
        p.pointer(136.0, 60.0);
    }
}

// ---- Casting changes, warnings, zero ----

fn measure_from(p: &Pen<'_>) {
    p.part(60.0, 46.0, 160.0, 64.0);
    p.line(&[(60.0, 46.0), (60.0, 110.0)], 4.4, p.c.good);
    p.line(&[(220.0, 46.0), (220.0, 110.0)], 4.4, p.c.mark);
    p.size((60.0, 28.0), (220.0, 28.0));
    p.pointer(62.0, 80.0);
}

/// A casting that comes up short of the part along one end, checked where it doesn't.
fn one_spot(p: &Pen<'_>) {
    let top = [(30.0, 42.0), (150.0, 42.0), (250.0, 82.0)];
    p.band(&top, &[(30.0, 118.0), (150.0, 118.0), (250.0, 118.0)], p.c.stock);
    p.line(&[(30.0, 60.0), (250.0, 60.0), (250.0, 118.0), (30.0, 118.0), (30.0, 59.0)], 2.2, p.c.part);
    p.line(&[(196.0, 60.0), (250.0, 60.0)], 3.4, p.c.bad);
    p.disc(86.0, 60.0, 6.0, p.c.good, Some((1.4, p.c.path)));
    p.tick(86.0, 28.0);
    p.cross(226.0, 38.0);
}

/// The yellow sign, the list it opens, and the place it means.
fn warning(p: &Pen<'_>, step: u8) {
    let sign = |x: f32, y: f32| {
        p.convex(&[(x, y - 11.0), (x + 13.0, y + 11.0), (x - 13.0, y + 11.0)], p.c.stock, Some(p.c.on_light));
        p.word(x, y + 3.0, "!", p.c.on_light);
    };
    let lines = |x: f32, n: usize| {
        for k in 0..n {
            let y = 38.0 + k as f32 * 30.0;
            sign(x, y);
            p.rect(x + 24.0, y - 4.0, 70.0, 8.0, p.c.path);
        }
    };
    match step {
        0 | 1 => {
            sign(44.0, 68.0);
            if step == 1 {
                p.word(76.0, 69.0, "3X", p.c.path);
            }
            p.pointer(48.0, 78.0);
            p.arrow((98.0, 68.0), (138.0, 68.0), p.c.mark);
            lines(166.0, 3);
        }
        _ => {
            sign(24.0, 68.0);
            p.rect(46.0, 64.0, 56.0, 8.0, p.c.path);
            p.pointer(74.0, 78.0);
            p.arrow((112.0, 68.0), (148.0, 68.0), p.c.mark);
            p.part(162.0, 66.0, 100.0, 50.0);
            p.tool(End::Flat, 208.0, 80.0, 12.0, 36.0);
            p.disc(208.0, 78.0, 19.0, Color32::TRANSPARENT, Some((3.0, p.c.bad)));
        }
    }
}

fn pick_out(p: &Pen<'_>) {
    slab(p, 84.0, 122.0, [70.0, 70.0, 40.0], p.c.part, p.c.part_edge);
    p.disc(190.0, 68.0, 13.0, p.c.path, Some((1.6, p.c.mark)));
    p.cross(190.0, 68.0);
    p.pointer(196.0, 76.0);
}

/// The whole-round holes a drill or boring bar makes, left out of the corners.
fn round_left_out(p: &Pen<'_>) {
    p.part(50.0, 18.0, 180.0, 102.0);
    p.rect(72.0, 52.0, 66.0, 50.0, p.c.ground);
    p.rect(88.0, 36.0, 50.0, 18.0, p.c.ground);
    p.disc(88.0, 52.0, 16.0, p.c.ground, None);
    p.line(&Pen::arc(88.0, 52.0, 16.0, 180.0, 270.0), 3.4, p.c.mark);
    p.disc(186.0, 69.0, 24.0, p.c.ground, Some((1.4, p.c.part_edge)));
    p.cross(186.0, 69.0);
}

// ---- Post and Manual NC ----

/// The short name a control has room for.
fn short_name(p: &Pen<'_>) {
    p.block(30.0, 18.0, 220.0, 34.0, p.c.path, p.c.shank_dark);
    p.word(140.0, 35.0, "1234-501-22-A_OP50B", p.c.on_light);
    p.cross(262.0, 35.0);
    p.arrow((140.0, 56.0), (140.0, 82.0), p.c.mark);
    p.block(80.0, 86.0, 120.0, 34.0, p.c.path, p.c.shank_dark);
    p.word(140.0, 103.0, "22A_OP50B", p.c.on_light);
    p.tick(218.0, 103.0);
}

/// The name of a row in the program's list, typed.
fn row_name(p: &Pen<'_>, name: &str) {
    for k in 0..3 {
        let y = 32.0 + k as f32 * 37.0;
        let on = k == 1;
        p.rect(24.0, y - 15.0, 232.0, 30.0, if on { p.c.shank } else { p.c.shank_dark.gamma_multiply(0.6) });
        p.disc(44.0, y, 7.0, p.c.tool, None);
        if on {
            p.word(130.0, y, name, p.c.on_light);
            p.line(&[(196.0, y - 9.0), (196.0, y + 9.0)], 2.0, p.c.mark);
        } else {
            p.rect(64.0, y - 4.0, 110.0, 8.0, p.c.path.gamma_multiply(0.5));
        }
    }
}

/// The tool a toolpath before the line left in the spindle, measured.
fn tool_before(p: &Pen<'_>) {
    p.stock(16.0, 92.0, 86.0, 30.0);
    p.tool(End::Flat, 58.0, 92.0, 14.0, 40.0);
    p.arrow((104.0, 62.0), (152.0, 62.0), p.c.mark);
    p.block(186.0, 96.0, 36.0, 26.0, p.c.holder, p.c.shank_dark);
    p.block(178.0, 88.0, 52.0, 8.0, p.c.mark, p.c.shank_dark);
    p.tool(End::Flat, 204.0, 86.0, 14.0, 40.0);
}

// ---- The forms ----

/// The note at the head of a toolpath's lines.
fn note(p: &Pen<'_>) {
    p.block(60.0, 14.0, 160.0, 112.0, p.c.path, p.c.shank_dark);
    p.word(140.0, 32.0, "T5 M06", p.c.on_light);
    p.rect(68.0, 44.0, 144.0, 24.0, p.c.mark);
    p.word(140.0, 56.0, "(CHECK CLAMP)", p.c.on_light);
    p.word(140.0, 82.0, "G00 X1. Y2.", p.c.on_light);
    p.word(140.0, 102.0, "G01 Z-.5 F20.", p.c.on_light);
}

/// The measured sizes going out to paper.
fn printed(p: &Pen<'_>, on: bool) {
    p.block(24.0, 74.0, 90.0, 34.0, p.c.holder, p.c.shank_dark);
    if on {
        p.block(38.0, 18.0, 62.0, 62.0, p.c.path, p.c.shank_dark);
        for (k, line) in ["1  1.0002", "2   .4998"].into_iter().enumerate() {
            p.word(69.0, 36.0 + k as f32 * 20.0, line, p.c.on_light);
        }
    }
}

/// A new tool, and the speeds that come with it.
fn own_speeds(p: &Pen<'_>) {
    p.tool(End::Flat, 60.0, 112.0, 13.0, 40.0);
    p.arrow((88.0, 68.0), (122.0, 68.0), p.c.mark);
    p.tool(End::Flat, 156.0, 112.0, 21.0, 52.0);
    for (k, word) in ["RPM", "IPM"].into_iter().enumerate() {
        let y = 48.0 + k as f32 * 40.0;
        p.block(194.0, y - 14.0, 68.0, 28.0, p.c.mark, p.c.shank_dark);
        p.word(228.0, y, word, p.c.on_light);
    }
}

fn change_tool(p: &Pen<'_>) {
    one_tool(p, End::Flat);
    p.size((120.0, 128.0), (160.0, 128.0));
    p.size((176.0, 44.0), (176.0, 118.0));
}

/// A drilled hole nothing says is tapped yet.
fn not_tapped(p: &Pen<'_>) {
    let m = p.middle();
    m.part(20.0, 24.0, 98.0, 92.0);
    m.disc(69.0, 70.0, 24.0, p.c.ground, Some((1.4, p.c.part_edge)));
    m.big_word(69.0, 70.0, "?", p.c.mark);
}

/// The hover pictures nothing else holds, by the message each hover says. (Sorted.)
#[rustfmt::skip]
pub(crate) const PICTURES: &[(&str, Picture)] = &[
    ("manufacture.post_as.short_part_tip", Picture::One(short_name)),
    ("ui.cam.casting_from_tip", Picture::One(measure_from)),
    ("ui.cam.casting_remove_tip", Picture::Two([("ui.cam_pic.moved", |p| casting_face(p, true)), ("ui.cam_pic.before", |p| casting_face(p, false))])),
    ("ui.cam.casting_short_tip", Picture::One(one_spot)),
    ("ui.cam.casting_start_over_tip", Picture::Two([("ui.cam_pic.moved", |p| casting_face(p, true)), ("ui.cam_pic.before", |p| casting_face(p, false))])),
    ("ui.cam.fix_in_design_tip", Picture::One(into_design)),
    ("ui.cam.fix_join_across_on_tip", Picture::Two([(forms::OFF, |p| across(p, false)), (forms::ON, |p| across(p, true))])),
    ("ui.cam.fix_number_ask_tip", Picture::One(number_asked)),
    ("ui.cam.fix_piece_add_tip", Picture::One(pieces)),
    ("ui.cam.fix_piece_fresh_tip", Picture::One(from_library)),
    ("ui.cam.fix_use_library_tip", Picture::One(from_library)),
    ("ui.cam.fix_usual_tip", Picture::One(|p| template(p, true))),
    ("ui.cam.machlib_below_tip", Picture::One(below_the_spindle)),
    ("ui.cam.machlib_control_tip", Picture::One(control)),
    ("ui.cam.machlib_feed_tip", Picture::One(|p| going(p, true))),
    ("ui.cam.machlib_from_tip", Picture::One(made_from)),
    ("ui.cam.machlib_library_tip", Picture::One(machine_tools)),
    ("ui.cam.machlib_proshop_tip", Picture::One(on_the_order)),
    ("ui.cam.machlib_proved_tip", Picture::One(proved)),
    ("ui.cam.machlib_rapid_tip", Picture::One(|p| going(p, false))),
    ("ui.cam.machlib_setter_tip", Picture::One(setter)),
    ("ui.cam.machlib_table_tip", Picture::One(table_size)),
    ("ui.cam.machlib_top_rpm_tip", Picture::One(turning)),
    ("ui.cam.machlib_travel_tip", Picture::One(travels)),
    ("ui.cam.manual.name_tip", Picture::One(|p| row_name(p, "M01"))),
    ("ui.cam.manual.tool_tip", Picture::One(tool_before)),
    ("ui.cam.material_text_tip", Picture::One(material_typed)),
    ("ui.cam.material_tip", Picture::One(material)),
    ("ui.cam.min_radius.hole_tip", Picture::One(round_left_out)),
    ("ui.cam.nc.machine_tip", Picture::One(|p| machine(&p.middle(), true))),
    ("ui.cam.stock_as_typed_tip", Picture::One(stock_back)),
    ("ui.cam.template_default_tip", Picture::One(|p| template(p, true))),
    ("ui.cam.template_tip", Picture::One(|p| template(p, false))),
    ("ui.cam.versions_differ.about", Picture::One(two_versions)),
    ("ui.cam.versions_other_stock.about", Picture::One(other_stock)),
    ("ui.cam.versions_side_by_side.about", Picture::One(two_versions)),
    ("ui.cam.waits_for_compare.about", Picture::One(|p| original_and_new(p, true))),
    ("ui.cam.waits_for_you.about", Picture::One(|p| original_and_new(p, false))),
    ("ui.cam.warnings.list_tip", Picture::One(|p| warning(p, 1))),
    ("ui.cam.warnings.open_tip", Picture::One(|p| warning(p, 0))),
    ("ui.cam.warnings.show_tip", Picture::One(|p| warning(p, 2))),
    ("ui.cam.zero_pick_remove_tip", Picture::One(pick_out)),
    ("ui.cam_op_tip_name", Picture::One(|p| row_name(p, "EM .5 Face"))),
    ("ui.cam_op_tip_note", Picture::One(note)),
    ("ui.cam_op_tip_probe_print", Picture::Two([(forms::OFF, |p| printed(p, false)), (forms::ON, |p| printed(p, true))])),
    ("ui.cam_op_tip_tap_size_unknown", Picture::One(not_tapped)),
    ("ui.cam_op_tip_tool_edit", Picture::One(change_tool)),
    ("ui.cam_op_tip_tool_sizes", Picture::One(change_tool)),
    ("ui.cam_several_tip_tool", Picture::One(own_speeds)),
];
