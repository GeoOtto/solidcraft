//! The order of the setup form's sections, and the preference that changes it.

use super::SetupPart::{Fixture, Orientation, Origin, Stock};
use super::*;

#[test]
fn the_fixture_comes_before_zero_until_a_person_moves_it() {
    assert_eq!(order(&[]), [Stock, Orientation, Fixture, Origin]);
    let moved = earlier(order(&[]), 3);
    assert_eq!(order(&moved), [Stock, Orientation, Origin, Fixture], "the order before this one is still there to pick");
    // Moved back, nothing is saved: a later version's usual order is followed again.
    assert!(earlier(order(&moved), 3).is_empty());
    assert_eq!(order(&earlier(order(&moved), 0)), order(&moved));
}

/// An order of a person's own is saved whole, so a new usual order leaves it as it was.
#[test]
fn an_order_saved_before_the_usual_one_changed_stays() {
    for saved in [["fixture", "stock", "orientation", "origin"], ["stock", "origin", "orientation", "fixture"]] {
        let names = saved.map(String::from);
        assert_eq!(order(&names).iter().map(|p| p.key()).collect::<Vec<_>>(), saved);
    }
}

#[test]
fn a_saved_order_with_names_missing_twice_or_unknown_still_shows_every_section() {
    let saved = ["fixture", "nonsense", "fixture", "stock"].map(String::from);
    assert_eq!(order(&saved), [Fixture, Stock, Orientation, Origin]);
}
