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
    let out = placed(&[(&line, SIZE), (&hole, SIZE)], PART, VIEW, VIEW);
    let plates = clear(&out);
    assert_eq!(plates[0].center(), pos2(450.0, 100.0));
    assert!(plates[1].right() < PART.left(), "off the part: {:?}", plates[1]);
    assert_eq!(leader_tip(&line, plates[0]), None);
    assert_eq!(leader_tip(&hole, plates[1]), Some(pos2(290.0, 210.0)), "to the nearest point of the hole");
}

#[test]
fn two_distances_at_one_place_do_not_lie_on_each_other() {
    let at = At::Line(pos2(450.0, 300.0));
    let plates = clear(&placed(&[(&at, SIZE), (&at, SIZE)], PART, VIEW, VIEW));
    assert_eq!(plates.len(), 2);
    assert!(leader_tip(&at, plates[1]).is_some(), "the one moved points back to its line");
}

#[test]
fn a_part_that_fills_the_view_still_has_its_words_in_it() {
    let holes: Vec<At> = (0..12u8).map(|i| At::Beside(vec![pos2(100.0 + 60.0 * f32::from(i), 300.0)])).collect();
    let callouts: Vec<_> = holes.iter().map(|h| (h, SIZE)).collect();
    let part = Rect::from_min_max(pos2(-4000.0, -3000.0), pos2(5000.0, 3500.0));
    assert_eq!(clear(&placed(&callouts, part, VIEW, VIEW)).len(), 12);
    assert_eq!(placed(&[(&At::Beside(vec![pos2(1200.0, 300.0)]), SIZE)], part, VIEW, VIEW), [None], "what it is for is out of the view");
    assert_eq!(placed(&[(&At::Beside(Vec::new()), SIZE)], part, VIEW, VIEW), [None]);
}

#[test]
fn words_stay_clear_of_a_panel_over_the_part() {
    let open = Rect::from_min_max(pos2(400.0, 0.0), VIEW.max);
    let (hole, line) = (At::Beside(vec![pos2(300.0, 200.0)]), At::Line(pos2(380.0, 300.0)));
    let plates = clear(&placed(&[(&hole, SIZE), (&line, SIZE)], PART, open, VIEW));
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
        let plates = clear(&placed(&[(&At::Beside(ring.to_vec()), SIZE)], part, open, VIEW));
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
