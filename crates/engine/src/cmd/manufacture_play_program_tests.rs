use solidcraft_doc::manufacture::model::{Move, MoveKind, MoveRole};

use super::{SectionOf, matched, section_operations};

/// What each section is of, as one word: an operation's id, `?` for one of several, `-` for none.
fn told(programs: &[&[&str]], posted: &[(&str, &str)], one_run: bool) -> Vec<String> {
    let programs: Vec<Vec<(usize, String)>> =
        programs.iter().map(|p| p.iter().enumerate().map(|(i, n)| (i + 1, (*n).to_string())).collect()).collect();
    let posted: Vec<(&str, String)> = posted.iter().map(|(id, n)| (*id, (*n).to_string())).collect();
    let word = |of: &SectionOf| match of {
        SectionOf::Operation(id) => id.clone(),
        SectionOf::OneOf(_) => "?".into(),
        SectionOf::Unknown => "-".into(),
    };
    section_operations(&programs, &posted, one_run).iter().map(|p| p.iter().map(|(_, of)| word(of)).collect::<Vec<_>>().join(" ")).collect()
}

/// A toolpath is never tied to another one's lines (Verify Vera on #869): those of one name go by
/// their order only where none is missing and the order is known.
#[test]
fn toolpaths_of_one_name_are_told_apart_only_where_their_order_is_certain() {
    let two = [("a", "POCKET"), ("b", "POCKET")];
    assert_eq!(told(&[&["POCKET", "FACE", "POCKET"]], &[two[0], ("f", "FACE"), two[1]], true), ["a f b"]);
    // The first has no moves, so only the second's section carries the name.
    assert_eq!(told(&[&["POCKET - NO MOVES", "POCKET"]], &two, true), ["- ?"]);
    // The first was refused by the post: it is not among those posted, and the name is the second's.
    assert_eq!(told(&[&["POCKET"]], &two[1..], true), ["b"]);
    // Three of one name in two vises, by tool, back and forth: A0 A1 B1 B0 C0 C1.
    let three = [("a", "POCKET"), ("b", "POCKET"), ("c", "POCKET")];
    assert_eq!(told(&[&["POCKET"; 6]], &three, false), ["? ? ? ? ? ?"]);
    // As many sections as toolpaths, but in two vises one may be cut twice and another left out.
    assert_eq!(told(&[&["POCKET"; 3]], &three, false), ["? ? ?"]);
    // In two programs.
    assert_eq!(told(&[&["POCKET"], &["POCKET"]], &two, true), ["?", "?"]);
    // A name used once is that toolpath's in every vise.
    assert_eq!(told(&[&["FACE", "FACE", "DRILL"]], &[("f", "FACE")], false), ["f f -"]);
    // One named like another in a vise.
    let vise = [("f", "FACE"), ("g", "FACE - G55")];
    assert_eq!(told(&[&["FACE", "FACE - G55"]], &vise, false), ["? ?"]);
    assert_eq!(told(&[&["FACE", "FACE - G55"]], &vise, true), ["f g"]);
}

/// A toolpath's move is found at the program's move that ends there, and one the post left out
/// never carries the ones after it to a later pass over the same place.
#[test]
fn a_move_the_program_left_out_does_not_carry_the_next_ones_to_a_later_pass() {
    let path = |xs: &[f64]| -> Vec<Move> {
        xs.iter().map(|x| Move { role: MoveRole::Auto, kind: MoveKind::Linear, to: [*x, 0.0, 0.0], axis: [0.0, 0.0, 1.0], feed: 100.0 }).collect()
    };
    let own = path(&[0.0, 10.0, 10.02, 20.0, 30.0]);
    assert_eq!(matched(&own, &own), [0, 1, 2, 3, 4]);
    // 10.02 is left out here, and comes again on the way back.
    assert_eq!(matched(&own, &path(&[0.0, 10.0, 20.0, 30.0, 20.0, 10.02, 0.0])), [0, 1, 1, 2, 3]);
    // Back and forth over the same two places.
    let zig = path(&[0.0, 9.0, 0.0, 9.0, 0.0]);
    assert_eq!(matched(&zig, &zig), [0, 1, 2, 3, 4]);
    // A cycle runs in strokes: its end is found past them.
    assert_eq!(matched(&path(&[0.0, 5.0, 8.0]), &path(&[0.0, 1.0, 0.5, 2.0, 1.5, 5.0, 8.0])), [0, 5, 6]);
}
