//! Building a fixture in the setup: pieces go on the joint point clicked or the next free one,
//! one vise holds the stock, what it stands on follows the stock, and the rest stand beside it.

use solidcraft_engine::doc::manufacture::model::{
    FixtureConfig, FixtureGroup, FixturePart, Frame, ModelRef, Mount, PartRole, QuarterTurn, Seat, Slide,
};

use super::*;

fn frame(x: f64, z: f64) -> Frame {
    Frame { origin: [x, 0.0, z], x_axis: [1.0, 0.0, 0.0], z_axis: [0.0, 0.0, 1.0] }
}

fn def(id: &str, kind: FixtureKind, seat: bool, joints: u32) -> FixtureDef {
    FixtureDef {
        proshop: None,
        id: id.into(),
        name: id.to_uppercase(),
        kind,
        source: "test".into(),
        model: ModelRef { path: format!("{id}.step"), sha256: "0".repeat(64) },
        parts: vec![FixturePart { name: "base".into(), bodies: vec!["Body".into()], role: PartRole::Base }],
        slide: None,
        jaw_sets: vec![],
        seat: seat.then(|| Seat { frame: frame(0.0, 50.0), jaw_height: 40.0, jaw_width: None }),
        mounts: vec![],
        stations: (0..joints).map(|k| frame(f64::from(k) * 96.0, 100.0)).collect(),
        min_grip: None,
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    }
}

pub(crate) fn vise() -> FixtureDef {
    let mut d = def("vise", FixtureKind::Vise, true, 0);
    // A setup refuses a vise with no moving jaw.
    d.parts.push(FixturePart { name: "jaw".into(), bodies: vec!["Jaw".into()], role: PartRole::MovingJaw });
    d.slide = Some(Slide { axis: [0.0, 1.0, 0.0], model_opening: 50.0, open_max: 200.0, centering: false });
    d
}

pub(crate) fn riser() -> FixtureDef {
    def("riser", FixtureKind::Plate, false, 3)
}

fn built(pieces: &[FixtureDef]) -> WorkholdingFields {
    let (doc, mut f) = (Document::default(), WorkholdingFields::default());
    for p in pieces {
        add(&doc, &mut f, p);
    }
    f
}

/// Each piece: its id, what it stands on, whether it holds the stock, whether it is on the table.
fn state(f: &WorkholdingFields) -> Vec<(&str, Option<At>, bool, bool)> {
    f.uses.iter().map(|u| (u.use_id(), u.on.clone().map(|on| (on, u.station)), u.holds(), u.table)).collect()
}

fn on(id: &str, joint: u32) -> Option<At> {
    Some((id.into(), joint))
}

#[test]
fn vises_added_after_a_riser_take_its_free_joint_points_and_one_holds_the_stock() {
    let f = built(&[riser(), vise(), vise()]);
    assert_eq!(
        state(&f),
        [("riser", None, false, false), ("vise", on("riser", 2), true, false), ("vise-2", on("riser", 1), false, false)],
        "the first on the riser's middle joint point; the riser goes where the stock's vise needs it"
    );
}

#[test]
fn a_piece_goes_on_the_joint_point_clicked_and_a_second_click_takes_that_back() {
    let mut f = built(&[riser()]);
    clicked(&mut f, ("riser".into(), 3));
    add(&Document::default(), &mut f, &vise());
    assert_eq!(state(&f)[1], ("vise", on("riser", 3), true, false));
    assert_eq!(f.build.target, None, "used up");
    clicked(&mut f, ("riser".into(), 1));
    clicked(&mut f, ("riser".into(), 1));
    assert_eq!(f.build.target, None);
}

#[test]
fn a_moved_piece_goes_to_the_joint_point_clicked_and_still_holds_the_stock() {
    let mut f = built(&[riser(), vise()]);
    f.build.moving = Some("vise".into());
    clicked(&mut f, ("riser".into(), 3));
    assert_eq!(state(&f)[1], ("vise", on("riser", 3), true, false));
    assert_eq!((f.build.moving, f.build.target), (None, None));
}

#[test]
fn the_stocks_vise_moved_to_another_riser_takes_that_riser_under_the_stock() {
    let mut f = built(&[riser(), vise(), riser()]);
    assert_eq!(state(&f)[2], ("riser-2", None, false, true), "beside the first");
    assert_eq!(f.uses[2].place_beside.as_deref(), Some("riser"));
    stand_on(&mut f, "vise", "riser-2", 1);
    assert_eq!(state(&f), [("riser", None, false, true), ("vise", on("riser-2", 1), true, false), ("riser-2", None, false, false)]);
    assert_eq!(f.uses[0].place_beside.as_deref(), Some("riser-2"));
}

/// Two of the same riser, then a vise put on the first: it is listed under that one, not under the
/// second (Felix, 2026-12-23).
#[test]
fn pieces_are_listed_under_what_they_stand_on() {
    let mut f = built(&[riser(), riser(), vise(), vise()]);
    stand_on(&mut f, "vise", "riser", 1);
    stand_on(&mut f, "vise-2", "riser-2", 1);
    assert_eq!(tree(&f), [(0, 0), (2, 1), (1, 0), (3, 1)]);
    // Two standing on each other (a damaged file) are still both listed.
    f.uses[0].on = Some("riser-2".into());
    f.uses[1].on = Some("riser".into());
    assert_eq!(tree(&f).len(), 4);
}

#[test]
fn a_piece_never_stands_on_what_stands_on_it() {
    let mut f = built(&[riser(), riser()]);
    stand_on(&mut f, "riser-2", "riser", 1);
    let before = f.clone();
    stand_on(&mut f, "riser", "riser-2", 1);
    assert_eq!(f, before);
    assert!(parents(&f, "riser").is_empty());
    assert_eq!(parents(&f, "riser-2"), [("riser".to_string(), "RISER".to_string())]);
}

#[test]
fn taking_out_the_riser_stands_its_vises_on_the_table() {
    let mut f = built(&[riser(), vise(), vise()]);
    remove(&mut f, 0);
    assert_eq!(state(&f), [("vise", None, true, false), ("vise-2", None, false, true)]);
    assert_eq!(f.uses[1].place_beside.as_deref(), Some("vise"));
}

#[test]
fn taking_out_the_stocks_vise_gives_the_stock_to_the_next() {
    let mut f = built(&[riser(), vise(), vise()]);
    remove(&mut f, 1);
    assert_eq!(state(&f), [("riser", None, false, false), ("vise-2", on("riser", 1), true, false)]);
}

#[test]
fn with_nothing_holding_the_stock_the_bottom_piece_stands_at_zero() {
    let mut f = built(&[riser(), vise()]);
    f.uses[1].idle = true;
    give_places(&mut f);
    let r = &f.uses[0];
    assert_eq!((r.table, r.table_x.as_str(), r.table_y.as_str(), r.table_z.as_str()), (true, "0", "0", "0"));
}

#[test]
fn a_riser_alone_is_said_to_be_a_guess_until_a_vise_is_on_it_or_its_place_is_typed() {
    assert_eq!(guessed(&WorkholdingFields::default()), None);
    let mut f = built(&[riser()]);
    assert_eq!(guessed(&f), Some("RISER"));
    stand_on_table(&mut f, "riser");
    f.uses[0].table = true;
    assert_eq!(guessed(&f), None);
    assert_eq!(guessed(&built(&[riser(), vise()])), None);
    assert_eq!(guessed(&built(&[vise()])), None);
    // A clamp on it holds no stock, nor does a vise standing idle.
    assert_eq!(guessed(&built(&[riser(), def("clamp", FixtureKind::Custom, false, 0)])), Some("RISER"));
    let mut f = built(&[riser(), vise()]);
    f.uses[1].idle = true;
    assert_eq!(guessed(&f), Some("RISER"));
}

#[test]
fn what_stands_on_a_joint_point_the_library_no_longer_has_stays_where_it_was() {
    let mut f = built(&[riser(), vise(), vise()]);
    let were = f.uses[0].def.stations.clone();
    f.uses[0].def.stations.truncate(1);
    keep_on(&mut f, "riser", &were);
    assert_eq!((f.uses[2].station, f.uses[2].on_at), (1, None), "its joint point is still there");
    assert_eq!(f.uses[1].on_at, Some(were[1]));
}

/// The pieces of a saved "two vises on a riser", as the engine hands them over.
fn saved_pieces(group: &str) -> Vec<FixtureUse> {
    let of = |d: FixtureDef, name: &str, idle: bool, at: Option<u32>| FixtureUse {
        id: format!("{group}/{name}"),
        config: FixtureConfig {
            on: at.map(|station| Mount { fixture: format!("{group}/riser"), station, turn: QuarterTurn::R0, at: None }),
            ..crate::manufacture_workholding::plain_config()
        },
        def: d,
        at: None,
        offset: None,
        idle,
        group: Some(FixtureGroup { id: group.into(), assembly: "two".into(), name: "Two vises".into(), proshop: None }),
        joined: None, joint: None,
        piece: None,
        jaws: None,
    };
    vec![of(riser(), "riser", false, None), of(vise(), "vise", true, Some(1)), of(vise(), "vise-2", true, Some(2))]
}

#[test]
fn a_saved_fixture_comes_in_with_its_first_vise_holding_the_stock_and_a_second_stands_beside() {
    let (doc, mut f) = (Document::default(), WorkholdingFields::default());
    add_pieces(&doc, &mut f, saved_pieces("two"));
    assert_eq!(
        state(&f),
        [("two/riser", None, false, false), ("two/vise", on("two/riser", 1), true, false), ("two/vise-2", on("two/riser", 2), false, false)]
    );
    assert!(f.uses.iter().all(|u| u.group.as_ref().is_some_and(|g| g.id == "two")));
    // The names a next pick must not take again.
    assert!(!groups(&f).is_empty() && groups(&f).iter().all(|g| g == "two"));
    add_pieces(&doc, &mut f, saved_pieces("two-2"));
    assert_eq!(state(&f)[3], ("two-2/riser", None, false, true));
    assert_eq!(f.uses[3].place_beside.as_deref(), Some("two/riser"));
    assert_eq!(f.uses.iter().filter(|u| u.holds()).count(), 1);
}

#[test]
fn a_plate_left_without_a_name_is_named_by_its_sizes() {
    crate::i18n::install();
    let (doc, mut library) = (Document::default(), vec![riser()]);
    let plate = NewPlate::new(&doc);
    let first = plate.auto_name(&doc, &library).unwrap();
    assert!(first.contains(&plate.length) && first.contains(&plate.thickness), "{first}");
    library.push(FixtureDef { name: first.clone(), ..riser() });
    assert_eq!(plate.auto_name(&doc, &library), Some(format!("{first} (2)")));
    assert_eq!(NewPlate { length: "eight".into(), ..plate }.auto_name(&doc, &library), None);
}

/// The setup form open on a 40 x 30 x 20 block: a new setup, or one already saved.
pub(crate) fn setup_open(saved: bool) -> crate::scenario::Harness {
    use crate::manufacture_window as window;
    let mut h = crate::scenario::Harness::new();
    h.app.home.open = false;
    h.app.run("solid.box", json!({"length": 40, "width": 30, "height": 20})).unwrap();
    if saved {
        h.app.run("cam.setup.create", json!({"stock_around": {"shape": "box", "side": 2, "top": 1, "bottom": 1}})).unwrap();
    }
    window::open(&mut h.app);
    let program = window::program(&mut h.app);
    let form = if saved { window::edit_setup_form(&h.app, &program, &program["setups"][0]) } else { window::new_setup_form(&h.app, &program) };
    if let Some(w) = h.app.manufacture.as_mut() {
        w.form = Some(Form::Setup(Box::new(form)));
    }
    h
}

/// Changes the open form's rows as `change` does, then draws the setup again.
pub(crate) fn typed(h: &mut crate::scenario::Harness, change: impl FnOnce(&Document, &mut crate::manufacture_window::SetupForm)) {
    let Some(Form::Setup(mut f)) = h.app.manufacture.as_mut().and_then(|w| w.form.take()) else { panic!("the setup form") };
    change(&h.app.session.doc, &mut f);
    crate::manufacture_window::refresh_preview(&h.app, &mut f, None);
    if let Some(w) = h.app.manufacture.as_mut() {
        w.form = Some(Form::Setup(f));
    }
}

/// The fixtures the view draws.
fn drawn(h: &crate::scenario::Harness) -> Vec<String> {
    let shown = crate::manufacture_fixture_view::shown_setup(&h.app);
    shown.map(|(s, _)| s.workholding.iter().map(|u| u.use_id().to_string()).collect()).unwrap_or_default()
}

/// George, 2026-12-23: the fixture shows before the setup is saved. Also while a size is left
/// blank: what is added shows, what is taken out goes with its joint points.
#[test]
fn a_fixture_shows_and_goes_while_a_size_is_left_blank() {
    for saved in [false, true] {
        let mut h = setup_open(saved);
        typed(&mut h, |_, _| ());
        assert!(drawn(&h).is_empty());
        typed(&mut h, |_, f| {
            f.stock.kind = crate::manufacture_stock::index_of(crate::manufacture_stock::StockType::RelativeBox);
            f.stock.side = "1 +".into();
        });
        typed(&mut h, |doc, f| add(doc, &mut f.workholding, &vise()));
        assert_eq!(drawn(&h), ["vise"], "added, saved: {saved}");
        // A good size again, with a riser under the vise: its joint points are there to click.
        typed(&mut h, |doc, f| {
            f.stock.side = "2 mm".into();
            f.workholding.uses.clear();
            add(doc, &mut f.workholding, &riser());
            add(doc, &mut f.workholding, &vise());
        });
        assert_eq!(drawn(&h), ["riser", "vise"]);
        assert_eq!(form(&h.app).unwrap().1.len(), 3);
        typed(&mut h, |_, f| f.stock.side = "1 +".into());
        assert_eq!(form(&h.app).unwrap().1.len(), 3, "they stay while a number is typed");
        typed(&mut h, |_, f| remove(&mut f.workholding, 0));
        assert_eq!(drawn(&h), ["vise"], "taken out, saved: {saved}");
        assert!(form(&h.app).unwrap().1.is_empty(), "no joint point of a piece that is gone");
    }
}

/// Parallels ticked while the stock's size does not read never take the height it had before.
#[test]
fn parallels_ticked_on_a_blank_size_take_no_old_height() {
    let mut h = setup_open(false);
    let height = |h: &crate::scenario::Harness| form(&h.app).unwrap().0.stock_height;
    h.frames(3);
    assert!(height(&h).is_some(), "the stock's height is known");
    typed(&mut h, |_, f| f.stock.side = "1 +".into());
    h.frames(2);
    assert_eq!(height(&h), None);
}

/// Make the plate leaves the shared library alone; its card's button, or saving the pieces as one
/// fixture, puts it there (George, 2026-12-24: "Only when I save it to the library").
#[test]
fn a_new_plate_goes_to_the_library_only_when_it_is_saved_there() {
    let dir = solidcraft_engine::io::vfs::temp_dir().join(format!("sc-new-plate-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let files = || std::fs::read_dir(&dir).unwrap().count();
    let mut h = setup_open(false);
    let Some(Form::Setup(mut form)) = h.app.manufacture.as_mut().and_then(|w| w.form.take()) else { panic!("the setup form") };
    let f = &mut form.workholding;
    f.folder = dir.to_string_lossy().into_owned();
    for _ in 0..2 {
        f.build.plate = Some(NewPlate::new(&h.app.session.doc));
        make_plate(&mut h.app, f);
        assert!(f.build.notes.is_empty(), "{:?}", f.build.notes);
    }
    assert_eq!((f.uses.len(), files()), (2, 0));
    assert!(f.uses.iter().all(|u| only_in_design(&u.def)));
    assert_ne!(f.uses[0].def.name, f.uses[1].def.name, "two made in a row read apart");
    plate_to_library(&mut h.app, f, 0).unwrap();
    assert!(!only_in_design(&f.uses[0].def) && only_in_design(&f.uses[1].def));
    assert_eq!(f.library.iter().map(|d| &d.name).collect::<Vec<_>>(), [&f.uses[0].def.name]);
    assert!(dir.join(&f.uses[0].def.model.path).is_file());
    // Saved as one fixture, whose pieces are the library's: the other one goes there first.
    crate::manufacture_window::refresh_preview(&h.app, &mut form, None);
    let params = form.preview.as_ref().filter(|(_, p)| p.is_some()).map(|(params, _)| params.clone()).expect("the setup reads");
    let f = &mut form.workholding;
    f.build.name = "Two plates".into();
    f.build.save = true;
    settle_save(&mut h.app, f, Some(&params));
    assert_eq!(f.build.said, Some(Ok("Two plates".into())));
    assert!(!only_in_design(&f.uses[1].def) && f.library.len() == 2);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A fixture is found by its nickname or its part number, and one named after the setup was made
/// goes by it there too (George, 2026-12-24).
#[test]
fn a_nickname_is_shown_first_and_either_name_finds_it() {
    let mut f = built(&[def("kurt", FixtureKind::Vise, true, 1)]);
    let part = f.uses[0].def.name.clone();
    assert_eq!(f.called(&f.uses[0]), part);
    let mut named = f.uses[0].def.clone();
    named.nickname = Some("Big blue".into());
    assert!(found_by(&named, "BLUE") && found_by(&named, &part) && found_by(&named, " ") && !found_by(&named, "green"));
    f.library = vec![named];
    assert_eq!(f.called(&f.uses[0]), "Big blue");
    assert_eq!(parents(&f, "none"), [("kurt".to_string(), "Big blue".to_string())]);
}

/// With one vise its opening and work offset are under More, folded, unless they hold something of
/// their own: a second vise taken out leaves the first one's G55 in sight (Verify Vera, 2026-12-29).
#[test]
fn a_lone_vises_own_offset_and_opening_stay_in_sight() {
    crate::i18n::install();
    let mut h = setup_open(false);
    h.step(&json!({"call": "ui.resize", "params": {"width": 1600, "height": 3000}})).unwrap();
    // The setup's own offset row has the same name.
    let rows = |h: &mut crate::scenario::Harness| {
        h.frames(4);
        [tr!("ui.cam.fix_opening"), tr!("ui.cam.fix_offset")].map(|row| h.widgets(row).len())
    };
    let none = rows(&mut h);
    let shown = |h: &mut crate::scenario::Harness| {
        let now = rows(h);
        [now[0] > none[0], now[1] > none[1]]
    };
    typed(&mut h, |doc, f| add(doc, &mut f.workholding, &vise()));
    assert_eq!(shown(&mut h), [false, false], "the usual ones are folded");
    typed(&mut h, |doc, f| add(doc, &mut f.workholding, &vise()));
    assert_eq!(shown(&mut h), [true, true], "two vises");
    typed(&mut h, |_, f| {
        f.workholding.uses[1].offset = "G55".into();
        remove(&mut f.workholding, 0);
    });
    assert_eq!(shown(&mut h), [false, true], "its own offset");
    typed(&mut h, |_, f| {
        f.workholding.uses[0].offset = "G54".into();
        f.workholding.uses[0].opening = 1;
    });
    assert_eq!(shown(&mut h), [true, false], "a typed opening");
}
