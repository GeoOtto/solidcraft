//! Each jaw of a vise is picked by its own box, on both sides or on one.

use solidcraft_engine::doc::manufacture::model::{FixtureConfig, JawMix, JawSet, Seat, SetupFinding};

use super::*;
use crate::manufacture_fixture_build::add;
use crate::manufacture_fixture_build::tests::{setup_open, typed, vise};
use crate::manufacture_window::Form;
use crate::manufacture_workholding::{WorkholdingFields, config_of, use_fields};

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

/// George, 2026-12-30: "you put in the vice, and then you can pick the 2 vice jaws".
#[test]
fn a_pick_goes_on_both_jaws_or_on_the_one_clicked() {
    let mut h = setup_open(false);
    typed(&mut h, |doc, f| add(doc, &mut f.workholding, &with_jaws()));
    let ctx = egui::Context::default();
    for _ in 0..3 {
        draw(&ctx, &mut h, Vec::new());
    }
    assert_eq!((config(&h).jaw_set, config(&h).plain_jaws), (None, false), "the stock picks until a person does");
    let id = rows(&h).uses[0].use_id().to_string();
    let (fixed, moving) = (format!("cam:fix-jaw:{id}:fixed"), format!("cam:fix-jaw:{id}:moving"));
    // Automatic, the vise's own, Lips, Tall.
    click(&ctx, &mut h, &fixed);
    click(&ctx, &mut h, "cam:fix-jaws:3");
    assert_eq!(config(&h).jaw_set.as_deref(), Some("Tall"), "on both");
    assert_eq!(rows(&h).build.jaw, None, "picked, the list is gone");
    // Only the moving one.
    click(&ctx, &mut h, &moving);
    assert!(rows(&h).build.jaw.as_ref().is_some_and(|o| o.moving && o.both));
    click(&ctx, &mut h, "sketch_palette:toggle:cam_fix_jaw_both");
    click(&ctx, &mut h, "cam:fix-jaws:2");
    let name = config(&h).jaw_set.unwrap();
    let u = &rows(&h).uses[0];
    assert_eq!(sides_of(&u.def, Some(&name)), [Some("Tall"), Some("Lips")]);
    // What that means is said over Save.
    let Some(Form::Setup(f)) = h.app.manufacture.as_ref().and_then(|w| w.form.as_ref()) else { panic!("the setup form") };
    let drawn = f.preview.as_ref().and_then(|(_, p)| p.as_ref()).expect("drawn");
    assert!(drawn.joined.iter().any(|x| matches!(x, SetupFinding::JawsMixed { what: JawMix::LipOnOneSide, .. })), "{:?}", drawn.joined);
    // A saved setup opened again shows the same two, and changes one of them.
    let again = use_fields(&h.app.session.doc, u.def.clone(), &config(&h), None);
    assert!(on_now(&again) == [Offer::Set("Tall"), Offer::Set("Lips")]);
    click(&ctx, &mut h, &fixed);
    assert!(rows(&h).build.jaw.as_ref().is_some_and(|o| !o.both), "two different ones: only the one clicked");
    click(&ctx, &mut h, "cam:fix-jaws:1");
    let u = &rows(&h).uses[0];
    assert!(on_now(u) == [Offer::Own, Offer::Set("Lips")]);
    assert_eq!(u.def.jaw_sets.len(), 3, "the pick before is gone");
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
    let h = setup_open(false);
    let mut u = use_fields(&h.app.session.doc, with_jaws(), &crate::manufacture_workholding::plain_config(), None);
    assert!(on_now(&u) == [Offer::Automatic; 2]);
    assert!(pick(&mut u, Offer::Own, false, true) && u.plain_jaws && on_now(&u) == [Offer::Own; 2]);
    assert!(config_of(&h.app.session.doc, &u).unwrap().plain_jaws);
    assert!(pick(&mut u, Offer::Automatic, true, false) && !u.plain_jaws && on_now(&u) == [Offer::Automatic; 2]);
    // A vise the stock picks nothing for has its own jaws on, and says nothing about it.
    u.def.jaw_sets.remove(0);
    assert!(pick(&mut u, Offer::Own, false, true) && !u.plain_jaws && on_now(&u) == [Offer::Own; 2]);
    // A jaw that is not there leaves the others on.
    assert!(!pick(&mut u, Offer::Set("Gone"), false, true) && on_now(&u) == [Offer::Own; 2]);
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
