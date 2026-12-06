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
