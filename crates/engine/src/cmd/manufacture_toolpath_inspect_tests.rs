//! Inspecting picked moves: the pass they belong to and their exact distance to the part.

use solidcraft_derive::json;
use solidcraft_doc::manufacture::model::MoveKind;

use super::super::manufacture_toolpath_edit::tests::{generate, moves_of, pocket, run};

#[test]
fn a_picked_move_names_its_pass_and_its_distance_to_the_part() {
    let (mut s, op) = pocket();
    generate(&mut s, &op);
    let moves = moves_of(&mut s, &op);
    // A cut along the first level (17.5) inside the 40 x 20 pocket: the floor at 15 is 2.5 below,
    // and the walls are at least the tool radius (5) away.
    let i = (1..moves.len())
        .find(|&i| {
            matches!(moves[i].kind, MoveKind::Linear) && moves[i].to[2] == 17.5 && moves[i - 1].to[2] == 17.5 && moves[i - 1].to != moves[i].to
        })
        .expect("a level cut at 17.5");
    let r = run(&mut s, "cam.toolpath.inspect", json!({"operation": op, "move": i}));
    assert_eq!(r["kind"], "feed");
    assert_eq!(r["feed"], json!(1000.0));
    assert_eq!(r["tool"], "T1");
    assert_eq!(r["tool_diameter"], json!(10.0));
    let d = r["part"]["distance"].as_f64().unwrap();
    assert!((d - 2.5).abs() < 1e-6, "{r}");
    assert_eq!(r["part"]["body"], "Part");
    let [a, b] = [r["pass_moves"][0].as_u64().unwrap() as usize, r["pass_moves"][1].as_u64().unwrap() as usize];
    assert!(a <= i && i < b, "{r}");
    assert_eq!(r["moves"], json!(moves.len()));
    // On the floor the tool touches the part.
    let j = (1..moves.len()).find(|&j| matches!(moves[j].kind, MoveKind::Linear) && moves[j].to[2] == 15.0 && moves[j - 1].to[2] == 15.0).unwrap();
    let floor = run(&mut s, "cam.toolpath.inspect", json!({"operation": op, "move": j}));
    assert!(floor["part"]["distance"].as_f64().unwrap().abs() < 1e-6, "{floor}");
    // A rapid is in no pass.
    let k = moves.iter().position(|m| matches!(m.kind, MoveKind::Rapid)).unwrap();
    let rapid = run(&mut s, "cam.toolpath.inspect", json!({"operation": op, "move": k}));
    assert_eq!((rapid["kind"].clone(), rapid["pass"].clone(), rapid["feed"].clone()), (json!("rapid"), json!(null), json!(0.0)));
    assert!(s.execute("cam.toolpath.inspect", &json!({"operation": op, "move": moves.len()})).is_err());
}
