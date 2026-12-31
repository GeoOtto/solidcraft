use super::*;

#[test]
fn a_unit_comes_off_only_a_number_that_is_multiplied() {
    let bare = |text: &str| bare_factors(text, "in");
    for (typed, read) in [
        ("flute_length*0.9 in", "flute_length*0.9"),
        ("flute length * .9in", "flute length * .9"),
        ("0.9 in * flute_length", "0.9 * flute_length"),
        ("(diameter + .1 in)*2\"", "(diameter + .1 in)*2"),
        ("2 in*(diameter - .1)", "2*(diameter - .1)"),
        ("stick-out*0.9 in - .05 in", "stick-out*0.9 - .05 in"),
        ("diameter*0.5 in + 0.1 in*diameter", "diameter*0.5 + 0.1*diameter"),
        ("(diameter*0.5 in) + 0.1 in*(diameter + 1)", "(diameter*0.5) + 0.1*(diameter + 1)"),
    ] {
        assert_eq!(bare(typed).as_deref(), Some(read), "{typed}");
    }
    for typed in [
        "",
        "0.5 in",
        "flute_length*0.9",
        "flute_length - 0.05 in",
        "flute_length*0.9 mm",
        "2 in * 3 in",
        "2 in*3",
        "0.5 in*diameter*0.5 in",
        "diameter*0.5 in*(diameter + 1)*0.5 in",
        "(diameter*0.5 in + 1)*0.5 in",
        "diameter*2 in^2",
        "* in",
        "é*2 é",
    ] {
        assert_eq!(bare(typed), None, "{typed}");
    }
}

#[test]
fn a_refusal_is_in_shop_words() {
    let doc = Document::default();
    crate::length_input::with_unit("in", || {
        for typed in [
            "1 in * 2 in",
            "",
            "2 +",
            "banana * 2",
            "1/0",
            "30 deg",
            "2 in + 3 deg",
            "sqrt(-1)",
            "foo(2)",
            "((",
            "1 in * 2 in * 3 in",
            "diameter*0.5 in*0.5 in",
            "0.5 in*diameter*0.5 in",
        ] {
            let said = crate::length_input::eval(&doc, typed, Kind::Length).unwrap_err().to_string();
            for word in ["xpression", "1D", "arameter", "unit-less", "`"] {
                assert!(!said.contains(word), "{typed}: {said}");
            }
        }
        let said = crate::length_input::eval(&doc, "1 in * 2 in", Kind::Length).unwrap_err().to_string();
        assert!(said.contains("1.25*0.5"), "{said}");
    });
    // Outside the Manufacture forms nothing changes.
    let said = crate::length_input::eval(&doc, "1 in * 2 in", Kind::Length).unwrap_err().to_string();
    assert!(said.starts_with("expression: "), "{said}");
}
