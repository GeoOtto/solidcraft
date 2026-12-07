use super::*;

fn library() -> ToolLibrary {
    match crate::read(include_str!("../tests/libraries/metric.json").as_bytes()) {
        Ok(imported) => imported.library,
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn the_same_tool_at_its_number_is_same_even_with_rounding() {
    let lib = library();
    let mut tool = lib.tools[0].clone();
    assert_eq!(check_tool(&lib, &tool), ToolCheck::Same);
    tool.diameter += LENGTH_TOLERANCE / 2.0;
    tool.description = "renamed in the program".into();
    assert_eq!(check_tool(&lib, &tool), ToolCheck::Same);
}

#[test]
fn another_shape_at_the_number_lists_the_fields() {
    let lib = library();
    let mut tool = lib.tools[0].clone();
    tool.diameter += 0.5;
    tool.body_length += 10.0;
    match check_tool(&lib, &tool) {
        ToolCheck::Differs { library, fields } => {
            assert_eq!(library.id, lib.tools[0].id);
            assert_eq!(fields, vec![Field::Diameter, Field::BodyLength]);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_tool_under_another_number_is_found_by_its_description() {
    let lib = library();
    let mut tool = lib.tools[1].clone();
    let library_number = tool.number;
    tool.number = 900;
    tool.description = format!("  {}  ", tool.description.to_uppercase());
    match check_tool(&lib, &tool) {
        ToolCheck::Renumbered { library_number: n, fields, .. } => {
            assert_eq!(n, library_number);
            assert!(fields.is_empty());
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_tool_nowhere_in_the_library_is_missing() {
    let lib = library();
    let mut tool = lib.tools[0].clone();
    tool.number = 900;
    tool.description = "not in this library".into();
    assert_eq!(check_tool(&lib, &tool), ToolCheck::Missing);
    tool.description = String::new();
    assert_eq!(check_tool(&lib, &tool), ToolCheck::Missing);
}

#[test]
fn tip_angles_compare_within_a_tenth_of_a_degree() {
    let mut a = library().tools[0].clone();
    let mut b = a.clone();
    a.tip_angle = Some(2.0);
    b.tip_angle = Some(2.0 + ANGLE_TOLERANCE / 2.0);
    assert!(shape_differences(&a, &b).is_empty());
    b.tip_angle = None;
    assert_eq!(shape_differences(&a, &b), vec![Field::TipAngle]);
    b.kind = solidcraft_cam_model::ToolKind::Probe;
    b.tip_angle = Some(2.0);
    assert_eq!(shape_differences(&a, &b).first(), Some(&Field::Kind));
}

#[test]
fn every_dimension_the_checks_use_is_compared() {
    use solidcraft_cam_model::{Holder, HolderSegment};
    let base = library().tools[0].clone();
    let holder = Holder {
        description: "ER32".into(),
        product_id: None,
        segments: vec![HolderSegment { height: 40.0, lower_diameter: 30.0, upper_diameter: 50.0 }],
    };
    let cases: Vec<(Field, Box<dyn Fn(&mut Tool)>)> = vec![
        (Field::ShankDiameter, Box::new(|t| t.shaft_diameter += 1.0)),
        (Field::ShoulderLength, Box::new(|t| t.shoulder_length += 1.0)),
        (Field::NeckDiameter, Box::new(|t| t.neck_diameter = Some(t.diameter * 0.9))),
        (Field::TaperAngle, Box::new(|t| t.taper_angle = Some(0.05))),
        (Field::ThreadPitch, Box::new(|t| t.thread_pitch = Some(1.5))),
        (Field::TipDiameter, Box::new(|t| t.tip_diameter = Some(0.5))),
    ];
    for (field, change) in cases {
        let mut t = base.clone();
        change(&mut t);
        assert_eq!(shape_differences(&t, &base), vec![field]);
    }
    // A sharp point of 0 is the same as none.
    let mut t = base.clone();
    t.tip_diameter = Some(0.0);
    assert_eq!(shape_differences(&t, &base), Vec::<Field>::new());
    // A taper of 0 is the same as none.
    let mut t = base.clone();
    t.taper_angle = Some(0.0);
    let mut b = base.clone();
    b.taper_angle = None;
    assert!(shape_differences(&t, &b).is_empty());
    // Holders: missing on one side, another shape, another name.
    let (mut a, mut b) = (base.clone(), base.clone());
    a.holder = Some(holder.clone());
    b.holder = None;
    assert_eq!(shape_differences(&a, &b), vec![Field::Holder]);
    b.holder = Some(holder.clone());
    assert!(shape_differences(&a, &b).is_empty());
    if let Some(h) = b.holder.as_mut() {
        h.segments[0].height += 5.0;
    }
    assert_eq!(shape_differences(&a, &b), vec![Field::Holder]);
    b.holder = Some(Holder { description: "Shrink fit".into(), ..holder });
    assert_eq!(shape_differences(&a, &b), vec![Field::Holder]);
}

#[test]
fn a_t_number_the_library_holds_twice_is_ambiguous() {
    let mut lib = library();
    let mut twin = lib.tools[1].clone();
    twin.id = "twin".into();
    twin.number = lib.tools[0].number;
    lib.tools.push(twin);
    match check_tool(&lib, &lib.tools[0].clone()) {
        ToolCheck::Ambiguous { candidates } => {
            assert_eq!(candidates.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec![lib.tools[0].id.as_str(), "twin"]);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn field_names_are_the_library_files_names() {
    assert_eq!(Field::ShankDiameter.name(), "shaft_diameter");
    assert_eq!(Field::Holder.name(), "holder");
}

#[test]
fn stick_out_still_differs_and_overall_length_never_does() {
    let base = library().tools[0].clone();
    let mut t = base.clone();
    t.body_length += 1.0;
    assert_eq!(shape_differences(&t, &base), vec![Field::BodyLength]);
    let mut t = base.clone();
    t.overall_length += 10.0;
    assert!(shape_differences(&t, &base).is_empty());
}

#[test]
fn a_probes_body_length_and_shaft_still_differ() {
    let mut base = library().tools[0].clone();
    base.kind = solidcraft_cam_model::ToolKind::Probe;
    let mut t = base.clone();
    t.body_length += 2.0;
    assert_eq!(shape_differences(&t, &base), vec![Field::BodyLength]);
    let mut t = base.clone();
    t.shaft_diameter += 1.0;
    assert_eq!(shape_differences(&t, &base), vec![Field::ShankDiameter]);
}
