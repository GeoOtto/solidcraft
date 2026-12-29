use serde_json::Value;
use solidcraft_derive::json;

use super::*;

#[test]
fn a_thread_is_said_as_the_shop_says_it() {
    for (name, said) in [
        ("#2-56 UNC", "#2-56"),
        ("#10-24 UNC", "#10-24"),
        ("#10-32 UNF", "#10-32"),
        ("1/4-20 UNC", "1/4-20"),
        ("5/16-18 UNC", "5/16-18"),
        ("1/2-13 UNC", "1/2-13"),
        ("1-8 UNC", "1-8"),
        ("1 1/2-6 UNC", "1 1/2-6"),
        ("M3", "M3x0.5"),
        ("M6", "M6x1"),
        ("M8", "M8x1.25"),
        ("M12", "M12x1.75"),
    ] {
        let t = solidcraft_doc::read_shop_thread(name).unwrap();
        assert_eq!(thread_words(t.major_diameter, t.pitch), said, "{name}");
    }
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.execute(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

/// Every hole in the design is 5 mm: the thread marked on it, the print's callout found on it and the
/// toolpath that taps it say what it is tapped with, and a hole nothing is said of is left out.
#[test]
fn holes_are_tapped_as_the_design_the_print_or_a_tap_says() {
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 60, "width": 40, "height": 20, "corner": [0, 0, 0], "body_name": "Part"}));
    let at = [10.0, 20.0, 30.0, 40.0, 50.0];
    for x in at {
        run(&mut s, "solid.cylinder", json!({"radius": 2.5, "height": 20, "base": [x, 20, 0], "operation": "cut", "targets": ["Part"]}));
    }
    run(&mut s, "solid.thread", json!({"face": [12.5, 20, 10], "designation": "M6"}));
    let setup = run(&mut s, "cam.setup.create", json!({"part_bodies": ["Part"]}))["setup"].as_str().unwrap().to_string();
    let wall = |s: &Session, x: f64| {
        let st = s.world_state().unwrap();
        let b = st.body("Part").unwrap();
        let along = |f: &usize| matches!(face_surface(&b.body, *f), Some(FaceSurface::Cylinder { origin, .. }) if (origin.x - x).abs() < 1e-6);
        let face = (0..b.body.face_count()).find(along).unwrap();
        (face, format_geometry_ref("Part", &solidcraft_doc::naming::face_names(b)[face]))
    };
    let tap = json!({
        "id": "tap", "number": 2, "length_offset": 2, "diameter_offset": 2, "kind": "tap", "description": "M6 tap",
        "diameter": 6.0, "corner_radius": 0.0, "flute_length": 22.0, "shoulder_length": 25.0, "body_length": 40.0,
        "overall_length": 75.0, "shaft_diameter": 6.0, "flutes": 3, "thread_pitch": 1.0, "material": "hss", "coolant": "flood", "presets": []
    });
    run(&mut s, "cam.tools.add", json!({"tools": [tap]}));
    let tapped = wall(&s, 20.0).1;
    run(
        &mut s,
        "cam.operation.create",
        json!({"setup": setup, "tool": "tap", "spindle_rpm": 800.0, "cutting_feed": 800.0, "plunge_feed": 800.0,
            "kind": {"kind": "three_axis", "strategy": "drill", "holes": [tapped], "cycle": {"cycle": "tap", "rigid": true}}}),
    );
    // On the print: one matched, one only guessed at.
    let row = |s: &Session, number: u32, x: f64, status: &str| {
        let on = json!({"what": "hole", "size": 5.0, "faces": [{"body": "Part", "index": wall(s, x).0}], "at": [[x, 20, 20]]});
        json!({"number": number, "listed": {"number": number, "nominal_text": "", "status": "confirmed", "source": "text", "kind": "thread", "text": "1/4-20 UNC", "thread": "1/4-20 UNC"},
            "size": {"kind": "thread", "status": status, "candidates": [on]}})
    };
    let rows = [row(&s, 1, 30.0, "matched"), row(&s, 2, 40.0, "several")];
    let print = serde_json::from_value(json!({"part": "Part", "plane": 0, "rows": rows})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().manufacture).prints.push(print);

    let st = s.world_state().unwrap();
    let found = tapped_holes(&s, &st, &setup);
    let said: Vec<(&str, Vec<String>)> = found.iter().map(|t| (t.name.as_str(), t.holes.clone())).collect();
    assert_eq!(said, [("M6x1", vec![wall(&s, 10.0).1, wall(&s, 20.0).1]), ("1/4-20", vec![wall(&s, 30.0).1])]);
}
