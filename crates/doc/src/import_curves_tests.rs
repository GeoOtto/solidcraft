use solidcraft_kernel::ImportedCurvePoints as _;
use std::sync::Arc;

use super::*;
use crate::assembly::IDENTITY;

/// A file of curves alone, in millimetres: a named line, an unnamed quarter arc and a second
/// unnamed line, the unnamed ones sharing their set's name.
fn scribe_file() -> Arc<str> {
    let mut t = String::from(
        "ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION((''),'2;1');\nFILE_NAME('t','',(''),(''),'','hand','');\nFILE_SCHEMA(('AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }'));\nENDSEC;\nDATA;\n",
    );
    t += "#8=PRODUCT_DEFINITION_CONTEXT('part definition',#9,'design');\n#9=APPLICATION_CONTEXT('');\n";
    t += "#20=(GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#21))GLOBAL_UNIT_ASSIGNED_CONTEXT((#22,#23))REPRESENTATION_CONTEXT('',''));\n";
    t += "#21=UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-6),#22,'','');\n#22=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));\n#23=(NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));\n";
    t += "#900=CARTESIAN_POINT('',(0.,5.,11.));\n#901=CARTESIAN_POINT('',(10.,5.,11.));\n#902=DIRECTION('',(1.,0.,0.));\n#903=VECTOR('',#902,1.);\n#904=LINE('',#900,#903);\n";
    t += "#905=TRIMMED_CURVE('SCRIBE-1',#904,(#900),(#901),.T.,.CARTESIAN.);\n";
    t += "#906=CARTESIAN_POINT('',(5.,5.,11.));\n#907=DIRECTION('',(0.,0.,1.));\n#908=AXIS2_PLACEMENT_3D('',#906,#907,#902);\n#909=CIRCLE('',#908,2.5);\n";
    t += "#910=TRIMMED_CURVE('',#909,(PARAMETER_VALUE(0.)),(PARAMETER_VALUE(1.5707963267948966)),.T.,.PARAMETER.);\n";
    t += "#917=CARTESIAN_POINT('',(0.,8.,11.));\n#918=CARTESIAN_POINT('',(10.,8.,11.));\n#919=LINE('',#917,#903);\n";
    t += "#920=TRIMMED_CURVE('',#919,(#917),(#918),.T.,.CARTESIAN.);\n";
    t += "#911=GEOMETRIC_CURVE_SET('SCRIBES',(#905,#910,#920));\n";
    t += "#60=GEOMETRICALLY_BOUNDED_WIREFRAME_SHAPE_REPRESENTATION('',(#911),#20);\n";
    t += "#51=PRODUCT('plate','plate','',(#52));\n#52=PRODUCT_CONTEXT('',#9,'mechanical');\n#53=PRODUCT_DEFINITION_FORMATION('','',#51);\n#50=PRODUCT_DEFINITION('design','',#53,#8);\n#54=PRODUCT_DEFINITION_SHAPE('','',#50);\n";
    t += "#59=SHAPE_DEFINITION_REPRESENTATION(#54,#60);\nENDSEC;\nEND-ISO-10303-21;\n";
    t.into()
}

fn import(doc: &mut Document) -> u64 {
    let kind = FeatureKind::Import {
        file: "scribes.step".into(),
        step: scribe_file(),
        components: Vec::new(),
        skip: Vec::new(),
        records: None,
        body_index: None,
    };
    doc.add_feature(kind, Some("Scribes")).unwrap()
}

#[test]
fn a_reference_splits_at_its_last_separator() {
    assert_eq!(parse_curve_ref("7::SCRIBE-1"), (Some(7), "SCRIBE-1"));
    assert_eq!(parse_curve_ref("SCRIBE-1"), (None, "SCRIBE-1"));
    // The owner is a feature id: a name that holds the separator itself is a bare name.
    assert_eq!(parse_curve_ref("A::B"), (None, "A::B"));
    assert_eq!(parse_curve_ref("7::A::B"), (None, "7::A::B"));
    assert_eq!(parse_curve_ref(&format_curve_ref(12, "#905~2")), (Some(12), "#905~2"));
}

#[test]
fn a_curve_keeps_its_own_name_when_no_other_shares_it() {
    let mut doc = Document::new("t");
    let id = import(&mut doc);
    let curves = doc.import_curves(id).unwrap();
    let names: Vec<&str> = curves.iter().map(|c| c.name.as_str()).collect();
    // The two unnamed curves share their set's name, so each is named after its record.
    assert_eq!(names, ["SCRIBE-1", "#910", "#920"]);
    assert_eq!(curves[0].reference(), format!("{id}::SCRIBE-1"));
    assert_eq!(doc.curve_owners(), [id]);
}

#[test]
fn curves_follow_their_imports_component() {
    let mut doc = Document::new("t");
    let id = import(&mut doc);
    let comp = doc.add_component(Some("Plate"), 0).unwrap();
    let mut moved = IDENTITY;
    moved[3] = [100.0, 0.0, -1.0, 1.0];
    doc.occurrences.iter_mut().find(|o| o.component == comp).unwrap().transform = moved;
    doc.feature_mut(id).unwrap().component = comp;
    let curves = doc.import_curves(id).unwrap();
    assert_eq!(curves[0].curve.ends, [[100.0, 5.0, 10.0], [110.0, 5.0, 10.0]]);
    let drawn = curves[1].curve.points(0.01);
    let near = |a: [f64; 3], b: [f64; 3]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9);
    assert!(near(drawn[0], [107.5, 5.0, 10.0]) && near(drawn[drawn.len() - 1], [105.0, 7.5, 10.0]), "{drawn:?}");
}

#[test]
fn a_reference_finds_its_curve_or_nothing() {
    let mut doc = Document::new("t");
    let (a, b) = (import(&mut doc), import(&mut doc));
    assert_eq!(doc.curve_by_ref(&format!("{b}::#910"), &[]).unwrap().map(|c| c.feature), Some(b));
    // A bare name in one allowed owner is found; in two it is refused, never guessed.
    assert_eq!(doc.curve_by_ref("SCRIBE-1", &[a]).unwrap().map(|c| c.feature), Some(a));
    assert!(doc.curve_by_ref("SCRIBE-1", &[a, b]).is_err());
    // A curve that is not there is missing, not another curve.
    assert_eq!(doc.curve_by_ref(&format!("{a}::SCRIBE-9"), &[a]).unwrap(), None);
    assert_eq!(doc.curve_by_ref("999::SCRIBE-1", &[a]).unwrap(), None);
    // A suppressed or rolled-back import shows no curves.
    doc.feature_mut(a).unwrap().suppressed = true;
    assert!(doc.import_curves(a).unwrap().is_empty());
    doc.marker = Some(1);
    assert!(doc.import_curves(b).unwrap().is_empty() && doc.curve_owners().is_empty());
}
