//! What a probing saves when it measures on the part, the stock or a fixture.

use solidcraft_engine::doc::manufacture::model::ProbeKind;

use super::*;

fn stock(side: &str) -> ZeroPick {
    ZeroPick::Stock { geometry: ZeroGeometry::Face { name: side.into() } }
}

fn probe(json: serde_json::Value) -> Probe {
    serde_json::from_value(json).unwrap()
}

#[test]
fn only_what_is_measured_is_saved_and_the_rest_comes_back() {
    let walls = || vec!["Part::wall".to_string()];
    let mut p = ProbePicks::default();
    assert_eq!(p.saved(walls()), (walls(), vec![]));
    assert!(p.needs(false).is_none() && p.needs(true).is_some());
    // The stock: all of it until a side is picked; the part's wall is left out either way.
    p.choose(STOCK);
    assert!(p.whole_stock() && p.needs(false).is_some(), "one side of it is a pick");
    assert_eq!(p.saved(walls()), (vec![], vec![]));
    p.toggle(stock("+x"));
    assert!(!p.whole_stock() && p.needs(true).is_none());
    assert_eq!(p.saved(walls()), (vec![], vec![stock("+x")]));
    // Clicked again it goes, and back on the part its wall is as it was.
    p.toggle(stock("-y"));
    p.toggle(stock("+x"));
    assert_eq!(p.saved(vec![]).1, vec![stock("-y")]);
    p.choose(PART);
    assert_eq!(p.saved(walls()), (walls(), vec![]));
    // A stock side is not measured with the fixture, and is there again on the stock.
    p.choose(FIXTURE);
    assert_eq!(p.saved(walls()), (vec![], vec![]));
    p.choose(STOCK);
    assert_eq!(p.saved(walls()), (vec![], vec![stock("-y")]));
    p.choose(FIXTURE);
    assert!(!p.whole_stock() && p.needs(false).is_some(), "a fixture has nothing to measure unpicked");
}

#[test]
fn a_saved_probing_opens_on_what_it_measures() {
    let base = |more: serde_json::Value| {
        let mut v = serde_json::json!({"probe": "surface_x", "target": []});
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        ProbePicks::read(&probe(v))
    };
    assert!(base(serde_json::json!({"target": ["Part::wall"]})).on_part());
    assert_eq!(base(serde_json::json!({"picks": [stock("+x")]})).on, STOCK);
    let jaw = serde_json::json!({"on": "fixture", "fixture": "vise", "body": "Jaw", "geometry": {"kind": "face", "name": "Jaw:face:1"}});
    assert_eq!(base(serde_json::json!({"picks": [jaw]})).on, FIXTURE);
    // Saved before the stock could be clicked: its side is the one the part's wall faces, kept so.
    let old = base(serde_json::json!({"target": ["Part::wall"], "from_stock": true}));
    assert!(old.on == STOCK && old.whole_stock() && old.needs(false).is_none());
    assert_eq!(old.saved(vec!["Part::wall".into()]), (vec!["Part::wall".to_string()], vec![]));
    assert!(ProbeKind::SurfaceZ.found_on_stock());
}
