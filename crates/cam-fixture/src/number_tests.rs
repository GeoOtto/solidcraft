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
    let make = |b: &BuiltFixture, now: &str| record(b, &[], &library, "0".repeat(64), false, now);
    let mut first = stack();
    carry(&mut first, None, None, FIRST).unwrap();
    assert_eq!(make(&first, FIRST), None);
    carry(&mut first, None, Some(&Wanted::New), FIRST).unwrap();
    let one = make(&first, FIRST).unwrap();
    assert_eq!(one.problem(), None);
    assert!(one.built && one.model == "built/two-vises.json");
    assert_eq!(one.pieces.iter().map(|p| (p.fixture.as_str(), p.count)).collect::<Vec<_>>(), [("riser", 1), ("vise", 2)]);
    // Changed before ProShop answered: it still asks, for the same record.
    let mut again = stack();
    carry(&mut again, Some(&first), None, LATER).unwrap();
    let two = make(&again, LATER).unwrap();
    assert_eq!((two.number, two.saved.as_str()), (one.number, LATER));
    // Answered: the number stays with it, and nothing more is asked.
    assert!(take(&mut again, &answered("r.json", Some("FX77"), LATER)));
    let mut third = stack();
    carry(&mut third, Some(&again), None, LATER).unwrap();
    assert_eq!((third.number.as_deref(), make(&third, LATER)), (Some("FX77"), None));
    assert!(carry(&mut third, Some(&again), Some(&Wanted::New), LATER).is_err());
    assert_eq!(built::read(built::write(&third).unwrap().as_bytes()), Ok(third));
}

#[test]
fn only_an_answer_to_its_own_saves_is_taken() {
    let mut b = stack();
    let old = answered("2026-12-20T080000Z two-vises.json", Some("FX12"), LATER);
    assert_eq!(answer(&b, std::slice::from_ref(&old)), None);
    b.asked = Some(Asked { existing: None, first: FIRST.into(), since: FIRST.into(), last: FIRST.into() });
    assert_eq!(answer(&b, std::slice::from_ref(&old)), None);
    let own = answered("2026-12-23T100000Z two-vises.json", Some("FX77"), FIRST);
    let refused = answered("2026-12-23T113000Z two-vises.json", None, LATER);
    let all = [old, refused.clone(), own.clone()];
    assert_eq!(answer(&b, &all), Some(&own));
    assert_eq!(answer(&b, &all[..2]), Some(&refused));
}

#[test]
fn what_was_asked_is_repeated_and_only_the_answer_to_it_is_taken() {
    let library = FixtureLibrary::default();
    let ask = |b: &BuiltFixture| record(b, &[], &library, "0".repeat(64), false, LATER).map(|r| r.number.unwrap());
    let saved = |old: &BuiltFixture, wanted: Option<Wanted>, now: &str| {
        let mut b = stack();
        carry(&mut b, Some(old), wanted.as_ref(), now).unwrap();
        b
    };
    let existing = |n: &str| Some(Wanted::Existing(format!(" {n} ")));
    let fx12 = NumberAsk::Existing { fixture_number: "FX12".into() };
    // A number ProShop has, asked for and saved again before the answer: never a new record.
    let one = saved(&stack(), existing("FX12"), FIRST);
    assert_eq!(ask(&saved(&one, None, LATER)), Some(fx12.clone()));
    // A new record asked for first keeps its mark, whatever is asked between.
    let new = saved(&stack(), Some(Wanted::New), FIRST);
    let other = saved(&new, existing("FX12"), "2026-12-23T11:00:00Z");
    assert_eq!((ask(&other), ask(&saved(&other, Some(Wanted::New), LATER))), (Some(fx12.clone()), ask(&new)));
    // The late answer to the new record is not the one to FX12.
    let late = answered("2026-12-23T100000Z two-vises.json", Some("FX77"), LATER);
    let own = answered("2026-12-23T110000Z two-vises.json", Some("FX12"), LATER);
    assert_eq!(answer(&other, &[late.clone()]), None);
    assert_eq!(answer(&other, &[late, own.clone()]), Some(&own));
    // Saved again after a problem: that problem is not the answer to this save, so it waits again,
    // and a number given to the save before is still taken.
    let refused = answered("2026-12-23T110000Z two-vises.json", None, LATER);
    assert_eq!(answer(&other, std::slice::from_ref(&refused)), Some(&refused));
    let resaved = saved(&other, None, LATER);
    assert_eq!((answer(&resaved, &[refused]), answer(&resaved, std::slice::from_ref(&own))), (None, Some(&own)));
    // One linked already can ask for another record; it keeps its number until the answer.
    let mut linked = one;
    assert!(take(&mut linked, &answered("r.json", Some("FX12"), LATER)) && linked.asked.is_none());
    let again = saved(&linked, existing("FX30"), LATER);
    assert_eq!((again.number.as_deref(), ask(&again)), (Some("FX12"), Some(NumberAsk::Existing { fixture_number: "FX30".into() })));
    assert_eq!(built::read(built::write(&again).unwrap().as_bytes()), Ok(again));
    // A link typed with the save settles it.
    let mut typed = BuiltFixture { proshop: Some(LINK.into()), ..stack() };
    carry(&mut typed, Some(&other), None, LATER).unwrap();
    assert_eq!((typed.proshop.as_deref(), typed.asked), (Some(LINK), None));
}
