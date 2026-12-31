//! The callouts on the part, run through the app, on a made-up plate and its print.

use cad_geom::det::DetMath;
use serde_json::json;

use super::*;
use crate::manufacture_print_on_part::{Ask, ask, tests::one_at_a_time, tests::plate_with_print, tests::settle};

const PLATE_CENTRE: Pos2 = pos2(0.0, 0.0);

fn known<R>(app: &SolveApp, f: impl FnOnce(&Known) -> R) -> R {
    with_known(app, f).expect("the callouts are worked out")
}

#[test]
fn a_laid_view_takes_over_from_the_notes_and_links_with_the_list() {
    let _one = one_at_a_time();
    let (mut h, plane, folder) = plate_with_print("dims");
    // Its words left over show with all of the dimensions alone.
    labels::set_show(Show::All);
    h.app.preferences.dimension_dual_units = true;
    h.frames(2);
    // Read, not laid: each callout stands as its note, drawn here and not as a note.
    let notes: Vec<u64> = h.app.session.doc.notes.iter().map(|n| n.id).collect();
    known(&h.app, |k| {
        assert_eq!(k.dims.len(), 2);
        assert!(k.dims.iter().all(|d| d.on_view.is_none()));
        assert_eq!(k.dims.iter().filter_map(|d| d.other.clone()).collect::<HashSet<_>>(), ["[76.20]", "[19.05]"].map(str::to_owned).into());
    });
    let own: Vec<bool> = notes.iter().map(|n| hides_note(&h.app, *n)).collect();
    assert!(!own.is_empty() && own.iter().all(|o| *o), "{own:?}");
    // A callout whose note is taken away is nowhere on the part, and its line says so.
    let gone = known(&h.app, |k| k.dims.iter().map(|d| (d.key, d.note)).next()).unwrap();
    h.app.run("note.delete", json!({"note": gone.1})).unwrap();
    h.frames(2);
    assert_eq!(on_part(&h.app, gone.0), Some(false));

    ask(Ask::Lay { plane });
    manufacture_print_rows::start(&mut h.app, manufacture_print_rows::PRINT_ROWS);
    h.frames(1);
    settle(&mut h);
    h.frames(2);
    let keys = known(&h.app, |k| {
        assert!(k.dims.iter().all(|d| d.on_view.is_some()), "both sizes lie on a view");
        k.dims.iter().map(|d| d.key).collect::<Vec<_>>()
    });
    assert!(keys.iter().all(|key| on_part(&h.app, *key) == Some(true)));
    // The eye over the canvases shut, the notes are back.
    crate::browser::toggle_folder(&mut h.app, crate::browser::CANVASES);
    h.frames(1);
    assert!(known(&h.app, |k| k.dims.iter().all(|d| d.on_view.is_none())));
    crate::browser::toggle_folder(&mut h.app, crate::browser::CANVASES);

    // The print unticked in the panel: nothing of it on the part, neither its views, its dimensions
    // nor the tags at a callout's places. One of its views asked for switches it on again.
    let place = json!({"sub": 1, "at": [5.0, 5.0, 20.0], "out": [0.0, 0.0, 1.0]});
    std::sync::Arc::make_mut(&mut h.app.session.doc_mut().manufacture).prints[0].rows[0].places = vec![serde_json::from_value(place).unwrap()];
    let set_off = |h: &mut crate::scenario::Harness, off: bool| {
        h.app.run("annotation.plane.edit", json!({"plane": plane, "set": {"hidden": off}})).unwrap();
        h.frames(2);
    };
    set_off(&mut h, true);
    assert!(known(&h.app, |k| k.dims.iter().all(|d| d.on_view.is_none() && d.on_faces.is_empty() && d.numbered.is_empty())));
    assert!(crate::ref_images::gpu_images(&h.app).is_empty(), "its views go with it");
    let view = h.app.session.doc.manufacture.prints[0].laid[0].canvas;
    ask(Ask::Edit { params: json!({"plane": plane, "canvases": [view], "visible": true}) });
    h.frames(3);
    assert!(!h.app.session.doc.annotations.plane(plane).unwrap().hidden);
    assert!(known(&h.app, |k| k.dims.iter().all(|d| d.on_view.is_some()) && k.dims.iter().any(|d| !d.numbered.is_empty())));
    assert!(!crate::ref_images::gpu_images(&h.app).is_empty());

    // A click with the list shut opens it, at the callout's line.
    manufacture_print_rows::close(&mut h.app);
    h.frames(1);
    let tile = Rect::from_center_size(PLATE_CENTRE, vec2(100.0, 100.0));
    DRAWN.with(|d| *d.borrow_mut() = vec![(tile, (keys[0], None), square(Rect::from_center_size(PLATE_CENTRE, vec2(20.0, 10.0))))]);
    let none = egui::Modifiers::NONE;
    // Not while a form picks on the model, nor with a key held that adds to the selection.
    h.app.start("cam.setup.create");
    h.frames(1);
    assert!(crate::manufacture_window::form_open(&h.app) && !click(&h.app, PLATE_CENTRE, none));
    crate::manufacture_window::close_form(&mut h.app);
    assert!(!click(&h.app, PLATE_CENTRE, egui::Modifiers::CTRL) && !click(&h.app, PLATE_CENTRE, egui::Modifiers::SHIFT));
    assert!(!click(&h.app, pos2(40.0, 40.0), none));
    DRAWN.with(|d| *d.borrow_mut() = vec![(tile, (keys[0], None), square(Rect::from_center_size(PLATE_CENTRE, vec2(20.0, 10.0))))]);
    assert!(click(&h.app, PLATE_CENTRE, none));
    h.frames(3);
    assert!(manufacture_print_rows::open(&h.app));
    assert_eq!(manufacture_print_rows::row_open(&h.app), Some(keys[0]));
    assert!(clicked().is_none(), "a click is told once");
    manufacture_print_rows::close(&mut h.app);
    labels::set_show(Show::Picked);
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_dimension_the_model_no_longer_agrees_with_is_wrong_under_a_laid_view_too() {
    let _one = one_at_a_time();
    let (mut h, plane, folder) = plate_with_print("wrong");
    let rows: Vec<_> = [1, 2].map(|n| json!({"number": n, "plus_mm": 0.1, "minus_mm": 0.1})).into();
    let accepted = h.app.run("print.accept", json!({"plane": plane, "rows": rows})).unwrap();
    assert_eq!(accepted["accepted"].as_array().map(Vec::len), Some(2), "{accepted}");
    ask(Ask::Lay { plane });
    settle(&mut h);
    h.frames(2);
    let wrong = |app: &SolveApp| -> Vec<Option<bool>> {
        known(app, |k| {
            assert!(k.dims.iter().all(|d| d.on_view.is_some()), "both sizes lie on a view");
            k.dims.iter().map(|d| crate::model_annotations::wrong_now(app, d.annotation.as_ref().unwrap())).collect()
        })
    };
    assert_eq!(wrong(&h.app), [Some(false); 2]);
    // The plate made longer: its length is outside the limits accepted, its height is not.
    let plate = h.app.session.doc.features.first().unwrap().id;
    h.app.run("timeline.edit", json!({"feature": plate, "set": {"length": 80.0}})).unwrap();
    h.frames(2);
    let mut after = wrong(&h.app);
    after.sort();
    assert_eq!(after, [Some(false), Some(true)]);
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_box_faces_us_only_as_its_reader_sees_it() {
    let q = [[10.0, 40.0], [50.0, 40.0], [50.0, 20.0], [10.0, 20.0]].map(|[x, y]| pos2(x, y));
    assert!(toward_us(&q) && holds(&q, pos2(30.0, 30.0)) && !holds(&q, pos2(60.0, 30.0)));
    let mut behind = q;
    behind.reverse();
    assert!(!toward_us(&behind));
}

#[test]
fn the_other_unit_keeps_the_prints_precision() {
    let of = |text: &str, mm: f64, unit: &str| other_unit("linear", mm, text, unit);
    assert_eq!(of("2.000", 50.8, "in").as_deref(), Some("[50.80]"));
    assert_eq!(of(".5", 12.7, "in").as_deref(), Some("[12.7]"));
    assert_eq!(of("42.0", 42.0, "mm").as_deref(), Some("[1.6535]"));
    assert_eq!(of("42", 42.0, "mm").as_deref(), Some("[1.654]"));
    // One that gives both already, and one that is no length.
    assert_eq!(of("2.000 [50.80]", 50.8, "in"), None);
    assert_eq!(other_unit("angle", 30.0, "30°", "in"), None);
}

#[test]
fn a_callout_running_up_the_sheet_is_known_from_its_box() {
    let at = |w: f64, h: f64| [[0.0, 0.0, 0.0], [w, 0.0, 0.0], [w, h, 0.0], [0.0, h, 0.0]];
    assert_eq!(set_of("3.000", at(28.0, 10.0)), (false, 1.0));
    assert_eq!(set_of("3.000", at(10.0, 28.0)), (true, 1.0));
    assert_eq!(set_of("4X .250 THRU EQ SPACED", at(60.0, 20.0)), (false, 2.0));
}

#[test]
fn a_click_anywhere_on_a_line_opens_it() {
    let _one = one_at_a_time();
    let (mut h, plane, folder) = plate_with_print("line");
    manufacture_print_rows::start(&mut h.app, manufacture_print_rows::PRINT_ROWS);
    h.frames(3);
    assert_eq!(manufacture_print_rows::row_open(&h.app), None);
    let number = known(&h.app, |k| k.dims.iter().find(|d| d.text.contains("3.000")).unwrap().key.1);
    let [x, y] = h.widget("3.000").expect("the callout's words on its line");
    h.call("ui.click", json!({"x": x, "y": y}));
    h.frames(3);
    assert_eq!(manufacture_print_rows::row_open(&h.app), Some((plane, number)));
    manufacture_print_rows::close(&mut h.app);
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_callout_goes_with_its_picture_where_a_section_cuts_it_away() {
    let _one = one_at_a_time();
    let (mut h, plane, folder) = plate_with_print("cut");
    ask(Ask::Lay { plane });
    settle(&mut h);
    h.frames(2);
    let gone = |app: &SolveApp| -> Vec<bool> {
        let cuts = crate::viewport::section_planes(app);
        known(app, |k| k.dims.iter().map(|d| d.on_view.as_ref().unwrap().cut_away(Vec3::ZERO, &cuts)).collect())
    };
    assert_eq!(gone(&h.app), [false; 2]);
    // The front view stands before the part: a cut through its middle takes that half or the other.
    let mut seen = Vec::new();
    for flip in [false, true] {
        h.app.run("inspect.section", json!({"plane": "XZ", "at": "25 mm", "flip": flip})).unwrap();
        let front_goes = crate::viewport::section_planes(&h.app)[0].normal.y < 0.0;
        assert_eq!(gone(&h.app), [front_goes; 2], "flip {flip}");
        seen.push(front_goes);
        if front_goes {
            let whole =
                |on: bool| KNOWN.with(|k| k.borrow_mut().as_mut().unwrap().dims.iter_mut().for_each(|d| d.on_view.as_mut().unwrap().on_section = on));
            whole(true);
            assert_eq!(gone(&h.app), [false; 2], "a section's own picture is drawn whole");
            whole(false);
        }
    }
    assert!(seen.contains(&true) && seen.contains(&false), "{seen:?}");
    let _ = std::fs::remove_dir_all(folder);
}

/// A made-up callout that waits, with these places on the part.
fn waiting(number: u64, on_view: Option<OnView>, on_faces: Vec<Place>) -> Dim {
    Dim {
        key: (1, number),
        text: "1.000".to_owned(),
        other: None,
        tapped: false,
        state: "waiting",
        status: None,
        on_view,
        on_faces,
        numbered: Vec::new(),
        note: None,
        annotation: None,
        faces: Vec::new(),
        own_size: false,
        open: true,
        words_at: None,
        general: false,
    }
}

#[test]
fn a_size_inside_the_part_shows_on_the_side_its_print_has_it() {
    let mut h = crate::scenario::Harness::new();
    h.app.run("solid.box", json!({"length": 40, "width": 40, "height": 20})).unwrap();
    // A blind bore from the top: its bottom is out of sight from the front.
    h.app.run("solid.cylinder", json!({"radius": 5, "height": 12, "base": [20, 20, 8], "axis": [0, 0, 1], "operation": "cut"})).unwrap();
    h.app.cam.target = Vec3::new(20.0, 20.0, 10.0);
    let tile = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
    let proj = Proj { cam: h.app.cam, vp: h.app.cam.view_proj(800.0 / 600.0, 100.0), rect: tile, bounds: None };
    let front = |seen: Vec<Vec<[f64; 3]>>| vec![Place { seen, ..place([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], Vec::new()) }];
    let (floor, end) = (vec![[20.0, 20.0, 8.05]], vec![[20.0, -0.05, 10.0]]);
    let (deep, plain) = (waiting(1, None, front(vec![end.clone(), floor.clone()])), waiting(2, None, front(vec![end])));
    // One that can be read from its other side is no hidden size.
    let mut from_above = waiting(3, None, front(vec![floor.clone()]));
    from_above.on_faces.push(Place { seen: vec![floor], ..place([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], Vec::new()) });
    let mut sight = Sight::of(&h.app, &proj, tile, &[]);
    assert_eq!([&deep, &plain, &from_above].map(|d| sight.inside(d)), [true, false, false]);
    // With the bore cut away there is nothing for its depth to stand on.
    h.app.run("inspect.section", json!({"plane": "XZ", "at": "30 mm", "flip": false})).unwrap();
    let mut cuts = crate::viewport::section_planes(&h.app);
    if cuts[0].keeps(Vec3::new(20.0, 20.0, 8.05), 1e-6) {
        h.app.run("inspect.section", json!({"plane": "XZ", "at": "30 mm", "flip": true})).unwrap();
        cuts = crate::viewport::section_planes(&h.app);
    }
    assert!(!Sight::of(&h.app, &proj, tile, &cuts).inside(&deep));
}

#[test]
fn along_the_tool_takes_a_sections_other_distances_off_its_picture() {
    let on = |runs: Option<[f64; 3]>| {
        let corners = [[0.0; 3], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]];
        Some(OnView { canvas: 7, corners, upright: false, lines: 1.0, on_section: true, runs: runs.map(Vec3::from) })
    };
    let text = |number: Option<u32>, at: f64| LaidText { number, strips: vec![[at; 5]] };
    let known = Known {
        document: String::new(),
        revision: 0,
        canvases_hidden: false,
        dual: false,
        // Across the part, down it, and a diameter, which has no way of its own.
        dims: vec![
            waiting(1, on(Some([1.0, 0.0, 0.0])), Vec::new()),
            waiting(2, on(Some([0.0, 0.0, -1.0])), Vec::new()),
            waiting(3, on(None), Vec::new()),
        ],
        notes: HashSet::new(),
        dimensions: HashSet::new(),
        annotations: HashSet::new(),
        texts: HashMap::new(),
        section_texts: HashMap::from([(7, vec![text(Some(1), 0.1), text(Some(2), 0.2), text(Some(3), 0.3), text(None, 0.4)])]),
        checking: HashSet::new(),
        open_texts: HashMap::new(),
    };
    let shows = |axis: [f64; 3], canvas: u64| section_along(&known, canvas, axis.into());
    let without = |out: &[f64], kept: &[f64]| {
        let strips = |at: &[f64]| Arc::new(at.iter().map(|a| [*a; 5]).collect::<Vec<_>>());
        Some(Shows::Without(strips(out), strips(kept)))
    };
    assert_eq!(shows([0.0, 0.0, 1.0], 7), without(&[0.1], &[0.2, 0.3, 0.4]));
    assert_eq!(shows([1.0, 0.0, 0.0], 7), without(&[0.2], &[0.1, 0.3, 0.4]));
    assert_eq!(shows([0.0, 0.0, 1.0], 8), None, "another picture is as it was");
}

fn place(right: [f64; 3], up: [f64; 3], arrows: Vec<[[f64; 3]; 2]>) -> Place {
    Place { right, up, middle: [0.0; 3], wide: 1.0, high: 1.0, lines: Vec::new(), arrows, seen: Vec::new() }
}

#[test]
fn along_the_tool_keeps_what_is_read_down_it_and_depths_along_it() {
    let z = Vec3::new(0.0, 0.0, 1.0);
    let (x, y, up, down) = ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0, -1.0]);
    let across = vec![[[0.0; 3], x], [[5.0, 0.0, 0.0], x]];
    let deep = vec![[[0.0; 3], up], [[0.0, 0.0, 5.0], up]];
    // Read from above, whatever it measures; from below, the tool isn't there.
    assert!(place(x, y, across.clone()).in_line(z));
    assert!(!place([-1.0, 0.0, 0.0], y, across.clone()).in_line(z));
    // From the side: a depth, not a width, nor a leader that happens to point down.
    assert!(place(x, up, deep.clone()).in_line(z));
    assert!(!place(x, up, across).in_line(z));
    assert!(!place(x, up, vec![[[0.0; 3], down]]).in_line(z));
    // The same part tipped on its side turns it round.
    assert!(!place(x, y, deep).in_line(Vec3::new(1.0, 0.0, 0.0)));
}

#[test]
fn a_callout_shows_only_while_nothing_stands_in_front_of_what_it_measures() {
    let mut h = crate::scenario::Harness::new();
    h.app.run("solid.box", json!({"length": 40, "width": 40, "height": 20})).unwrap();
    let tile = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
    let sees = |app: &mut SolveApp, pitch: f64, seen: Vec<Vec<[f64; 3]>>| {
        (app.cam.target, app.cam.pitch, app.cam.yaw) = (Vec3::new(20.0, 20.0, 10.0), pitch, 0.3);
        let proj = Proj { cam: app.cam, vp: app.cam.view_proj(800.0 / 600.0, 100.0), rect: tile, bounds: None };
        let mut sight = Sight::of(app, &proj, tile, &[]);
        let kept = sight.answers.len();
        let shows = sight.shows(&proj, (1, 1), 0, &Place { seen, ..place([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], Vec::new()) });
        sight.keep();
        (shows, kept)
    };
    let (top, bottom) = (vec![[20.0, 20.0, 20.05]], vec![[20.0, 20.0, -0.05]]);
    assert_eq!(sees(&mut h.app, 1.2, vec![top.clone()]), (true, 0), "looked at from above");
    assert_eq!(sees(&mut h.app, 1.2, vec![top.clone()]), (true, 1), "kept while the view is still");
    assert_eq!(sees(&mut h.app, -1.2, vec![top.clone()]), (false, 0), "the block is in front of it");
    assert_eq!(sees(&mut h.app, -1.2, vec![bottom.clone()]).1, 1);
    h.app.run("solid.box", json!({"length": 5, "width": 5, "height": 5, "corner": [90, 90, 0]})).unwrap();
    assert_eq!(sees(&mut h.app, -1.2, vec![bottom.clone()]), (true, 0), "a changed design is looked at again");
    // Two views side by side each keep their own.
    SIGHT.with(|k| k.borrow_mut().clear());
    let beside = Rect::from_min_size(pos2(800.0, 0.0), vec2(800.0, 600.0));
    let proj = Proj { cam: h.app.cam, vp: h.app.cam.view_proj(800.0 / 600.0, 100.0), rect: tile, bounds: None };
    for t in [tile, beside, tile, beside] {
        Sight::of(&h.app, &proj, t, &[]).keep();
    }
    assert_eq!(SIGHT.with(|k| k.borrow().len()), 2);
    h.app.cam.pitch = 0.1;
    assert_eq!(sees(&mut h.app, 1.1, vec![top, bottom]), (false, 0), "both ends of a length have to show");
}

#[test]
fn each_place_of_a_callout_with_several_has_its_own_tag() {
    let _one = one_at_a_time();
    let mut h = crate::scenario::Harness::new();
    h.app.run("solid.box", json!({"length": 40, "width": 40, "height": 20})).unwrap();
    let tile = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
    let place = |sub, at: [f64; 3], out: [f64; 3]| json!({"sub": sub, "at": at, "out": out});
    let up = [0.0, 0.0, 1.0];
    let row = json!({"number": 24, "text": "3X R.25", "places": [
        place(1, [5.0, 5.0, 20.0], up), place(2, [35.0, 35.0, 20.0], up), place(3, [20.0, 20.0, 0.0], [0.0, 0.0, -1.0])]});
    let row: PrintRow = serde_json::from_value(row).unwrap();
    let dim = |key, numbered| Dim {
        key,
        text: row.text.clone(),
        other: None,
        tapped: false,
        state: "waiting",
        status: None,
        on_view: None,
        on_faces: Vec::new(),
        numbered,
        note: None,
        annotation: None,
        faces: Vec::new(),
        own_size: false,
        open: true,
        general: false,
        words_at: None,
    };
    let known = Known {
        document: String::new(),
        revision: 0,
        canvases_hidden: false,
        dual: false,
        dims: vec![
            dim((1, 24), numbered(&row, &[FarEnd { sub: 2, at: [35.0, 35.0, 0.0] }])),
            dim((1, 25), numbered(&row, &[FarEnd { sub: 2, at: [35.0, 35.0, 0.0] }])),
        ],
        notes: HashSet::new(),
        dimensions: HashSet::new(),
        annotations: HashSet::new(),
        texts: HashMap::new(),
        section_texts: HashMap::new(),
        checking: HashSet::new(),
        open_texts: HashMap::new(),
    };
    let tags = |app: &mut SolveApp, pitch: f64, axis: Option<Vec3>, open: Option<Key>| -> Vec<(usize, String)> {
        (app.cam.target, app.cam.pitch, app.cam.yaw) = (Vec3::new(20.0, 20.0, 10.0), pitch, 0.3);
        let proj = Proj { cam: app.cam, vp: app.cam.view_proj(800.0 / 600.0, 100.0), rect: tile, bounds: None };
        let mut sight = Sight::of(app, &proj, tile, &[]);
        let found = place_tags(&proj, &known, axis, &mut sight, open, &[], &[], &|_| true);
        for (i, a) in found.iter().enumerate() {
            assert!(found[..i].iter().all(|b| !b.rect.intersects(a.rect)), "{} on another tag", a.label);
        }
        found.into_iter().map(|t| (t.dim, t.label.to_owned())).collect()
    };
    let named = |dims: [usize; 2], labels: &[&str]| -> Vec<_> { dims.iter().flat_map(|d| labels.iter().map(|l| (*d, (*l).to_owned()))).collect() };
    // From above the two on top, from below the one there; two callouts at the same places keep off
    // each other, the open one's going first.
    assert_eq!(tags(&mut h.app, 1.2, None, None), named([0, 1], &["24.1", "24.2"]));
    assert_eq!(tags(&mut h.app, 1.2, None, Some((1, 25))), named([1, 0], &["24.1", "24.2"]));
    assert_eq!(tags(&mut h.app, -1.2, None, None), named([0, 1], &["24.2", "24.3"]), "the one through is tagged from behind too");
    // Off a callout's words when there is room beside them.
    let proj = Proj { cam: h.app.cam, vp: h.app.cam.view_proj(800.0 / 600.0, 100.0), rect: tile, bounds: None };
    let mut sight = Sight::of(&h.app, &proj, tile, &[]);
    let first = place_tags(&proj, &known, None, &mut sight, None, &[], &[], &|_| true)[0].rect;
    let moved = place_tags(&proj, &known, None, &mut sight, None, &[(0, corners_of(first))], &[], &|_| true)[0].rect;
    assert!(!moved.intersects(first), "{first:?} {moved:?}");
    // Words at a slant are kept off by their own box: beside them there is room, though the upright
    // box round them reaches over every corner.
    let (a, b) = (first.center(), first.center() + vec2(80.0, 80.0));
    let slanted = [a + vec2(-3.0, 3.0), b + vec2(-3.0, 3.0), b + vec2(3.0, -3.0), a + vec2(3.0, -3.0)];
    let wide = |q: [Pos2; 4]| q.map(|p| p - vec2(50.0, 50.0));
    let moved = place_tags(&proj, &known, None, &mut sight, None, &[(0, wide(slanted))], &[], &|_| true)[0].rect;
    assert!(!moved.intersects(first) && Rect::from_points(&wide(slanted)).intersects(moved), "{first:?} {moved:?}");
    // Along the tool: only what the tool looks at.
    assert_eq!(tags(&mut h.app, 1.2, Some(Vec3::new(1.0, 0.0, 0.0)), None), named([0, 1], &[]));
    assert_eq!(tags(&mut h.app, 1.2, Some(Vec3::from(up)), None).len(), 4);

    // A click on one says which.
    DRAWN.with(|d| {
        *d.borrow_mut() = vec![
            (tile, ((1, 24), None), corners_of(tile)),
            (tile, ((1, 24), Some(2)), square(Rect::from_center_size(pos2(50.0, 50.0), vec2(20.0, 10.0)))),
        ]
    });
    KNOWN.with(|k| *k.borrow_mut() = Some(Known { document: h.app.session.document_id.clone(), ..known }));
    assert!(click(&h.app, pos2(50.0, 50.0), egui::Modifiers::NONE));
    assert_eq!(clicked(), Some(((1, 24), Some(2))));
    assert!(click(&h.app, pos2(400.0, 400.0), egui::Modifiers::NONE));
    assert_eq!(clicked(), Some(((1, 24), None)));
    KNOWN.with(|k| *k.borrow_mut() = None);
}

/// A view laid over the part is a picture: from behind all of it is backward and turned round its
/// words stand on their heads, so it is put away there, and what it alone showed is written
/// the right way up.
#[test]
fn a_prints_picture_never_shows_backward_nor_its_words_upside_down() {
    let _one = one_at_a_time();
    let (mut h, plane, folder) = plate_with_print("reads");
    labels::set_show(Show::All);
    ask(Ask::Lay { plane });
    manufacture_print_rows::start(&mut h.app, manufacture_print_rows::PRINT_ROWS);
    h.frames(1);
    settle(&mut h);
    h.frames(2);
    let laid: Vec<u64> = h.app.session.doc.manufacture.prints[0].laid.iter().map(|v| v.canvas).collect();
    let canvas = |app: &SolveApp| crate::ref_images::gpu_images(app).len();
    let view = known(&h.app, |k| k.dims.iter().find_map(|d| d.on_view.as_ref().map(|v| (v.canvas, v.corners.map(Vec3::from))))).unwrap();
    let front = callout_place::front(view.1).normalized().unwrap();
    // Looked at from its front, the print's own up at the top of the screen; then turned.
    let look = |h: &mut crate::scenario::Harness, from: Vec3, roll: f64| {
        h.app.cam.yaw = 0.0;
        h.app.cam.pitch = 0.0;
        h.app.cam.roll = 0.0;
        // The camera whose back is nearest `from`, of the ways square to the model.
        let half = std::f64::consts::FRAC_PI_2;
        let ways = (0..4).flat_map(|y| (-1..=1).map(move |p| (f64::from(y) * half, f64::from(p) * half)));
        let back = |(yaw, pitch): (f64, f64)| solidcraft_viewport::Camera { yaw, pitch, ..h.app.cam }.back();
        let (yaw, pitch) = ways.max_by(|a, b| back(*a).dot(from).total_cmp(&back(*b).dot(from))).unwrap();
        (h.app.cam.yaw, h.app.cam.pitch) = (yaw, pitch);
        let (across, up, _) = h.app.cam.basis();
        let own = view.1[1] - view.1[0];
        // Rolled until the print's right runs across the screen.
        h.app.cam.roll = own.dot(up).det_atan2(own.dot(across)) + roll;
    };
    look(&mut h, front, 0.0);
    assert!(!upside_down(&h.app.cam, view.1));
    assert!(picture_reads(&h.app, view.0, view.1), "from its front, the right way up");
    let upright = canvas(&h.app);
    assert!(upright > 0);
    look(&mut h, front, std::f64::consts::PI);
    assert!(upside_down(&h.app.cam, view.1));
    // A picture of leftover words alone goes; the callout is written there instead.
    assert_eq!(picture_reads(&h.app, view.0, view.1), !words_only(&h.app, view.0));
    look(&mut h, front * -1.0, 0.0);
    assert!(laid.contains(&view.0) && !picture_reads(&h.app, view.0, view.1), "backward from behind");
    // Any other canvas shows from everywhere.
    assert!(picture_reads(&h.app, u64::MAX, view.1));
    labels::set_show(Show::Picked);
    manufacture_print_rows::close(&mut h.app);
    let _ = std::fs::remove_dir_all(folder);
}

/// A callout for several alike leads to the one pointed at.
#[test]
fn a_ring_is_moved_to_another_place_alike() {
    let ring = [[11.0, 5.0, 2.0], [10.0, 6.0, 2.0], [9.0, 5.0, 2.0], [10.0, 4.0, 2.0]];
    let moved = ring_at(&ring, Vec3::new(30.0, 25.0, 0.0)).unwrap();
    assert!((moved[0] - Vec3::new(31.0, 25.0, 0.0)).len() < 1e-9, "{moved:?}");
    assert_eq!(moved.len(), 4);
    assert!(ring_at(&[], Vec3::ZERO).is_none());
}

/// All at once they are too many to read: none shows until the face it is for is pointed at, or its
/// line in the list is; the other two choices show the side looked at, and all.
#[test]
fn only_the_dimensions_of_what_is_pointed_at_show_until_more_are_asked_for() {
    let _one = one_at_a_time();
    let (mut h, plane, folder) = plate_with_print("picked");
    ask(Ask::Lay { plane });
    manufacture_print_rows::start(&mut h.app, manufacture_print_rows::PRINT_ROWS);
    h.frames(1);
    settle(&mut h);
    h.frames(2);
    let dims: Vec<(Key, Vec<labels::Face>, bool)> =
        known(&h.app, |k| k.dims.iter().map(|d| (d.key, d.faces.clone(), !d.on_faces.is_empty())).collect());
    assert!(dims.iter().any(|(_, faces, placed)| *placed && !faces.is_empty()), "{dims:?}");
    let faceless =
        known(&h.app, |k| k.dims.iter().filter(|d| d.own_size && !d.on_faces.is_empty() && d.faces.is_empty()).map(|d| d.key.1).collect::<Vec<_>>());
    assert!(faceless.is_empty(), "a hole's size shows when the hole is pointed at: {faceless:?}");
    let sides = known(&h.app, |k| k.dims.iter().flat_map(|d| &d.on_faces).map(|p| p.sheet().toward()).collect::<Vec<_>>());
    let toward = sides.first().copied().unwrap();
    // Square to the side a callout is read from, so nothing stands in front of it.
    let half = std::f64::consts::FRAC_PI_2;
    let ways = (0..4).flat_map(|y| (-1..=1).map(move |p| (f64::from(y) * half, f64::from(p) * half)));
    let back = |(yaw, pitch): (f64, f64)| solidcraft_viewport::Camera { yaw, pitch, ..h.app.cam }.back();
    let (yaw, pitch) = ways.max_by(|a, b| back(*a).dot(toward).total_cmp(&back(*b).dot(toward))).unwrap();
    let tile = Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 700.0));
    // What is written with `pointed` under the pointer.
    let written = |h: &mut crate::scenario::Harness, pointed: Option<&labels::Face>| -> HashSet<u64> {
        (h.app.cam.yaw, h.app.cam.pitch, h.app.cam.roll) = (yaw, pitch, 0.0);
        h.app.viewport.hover = pointed.map(|(body, index)| crate::viewport::Hit::Face { body: body.clone(), index: *index, point: Vec3::ZERO });
        let boxes = crate::viewport::body_bounds(&h.app, &h.app.session.model.state());
        let b = boxes.first().unwrap().1;
        h.app.cam.target = (b.min + b.max) * 0.5;
        // Far enough for the words beside the part, where the print has them.
        h.app.cam.distance = (b.max - b.min).length() * 3.0;
        let proj = Proj { cam: h.app.cam, vp: h.app.cam.view_proj(900.0 / 700.0, 100.0), rect: tile, bounds: None };
        DRAWN.with(|d| d.borrow_mut().clear());
        HOVERED.with(|o| *o.borrow_mut() = None);
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(tile), ..Default::default() }, |ui| {
            paint(&h.app, &ui.ctx().layer_painter(egui::LayerId::background()).with_clip_rect(tile), &proj);
        });
        out.textures_delta.clear();
        DRAWN.with(|d| d.borrow().iter().map(|(_, (key, _), _)| key.1).collect())
    };
    assert_eq!(labels::show(), Show::Picked);
    // While the print is checked, what isn't OK'd stays where the print has it; once OK'd it hides
    // until it is pointed at, and once all are nothing is left but what is pointed at.
    let views: HashSet<u64> = known(&h.app, |k| k.dims.iter().filter(|d| d.on_view.is_some()).map(|d| d.key.1).collect());
    let waits = written(&mut h, None);
    assert!(!waits.is_empty() && waits.is_subset(&views), "{waits:?} of {views:?}");
    let ok = |h: &mut crate::scenario::Harness, only: Option<u64>| {
        let doc = h.app.session.doc_mut();
        let rows = &mut std::sync::Arc::make_mut(&mut doc.manufacture).prints[0].rows;
        rows.iter_mut().filter(|r| only.is_none_or(|n| u64::from(r.number) == n)).for_each(|r| r.accepted = true);
        h.app.session.revision += 1;
        h.frames(2);
    };
    let first = *waits.iter().min().unwrap();
    ok(&mut h, Some(first));
    assert_eq!(written(&mut h, None), waits.iter().copied().filter(|n| *n != first).collect());
    ok(&mut h, None);
    assert_eq!(written(&mut h, None), HashSet::new(), "nothing is pointed at");
    labels::set_show(Show::All);
    let all = written(&mut h, None);
    assert!(!all.is_empty());
    labels::set_show(Show::Picked);
    for (key, faces, _) in dims.iter().filter(|(key, faces, placed)| *placed && !faces.is_empty() && all.contains(&key.1)) {
        let on = written(&mut h, faces.first());
        let meant: HashSet<u64> = dims.iter().filter(|(_, f, _)| f.contains(&faces[0])).map(|(k, ..)| k.1).collect();
        assert!(on.contains(&key.1) && on.is_subset(&meant), "{on:?} of {meant:?}");
    }
    // The side looked at: sizes of one thing alone.
    labels::set_show(Show::Side);
    h.app.viewport.hover = None;
    h.app.session.revision += 1;
    KNOWN.with(|k| k.borrow_mut().as_mut().unwrap().revision += 1);
    let own: HashSet<u64> = known(&h.app, |k| k.dims.iter().filter(|d| d.own_size).map(|d| d.key.1).collect());
    assert_eq!(written(&mut h, None), all.intersection(&own).copied().collect());
    labels::set_show(Show::Picked);
    manufacture_print_rows::close(&mut h.app);
    let _ = std::fs::remove_dir_all(folder);
}

/// A callout for several holes alike, written beside its point, stands at the hole pointed at, and
/// at the first with none pointed at. A hole only selected gives way to the one under the pointer.
#[test]
fn a_callout_for_several_holes_stands_at_the_one_pointed_at() {
    let _one = one_at_a_time();
    let mut h = crate::scenario::Harness::new();
    h.app.run("solid.box", json!({"length": 60, "width": 40, "height": 20})).unwrap();
    let body = h.app.session.model.state().bodies[0].name.clone();
    let holes = [[10.0, 20.0, 20.0], [30.0, 20.0, 20.0], [50.0, 20.0, 20.0]];
    let place = |i: usize| json!({"sub": i + 1, "at": holes[i], "out": [0.0, 0.0, 1.0], "faces": [{"body": body, "index": i}]});
    let row = json!({"number": 79, "text": "3X M10X1.5 TAP THRU", "places": [place(0), place(1), place(2)]});
    let row: PrintRow = serde_json::from_value(row).unwrap();
    let note = json!({"id": 5, "anchor": holes[0], "text": "3X M10X1.5 TAP THRU"});
    h.app.session.doc_mut().notes.push(serde_json::from_value(note).unwrap());
    let mut dim = waiting(79, None, Vec::new());
    (dim.text, dim.note, dim.numbered) = (row.text.clone(), Some(5), numbered(&row, &[]));
    dim.faces = (0..3).map(|i| (body.clone(), i)).collect();
    let known = Known {
        document: h.app.session.document_id.clone(),
        revision: h.app.session.revision,
        canvases_hidden: false,
        dual: false,
        dims: vec![dim],
        notes: HashSet::new(),
        dimensions: HashSet::new(),
        annotations: HashSet::new(),
        texts: HashMap::new(),
        section_texts: HashMap::new(),
        checking: HashSet::new(),
        open_texts: HashMap::new(),
    };
    KNOWN.with(|k| *k.borrow_mut() = Some(known));
    let tile = Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 700.0));
    (h.app.cam.target, h.app.cam.pitch, h.app.cam.yaw) = (Vec3::new(30.0, 20.0, 10.0), 1.2, 0.3);
    let proj = Proj { cam: h.app.cam, vp: h.app.cam.view_proj(900.0 / 700.0, 100.0), rect: tile, bounds: None };
    let on = holes.map(|c| proj.to_screen(Vec3::from(c)).unwrap());
    let mut stands_at = |pointed: Option<usize>, selected: Option<usize>| -> usize {
        h.app.viewport.hover = pointed.map(|index| crate::viewport::Hit::Face { body: body.clone(), index, point: Vec3::ZERO });
        h.app.session.selection =
            selected.map(|index| solidcraft_engine::Sel::Face { body: body.clone(), index, point: Vec3::ZERO }).into_iter().collect();
        DRAWN.with(|d| d.borrow_mut().clear());
        HOVERED.with(|o| *o.borrow_mut() = None);
        let ctx = egui::Context::default();
        let mut out = ctx.run_ui(egui::RawInput { screen_rect: Some(tile), ..Default::default() }, |ui| {
            paint(&h.app, &ui.ctx().layer_painter(egui::LayerId::background()).with_clip_rect(tile), &proj);
        });
        out.textures_delta.clear();
        // Its words start up and to the right of the point they are for.
        let words = DRAWN.with(|d| d.borrow().iter().find(|(_, (_, sub), _)| sub.is_none()).map(|(.., q)| Rect::from_points(q))).expect("written");
        let near = |p: &Pos2| p.distance(words.left_bottom());
        (0..3).min_by(|a, b| near(&on[*a]).total_cmp(&near(&on[*b]))).unwrap()
    };
    labels::set_show(Show::All);
    assert_eq!(stands_at(None, None), 0);
    labels::set_show(Show::Picked);
    for hole in [2, 0, 1] {
        assert_eq!(stands_at(Some(hole), None), hole);
        assert_eq!(stands_at(Some(hole), Some(0)), hole, "the first one selected");
    }
    KNOWN.with(|k| *k.borrow_mut() = None);
}

/// An OK'd dimension's words are dragged where they are wanted and stay there, saved with the
/// design, one undo step; from its line they go back. No selection box is drawn on the way.
#[test]
fn an_okd_dimensions_words_are_dragged_and_put_back() {
    let _one = one_at_a_time();
    let (mut h, plane, folder) = plate_with_print("moved");
    ask(Ask::Lay { plane });
    h.frames(1);
    settle(&mut h);
    let rows: Vec<_> = [1, 2].map(|n| json!({"number": n, "plus_mm": 0.1, "minus_mm": 0.1})).into();
    let accepted = h.app.run("print.accept", json!({"plane": plane, "rows": rows})).unwrap();
    assert_eq!(accepted["accepted"].as_array().map(Vec::len), Some(2), "{accepted}");
    labels::set_show(Show::All);
    let toward = known(&h.app, |k| k.dims.iter().flat_map(|d| &d.on_faces).map(|p| p.sheet().toward()).next()).expect("one on a face");
    let half = std::f64::consts::FRAC_PI_2;
    let ways = (0..4).flat_map(|y| (-1..=1).map(move |p| (f64::from(y) * half, f64::from(p) * half)));
    let back = |(yaw, pitch): (f64, f64)| solidcraft_viewport::Camera { yaw, pitch, ..h.app.cam }.back();
    let (yaw, pitch) = ways.max_by(|a, b| back(*a).dot(toward).total_cmp(&back(*b).dot(toward))).unwrap();
    (h.app.cam.yaw, h.app.cam.pitch, h.app.cam.roll) = (yaw, pitch, 0.0);
    h.app.home.open = false;
    let around = crate::viewport::body_bounds(&h.app, &h.app.session.model.state()).first().unwrap().1;
    h.app.cam.target = (around.min + around.max) * 0.5;
    h.app.cam.distance = (around.max - around.min).length() * 3.0;
    h.frames(4);
    let words = |key: Key| DRAWN.with(|d| d.borrow().iter().find(|(_, hit, _)| *hit == (key, None)).map(|(.., q)| Rect::from_points(q)));
    let key = known(&h.app, |k| k.dims.iter().filter(|d| d.accepted()).map(|d| d.key).find(|k| words(*k).is_some())).expect("one is written");
    let kept =
        |h: &crate::scenario::Harness| h.app.session.doc.manufacture.prints[0].rows.iter().find(|r| u64::from(r.number) == key.1).unwrap().words_at;
    let from = words(key).unwrap().center();
    let by = vec2(60.0, -45.0);
    let button =
        |pos: Pos2, pressed: bool| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Default::default() };
    h.frame_with(vec![egui::Event::PointerMoved(from)]);
    h.frame_with(vec![button(from, true)]);
    for k in 1..=6 {
        h.frame_with(vec![egui::Event::PointerMoved(from + by * (k as f32 / 6.0))]);
        assert!(h.app.viewport.boxsel.is_none(), "step {k} drew a selection box");
    }
    assert!(dragging() && kept(&h).is_none(), "kept once it is let go");
    h.frame_with(vec![button(from + by, false)]);
    h.frames(3);
    assert!(!dragging() && h.app.session.selection.is_empty());
    assert!(kept(&h).is_some(), "saved with the design");
    let now = words(key).expect("still written").center();
    assert!((now - from - by).length() < 2.0, "from {from} by {by} to {now}");
    // Turned, it stays with the part; the camera turned back, it is where it was left.
    h.app.cam.yaw += 0.2;
    h.frames(2);
    h.app.cam.yaw -= 0.2;
    h.frames(2);
    assert!((words(key).unwrap().center() - now).length() < 1.0);
    h.app.run("edit.undo", json!({})).unwrap();
    assert!(kept(&h).is_none(), "one undo step");
    h.app.run("edit.redo", json!({})).unwrap();
    assert!(kept(&h).is_some());
    h.app.run(manufacture_print_rows::MOVE_WORDS, json!({"plane": plane, "rows": [key.1]})).unwrap();
    h.frames(3);
    assert!(kept(&h).is_none() && (words(key).unwrap().center() - from).length() < 2.0, "put back");
    labels::set_show(Show::Picked);
    let _ = std::fs::remove_dir_all(folder);
}
