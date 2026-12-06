//! Curves an imported file gives on their own, outside any solid (scribe lines, marking and
//! layout curves): they come in with the part and `model.curves` lists them.

use serde_json::{Value, json};
use solidcraft_engine::Session;

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

/// Scribe lines a customer's file gives beside the part, outside any solid, come in with it:
/// `model.curves` lists them by a name that stays the same while the file does.
#[test]
fn curves_beside_an_inserted_part_are_listed() {
    let dir = std::env::temp_dir().join(format!("solidcraft-step-curves-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::default();
    run(&mut s, "solid.box", json!({"length": 10, "width": 10, "height": 10}));
    let p = dir.join("Plate.step");
    run(&mut s, "file.export", json!({"path": p.to_string_lossy()}));
    // A wireframe representation of its own, in millimetres: a named line 1 mm over the top
    // face, and a quarter arc of radius 2.5 with no name.
    let curves = "#900020=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#900021))GLOBAL_UNIT_ASSIGNED_CONTEXT((#900022,#900023))REPRESENTATION_CONTEXT('',''));\n\
        #900021=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-6),#900022,'','');\n\
        #900022=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\n\
        #900023=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));\n\
        #900900=CARTESIAN_POINT('',(0.,5.,11.));\n#900901=CARTESIAN_POINT('',(10.,5.,11.));\n#900902=DIRECTION('',(1.,0.,0.));\n\
        #900903=VECTOR('',#900902,1.);\n#900904=LINE('',#900900,#900903);\n\
        #900905=TRIMMED_CURVE('SCRIBE-1',#900904,(#900900),(#900901),.T.,.CARTESIAN.);\n\
        #900906=CARTESIAN_POINT('',(5.,5.,11.));\n#900907=DIRECTION('',(0.,0.,1.));\n#900908=AXIS2_PLACEMENT_3D('',#900906,#900907,#900902);\n\
        #900909=CIRCLE('',#900908,2.5);\n\
        #900910=TRIMMED_CURVE('',#900909,(PARAMETER_VALUE(0.)),(PARAMETER_VALUE(1.5707963267948966)),.T.,.PARAMETER.);\n\
        #900911=GEOMETRIC_CURVE_SET('SCRIBES',(#900905,#900910));\n\
        #900060=GEOMETRICALLY_BOUNDED_WIREFRAME_SHAPE_REPRESENTATION('',(#900911),#900020);\n";
    let text = std::fs::read_to_string(&p).unwrap();
    let (data, end) = text.rsplit_once("ENDSEC;").unwrap();
    std::fs::write(&p, format!("{data}{curves}ENDSEC;{end}")).unwrap();

    let mut d = Session::default();
    let r = run(&mut d, "file.insert_step", json!({"path": p.to_string_lossy()}));
    assert_eq!(d.model.state().bodies.len(), 1, "{r}");
    let listed = run(&mut d, "model.curves", json!({}));
    let [line, arc] = listed["curves"].as_array().map(Vec::as_slice).unwrap_or_default() else { panic!("{listed}") };
    let feature = line["feature"].as_u64().unwrap();
    assert_eq!(
        (line["name"].as_str(), line["kind"].as_str(), line["reference"].as_str()),
        (Some("SCRIBE-1"), Some("line"), Some(format!("{feature}::SCRIBE-1").as_str())),
        "{listed}"
    );
    assert_eq!((line["start"].clone(), line["end"].clone()), (json!([0.0, 5.0, 11.0]), json!([10.0, 5.0, 11.0])), "{listed}");
    assert!((line["length"].as_f64().unwrap() - 10.0).abs() < 1e-9, "{listed}");
    assert_eq!((arc["name"].as_str(), arc["kind"].as_str(), arc["closed"].as_bool()), (Some("SCRIBES"), Some("arc"), Some(false)), "{listed}");
    // The arc's length is measured along a drawing fine to a micron: a quarter of 2 π 2.5.
    assert!((arc["length"].as_f64().unwrap() - 2.5 * std::f64::consts::FRAC_PI_2).abs() < 1e-3, "{listed}");
    assert_ne!(line["chain"], arc["chain"]);
    // One import's curves by its id; a feature that is no import is refused by name.
    let own = run(&mut d, "model.curves", json!({"feature": feature}));
    assert_eq!(own["curves"].as_array().map(Vec::len), Some(2), "{own}");
    let e = d.execute("model.curves", &json!({"feature": 999_999})).unwrap_err().to_string();
    assert!(e.contains("not an import"), "{e}");

    // A click finds the curve its ray passes nearest, on the curve itself: straight down over
    // the arc's middle is the arc, beside the line within reach is the line, far from both is
    // nothing, and a curve further along the ray than the depth allowed is left out.
    let k = 2.5 * std::f64::consts::FRAC_1_SQRT_2;
    let at = |d: &mut Session, x: f64, y: f64, more: Value| {
        let mut p = json!({"origin": [x, y, 50.0], "direction": [0, 0, -1], "reach": 0.3});
        p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        run(d, "model.curve_at", p)
    };
    let on_arc = at(&mut d, 5.0 + k, 5.0 + k, json!({}));
    assert_eq!(on_arc["curve"]["reference"], arc["reference"], "{on_arc}");
    assert!(on_arc["distance"].as_f64().unwrap() < 1e-6 && (on_arc["depth"].as_f64().unwrap() - 39.0).abs() < 1e-6, "{on_arc}");
    let by_line = at(&mut d, 9.0, 5.2, json!({}));
    assert_eq!(by_line["curve"]["reference"], line["reference"], "{by_line}");
    assert!((by_line["distance"].as_f64().unwrap() - 0.2).abs() < 1e-6, "{by_line}");
    assert_eq!(by_line["point"], json!([9.0, 5.0, 11.0]), "{by_line}");
    assert!(at(&mut d, 9.0, 8.0, json!({})).get("curve").is_none());
    assert!(at(&mut d, 9.0, 5.2, json!({"max_depth": 30.0})).get("curve").is_none());
    // Past the line's end only its end counts: 0.5 beyond it is out of reach, though the line
    // carried on would pass under the ray.
    assert!(at(&mut d, 10.5, 5.0, json!({})).get("curve").is_none());
    // The ray does not run backwards: from below the curves, looking down, the line is measured
    // from the ray's start (11 - 5 = 6 away, depth 0), so it is out of reach.
    let below = run(&mut d, "model.curve_at", json!({"origin": [9.0, 5.0, 5.0], "direction": [0, 0, -1], "reach": 0.3}));
    assert!(below.get("curve").is_none(), "{below}");
    let below = run(&mut d, "model.curve_at", json!({"origin": [9.0, 5.0, 5.0], "direction": [0, 0, -1], "reach": 7.0}));
    assert!((below["distance"].as_f64().unwrap() - 6.0).abs() < 1e-6 && below["depth"].as_f64().unwrap().abs() < 1e-9, "{below}");
    // With perspective the pick is judged as it looks, not as it measures. A level ray along +Y
    // from (6, 4, 11.3) passes 0.3 over the line at depth 1 and 0.3 over the arc at depth
    // 1 + 2.5 sin(acos 0.4). With no spread both use 0.6 of a reach of 0.5: as near as each
    // other, so the one nearer the start, the line. With a reach that grows 0.5 a millimetre
    // the line uses 0.6 of its 0.5 and the arc 0.3 of about 1.65: the arc looks nearer.
    let level = |d: &mut Session, reach: f64, spread: f64| {
        run(d, "model.curve_at", json!({"origin": [6.0, 4.0, 11.3], "direction": [0, 1, 0], "reach": reach, "spread": spread}))
    };
    assert_eq!(level(&mut d, 0.5, 0.0)["curve"]["reference"], line["reference"]);
    let far = level(&mut d, 1e-9, 0.5);
    assert_eq!(far["curve"]["reference"], arc["reference"], "{far}");
    assert!((far["distance"].as_f64().unwrap() - 0.3).abs() < 1e-6, "{far}");
    assert!((far["depth"].as_f64().unwrap() - (1.0 + 2.5 * 0.4_f64.acos().sin())).abs() < 1e-6, "{far}");
    let e = d.execute("model.curve_at", &json!({"origin": [0, 0, 50], "direction": [0, 0, 0], "reach": 0.3})).unwrap_err().to_string();
    assert!(e.contains("direction"), "{e}");

    // The curves are read from the file the design keeps, not kept apart from it: saved,
    // reopened without the STEP file and with no read of it remembered, the same references
    // name the same curves.
    let design = p.with_extension("solidcraft");
    run(&mut d, "file.save_as", json!({"path": design.to_string_lossy()}));
    std::fs::remove_file(&p).unwrap();
    solidcraft_kernel::forget_recent_step_imports();
    let mut again = Session::default();
    run(&mut again, "doc.open", json!({"path": design.to_string_lossy()}));
    solidcraft_kernel::forget_recent_step_imports();
    let reopened = run(&mut again, "model.curves", json!({}));
    assert_eq!(reopened["curves"], listed["curves"], "{reopened}");
    assert!(reopened.get("warnings").is_none(), "{reopened}");
    std::fs::remove_dir_all(&dir).ok();
}
