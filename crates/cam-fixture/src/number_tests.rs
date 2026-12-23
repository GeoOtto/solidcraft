use super::*;
use crate::answers;

const FIRST: &str = "2026-12-23T10:00:00Z";
const LATER: &str = "2026-12-23T11:30:00Z";
const LINK: &str = "https://shop.example/fixtures/FX77";

fn stack() -> BuiltFixture {
    let piece = |id: &str, of: PieceOf, on: Option<&str>| {
        let on = on.map(|f| serde_json::json!({"fixture": f, "station": 0}));
        built::Piece { id: id.into(), of, config: serde_json::from_value(serde_json::json!({"on": on})).unwrap(), joint: None }
    };
    BuiltFixture {
        format: built::FORMAT.into(),
        version: built::VERSION,
        id: "two-vises".into(),
        name: "Two vises".into(),
        proshop: None,
        number: None,
        asked: None,
        pieces: vec![
            piece("riser", PieceOf::Fixture("riser".into()), None),
            piece("a", PieceOf::Fixture("vise".into()), Some("riser")),
            piece("b", PieceOf::Fixture("vise".into()), Some("riser")),
        ],
    }
}

fn answered(record: &str, number: Option<&str>, at: &str) -> Answer {
    Answer {
        format: answers::FORMAT.into(),
        version: answers::VERSION,
        fixture: "two-vises".into(),
        record: record.into(),
        fixture_number: number.map(Into::into),
        proshop: number.map(|_| LINK.into()),
        problem: number.is_none().then(|| "ProShop has no such fixture".into()),
        answered: at.into(),
    }
}

#[test]
fn a_save_that_asks_leaves_one_record_and_saving_again_asks_with_the_same_mark() {
    let library = FixtureLibrary::default();
    let make = |b: &BuiltFixture, wanted: Option<&Wanted>, now: &str| record(b, wanted, &[], &library, "0".repeat(64), false, now);
    let mut first = stack();
    carry(&mut first, None, None, FIRST).unwrap();
    assert_eq!(make(&first, None, FIRST), None);
    carry(&mut first, None, Some(&Wanted::New), FIRST).unwrap();
    let one = make(&first, Some(&Wanted::New), FIRST).unwrap();
    assert_eq!(one.problem(), None);
    assert!(one.built && one.model == "built/two-vises.json");
    assert_eq!(one.pieces.iter().map(|p| (p.fixture.as_str(), p.count)).collect::<Vec<_>>(), [("riser", 1), ("vise", 2)]);
    // Changed before ProShop answered: it still asks, for the same record.
    let mut again = stack();
    carry(&mut again, Some(&first), None, LATER).unwrap();
    let two = make(&again, None, LATER).unwrap();
    assert_eq!((two.number, two.saved.as_str()), (one.number, LATER));
    // Answered: the number stays with it, and nothing more is asked.
    (again.proshop, again.number) = (Some(LINK.into()), Some("FX77".into()));
    let mut third = stack();
    carry(&mut third, Some(&again), None, LATER).unwrap();
    assert_eq!((third.number.as_deref(), make(&third, None, LATER)), (Some("FX77"), None));
    assert!(carry(&mut third, Some(&again), Some(&Wanted::New), LATER).is_err());
    assert_eq!(built::read(built::write(&third).unwrap().as_bytes()), Ok(third));
}

#[test]
fn only_an_answer_to_its_own_saves_is_taken() {
    let mut b = stack();
    let old = answered("2026-12-20T080000Z two-vises.json", Some("FX12"), LATER);
    assert_eq!(answer(&b, std::slice::from_ref(&old)), None);
    b.asked = Some(FIRST.into());
    assert_eq!(answer(&b, std::slice::from_ref(&old)), None);
    let own = answered("2026-12-23T100000Z two-vises.json", Some("FX77"), FIRST);
    let refused = answered("2026-12-23T113000Z two-vises.json", None, LATER);
    let all = [old, refused.clone(), own.clone()];
    assert_eq!(answer(&b, &all), Some(&own));
    assert_eq!(answer(&b, &all[..2]), Some(&refused));
}
