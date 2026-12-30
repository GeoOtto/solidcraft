//! The hover pictures of the print's list and views, and what was left of the Tools panel. The pen
//! is in [`crate::manufacture_hover_pictures`].

use egui::Color32;

use crate::manufacture_hover_pictures::{self as forms, End, Pen, Picture, plate, tolerance_zone};
use crate::manufacture_hover_pictures_setup::{folder, slab};

// ---- The print ----

/// A tag on a print or in its list: its number in a circle.
fn tag(p: &Pen<'_>, x: f32, y: f32, number: &str, c: Color32) {
    p.disc(x, y, 9.5, c, Some((1.4, p.c.path)));
    p.word(x, y, number, p.c.on_light);
}

/// A print's page, its part drawn in lines, `tags` of its two sizes in color.
fn page(p: &Pen<'_>, x: f32, tags: bool) {
    let ink = p.c.on_light;
    p.block(x, 16.0, 118.0, 106.0, p.c.path, p.c.shank_dark);
    p.rect(x + 70.0, 104.0, 44.0, 1.4, ink);
    p.rect(x + 70.0, 104.0, 1.4, 16.0, ink);
    p.line(&[(x + 26.0, 44.0), (x + 76.0, 44.0), (x + 76.0, 84.0), (x + 26.0, 84.0), (x + 26.0, 43.0)], 1.8, ink);
    p.disc(x + 51.0, 64.0, 9.0, Color32::TRANSPARENT, Some((1.8, ink)));
    p.line(&[(x + 26.0, 32.0), (x + 76.0, 32.0)], 1.2, ink);
    p.line(&[(x + 58.0, 58.0), (x + 88.0, 40.0)], 1.2, ink);
    if tags {
        tag(p, x + 51.0, 31.0, "1", p.c.good);
        tag(p, x + 96.0, 38.0, "2", p.c.mark);
    }
}

/// Rows of the print's list: each with its tag, the ones in `lit` in color, `ticked` or not.
fn list(p: &Pen<'_>, x: f32, lit: [bool; 3], ticked: bool) {
    for (k, on) in lit.into_iter().enumerate() {
        let y = 34.0 + k as f32 * 36.0;
        if on {
            p.rect(x - 2.0, y - 15.0, 122.0, 30.0, p.c.shank_dark.gamma_multiply(0.6));
        }
        tag(p, x + 13.0, y, &(k + 1).to_string(), if on { if ticked { p.c.good } else { p.c.mark } } else { p.c.shank_dark });
        p.rect(x + 32.0, y - 4.0, 52.0, 8.0, p.c.path);
        if ticked && on {
            p.tick(x + 102.0, y);
        }
    }
}

fn page_and_list(p: &Pen<'_>) {
    page(p, 8.0, true);
    list(p, 146.0, [true, true, false], false);
}

/// A print read out of a folder.
fn read_print(p: &Pen<'_>, picked: bool) {
    folder(p, 20.0, 48.0, p.c.stock);
    if picked {
        p.pointer(50.0, 72.0);
    }
    p.arrow((92.0, 69.0), (136.0, 69.0), p.c.mark);
    page(p, 150.0, false);
}

/// One row, taken (`ok`), left off, or asking for a look.
fn row(p: &Pen<'_>, c: Color32, text: &str, end: i8) {
    p.rect(20.0, 48.0, 240.0, 42.0, p.c.shank_dark.gamma_multiply(0.6));
    tag(p, 44.0, 69.0, "2", c);
    p.word(128.0, 69.0, text, p.c.path);
    match end {
        1 => p.tick(230.0, 69.0),
        -1 => p.cross(230.0, 69.0),
        _ => p.big_word(230.0, 69.0, "?", p.c.mark),
    }
}

/// The part with `n` sizes over it.
fn sizes_on_part(p: &Pen<'_>, n: usize, lit: bool) {
    slab(p, 140.0, 126.0, [84.0, 74.0, 24.0], p.c.part, p.c.part_edge);
    let at = [(108.0, 40.0, "2.000"), (196.0, 44.0, "1.500"), (56.0, 84.0, ".750"), (228.0, 88.0, ".250"), (142.0, 74.0, "1.000")];
    for &(x, y, text) in at.iter().take(n) {
        p.rect(x - 21.0, y - 9.0, 42.0, 18.0, if lit { p.c.mark } else { p.c.path });
        p.word(x, y, text, p.c.on_light);
    }
    if lit {
        p.pointer(136.0, 66.0);
    }
}

/// A print's view on the part's own side, `off` it or right on it.
fn view_on_part(p: &Pen<'_>, off: f32) {
    p.part(30.0, 92.0, 78.0, 30.0);
    let y = 92.0 - off;
    p.line(&[(24.0, y), (114.0, y)], 4.0, p.c.path);
    for x in [36.0, 62.0, 88.0] {
        p.line(&[(x, y), (x, y - 12.0)], 1.6, p.c.mark);
    }
    if off > 4.0 {
        p.size((124.0, 92.0), (124.0, y));
    }
}

/// The page laid on the part.
fn lay_view(p: &Pen<'_>) {
    page(p, 6.0, false);
    p.arrow((132.0, 69.0), (162.0, 69.0), p.c.mark);
    p.part(174.0, 30.0, 98.0, 78.0);
    p.disc(223.0, 69.0, 17.0, p.c.ground, Some((1.4, p.c.part_edge)));
    p.size((174.0, 20.0), (272.0, 20.0));
    p.size((206.0, 69.0), (240.0, 69.0));
}

/// The part whole, or cut open through its hole.
fn section(p: &Pen<'_>, cut: bool) {
    p.part(18.0, 34.0, 102.0, 72.0);
    if cut {
        p.rect(54.0, 34.0, 30.0, 72.0, p.c.ground);
        p.line(&[(54.0, 34.0), (54.0, 106.0)], 1.6, p.c.part_edge);
        p.line(&[(84.0, 34.0), (84.0, 106.0)], 1.6, p.c.part_edge);
        for (from, to) in [(18.0, 54.0), (84.0, 120.0)] {
            for k in 0..5 {
                let y = 48.0 + k as f32 * 14.0;
                p.line(&[(from, y), (to, y - 14.0)], 1.8, p.c.mark);
            }
        }
    } else {
        p.dashed((54.0, 34.0), (54.0, 106.0), p.c.on_light);
        p.dashed((84.0, 34.0), (84.0, 106.0), p.c.on_light);
    }
}

fn page_size(p: &Pen<'_>, large: bool) {
    let (x, y, w, h) = if large { (8.0, 10.0, 122.0, 118.0) } else { (8.0, 40.0, 54.0, 58.0) };
    p.block(x, y, w, h, p.c.path, p.c.shank_dark);
    let (cx, cy, k) = (x + w / 2.0, y + h / 2.0, w / 122.0);
    p.disc(cx, cy, 30.0 * k, Color32::TRANSPARENT, Some((1.8, p.c.on_light)));
    p.line(&[(cx - 30.0 * k, cy), (cx + 30.0 * k, cy)], 1.4, p.c.on_light);
    if !large {
        slab(p, 98.0, 98.0, [28.0, 28.0, 18.0], p.c.part, p.c.part_edge);
    }
}

/// What is measured on the model: between two faces, their angle, a hole, a chamfer.
fn measured(p: &Pen<'_>, what: u8) {
    match what {
        0 => {
            p.part(80.0, 44.0, 120.0, 70.0);
            p.line(&[(80.0, 44.0), (80.0, 114.0)], 4.4, p.c.mark);
            p.line(&[(200.0, 44.0), (200.0, 114.0)], 4.4, p.c.mark);
            p.size((80.0, 26.0), (200.0, 26.0));
            p.pointer(200.0, 78.0);
        }
        1 => {
            p.convex(&[(70.0, 114.0), (216.0, 114.0), (216.0, 30.0)], p.c.part, Some(p.c.part_edge));
            p.line(&[(70.0, 114.0), (216.0, 114.0)], 4.4, p.c.mark);
            p.line(&[(70.0, 114.0), (216.0, 30.0)], 4.4, p.c.mark);
            p.line(&Pen::arc(70.0, 114.0, 70.0, -29.0, 0.0), 2.4, p.c.path);
            p.pointer(170.0, 58.0);
        }
        2 => {
            p.part(76.0, 14.0, 128.0, 110.0);
            p.disc(140.0, 69.0, 32.0, p.c.ground, Some((4.0, p.c.mark)));
            p.size((108.0, 69.0), (172.0, 69.0));
            p.pointer(163.0, 92.0);
        }
        _ => {
            p.convex(&[(60.0, 40.0), (164.0, 40.0), (204.0, 80.0), (204.0, 122.0), (60.0, 122.0)], p.c.part, Some(p.c.part_edge));
            p.line(&[(164.0, 40.0), (204.0, 80.0)], 4.4, p.c.mark);
            p.dashed((164.0, 40.0), (164.0, 14.0), p.c.mark);
            p.dashed((204.0, 80.0), (204.0, 14.0), p.c.mark);
            p.size((164.0, 24.0), (204.0, 24.0));
            p.pointer(184.0, 60.0);
        }
    }
}

/// A note of the print's put on a face of the model.
fn note_to_face(p: &Pen<'_>) {
    p.block(12.0, 30.0, 76.0, 34.0, p.c.path, p.c.shank_dark);
    p.word(50.0, 47.0, "BREAK", p.c.on_light);
    slab(p, 200.0, 124.0, [56.0, 56.0, 28.0], p.c.part, p.c.part_edge);
    p.arrow((96.0, 48.0), (182.0, 66.0), p.c.mark);
    p.pointer(188.0, 68.0);
}

/// The places of a callout, numbered.
fn places(p: &Pen<'_>) {
    let m = p.middle();
    plate(&m, [true, true, true, true, false], None);
    p.big_word(36.0, 69.0, "4X", p.c.path);
}

/// The print says a size the model hasn't.
fn not_found(p: &Pen<'_>) {
    page(p, 8.0, false);
    tag(p, 104.0, 38.0, "2", p.c.bad);
    p.part(160.0, 34.0, 96.0, 72.0);
    p.cross(208.0, 70.0);
}

/// A tool looking straight down on what it can make.
fn seen_by_tool(p: &Pen<'_>) {
    p.part(20.0, 92.0, 240.0, 60.0);
    p.rect(124.0, 92.0, 32.0, 24.0, p.c.ground);
    p.tool(End::Flat, 140.0, 84.0, 14.0, 40.0);
    p.size((124.0, 128.0), (156.0, 128.0));
    p.size((176.0, 92.0), (176.0, 116.0));
}

// ---- Tools ----

/// The job's tool, the library's, or both ways: which one's settings go over the other's.
fn between_library(p: &Pen<'_>, to_library: bool) {
    let c = p.c;
    p.rect(32.0, 22.0, 22.0, 44.0, c.shank);
    p.block(32.0, 66.0, 22.0, 42.0, if to_library { c.mark } else { c.tool }, c.tool_light);
    folder(p, 196.0, 50.0, if to_library { c.stock } else { c.mark });
    if to_library { p.arrow((74.0, 70.0), (178.0, 70.0), c.mark) } else { p.arrow((178.0, 70.0), (74.0, 70.0), c.mark) }
}

/// A tool of the job held against its own in the library, and they differ.
fn differs(p: &Pen<'_>) {
    p.tool(End::Flat, 66.0, 112.0, 20.0, 50.0);
    p.big_word(140.0, 69.0, "\u{2260}", p.c.mark);
    folder(p, 186.0, 50.0, p.c.stock);
}

/// One tool, and another the same made beside it.
fn copied(p: &Pen<'_>) {
    p.tool(End::Flat, 70.0, 112.0, 20.0, 50.0);
    p.arrow((104.0, 72.0), (168.0, 72.0), p.c.mark);
    p.tool(End::Flat, 206.0, 112.0, 20.0, 50.0);
    p.line(&[(182.0, 116.0), (230.0, 116.0)], 3.0, p.c.mark);
}

/// Libraries in a folder, one of them picked.
fn libraries(p: &Pen<'_>, picked: Option<usize>) {
    for k in 0..3 {
        folder(p, 26.0 + k as f32 * 86.0, 48.0, if picked == Some(k) { p.c.mark } else { p.c.stock });
    }
    if let Some(k) = picked {
        p.pointer(56.0 + k as f32 * 86.0, 72.0);
    }
}

/// The pockets of a machine beside the length and diameter numbers a program calls.
fn offsets(p: &Pen<'_>) {
    p.tool(End::Flat, 60.0, 112.0, 20.0, 50.0);
    for (k, word) in ["T5", "H5", "D5"].into_iter().enumerate() {
        let x = 126.0 + k as f32 * 52.0;
        p.block(x - 21.0, 50.0, 42.0, 38.0, if k == 0 { p.c.path } else { p.c.mark }, p.c.shank_dark);
        p.word(x, 69.0, word, p.c.on_light);
    }
}

// ---- What was left of the forms and New Setup ----

/// How many teeth of a thread mill cut at each step.
fn teeth(p: &Pen<'_>, n: usize) {
    p.rect(0.0, 10.0, 48.0, 128.0, p.c.part);
    p.rect(66.0, -2.0, 34.0, 24.0, p.c.shank);
    p.rect(66.0, 20.0, 34.0, 96.0, p.c.tool);
    for k in 0..8 {
        let y = 24.0 + k as f32 * 11.0;
        let cuts = k >= 8 - n;
        p.convex(&[(67.0, y), (47.0, y + 5.5), (67.0, y + 11.0)], if cuts { p.c.mark } else { p.c.tool }, Some(p.c.tool_light));
    }
}

/// Faces of a part set apart from the rest.
fn set_apart(p: &Pen<'_>) {
    p.part(20.0, 78.0, 240.0, 60.0);
    p.block(150.0, 50.0, 60.0, 28.0, p.c.mark, p.c.part_edge);
    p.dashed((138.0, 78.0), (138.0, 34.0), p.c.path);
    p.dashed((138.0, 34.0), (222.0, 34.0), p.c.path);
    p.dashed((222.0, 34.0), (222.0, 78.0), p.c.path);
    p.tool(End::Flat, 78.0, 78.0, 20.0, 46.0);
}

/// A side of the limit box typed on its own.
fn box_sides(p: &Pen<'_>) {
    let m = p.middle();
    m.part(34.0, 42.0, 70.0, 54.0);
    m.line(&[(16.0, 30.0), (126.0, 30.0), (126.0, 122.0), (16.0, 122.0), (16.0, 29.0)], 2.2, m.c.mark);
    m.size((16.0, 69.0), (34.0, 69.0));
    m.size((104.0, 69.0), (126.0, 69.0));
    m.size((69.0, 30.0), (69.0, 42.0));
    m.size((69.0, 96.0), (69.0, 122.0));
}

/// The pictures of the print and the rest, by the message each hover says. (Sorted.)
#[rustfmt::skip]
pub(crate) const PICTURES: &[(&str, Picture)] = &[
    ("ui.cam_op_tip_group_add", Picture::One(set_apart)),
    ("ui.cam_op_tip_limit_sides", Picture::One(box_sides)),
    ("ui.cam_op_tip_probe_null_band", Picture::Two([("ui.cam_pic.left_alone_in", |p| tolerance_zone(p, true)), ("ui.cam_pic.corrected_out", |p| tolerance_zone(p, false))])),
    ("ui.cam_op_tip_teeth_per_step", Picture::Two([("1", |p| teeth(p, 1)), ("4", |p| teeth(p, 4))])),
    ("ui.cam_tool_offsets_follow_help", Picture::One(offsets)),
    ("ui.cam_tools_check_libraries_help", Picture::One(differs)),
    ("ui.cam_tools_copy_tool_help", Picture::One(copied)),
    ("ui.cam_tools_link_send_help", Picture::One(|p| between_library(p, true))),
    ("ui.cam_tools_link_take_help", Picture::One(|p| between_library(p, false))),
    ("ui.cam_tools_pick_folder_help", Picture::One(|p| libraries(p, None))),
    ("ui.cam_tools_pick_library_help", Picture::One(|p| libraries(p, Some(1)))),
    ("ui.cam_tools_show_differs_help", Picture::One(differs)),
    ("ui.print_on_part.along_tool_tip", Picture::One(seen_by_tool)),
    ("ui.print_on_part.lay_tip", Picture::One(lay_view)),
    ("ui.print_on_part.section_tip", Picture::Two([(forms::OFF, |p| section(p, false)), (forms::ON, |p| section(p, true))])),
    ("ui.print_on_part.show_all_tip", Picture::One(|p| sizes_on_part(p, 5, false))),
    ("ui.print_on_part.show_picked_tip", Picture::One(|p| sizes_on_part(p, 1, true))),
    ("ui.print_on_part.show_side_tip", Picture::One(|p| sizes_on_part(p, 2, false))),
    ("ui.print_on_part.slide_tip", Picture::Two([("0", |p| view_on_part(p, 2.0)), ("ui.cam_pic.moved_out", |p| view_on_part(p, 38.0))])),
    ("ui.print_rows.accept_all_tip", Picture::Two([("ui.cam_pic.before", |p| list(p, 8.0, [false; 3], false)), ("ui.cam_pic.accepted", |p| list(p, 8.0, [true, true, false], true))])),
    ("ui.print_rows.how_many_tip", Picture::One(places)),
    ("ui.print_rows.leave_off_tip", Picture::One(|p| row(p, p.c.shank_dark, "1.000", -1))),
    ("ui.print_rows.look_tip", Picture::One(|p| row(p, p.c.mark, "1.000", 0))),
    ("ui.print_rows.measure_angle_tip", Picture::One(|p| measured(p, 1))),
    ("ui.print_rows.measure_chamfer_tip", Picture::One(|p| measured(p, 3))),
    ("ui.print_rows.measure_round_tip", Picture::One(|p| measured(p, 2))),
    ("ui.print_rows.measure_two_tip", Picture::One(|p| measured(p, 0))),
    ("ui.print_rows.place_tip", Picture::One(|p| plate(&p.middle(), [false, false, true, false, false], Some(2)))),
    ("ui.print_rows.point_tip", Picture::One(note_to_face)),
    ("ui.print_rows.read_other_tip", Picture::One(|p| read_print(p, true))),
    ("ui.print_rows.read_tip", Picture::One(|p| read_print(p, false))),
    ("ui.print_rows.says_not_found_tip", Picture::One(not_found)),
    ("ui.print_rows.tagged_tip", Picture::One(|p| page(p, 81.0, true))),
    ("ui.print_rows.typed_tip", Picture::One(|p| row(p, p.c.mark, "1.000 \u{b1}", 0))),
    ("ui.print_rows.use_tip", Picture::One(|p| row(p, p.c.good, "1.000", 1))),
    ("ui.print_rows.view_tip", Picture::One(page_and_list)),
    ("ui.print_view.larger_tip", Picture::Two([(forms::SMALL, |p| page_size(p, false)), (forms::BIG, |p| page_size(p, true))])),
    ("ui.print_view.smaller_tip", Picture::Two([(forms::SMALL, |p| page_size(p, false)), (forms::BIG, |p| page_size(p, true))])),
];
