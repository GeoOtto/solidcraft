//! The order of the setup form's sections, and the preference that changes it.

use super::SetupPart::{Fixture, Orientation, Origin, Stock};
use super::*;

#[test]
fn the_fixture_comes_last_until_a_person_moves_it() {
    assert_eq!(order(&[]), [Stock, Orientation, Origin, Fixture]);
    let moved = earlier(order(&[]), 3);
    assert_eq!(order(&moved), [Stock, Orientation, Fixture, Origin]);
    // Moved back, nothing is saved: a later version's usual order is followed again.
    assert!(earlier(order(&moved), 3).is_empty());
    assert_eq!(order(&earlier(order(&moved), 0)), order(&moved));
}

#[test]
fn a_saved_order_with_names_missing_twice_or_unknown_still_shows_every_section() {
    let saved = ["fixture", "nonsense", "fixture", "stock"].map(String::from);
    assert_eq!(order(&saved), [Fixture, Stock, Orientation, Origin]);
}
