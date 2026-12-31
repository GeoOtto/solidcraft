//! A vise's jaws are picked by the same buttons on every vise, on both sides or on one.

use solidcraft_engine::doc::manufacture::model::{FixtureConfig, FixturePart, JawMix, JawSet, PartRole, Seat, SetupFinding};

use super::*;
use crate::manufacture_fixture_build::add;
use crate::manufacture_fixture_build::tests::{setup_open, typed, vise};
use crate::manufacture_window::Form;
use crate::manufacture_workholding::{WorkholdingFields, as_in_library, config_of, use_fields};

fn set(name: &str, grips: JawGrip, jaw_height: f64) -> JawSet {
    let seat = vise().seat.map(|s| Seat { jaw_height, ..s });
    JawSet {
        name: name.into(),
        fixed_bodies: vec![],
        moving_bodies: vec![],
        seat,
        grips,
        model: None,
        frame: None,
        replaces: vec![],
        grip_inset: None,
        pair: None,
    }
}

/// The library's vise with two sets of jaws.
fn with_jaws() -> FixtureDef {
    FixtureDef { jaw_sets: vec![set("Lips", JawGrip::Gripper, 2.5), set("Tall", JawGrip::Plain, 40.0)], ..vise() }
}

fn rows(h: &crate::scenario::Harness) -> &WorkholdingFields {
    let Some(Form::Setup(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { panic!("the setup form") };
    &f.workholding
}

fn config(h: &crate::scenario::Harness) -> FixtureConfig {
    config_of(&h.app.session.doc, &rows(h).uses[0]).unwrap()
}

/// The form drawn tall enough to show all of it.
fn draw(ctx: &egui::Context, h: &mut crate::scenario::Harness, events: Vec<egui::Event>) {
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(340.0, 2400.0));
    let input = egui::RawInput { screen_rect: Some(screen), events, ..Default::default() };
    let mut out = ctx.run_ui(input, |ui| crate::manufacture_window::form_content_in_unit(&mut h.app, ui));
    out.textures_delta.clear();
}

fn click(ctx: &egui::Context, h: &mut crate::scenario::Harness, handle: &str) {
    let pos = crate::scenario::handle_at(handle).unwrap_or_else(|| panic!("{handle} is not on the form"));
    let button = |pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    draw(ctx, h, vec![egui::Event::PointerMoved(pos), button(true)]);
    draw(ctx, h, vec![button(false)]);
    for _ in 0..3 {
        draw(ctx, h, Vec::new());
    }
}

/// The vise with both its jaws parts of their own, and no jaws in the library.
fn with_own_jaws() -> FixtureDef {
    let mut def = vise();
    def.parts.push(FixturePart { name: "fixed".into(), bodies: vec!["Fixed".into()], role: PartRole::FixedJaw });
    def
}

/// George, 2026-12-31: "i want the automatic gripper and softjaw options for all vises", and
/// 2026-12-30: "you put in the vice, and then you can pick the 2 vice jaws".
#[test]
fn a_button_puts_jaws_on_both_sides_and_each_side_can_have_its_own() {
    let mut h = setup_open(false);
    typed(&mut h, |doc, f| add(doc, &mut f.workholding, &with_jaws()));
    let ctx = egui::Context::default();
    for _ in 0..3 {
        draw(&ctx, &mut h, Vec::new());
    }
    assert_eq!((config(&h).jaw_set, config(&h).plain_jaws), (None, false), "the stock picks until a person does");
    let open = rows(&h).openings.clone();
    assert!(matches!(&open[..], [(id, mm)] if *id == rows(&h).uses[0].use_id() && *mm > 0.0), "what a typed opening starts from: {open:?}");
    let id = rows(&h).uses[0].use_id().to_string();
    let button = |name: &str| format!("cam:fix-jaws:{id}:{name}");
    assert!(crate::scenario::handle_at(&button("Lips")).is_none(), "the Gripper button is these");
    click(&ctx, &mut h, &button("gripper"));
    assert_eq!(config(&h).jaw_set.as_deref(), Some("Lips"));
    click(&ctx, &mut h, &button("Tall"));
    assert_eq!((config(&h).jaw_set.as_deref(), config(&h).cut), (Some("Tall"), None), "on both");
    // Soft jaws are cut from the plain ones that are on, until those are pressed again.
    click(&ctx, &mut h, &button("soft"));
    assert_eq!((config(&h).jaw_set.as_deref(), config(&h).cut.map(|c| c.into.round())), (Some("Tall"), Some(3.0)));
    assert_eq!(lit(&rows(&h).uses[0]), [Some(Offer::Soft), Some(Offer::Set("Tall"))]);
    click(&ctx, &mut h, &button("Tall"));
    assert_eq!((config(&h).jaw_set.as_deref(), config(&h).cut), (Some("Tall"), None));
    // Another jaw on the moving side only: the vise's own, Lips, Tall.
    let each = "sketch_palette:toggle:cam_fix_jaw_each";
    click(&ctx, &mut h, each);
    click(&ctx, &mut h, &format!("cam:fix-jaw:{id}:moving"));
    assert_eq!(rows(&h).build.jaw.as_ref().and_then(|o| o.list), Some(true));
    click(&ctx, &mut h, "cam:fix-jaws:1");
    assert_eq!(rows(&h).build.jaw.as_ref().and_then(|o| o.list), None, "picked, the list is gone");
    let u = &rows(&h).uses[0];
    assert_eq!(jaws_on(u), [Some("Tall"), Some("Lips")]);
    // What that means is said over Save.
    let Some(Form::Setup(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { panic!("the setup form") };
    let drawn = f.preview.as_ref().and_then(|(_, p)| p.as_ref()).expect("drawn");
    assert!(drawn.joined.iter().any(|x| matches!(x, SetupFinding::JawsMixed { what: JawMix::LipOnOneSide, .. })), "{:?}", drawn.joined);
    // A saved setup opened again shows the same two, and changes one of them.
    let again = use_fields(&h.app.session.doc, u.def.clone(), &config(&h), None);
    assert_eq!(jaws_on(&again), [Some("Tall"), Some("Lips")]);
    click(&ctx, &mut h, &format!("cam:fix-jaw:{id}:fixed"));
    click(&ctx, &mut h, "cam:fix-jaws:0");
    let u = &rows(&h).uses[0];
    assert_eq!(jaws_on(u), [None, Some("Lips")]);
    assert_eq!(u.def.jaw_sets.len(), 3, "the pick before is gone");
    // The same on both again: the fixed one's.
    click(&ctx, &mut h, each);
    assert_eq!((jaws_on(&rows(&h).uses[0]), config(&h).plain_jaws), ([None; 2], true));
    assert!(crate::scenario::handle_at(&button("own")).is_some());
}

/// One press takes the library's copy for every fixture of the setup that is older; one that is the
/// same, or was changed in the design, stays.
#[test]
fn one_press_takes_the_librarys_copy_for_every_vise() {
    let mut h = setup_open(false);
    let other = FixtureDef { id: "other".into(), ..vise() };
    typed(&mut h, |doc, f| {
        for def in [vise(), other.clone(), vise()] {
            add(doc, &mut f.workholding, &def);
        }
    });
    // Its first draw reads the library, none here; then there is this one.
    let ctx = egui::Context::default();
    draw(&ctx, &mut h, Vec::new());
    typed(&mut h, |_, f| f.workholding.library = vec![with_jaws(), other.clone()]);
    for _ in 0..3 {
        draw(&ctx, &mut h, Vec::new());
    }
    let id = |h: &_, k: usize| format!("cam:fix-use-library:{}", rows(h).uses[k].use_id());
    let (first, second) = (id(&h, 0), id(&h, 1));
    assert!(crate::scenario::handle_at(&second).is_none(), "nothing newer to take");
    click(&ctx, &mut h, &first);
    let sets: Vec<_> = rows(&h).uses.iter().map(|u| u.def.jaw_sets.len()).collect();
    assert_eq!(sets, [2, 0, 2]);
}

/// A vise with no jaws in the library: its own with a step cut in them, or cut to the part.
#[test]
fn every_vise_has_gripper_and_soft_jaws_unless_a_jaw_is_part_of_its_base() {
    crate::i18n::install();
    let doc = Document::default();
    let fields = |def: FixtureDef| use_fields(&doc, def, &crate::manufacture_workholding::plain_config(), None);
    let mut u = fields(with_own_jaws());
    assert_eq!(offers(&u.def), [Offer::Automatic, Offer::Gripper, Offer::Soft, Offer::Own]);
    assert!([Offer::Gripper, Offer::Soft].iter().all(|o| about(&doc, &u, *o, true).is_ok()));
    assert!(pick(&doc, &mut u, Offer::Gripper) && lit(&u) == [Some(Offer::Gripper), None]);
    let name = config_of(&doc, &u).unwrap().jaw_set.expect("the step");
    assert!(u.def.jaw_sets.iter().any(|j| j.name == name && step_of(j) == Some(STEP)));
    assert_eq!(offers(&u.def).len(), 4, "the step is no set of its own");
    // Saved and opened again, and taken from the library again, it is still on.
    let mut again = use_fields(&doc, u.def.clone(), &config_of(&doc, &u).unwrap(), None);
    assert_eq!(lit(&again)[0], Some(Offer::Gripper));
    as_in_library(&mut again, &with_own_jaws());
    assert_eq!(lit(&again)[0], Some(Offer::Gripper));
    // Soft jaws are cut from the vise's own, whole again with any other button.
    assert!(pick(&doc, &mut u, Offer::Soft) && lit(&u) == [Some(Offer::Soft), None]);
    let c = config_of(&doc, &u).unwrap();
    assert!(c.cut.is_some_and(|c| (c.into - CUT_INTO).abs() < 1e-9 && c.clearance == 0.0) && c.jaw_set.is_none());
    assert!(u.def.jaw_sets.is_empty(), "the step is gone");
    assert!(pick(&doc, &mut u, Offer::Automatic) && !u.cut && lit(&u) == [Some(Offer::Automatic), None]);
    // Not where it doesn't hold the stock.
    assert!(about(&doc, &u, Offer::Soft, false).is_err());

    // The fixed jaw is part of the base: gray, and a press does nothing.
    let mut u = fields(vise());
    for offer in [Offer::Gripper, Offer::Soft] {
        assert_eq!(about(&doc, &u, offer, true), Err(tr!("ui.cam.fix_jaws_one_piece")));
        assert!(!pick(&doc, &mut u, offer) && lit(&u)[0] == Some(Offer::Automatic) && !u.cut);
    }
    // With plain jaws in the library, those are what gets cut.
    let mut u = fields(FixtureDef { jaw_sets: vec![set("Tall", JawGrip::Plain, 40.0)], ..vise() });
    assert!(pick(&doc, &mut u, Offer::Soft) && lit(&u) == [Some(Offer::Soft), Some(Offer::Set("Tall"))]);
}

/// George, 2026-12-30: "The grip and above vise bottom should be next to eachother".
#[test]
fn the_grip_and_the_height_above_the_bed_stay_side_by_side() {
    let mut h = setup_open(false);
    let ctx = egui::Context::default();
    let mut at = |grip: Option<f64>| {
        typed(&mut h, |doc, f| {
            if f.workholding.uses.is_empty() {
                add(doc, &mut f.workholding, &with_jaws());
            }
            if let Some(grip) = grip {
                f.workholding.uses[0].grip = crate::length_input::shown(doc, grip);
            }
        });
        for _ in 0..3 {
            draw(&ctx, &mut h, Vec::new());
        }
        ["cam:fix-grip", "cam:fix-above-bed"].map(|name| crate::scenario::handle_at(name).unwrap_or_else(|| panic!("{name} is not on the form")))
    };
    let [grip, bed] = at(Some(1.0));
    assert!(bed.x - grip.x > 100.0 && (bed.y - grip.y).abs() < 20.0, "{grip:?} {bed:?}");
    // On the bed the height reads 0 and the grip's box keeps its place under the cursor.
    let full = vise().seat.unwrap().jaw_height;
    let [on_bed, zero] = at(Some(full));
    assert_eq!((on_bed, zero.y), (grip, bed.y));
}

#[test]
fn the_vises_own_jaws_stay_where_the_stock_would_pick_others() {
    let doc = Document::default();
    let mut u = use_fields(&doc, with_jaws(), &crate::manufacture_workholding::plain_config(), None);
    assert_eq!(lit(&u), [Some(Offer::Automatic), None]);
    assert!(pick(&doc, &mut u, Offer::Own) && u.plain_jaws && lit(&u) == [Some(Offer::Own), None]);
    assert!(config_of(&doc, &u).unwrap().plain_jaws);
    assert!(pick(&doc, &mut u, Offer::Automatic) && !u.plain_jaws && lit(&u) == [Some(Offer::Automatic), None]);
    // A setup saved with the old Gripper box ticked has its gripper jaws on.
    u.gripper = true;
    assert_eq!(lit(&u), [Some(Offer::Gripper), None]);
    assert!(pick(&doc, &mut u, Offer::Own) && !u.gripper);
    // A jaw that is not there leaves the others on.
    assert!(!pick(&doc, &mut u, Offer::Set("Gone")) && lit(&u) == [Some(Offer::Own), None]);
}

#[test]
fn what_is_wrong_with_two_jaws_is_said_by_name() {
    crate::i18n::install();
    let mut h = setup_open(false);
    typed(&mut h, |doc, f| add(doc, &mut f.workholding, &with_jaws()));
    let Some(Form::Setup(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { panic!("the setup form") };
    for what in [JawMix::LipOnOneSide, JawMix::Floors { by: 2.54 }, JawMix::DovetailOnOneSide, JawMix::DovetailsDiffer, JawMix::NoneHeld] {
        let lines =
            crate::manufacture_stock_joint::said(&h.app.session.doc, &f.workholding, &[SetupFinding::JawsMixed { fixture: "vise".into(), what }]);
        assert!(lines.len() == 1 && !lines[0].starts_with("ui."), "{lines:?}");
    }
}
