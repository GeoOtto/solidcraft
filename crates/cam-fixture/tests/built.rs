//! Fixtures built from fixtures: saved from a setup, picked again, and stood inside one another.
#![allow(clippy::unwrap_used, clippy::panic)]

use solidcraft_cam_fixture::built::{BuiltFixture, FORMAT, Piece, PieceOf, VERSION, check, expand, from_uses, read, write};
use solidcraft_cam_fixture::{Placement, place};
use solidcraft_cam_model::{
    FixtureConfig, FixtureDef, FixtureKind, FixtureLibrary, FixturePart, FixtureUse, Frame, JawSet, ModelRef, Mount, PartRole, QuarterTurn, Seat,
    Stock,
};

const X: [f64; 3] = [1.0, 0.0, 0.0];
const Z: [f64; 3] = [0.0, 0.0, 1.0];

fn at(origin: [f64; 3]) -> Frame {
    Frame { origin, x_axis: X, z_axis: Z }
}

fn fixture(id: &str, kind: FixtureKind, joints: &[[f64; 3]]) -> FixtureDef {
    FixtureDef {
        proshop: None,
        id: id.into(),
        name: id.to_uppercase(),
        kind,
        source: "hand-made".into(),
        model: ModelRef { path: format!("{id}.step"), sha256: "1".repeat(64) },
        parts: vec![FixturePart { name: "base".into(), bodies: vec!["Base".into()], role: PartRole::Base }],
        slide: None,
        jaw_sets: vec![],
        seat: None,
        mounts: vec![],
        stations: joints.iter().map(|o| at(*o)).collect(),
        min_grip: None,
        dovetail: None,
        configs: vec![],
        datums: vec![],
        nickname: None,
    }
}

fn config(jaws: Option<&str>, on: Option<Mount>) -> FixtureConfig {
    FixtureConfig { jaw_set: jaws.map(Into::into), on, ..serde_json::from_str("{}").unwrap() }
}

fn on(fixture: &str, station: u32) -> Option<Mount> {
    Some(Mount { fixture: fixture.into(), station, turn: QuarterTurn::R0, at: None })
}

/// A riser with three joint points, a vise with soft jaws, a clamp and a base plate with two joint
/// points.
fn library() -> FixtureLibrary {
    let mut vise = fixture("vise", FixtureKind::Vise, &[]);
    vise.seat = Some(serde_json::from_value::<Seat>(serde_json::json!({"frame": at([0.0, 0.0, 50.0]), "jaw_height": 40.0})).unwrap());
    vise.jaw_sets = vec![serde_json::from_value::<JawSet>(serde_json::json!({"name": "Soft", "fixed_bodies": [], "moving_bodies": []})).unwrap()];
    FixtureLibrary {
        name: "Shop".into(),
        fixtures: vec![
            fixture("riser", FixtureKind::Plate, &[[-96.0, 0.0, 100.0], [0.0, 0.0, 100.0], [96.0, 0.0, 100.0]]),
            vise,
            fixture("clamp", FixtureKind::Custom, &[]),
            fixture("base", FixtureKind::Plate, &[[-300.0, 0.0, 30.0], [300.0, 0.0, 30.0]]),
        ],
        default_fixture: None,
    }
}

fn used(id: &str, fixture: &str, config: FixtureConfig) -> FixtureUse {
    let def = library().fixtures.into_iter().find(|f| f.id == fixture).unwrap();
    let idle = def.seat.is_some();
    FixtureUse { id: id.into(), def, config, at: None, offset: None, idle, group: None, joined: None, joint: None, piece: None, jaws: None }
}

/// Two vises on a riser, the second with soft jaws, and a clamp standing loose on the table.
fn setup() -> Vec<FixtureUse> {
    let mut riser = used("riser", "riser", config(None, None));
    riser.at = Some(at([10.0, 20.0, -200.0]));
    let mut clamp = used("clamp", "clamp", config(None, None));
    clamp.at = Some(at([10.0, -80.0, -200.0]));
    vec![used("vise", "vise", config(None, on("riser", 1))), clamp, used("vise-2", "vise", config(Some("Soft"), on("riser", 3))), riser]
}

fn placed(w: &[FixtureUse]) -> Placement {
    place(w, &Stock::Box { min: [0.0, 0.0, -20.0], max: [50.0, 50.0, 0.0], tenon: None }, None).unwrap()
}

fn save(id: &str, ids: &[&str], w: &[FixtureUse], built: &[BuiltFixture]) -> BuiltFixture {
    from_uses((id, "Two vises", Some("https://shop/fx-42")), ids, w, &placed(w), built, &library()).unwrap()
}

fn origin(p: &Placement, id: &str) -> [f64; 3] {
    p.fixtures.iter().find(|f| f.id == id).unwrap_or_else(|| panic!("no {id}")).frame.origin
}

fn apart(p: &Placement, a: &str, b: &str) -> [f64; 3] {
    let (a, b) = (origin(p, a), origin(p, b));
    [b[0] - a[0], b[1] - a[1], b[2] - a[2]]
}

fn near(a: [f64; 3], b: [f64; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9)
}

const ALL: [&str; 4] = ["vise", "clamp", "vise-2", "riser"];

/// Puts a picked built fixture on the table.
fn on_table(mut uses: Vec<FixtureUse>) -> Vec<FixtureUse> {
    uses[0].at = Some(at([700.0, 0.0, -50.0]));
    uses
}

#[test]
fn a_stack_saved_from_a_setup_comes_back_as_it_stood() {
    let w = setup();
    let b = save("two-vises", &ALL, &w, &[]);
    assert_eq!(b.pieces[0].id, "riser", "the bottom piece is first: {:?}", b.pieces);
    assert_eq!(b.pieces.iter().filter(|p| p.of == PieceOf::Fixture("vise".into())).count(), 2);
    let b = read(write(&b).unwrap().as_bytes()).unwrap();
    let e = expand("two-vises", &[b], &library(), "fx").unwrap();
    assert!(e.notes.is_empty(), "{:?}", e.notes);
    let uses = on_table(e.uses);
    assert!(uses.iter().all(|u| u.group.as_ref().is_some_and(|g| g.id == "fx" && g.proshop.as_deref() == Some("https://shop/fx-42"))));
    let (then, now) = (placed(&w), placed(&uses));
    for (was, is) in [("vise", "fx/vise"), ("vise-2", "fx/vise-2"), ("clamp", "fx/clamp")] {
        assert!(near(apart(&then, "riser", was), apart(&now, "fx/riser", is)), "{was}: {:?}", apart(&now, "fx/riser", is));
    }
    assert_eq!(uses.iter().find(|u| u.id == "fx/vise-2").and_then(|u| u.config.jaw_set.as_deref()), Some("Soft"));
}

#[test]
fn a_built_fixture_stands_inside_another_and_changes_with_it() {
    let two = save("two-vises", &ALL, &setup(), &[]);
    // The base plate with the built fixture on both of its joint points.
    let mut w = vec![used("base", "base", config(None, None))];
    w[0].at = Some(at([0.0, 0.0, -300.0]));
    for (group, joint) in [("left", 1), ("right", 2)] {
        let mut uses = expand("two-vises", std::slice::from_ref(&two), &library(), group).unwrap().uses;
        uses[0].config.on = on("base", joint);
        w.extend(uses);
    }
    let ids: Vec<&str> = w.iter().map(FixtureUse::use_id).collect();
    let four = save("four-vises", &ids, &w, std::slice::from_ref(&two));
    assert_eq!(four.pieces.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["base", "two-vises", "two-vises-2"]);
    let e = expand("four-vises", &[four.clone(), two.clone()], &library(), "fx").unwrap();
    assert_eq!(e.uses.len(), 9);
    let (then, now) = (placed(&w), placed(&on_table(e.uses)));
    assert!(near(apart(&then, "base", "right/vise-2"), apart(&now, "fx/base", "fx/two-vises-2/vise-2")));

    // Other jaws on one vise: that one is no longer the saved fixture, so its pieces go in singly.
    let mut changed = w.clone();
    changed.iter_mut().find(|u| u.id == "right/vise").unwrap().config.jaw_set = Some("Soft".into());
    let b = save("mixed", &ids, &changed, std::slice::from_ref(&two));
    assert_eq!(b.pieces.iter().filter(|p| matches!(p.of, PieceOf::Built(_))).count(), 1);
    assert_eq!(expand("mixed", &[b, two], &library(), "fx").unwrap().uses.len(), 9);
}

#[test]
fn a_piece_the_library_lost_is_left_out_with_what_stands_on_it() {
    let two = save("two-vises", &ALL, &setup(), &[]);
    let mut lib = library();
    lib.fixtures.retain(|f| f.id != "clamp");
    let e = expand("two-vises", std::slice::from_ref(&two), &lib, "fx").unwrap();
    assert_eq!((e.uses.len(), e.notes.len()), (3, 1), "{:?}", e.notes);
    lib.fixtures.retain(|f| f.id != "riser");
    assert!(expand("two-vises", &[two], &lib, "fx").unwrap_err().contains("none of `two-vises`"));
}

#[test]
fn a_joint_point_is_known_by_its_place_and_one_that_is_gone_leaves_the_piece_where_it_was() {
    let w = setup();
    let two = save("two-vises", &ALL, &w, &[]);
    let then = placed(&w);
    let lands = |lib: &FixtureLibrary| {
        let e = expand("two-vises", std::slice::from_ref(&two), lib, "fx").unwrap();
        let now = placed(&on_table(e.uses));
        for (was, is) in [("vise", "fx/vise"), ("vise-2", "fx/vise-2")] {
            assert!(near(apart(&then, "riser", was), apart(&now, "fx/riser", is)), "{was}");
        }
        e.notes
    };
    // The second joint point, which nothing stands on, taken out: the third is now the second.
    let mut lib = library();
    lib.fixtures[0].stations.remove(1);
    assert_eq!(lands(&lib), Vec::<String>::new());
    // The one the second vise stands on, taken out too, or moved.
    lib.fixtures[0].stations.pop();
    let gone = lands(&lib);
    assert!(matches!(&gone[..], [n] if n.contains("fx/vise-2") && n.contains("no longer on")), "{gone:?}");
    let mut lib = library();
    lib.fixtures[0].stations[2].origin[0] += 4.0;
    assert_eq!(lands(&lib), gone);
}

#[test]
fn a_damaged_or_endless_recipe_is_refused_by_name() {
    let piece = |id: &str, of: PieceOf, on: Option<Mount>| Piece { id: id.into(), of, config: config(None, on), joint: None };
    let made = |id: &str, pieces| BuiltFixture {
        format: FORMAT.into(),
        version: VERSION,
        id: id.into(),
        name: id.into(),
        proshop: None,
        number: None,
        asked: None,
        pieces,
    };
    let ring = [made("a", vec![piece("p", PieceOf::Built("b".into()), None)]), made("b", vec![piece("p", PieceOf::Built("a".into()), None)])];
    assert!(expand("a", &ring, &library(), "fx").unwrap_err().contains("inside itself"));
    // Each one holds the next twice: it would come to thousands.
    let twice: Vec<BuiltFixture> = (0..8)
        .map(|k| {
            let of = if k == 7 { PieceOf::Fixture("base".into()) } else { PieceOf::Built(format!("k{}", k + 1)) };
            let m = Mount { at: Some(at([0.0; 3])), ..on("p", 1).unwrap() };
            made(&format!("k{k}"), vec![piece("p", of.clone(), None), piece("q", of, Some(m))])
        })
        .collect();
    assert!(expand("k0", &twice, &library(), "fx").unwrap_err().contains("more than"));
    let vise = || PieceOf::Fixture("vise".into());
    for (bad, why) in [
        (made("a", vec![]), "1 to"),
        (made("../a", vec![piece("p", vise(), None)]), "its id"),
        (made("a", vec![piece("p", vise(), on("p", 1))]), "bottom piece"),
        (made("a", vec![piece("p", vise(), None), piece("q", vise(), None)]), "stands on nothing"),
        (made("a", vec![piece("p", vise(), None), piece("p", vise(), on("p", 1))]), "two pieces"),
        (BuiltFixture { version: VERSION + 1, ..made("a", vec![piece("p", vise(), None)]) }, "newer"),
        (BuiltFixture { proshop: Some("http://x".into()), ..made("a", vec![piece("p", vise(), None)]) }, "https"),
    ] {
        assert!(check(&bad).unwrap_err().contains(why), "{why}: {:?}", check(&bad));
    }
    assert!(read(b"[1, 2").is_err());
}

#[test]
fn pieces_the_library_lacks_count_too_so_a_nested_recipe_ends() {
    let piece = |id: &str, of: PieceOf, on: Option<Mount>| Piece { id: id.into(), of, config: config(None, on), joint: None };
    // Each holds the next five times, and the last holds a fixture the library does not have.
    let nested: Vec<BuiltFixture> = (0..8)
        .map(|k| {
            let of = || if k == 7 { PieceOf::Fixture("gone".into()) } else { PieceOf::Built(format!("k{}", k + 1)) };
            let pieces =
                (0..5).map(|n| piece(&format!("p{n}"), of(), (n > 0).then(|| Mount { at: Some(at([0.0; 3])), ..on("p0", 1).unwrap() }))).collect();
            BuiltFixture {
                format: FORMAT.into(),
                version: VERSION,
                id: format!("k{k}"),
                name: "K".into(),
                proshop: None,
                number: None,
                asked: None,
                pieces,
            }
        })
        .collect();
    assert!(expand("k0", &nested, &library(), "fx").unwrap_err().contains("more than"));
}

#[test]
fn long_shop_names_still_give_uses_a_setup_can_name() {
    let long = "two-kurt-dx6-vises-side-by-side-on-the-4816-riser";
    let mut lib = library();
    let mut w = setup();
    for f in lib.fixtures.iter_mut().chain(w.iter_mut().map(|u| &mut u.def)) {
        f.id = format!("{}-with-a-long-name-from-the-shop-library", f.id);
    }
    let b = from_uses((long, "Two vises", None), &ALL, &w, &placed(&w), &[], &lib).unwrap();
    let inside = expand(long, std::slice::from_ref(&b), &lib, "fx-2").unwrap();
    assert!(inside.notes.is_empty() && inside.uses.len() == 4);
    assert!(inside.uses.iter().all(|u| u.id.len() <= 64), "{:?}", inside.uses.iter().map(|u| &u.id).collect::<Vec<_>>());
    // One recipe that would go over is refused in words, never handed to a setup that refuses it.
    let deep = |id: &str, of: PieceOf| BuiltFixture {
        id: id.into(),
        pieces: vec![Piece { id: "p".repeat(40), of, config: config(None, None), joint: None }],
        ..b.clone()
    };
    let set = [deep("a", PieceOf::Built("b".into())), deep("b", PieceOf::Built(long.into())), b.clone()];
    assert!(expand("a", &set, &lib, "fx").unwrap_err().contains("too deep"));
}
