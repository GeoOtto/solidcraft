//! Curves on their own: small files written here entity by entity, each read and checked
//! against values worked by hand (ends, the point half way, the length of the interval).
//! Hostile files are failures that name their curve, never panics.

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

use super::*;
use crate::p21;

fn parse(data: &str) -> p21::Exchange {
    let t = format!("ISO-10303-21;\nHEADER;FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));ENDSEC;\nDATA;\n{data}ENDSEC;\nEND-ISO-10303-21;\n");
    match p21::parse(&t) {
        Ok(ex) => ex,
        Err(e) => panic!("{e}\n{t}"),
    }
}

fn read(data: &str, item: u64) -> (Vec<Wire>, Vec<WireFailure>) {
    read_wires(&parse(data), item, units::Context::default())
}

fn near(a: P3, b: P3) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-9)
}

fn at(w: &Wire, s: f64) -> P3 {
    let eval = CurveEval::new(&w.curve).unwrap();
    let [lo, hi] = w.interval;
    let p = eval.point(lo + s * (hi - lo)).unwrap();
    [p.x, p.y, p.z]
}

/// A circle of radius 10 about the Z axis at height 5.
const CIRCLE: &str = "#1=CARTESIAN_POINT('',(0.,0.,5.));\n#2=DIRECTION('',(0.,0.,1.));\n#3=DIRECTION('',(1.,0.,0.));\n#4=AXIS2_PLACEMENT_3D('',#1,#2,#3);\n#5=CIRCLE('ring',#4,10.);\n";

#[test]
fn a_trimmed_line_runs_between_its_trim_points() {
    let (wires, failures) = read(
        "#1=CARTESIAN_POINT('',(0.,0.,5.));\n#2=DIRECTION('',(1.,0.,0.));\n#3=VECTOR('',#2,1.);\n#4=LINE('',#1,#3);\n\
         #5=CARTESIAN_POINT('',(2.,0.,5.));\n#6=CARTESIAN_POINT('',(12.,0.,5.));\n\
         #7=TRIMMED_CURVE('scribe 1',#4,(#5),(#6),.T.,.CARTESIAN.);\n#8=GEOMETRIC_CURVE_SET('lines',(#7));\n",
        8,
    );
    assert!(failures.is_empty(), "{failures:?}");
    let [w] = wires.as_slice() else { panic!("{wires:?}") };
    assert_eq!((w.item, w.chain, w.name.as_str(), w.forward), (7, 7, "scribe 1", true));
    assert!(near(w.ends[0], [2.0, 0.0, 5.0]) && near(w.ends[1], [12.0, 0.0, 5.0]), "{:?}", w.ends);
    assert!(near(at(w, 0.5), [7.0, 0.0, 5.0]));
    assert!(matches!(w.curve, BCurve::Line { .. }));
}

#[test]
fn a_circle_trimmed_by_parameters_is_that_arc_either_way_round() {
    // A quarter turn from +X to +Y, and the same quarter run backwards from +Y to +X.
    let data = format!(
        "{CIRCLE}#6=TRIMMED_CURVE('',#5,(PARAMETER_VALUE(0.)),(PARAMETER_VALUE({FRAC_PI_2:.17})),.T.,.PARAMETER.);\n\
         #7=TRIMMED_CURVE('',#5,(PARAMETER_VALUE({FRAC_PI_2:.17})),(PARAMETER_VALUE(0.)),.F.,.PARAMETER.);\n\
         #8=GEOMETRIC_CURVE_SET('',(#6,#7));\n"
    );
    let (wires, failures) = read(&data, 8);
    assert!(failures.is_empty(), "{failures:?}");
    let [a, b] = wires.as_slice() else { panic!("{wires:?}") };
    let (x, y) = ([10.0, 0.0, 5.0], [0.0, 10.0, 5.0]);
    assert!(near(a.ends[0], x) && near(a.ends[1], y), "{:?}", a.ends);
    assert!(near(b.ends[0], y) && near(b.ends[1], x), "{:?}", b.ends);
    let half = [10.0 * FRAC_PI_4.cos(), 10.0 * FRAC_PI_4.sin(), 5.0];
    for w in [a, b] {
        assert!(matches!(w.curve, BCurve::Circle { .. }));
        assert!((w.interval[1] - w.interval[0] - FRAC_PI_2).abs() < 1e-12, "{:?}", w.interval);
        assert!(near(at(w, 0.5), half), "{:?}", at(w, 0.5));
    }
    assert!(a.forward && !b.forward);
}

#[test]
fn a_bare_circle_is_its_whole_turn_and_a_bare_line_is_refused_alone() {
    let data =
        format!("{CIRCLE}#6=CARTESIAN_POINT('',(0.,0.,0.));\n#7=VECTOR('',#3,1.);\n#8=LINE('axis',#6,#7);\n#9=GEOMETRIC_CURVE_SET('',(#8,#5,#6));\n");
    let (wires, failures) = read(&data, 9);
    let [w] = wires.as_slice() else { panic!("{wires:?}") };
    assert_eq!(w.name, "ring");
    assert!(near(w.ends[0], w.ends[1]));
    assert!((w.interval[1] - w.interval[0] - TAU).abs() < 1e-12);
    assert!(near(at(w, 0.5), [-10.0, 0.0, 5.0]));
    // The line is named; the point in the set is no curve and no failure.
    let [f] = failures.as_slice() else { panic!("{failures:?}") };
    assert_eq!(f.item, 8);
    assert!(f.message.contains("#8") && f.message.contains("no trim"), "{}", f.message);
}

#[test]
fn a_spline_and_a_polyline_cover_their_whole_range() {
    let (wires, failures) = read(
        "#1=CARTESIAN_POINT('',(0.,0.,1.));\n#2=CARTESIAN_POINT('',(1.,2.,1.));\n#3=CARTESIAN_POINT('',(3.,2.,1.));\n#4=CARTESIAN_POINT('',(4.,0.,1.));\n\
         #5=B_SPLINE_CURVE_WITH_KNOTS('s',3,(#1,#2,#3,#4),.UNSPECIFIED.,.F.,.F.,(4,4),(0.,1.),.UNSPECIFIED.);\n\
         #6=POLYLINE('p',(#1,#2,#3));\n#7=GEOMETRIC_SET('',(#5,#6));\n",
        7,
    );
    assert!(failures.is_empty(), "{failures:?}");
    let [s, p] = wires.as_slice() else { panic!("{wires:?}") };
    assert!(near(s.ends[0], [0.0, 0.0, 1.0]) && near(s.ends[1], [4.0, 0.0, 1.0]));
    // A cubic Bézier at one half: (P0 + 3 P1 + 3 P2 + P3) / 8.
    assert!(near(at(s, 0.5), [2.0, 1.5, 1.0]), "{:?}", at(s, 0.5));
    assert!(near(p.ends[0], [0.0, 0.0, 1.0]) && near(p.ends[1], [3.0, 2.0, 1.0]));
    assert!(near(at(p, 0.5), [1.0, 2.0, 1.0]));
}

/// Two trimmed lines of an L: (0,0,0) to (10,0,0), and the second written from (10,5,0) back to
/// (10,0,0).
const ELL: &str = "#1=CARTESIAN_POINT('',(0.,0.,0.));\n#2=CARTESIAN_POINT('',(10.,0.,0.));\n#3=CARTESIAN_POINT('',(10.,5.,0.));\n\
     #4=DIRECTION('',(1.,0.,0.));\n#5=DIRECTION('',(0.,-1.,0.));\n#6=VECTOR('',#4,1.);\n#7=VECTOR('',#5,1.);\n\
     #8=LINE('',#1,#6);\n#9=LINE('',#3,#7);\n\
     #10=TRIMMED_CURVE('',#8,(#1),(#2),.T.,.CARTESIAN.);\n#11=TRIMMED_CURVE('',#9,(#3),(#2),.T.,.CARTESIAN.);\n";

#[test]
fn a_composite_curve_is_one_chain_run_as_its_segments_say() {
    let data = format!(
        "{ELL}#12=COMPOSITE_CURVE_SEGMENT(.CONTINUOUS.,.T.,#10);\n#13=COMPOSITE_CURVE_SEGMENT(.DISCONTINUOUS.,.F.,#11);\n\
         #14=COMPOSITE_CURVE('mark A',(#12,#13),.F.);\n"
    );
    let (wires, failures) = read(&data, 14);
    assert!(failures.is_empty(), "{failures:?}");
    let [a, b] = wires.as_slice() else { panic!("{wires:?}") };
    assert_eq!((a.chain, b.chain, a.item, b.item), (14, 14, 10, 11));
    assert_eq!((a.name.as_str(), b.name.as_str()), ("mark A", "mark A"));
    // The second segment runs its curve backwards, so the chain is continuous at (10, 0, 0).
    assert!(near(a.ends[1], [10.0, 0.0, 0.0]) && near(b.ends[0], [10.0, 0.0, 0.0]) && near(b.ends[1], [10.0, 5.0, 0.0]), "{:?} {:?}", a.ends, b.ends);
    assert!(a.forward && !b.forward);
}

#[test]
fn a_composite_curve_is_read_whole_or_not_at_all() {
    // Its second segment is a line with no trim.
    let data = format!(
        "{ELL}#12=COMPOSITE_CURVE_SEGMENT(.CONTINUOUS.,.T.,#10);\n#13=COMPOSITE_CURVE_SEGMENT(.DISCONTINUOUS.,.T.,#9);\n#14=COMPOSITE_CURVE('',(#12,#13),.F.);\n#15=GEOMETRIC_CURVE_SET('',(#14,#11));\n"
    );
    let (wires, failures) = read(&data, 15);
    assert_eq!(wires.iter().map(|w| w.item).collect::<Vec<_>>(), [11]);
    assert_eq!(failures.iter().map(|f| f.item).collect::<Vec<_>>(), [14]);
}

#[test]
fn hostile_curves_are_failures() {
    for (data, item) in [
        // A composite curve that is its own segment's parent.
        ("#1=COMPOSITE_CURVE_SEGMENT(.CONTINUOUS.,.T.,#2);\n#2=COMPOSITE_CURVE('',(#1),.F.);\n", 2),
        // A segment that is no segment, and one that is missing.
        ("#1=CARTESIAN_POINT('',(0.,0.,0.));\n#2=COMPOSITE_CURVE('',(#1),.F.);\n", 2),
        ("#2=COMPOSITE_CURVE('',(#9),.F.);\n", 2),
        ("#2=COMPOSITE_CURVE('',(),.F.);\n", 2),
        // A set with no list, and a trimmed curve of a missing basis.
        ("#2=GEOMETRIC_CURVE_SET('',$);\n", 2),
        ("#1=CARTESIAN_POINT('',(0.,0.,0.));\n#2=TRIMMED_CURVE('',#7,(#1),(#1),.T.,.CARTESIAN.);\n", 2),
        // A polyline of one point, and of a point with no number in it.
        ("#1=CARTESIAN_POINT('',(0.,0.,0.));\n#2=POLYLINE('',(#1));\n", 2),
        ("#1=CARTESIAN_POINT('',(0.,0.,1.E400));\n#3=CARTESIAN_POINT('',(1.,0.,0.));\n#2=POLYLINE('',(#1,#3));\n", 2),
    ] {
        let (wires, failures) = read(data, item);
        assert!(wires.is_empty() && failures.len() == 1, "{data}: {wires:?} {failures:?}");
    }
    let (wires, failures) = read("#1=CARTESIAN_POINT('',(0.,0.,0.));\n", 5);
    assert!(wires.is_empty() && failures.len() == 1);
}

#[test]
fn only_curves_with_an_extent_are_wires_as_items() {
    let ex = parse(&format!(
        "{ELL}{}",
        "#20=B_SPLINE_CURVE_WITH_KNOTS('',1,(#1,#2),.UNSPECIFIED.,.F.,.F.,(2,2),(0.,1.),.UNSPECIFIED.);\n#21=POLYLINE('',(#1,#2));\n"
    ));
    let is = |id: u64| is_bounded_curve(ex.get(id).unwrap());
    assert!(is(10) && is(20) && is(21));
    assert!(!is(8) && !is(1));
    assert!(is_curve_set("GEOMETRIC_CURVE_SET") && is_curve_set("GEOMETRIC_SET") && !is_curve_set("MANIFOLD_SOLID_BREP"));
}
