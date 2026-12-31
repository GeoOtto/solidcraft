//! Joining a vise to the part from the setup form: the clicks, the card's rows, and which vise
//! the setup's work offset follows.

use egui::{Event, Key, Modifiers, PointerButton, vec2};
use serde_json::json;
use solidcraft_engine::doc::manufacture::model::{FixtureUse, SetupFinding, ZeroGeometry};

use super::*;
use crate::manufacture_fixture_build::tests::{riser, setup_open, typed, vise};
use crate::manufacture_fixture_build::{add, remove};
use crate::manufacture_workholding::list_param;

fn inches() -> Document {
    Document { units: "in".into(), ..Document::default() }
}

fn corner(name: &str) -> JointTarget {
    JointTarget { to: ZeroPick::Stock { geometry: ZeroGeometry::Point { name: name.into() } }, at: [0.0; 3], near: [0.0; 3], keep_grip: false }
}

fn sent(doc: &Document, f: &WorkholdingFields) -> Vec<FixtureUse> {
    serde_json::from_value(list_param(doc, f).unwrap()).unwrap()
}

/// Each vise: whether it holds the stock, whether it is joined, and its work offset as sent.
fn state(doc: &Document, f: &WorkholdingFields) -> Vec<(bool, bool, bool)> {
    let sent = sent(doc, f);
    f.uses.iter().zip(sent).filter(|(u, _)| u.def.seat.is_some()).map(|(u, s)| (u.holds(), s.joined.is_some(), s.offset.is_some())).collect()
}

/// George, 2026-12-30: "When this is set to stock should it not hide the options for joining to the
/// part or fixture". What is joined keeps its rows, and a vise holding nothing its buttons.
#[test]
fn the_vise_holding_the_stock_shows_a_join_only_once_it_is_picked() {
    use crate::manufacture_piece_joint::Placing;
    let shown = |change: &dyn Fn(&mut WorkholdingFields, String)| {
        crate::scenario::clear_handles();
        let mut h = setup_open(false);
        typed(&mut h, |doc, f| {
            add(doc, &mut f.workholding, &vise());
            let id = f.workholding.uses[0].use_id().to_string();
            change(&mut f.workholding, id);
        });
        let ctx = egui::Context::default();
        for _ in 0..3 {
            let screen = egui::Rect::from_min_size(Pos2::ZERO, vec2(340.0, 2400.0));
            let input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| crate::manufacture_window::form_content_in_unit(&mut h.app, ui));
            out.textures_delta.clear();
        }
        let Some(Form::Setup(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { panic!("the setup form") };
        let id = f.workholding.uses[0].use_id();
        ["cam:fix-join:", "cam:fix-joint:"].map(|name| crate::scenario::handle_at(&format!("{name}{id}")).is_some())
    };
    assert_eq!(shown(&|_, _| ()), [false, false], "automatic");
    assert_eq!(shown(&|f, _| f.uses[0].idle = true), [true, true], "holds nothing");
    assert_eq!(shown(&|f, id| f.build.joining = Some(Joining { id, point: None, wrong: None })), [false, false], "being joined: Cancel");
    assert_eq!(shown(&|f, id| f.build.piece = Some(Placing::start(&id))), [false, false]);
    let doc = inches();
    let to_corner = |f: &mut WorkholdingFields, id: String| join(&doc, f, &id, JawPoint::default(), corner("-x+y+z"));
    assert_eq!(shown(&to_corner), [true, false], "joined to the stock: its points can be picked again");
}

/// Two vises on one long part, on the table and on a riser: the first keeps the setup's offset,
/// the second runs in it, and taken off the part again has its own back.
#[test]
fn a_second_vise_joined_to_the_part_holds_it_in_the_firsts_offset() {
    let doc = inches();
    for on_riser in [false, true] {
        let mut f = WorkholdingFields::default();
        if on_riser {
            add(&doc, &mut f, &riser());
        }
        add(&doc, &mut f, &vise());
        add(&doc, &mut f, &vise());
        for (u, offset) in f.uses.iter_mut().filter(|u| u.def.seat.is_some()).zip(["G54", "G55"]) {
            u.offset = offset.into();
            // Where the preview puts one beside the other on the table.
            if u.place_beside.take().is_some() {
                (u.table_x, u.table_y, u.table_z) = ("12 in".into(), "0 in".into(), "0 in".into());
            }
        }
        assert_eq!(state(&doc, &f), [(true, false, true), (false, false, true)]);
        join(&doc, &mut f, "vise-2", JawPoint::default(), corner("+x+y+z"));
        assert_eq!(state(&doc, &f), [(true, false, true), (true, true, false)], "on a riser: {on_riser}");
        assert_eq!(holder_of(&f), Some(("vise".into(), "G54".into())));
        assert!(f.uses.iter().all(|u| !u.table && u.place_beside.is_none()), "nothing left on the table");
        // Both joined: the first is still the one the setup runs in.
        join(&doc, &mut f, "vise", JawPoint::default(), corner("-x+y+z"));
        assert_eq!(state(&doc, &f), [(true, true, true), (true, true, false)]);
        assert_eq!(holder_of(&f), Some(("vise".into(), "G54".into())));
        // The first by itself again, then the second: that one goes back to where it stood.
        back_to_automatic(&mut f, "vise");
        assert_eq!(state(&doc, &f), [(true, false, true), (true, true, false)]);
        back_to_automatic(&mut f, "vise-2");
        let second = f.uses.last().unwrap();
        assert_eq!((second.idle, second.table), (on_riser, !on_riser));
        assert_eq!((second.offset.as_str(), holder_of(&f)), ("G55", Some(("vise".into(), "G54".into()))));
    }
}

/// The vise above the one holding the stock joined too, then the one below placed by itself: the
/// setup's offset stays G54 all along.
#[test]
fn joining_never_changes_the_setups_offset() {
    let doc = inches();
    let mut f = WorkholdingFields::default();
    add(&doc, &mut f, &vise());
    add(&doc, &mut f, &vise());
    (f.uses[0].offset, f.uses[1].offset) = ("G54".into(), "G55".into());
    join(&doc, &mut f, "vise", JawPoint::default(), corner("-x+y+z"));
    join(&doc, &mut f, "vise-2", JawPoint::default(), corner("+x+y+z"));
    back_to_automatic(&mut f, "vise-2");
    assert_eq!(holder_of(&f), Some(("vise-2".into(), "G54".into())));
    assert_eq!(f.uses[0].offset, "G55");
    // The one holding it taken out: the joined one still does.
    remove(&mut f, 1);
    assert_eq!(state(&doc, &f), [(true, true, true)]);
    assert_eq!(holder_of(&f), Some(("vise".into(), "G54".into())));
}

/// "This fixture" changed on the card itself, in the window: the first vise put aside while the
/// joined one still holds the part, then taken back.
#[test]
fn a_vise_put_aside_or_taken_back_beside_a_joined_one_keeps_the_offset() {
    let mut h = setup_open(false);
    typed(&mut h, |doc, f| {
        let w = &mut f.workholding;
        add(doc, w, &vise());
        add(doc, w, &vise());
        (w.uses[0].offset, w.uses[1].offset) = ("G54".into(), "G55".into());
        join(doc, w, "vise-2", JawPoint::default(), corner("+x+y+z"));
        // As the row does, both ways.
        for aside in [true, false] {
            let before = holder_of(w).map(|(id, _)| id);
            if aside {
                w.uses[0].table = true;
            } else {
                crate::manufacture_fixture_build::take_stock(w, "vise");
            }
            keep_offset(w, before);
            let now = holder_of(w).unwrap();
            assert_eq!(now, (if aside { "vise-2" } else { "vise" }.into(), "G54".into()));
        }
        assert_eq!(w.uses[1].offset, "G55");
    });
}

#[test]
fn the_typed_distances_are_kept_in_the_setup_and_read_back() {
    let doc = inches();
    let mut f = WorkholdingFields::default();
    add(&doc, &mut f, &vise());
    join(&doc, &mut f, "vise", JawPoint { end: 1, floor: true }, corner("+x+y+z"));
    let j = f.uses[0].joined.as_ref().unwrap();
    assert_eq!((j.along.as_str(), j.up.as_str()), (length_input::shown(&doc, 0.0).as_str(), length_input::shown(&doc, 0.0).as_str()), "never blank");
    let j = f.uses[0].joined.as_mut().unwrap();
    (j.along, j.up) = ("-1.5".into(), "0.25".into());
    assert_eq!(f.uses[0].joined.as_ref().unwrap().across, None, "the jaws close on the stock until it is asked for");
    f.uses[0].joined.as_mut().unwrap().across = Some("-0.5".into());
    let uses = sent(&doc, &f);
    assert!((uses[0].joined.as_ref().unwrap().across.unwrap() + 12.7).abs() < 1e-9);
    let [along, up] = uses[0].joined.as_ref().unwrap().offset;
    assert!((along + 38.1).abs() < 1e-9 && (up - 6.35).abs() < 1e-9, "{along} {up}");
    let again = crate::manufacture_workholding::edit_fields(&doc, &json!({"workholding": uses.clone()}));
    assert_eq!(sent(&doc, &again)[0].joined, uses[0].joined);
    // One that does not read is said by the vise's name.
    f.uses[0].joined.as_mut().unwrap().along = "1 +".into();
    assert!(list_param(&doc, &f).unwrap_err().contains("VISE"));
}

#[test]
fn what_is_wrong_with_a_joint_is_said_by_the_vises_name() {
    let doc = inches();
    let mut f = WorkholdingFields::default();
    add(&doc, &mut f, &vise());
    let found = [
        SetupFinding::JointMisses { fixture: "vise".into(), miss: JointMiss::PastEnd { by: 25.4 } },
        SetupFinding::JointLost { fixture: "vise".into(), why: "x".into() },
        SetupFinding::JointLost { fixture: "gone".into(), why: "x".into() },
    ];
    let lines = said(&doc, &f, &found);
    assert_eq!(lines.len(), 2);
    assert!(lines.iter().all(|l| l.contains("VISE")) && lines[0].contains(&tenths(&doc, 25.4)), "{lines:?}");
}

/// Where handle `name` is once the view has stopped turning to the setup, which it does when the
/// pointer first comes over it.
fn at_rest(h: &mut crate::scenario::Harness, name: &str) -> Pos2 {
    h.frames(3);
    h.step(&json!({"move": {"handle": name}})).unwrap();
    h.frames(60);
    let was = crate::scenario::handle_at(name).unwrap_or_else(|| panic!("{name} is drawn"));
    h.frames(10);
    assert_eq!(crate::scenario::handle_at(name), Some(was), "the view is still");
    was
}

/// The whole thing in the window, in a new setup and in a saved one: a click on the vise, one on
/// the part, and the vise is joined there and still drawn.
#[test]
fn a_click_on_the_vise_and_one_on_the_part_join_it() {
    fn rows(h: &crate::scenario::Harness) -> &WorkholdingFields {
        let Some(Form::Setup(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { panic!("the setup form") };
        &f.workholding
    }
    for saved in [false, true] {
        let mut h = setup_open(saved);
        typed(&mut h, |doc, f| {
            add(doc, &mut f.workholding, &vise());
            f.workholding.build.joining = Some(Joining { id: "vise".into(), point: None, wrong: None });
        });
        // The middle of the jaws' top.
        at_rest(&mut h, "cam-jaw-0-top");
        h.step(&json!({"click": {"handle": "cam-jaw-0-top"}})).unwrap();
        h.frames(2);
        assert_eq!(rows(&h).build.joining.as_ref().and_then(|j| j.point), Some(JawPoint::default()), "saved: {saved}");
        // Esc puts the vise down and leaves the form open.
        h.step(&json!({"key": "Escape"})).unwrap();
        h.frames(2);
        assert_eq!(rows(&h).build.joining, None, "saved: {saved}");
        typed(&mut h, |_, f| f.workholding.build.joining = Some(Joining { id: "vise".into(), point: Some(JawPoint::default()), wrong: None }));
        h.frames(2);
        // The middle of the block.
        h.step(&json!({"click": {"world": [20, 15, 20]}})).unwrap();
        h.frames(3);
        let f = rows(&h);
        assert_eq!(f.build.joining, None, "saved: {saved}");
        let j = f.uses[0].joined.as_ref().expect("joined");
        assert!(matches!(&j.to, ZeroPick::Part { .. } | ZeroPick::Stock { .. }));
        let drawn = crate::manufacture_fixture_view::shown_setup(&h.app).unwrap().0;
        assert!(drawn.workholding[0].joined.is_some());
    }
}

/// A click beside the jaws' points, with the part's edge behind it, says so and turns nothing, in a
/// setup still waiting for its tool axis too. Asking for the tool axis then puts the vise down.
#[test]
fn a_click_beside_the_jaws_points_never_turns_the_setup() {
    use crate::manufacture_setup::PickFor;
    fn open(h: &mut crate::scenario::Harness) -> &mut crate::manufacture_window::SetupForm {
        let Some(Form::Setup(f)) = h.app.manufacture.as_mut().and_then(|w| w.form.as_mut()) else { panic!("the setup form") };
        f
    }
    for (saved, joins) in [(false, true), (true, true), (false, false)] {
        let mut h = setup_open(saved);
        typed(&mut h, |doc, f| {
            add(doc, &mut f.workholding, &vise());
            f.place.pick = Some(PickFor::ToolAxis);
        });
        h.frames(3);
        let was = (open(&mut h).place.z, open(&mut h).place.x);
        if joins {
            open(&mut h).workholding.build.joining = Some(Joining { id: "vise".into(), point: None, wrong: None });
            at_rest(&mut h, "cam-jaw-0-top");
            assert_eq!(open(&mut h).place.pick, None);
        }
        // The part's top edge, well away from the jaws' points.
        h.step(&json!({"click": {"world": [40, 8, 20]}})).unwrap();
        h.frames(3);
        let f = open(&mut h);
        let now = (f.place.z, f.place.x);
        // Without a vise being joined this same click does turn it, so it is one that matters.
        assert_eq!(now == was && f.place.z_free.is_none(), joins, "saved: {saved}, {was:?} {now:?}");
        if joins {
            let j = f.workholding.build.joining.as_ref().expect("still asks for a point of the jaws");
            assert!(j.point.is_none() && j.wrong.is_some());
            f.place.pick = Some(PickFor::ToolAxis);
            h.frames(2);
            assert_eq!(open(&mut h).workholding.build.joining, None);
            assert_eq!(open(&mut h).place.pick, Some(PickFor::ToolAxis));
        }
    }
}

/// A drag on the handle of a vise placed by itself joins it where it stood and slides it; a second
/// drag goes on from there, and a press that goes nowhere leaves it placed by itself.
#[test]
fn a_drag_slides_the_vise_along_the_part() {
    fn along(h: &crate::scenario::Harness) -> Option<f64> {
        let Some(Form::Setup(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { panic!("the setup form") };
        let j = f.workholding.uses[0].joined.as_ref()?;
        Some(length_input::eval(&h.app.session.doc, &j.along, Kind::Length).unwrap())
    }
    let drag = |h: &mut crate::scenario::Harness, by: [f32; 2]| {
        let from = at_rest(h, "cam-slide-vise");
        h.step(&json!({"drag": [[from.x, from.y], [from.x + by[0], from.y + by[1]]]})).unwrap();
        h.frames(3);
    };
    let mut h = setup_open(false);
    typed(&mut h, |doc, f| {
        add(doc, &mut f.workholding, &vise());
    });
    let stood = at_rest(&mut h, "cam-slide-vise");
    h.step(&json!({"click": {"handle": "cam-slide-vise"}})).unwrap();
    h.frames(2);
    assert_eq!(along(&h), None, "still placed by itself");
    drag(&mut h, [80.0, 0.0]);
    let first = along(&h).expect("joined by the drag");
    assert!(first.abs() > 1.0, "{first}");
    // The jaws go the way the hand went.
    let now = at_rest(&mut h, "cam-slide-vise");
    assert!(now.x - stood.x > 40.0, "dragged to the right from {stood:?}, now at {now:?}");
    drag(&mut h, [80.0, 0.0]);
    let second = along(&h).unwrap();
    assert!((second - 2.0 * first).abs() < 0.5 * first.abs(), "goes on from where it was: {first} then {second}");
    // Esc with the button still down puts it back, and moving on then does nothing.
    let from = at_rest(&mut h, "cam-slide-vise");
    let button = |pos: Pos2, pressed: bool| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    let across = |h: &mut crate::scenario::Harness, x: f32| {
        for i in 1..=8 {
            h.frame_with(vec![Event::PointerMoved(from + vec2(x * i as f32 / 8.0, 0.0))]);
        }
    };
    h.frame_with(vec![button(from, true)]);
    across(&mut h, 80.0);
    assert!(along(&h).unwrap() > second, "a third drag");
    let key = |pressed: bool| Event::Key { key: Key::Escape, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
    h.frame_with(vec![key(true), key(false)]);
    assert_eq!(along(&h), Some(second), "Esc puts it back");
    across(&mut h, -80.0);
    h.frame_with(vec![button(from, false)]);
    h.frames(2);
    assert_eq!(along(&h), Some(second));
}
