use super::*;

const IN: f64 = 25.4;

fn inches() -> Document {
    Document { units: "in".into(), ..Document::default() }
}

fn said(kind: ToolKind, inches_across: f64, description: &str) -> String {
    let doc = inches();
    let mm = inches_across * IN;
    both(&doc, &read(&doc, kind, mm, description), mm)
}

/// A library kept in inches holds a 5 mm drill as .1969: it is a 5 mm drill all the same.
#[test]
fn a_metric_tool_kept_in_inches_reads_in_its_own_size_first() {
    let drill = ToolKind::Drill;
    assert_eq!(said(drill, 0.1969, "DR 5mm (M6 tap)"), "5mm [.1969]");
    assert_eq!(said(drill, 0.4016, "10.2 MM JOBBER"), "10.2mm [.4016]");
    assert_eq!(said(drill, 5.0 / IN, ""), "5mm [.1969]", "a whole tenth of a millimetre needs no words");
    assert_eq!(said(ToolKind::Tap, 0.2362, "TAP M6X1.0"), "6mm [.2362]");
    assert_eq!(said(ToolKind::FlatEndMill, 0.4724, "EM 12mm 4FL"), "12mm [.4724]");
}

#[test]
fn an_inch_drill_reads_with_its_fraction_letter_or_number() {
    let drill = ToolKind::Drill;
    assert_eq!(said(drill, 0.201, "#7 DRILL"), "#7 .201 [5.11]");
    assert_eq!(said(drill, 0.257, "DR F"), "F .257 [6.53]");
    assert_eq!(said(drill, 0.4219, "27/64 JOBBER"), "27/64 .4219 [10.72]");
    assert_eq!(said(drill, 1.0625, "1-1/16 INSERT DRILL"), "1-1/16 1.0625 [26.99]");
    assert_eq!(said(drill, 0.5, ""), ".5 [12.7]");
    assert_eq!(said(ToolKind::FlatEndMill, 0.75, "3/4 EM"), ".75 [19.05]");
}

/// What a description says of another size is not the tool's: the hole it is for, a wrong note.
#[test]
fn a_size_that_is_not_the_tools_is_not_believed() {
    let drill = ToolKind::Drill;
    assert_eq!(said(drill, 0.201, "DR (1/4-20, 5mm)"), ".201 [5.11]");
    assert_eq!(said(drill, 0.25, "5mm drill"), ".25 [6.35]");
    assert_eq!(said(drill, 0.25, "#0 #61 1/0 M 5/ mm"), ".25 [6.35]");
    assert_eq!(said(drill, 0.5, "\u{e9}\u{b5}mm 9e9mm \u{3a9}"), ".5 [12.7]");
}

#[test]
fn a_metric_design_marks_neither_size_with_a_unit() {
    let doc = Document { units: "mm".into(), ..Document::default() };
    let five = read(&doc, ToolKind::Drill, 5.0, "");
    assert_eq!(both(&doc, &five, 5.0), "5 [.1969]");
}

/// The gauge tables fall from size to size, and their ends are the known ones.
#[test]
fn the_gauge_sizes_are_in_order() {
    assert!(NUMBERS.windows(2).all(|w| w[0] > w[1]) && LETTERS.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(named_size("#60").map(|(_, mm)| (mm / IN * 1e4).round()), Some(400.0));
    assert_eq!(named_size("Z").map(|(_, mm)| (mm / IN * 1e3).round()), Some(413.0));
    assert_eq!(named_size("#0"), None);
}
