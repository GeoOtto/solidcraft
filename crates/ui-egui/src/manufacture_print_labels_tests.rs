//! Which of a print's dimensions show, and where their words stand.

use super::*;

const VIEW: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(900.0, 600.0));
const PART: Rect = Rect::from_min_max(pos2(250.0, 150.0), pos2(650.0, 450.0));
const SIZE: Vec2 = vec2(110.0, 26.0);

fn clear(plates: &[Option<Rect>]) -> Vec<Rect> {
    let plates: Vec<Rect> = plates.iter().flatten().copied().collect();
    for (i, a) in plates.iter().enumerate() {
        assert!(VIEW.contains_rect(*a), "{a:?} is out of the view");
        assert!(plates[..i].iter().all(|b| !a.intersects(*b)), "{a:?} is on another");
    }
    plates
}

#[test]
fn a_distance_keeps_its_line_and_a_size_stands_beside_the_part() {
    let (line, hole) = (At::Line(pos2(450.0, 100.0)), At::Beside(vec![pos2(300.0, 200.0), pos2(290.0, 210.0)]));
    let out = placed(&[(&line, SIZE), (&hole, SIZE)], PART, VIEW, VIEW).0;
    let plates = clear(&out);
    assert_eq!(plates[0].center(), pos2(450.0, 100.0));
    assert!(plates[1].right() < PART.left(), "off the part: {:?}", plates[1]);
    assert_eq!(leader_tip(&line, plates[0]), None);
    assert_eq!(leader_tip(&hole, plates[1]), Some(pos2(290.0, 210.0)), "to the nearest point of the hole");
}

#[test]
fn two_distances_at_one_place_do_not_lie_on_each_other() {
    let at = At::Line(pos2(450.0, 300.0));
    let plates = clear(&placed(&[(&at, SIZE), (&at, SIZE)], PART, VIEW, VIEW).0);
    assert_eq!(plates.len(), 2);
    assert!(leader_tip(&at, plates[1]).is_some(), "the one moved points back to its line");
}

#[test]
fn a_part_that_fills_the_view_still_has_its_words_in_it() {
    let holes: Vec<At> = (0..12u8).map(|i| At::Beside(vec![pos2(100.0 + 60.0 * f32::from(i), 300.0)])).collect();
    let callouts: Vec<_> = holes.iter().map(|h| (h, SIZE)).collect();
    let part = Rect::from_min_max(pos2(-4000.0, -3000.0), pos2(5000.0, 3500.0));
    assert_eq!(clear(&placed(&callouts, part, VIEW, VIEW).0).len(), 12);
    assert_eq!(placed(&[(&At::Beside(vec![pos2(1200.0, 300.0)]), SIZE)], part, VIEW, VIEW).0, [None], "what it is for is out of the view");
    assert_eq!(placed(&[(&At::Beside(Vec::new()), SIZE)], part, VIEW, VIEW).0, [None]);
}

#[test]
fn words_stay_clear_of_a_panel_over_the_part() {
    let open = Rect::from_min_max(pos2(400.0, 0.0), VIEW.max);
    let (hole, line) = (At::Beside(vec![pos2(300.0, 200.0)]), At::Line(pos2(380.0, 300.0)));
    let plates = clear(&placed(&[(&hole, SIZE), (&line, SIZE)], PART, open, VIEW).0);
    assert!(plates.len() == 2 && plates.iter().all(|p| open.contains_rect(*p)), "{plates:?}");
}

#[test]
fn a_size_with_no_room_beside_the_part_never_lies_on_its_own_hole() {
    // The part fills what the panel leaves open: the words go on it, but not on the hole.
    let open = Rect::from_min_max(pos2(0.0, 0.0), pos2(420.0, 600.0));
    let part = Rect::from_min_max(pos2(10.0, 100.0), pos2(890.0, 500.0));
    for x in [40.0, 130.0, 210.0, 300.0, 390.0] {
        let hole = Rect::from_center_size(pos2(x, 300.0), vec2(40.0, 40.0));
        let ring = [hole.left_center(), hole.center_top(), hole.right_center(), hole.center_bottom()];
        let plates = clear(&placed(&[(&At::Beside(ring.to_vec()), SIZE)], part, open, VIEW).0);
        assert!(plates.len() == 1 && open.contains_rect(plates[0]) && !plates[0].intersects(hole), "at {x}: {plates:?}");
    }
}

#[test]
fn what_was_pointed_at_stays_until_something_else_is() {
    let mut h = crate::scenario::Harness::new();
    h.app.run("solid.box", serde_json::json!({"length": 40, "width": 40, "height": 20})).unwrap();
    let body = h.app.session.model.state().bodies[0].name.clone();
    let face = |index: usize| Hit::Face { body: body.clone(), index, point: cad_values::Vec3::ZERO };
    assert!(faces_meant(&h.app).is_empty());
    h.app.viewport.hover = Some(face(2));
    assert_eq!(faces_meant(&h.app), HashSet::from([(body.clone(), 2)]));
    // Off the part, on the way to the words beside it.
    h.app.viewport.hover = None;
    assert_eq!(faces_meant(&h.app), HashSet::from([(body.clone(), 2)]));
    h.app.viewport.hover = Some(face(3));
    h.app.session.selection = vec![Sel::Face { body: body.clone(), index: 1, point: cad_values::Vec3::ZERO }];
    assert_eq!(faces_meant(&h.app), HashSet::from([(body.clone(), 1), (body.clone(), 3)]));
    // An edge is of two faces.
    h.app.session.selection.clear();
    h.app.viewport.hover = Some(Hit::Edge { body, index: 0, mid: cad_values::Vec3::ZERO, point: cad_values::Vec3::ZERO });
    assert_eq!(faces_meant(&h.app).len(), 2);
}

/// Dimensions still to be checked stay where their print has them: of two in one place the first
/// keeps its words, the other only its tag. Nothing else is written over them.
#[test]
fn what_is_still_to_be_checked_stays_where_the_print_has_it() {
    let at = |x: f32| At::Print { at: pos2(x, 300.0), high: 12.0, tip: None };
    let (a, b, c, line) = (at(300.0), at(340.0), at(600.0), At::Line(pos2(600.0, 300.0)));
    let (plates, small) = placed(&[(&line, SIZE), (&a, SIZE), (&b, SIZE), (&c, SIZE)], PART, VIEW, VIEW);
    let centers: Vec<f32> = clear(&plates).iter().skip(1).map(|p| p.center().x).collect();
    assert_eq!((centers, small), (vec![300.0, 340.0, 600.0], HashSet::from([2])));
    let line = plates[0].unwrap();
    assert!(plates[1..].iter().flatten().all(|p| !p.intersects(line)), "{plates:?}");
}

/// The numbers of both units start at one edge and so do their tolerances, whatever stands before
/// them; the brackets and the diameter sign hang to the left.
#[test]
fn both_units_line_up_on_their_digits_and_their_tolerances() {
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
        let set = |text: &str, other: Option<&str>, tapped: bool| {
            Set::of(ui.painter(), &Words { text: text.to_owned(), other: other.map(str::to_owned), tapped }, 14.0, Color32::BLACK)
        };
        let at = |s: &Set, text: &str| s.parts.iter().find(|(_, g)| g.text() == text).unwrap_or_else(|| panic!("no {text}")).0;
        let both = set("\u{2300}40.00 +.03/-.00 [1.575 +.001/-.000] THRU", None, false);
        assert_eq!(at(&both, "40.00").x, at(&both, "1.575").x);
        assert_eq!(at(&both, "+.03").x, at(&both, "+.001").x);
        assert!(at(&both, "+.03").y < at(&both, "-.00").y && at(&both, "40.00").y < at(&both, "1.575").y);
        assert!(at(&both, "\u{2300}").x < at(&both, "40.00").x && at(&both, "THRU").y > at(&both, "1.575").y);
        assert_eq!(both.strokes.len(), 6, "a pair of tall brackets");
        // The other unit written by us stands as the print's own would; a tap drill is a line of its own.
        let ours = set("1.250", Some("[31.75]"), false);
        assert_eq!(at(&ours, "1.250").x, at(&ours, "31.75").x);
        let tap = set("M6X1.0 TAP", Some("Drill 5.0"), true);
        assert!(tap.strokes.is_empty() && at(&tap, "Drill 5.0").y > at(&tap, "M6X1.0 TAP").y);
        assert!(both.parts.iter().all(|(p, g)| p.x >= 0.0 && p.x + g.size().x <= both.size.x + 0.5 && p.y + g.size().y <= both.size.y + 3.0));
    });
    out.textures_delta.clear();
}
