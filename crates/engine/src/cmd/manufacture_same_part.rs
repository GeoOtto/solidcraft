//! Whether two bodies are the same part, for what is kept of a toolpath, its check and its stock.
//!
//! A design saved by another version is built again beside the window, and taking that in, like
//! placing a component again, gives a new body with the same geometry. Going by the shared record
//! alone ([`Body::same_shape`]) threw away every toolpath then, and those being made as they were
//! done (George, 2026-12-25). So two records are compared, once for a pair of bodies.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::Value;
use solidcraft_doc::manufacture::model::{Operation, OperationKind, Setup, Strategy};
use solidcraft_doc::naming::{edge_names, face_names, vertex_names};
use solidcraft_doc::{ModelBody, ModelState};
use solidcraft_kernel::{Body, WeakBodyIdentity};

/// Two bodies compared, and whether they hold the same geometry.
struct Compared {
    a: WeakBodyIdentity,
    b: WeakBodyIdentity,
    same: bool,
}

/// How many pairs are remembered; the oldest go first.
const MAX_COMPARED: usize = 256;

static COMPARED: Mutex<Vec<Compared>> = Mutex::new(Vec::new());

/// Whether `a` and `b` have the same geometry, face for face, whatever their color. Asked on every
/// repaint while the bodies are others than those kept: their records are read the first time only.
pub(super) fn same_part(a: &Body, b: &Body) -> bool {
    if a.same_shape(b) {
        return true;
    }
    // A mesh body's record says nothing of its triangles.
    if a.is_mesh() || b.is_mesh() {
        return false;
    }
    let compared = || COMPARED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(c) = compared().iter().find(|c| c.a.matches(a) && c.b.matches(b)) {
        return c.same;
    }
    let same = a.same_content(b);
    let mut compared = compared();
    compared.retain(|c| c.a.is_alive() && c.b.is_alive());
    if compared.len() >= MAX_COMPARED {
        compared.remove(0);
    }
    compared.push(Compared { a: a.weak_identity(), b: b.weak_identity(), same });
    same
}

/// Which face, edge and corner of a body carry one name, by their numbers there: a corner where a
/// round edge closes has the edge's own name.
type Carry = [Option<usize>; 3];

/// Which faces, edges and corners the picks of a toolpath, and of the toolpaths and setups it
/// reads, named when it was made. Names follow the design's features, so the same metal made
/// another way can have them elsewhere, and making the toolpath again would then cut there.
#[derive(Default)]
pub(super) struct Picks {
    /// Every text the operations and setups hold, whatever it is: a pick is "<body>::<name>" in
    /// one text (a geometry reference), or the name alone beside its body's (a zero's or a
    /// probe's pick, which on the stock has no body beside it).
    texts: Vec<String>,
    on: Vec<On>,
    /// Bodies the setups, or an operation's own model or boundary, named that weren't in the design: one of them
    /// back changes what the toolpath is made from, or keeps out of.
    gone: Vec<String>,
}

/// What [`Picks::texts`] named on one body.
struct On {
    body: String,
    /// The body's face names then. The same names on the same part put every edge's and corner's
    /// name where it was too, for those are made from them.
    faces: Arc<Vec<String>>,
    /// For each of the texts, in their order.
    named: Vec<Carry>,
}

/// The first face, edge and corner of a body with each name.
struct Names {
    lists: [HashMap<String, usize>; 3],
}

impl Names {
    fn of(b: &ModelBody) -> Names {
        let first = |names: &[String]| {
            let mut at = HashMap::with_capacity(names.len());
            for (i, n) in names.iter().enumerate() {
                at.entry(n.clone()).or_insert(i);
            }
            at
        };
        Names { lists: [first(&face_names(b)), first(&edge_names(b)), first(&vertex_names(b))] }
    }

    fn carry(&self, name: &str) -> Carry {
        std::array::from_fn(|k| self.lists.get(k).and_then(|l| l.get(name)).copied())
    }
}

/// The name `text` gives on body `body`, and whether it is surely meant for that body; `None` when
/// it is meant for another.
fn name_on<'a>(text: &'a str, body: &str) -> Option<(&'a str, bool)> {
    match text.rsplit_once("::") {
        Some((of, name)) => (of == body).then_some((name, true)),
        None => Some((text, false)),
    }
}

/// Every text in `v`, whatever it is.
fn texts(v: Value, out: &mut BTreeSet<String>) {
    match v {
        Value::String(t) => {
            out.insert(t);
        }
        Value::Array(items) => items.into_iter().for_each(|v| texts(v, out)),
        Value::Object(fields) => fields.into_iter().for_each(|(_, v)| texts(v, out)),
        _ => {}
    }
}

/// The names of a body `text` can hold: itself, or what it has a pick on.
fn can_be_a_body(text: &str) -> impl Iterator<Item = &str> {
    [Some(text), text.rsplit_once("::").map(|(of, _)| of)].into_iter().flatten()
}

/// Every text of `setups` and their toolpaths that can be the name of a body they name themselves: the
/// part, a fixture body, the stock, a zero's pick, a toolpath's geometry, model or boundary. Not the
/// library fixtures' own.
pub(super) fn named_in(setups: &[Setup]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for su in setups {
        let bare = Setup { operations: Vec::new(), workholding: Vec::new(), fixture_links: Vec::new(), findings: Vec::new(), ..su.clone() };
        // Another program's own moves name no body, and there can be very many.
        let moves = |o: &&Operation| matches!(&o.kind, OperationKind::ThreeAxis(Strategy::Locked(_)));
        let operations = su.operations.iter().filter(|o| !moves(o)).map(serde_json::to_value);
        for v in std::iter::once(serde_json::to_value(bare)).chain(operations).flatten() {
            texts(v, &mut found);
        }
    }
    found.iter().flat_map(|t| can_be_a_body(t)).map(str::to_string).collect()
}

impl Picks {
    /// The picks in `setups` (their operations not looked at) and `operations`, as they are on the
    /// bodies those name and on `read`, the bodies the toolpath was made from.
    pub(super) fn named<'a>(st: &ModelState, setups: &[&'a Setup], operations: &[&'a Operation], read: impl Iterator<Item = &'a str>) -> Picks {
        let mut found = BTreeSet::new();
        let bare = setups.iter().map(|su| serde_json::to_value(Setup { operations: Vec::new(), ..(*su).clone() }));
        for v in bare.chain(operations.iter().map(serde_json::to_value)).flatten() {
            texts(v, &mut found);
        }
        // A setup names its bodies outright, so they are among the texts.
        let mut bodies: BTreeSet<&str> = read.collect();
        bodies.extend(found.iter().flat_map(|t| can_be_a_body(t)));
        let on = bodies.into_iter().filter_map(|n| st.body(n)).map(|b| {
            let names = Names::of(b);
            let named = found.iter().map(|t| name_on(t, &b.name).map_or([None; 3], |(name, _)| names.carry(name))).collect();
            On { body: b.name.clone(), faces: face_names(b), named }
        });
        let on = on.collect();
        let own = operations.iter().filter_map(|o| o.model.as_ref()).flat_map(|m| m.bodies.iter().cloned());
        let boxed = operations.iter().flat_map(|o| super::manufacture_boundary::bodies_read(o));
        let named = setups.iter().flat_map(|su| su.part_bodies.iter().chain(&su.fixture_bodies)).cloned().chain(own).chain(boxed);
        let gone = named.filter(|n| st.body(n).is_none()).collect();
        Picks { texts: found.into_iter().collect(), on, gone }
    }

    /// What each of them named as one number, the same from one run of the app to the next: the
    /// texts that name something and which face, edge or corner of which body it is.
    pub(super) fn print(&self) -> String {
        let mut out = String::new();
        for on in &self.on {
            let named = self.texts.iter().zip(&on.named).filter(|(_, c)| **c != [None; 3]);
            named.for_each(|(t, c)| out.push_str(&format!("{:?}{t:?}{c:?}", on.body)));
        }
        out.push_str(&format!("{:?}", self.gone));
        super::manufacture_shape_print::text_print(out.as_bytes())
    }

    /// Whether each of them names what it did, on bodies that are the same part as then. Where a
    /// body's names moved, a pick meant for it that names nothing there counts as moved: nothing
    /// tells where it would be found.
    pub(super) fn hold(&self, st: &ModelState) -> bool {
        if self.gone.iter().any(|n| st.body(n).is_some()) {
            return false;
        }
        self.on.iter().all(|on| {
            let Some(b) = st.body(&on.body) else { return on.named.iter().all(|was| *was == [None; 3]) };
            let faces = face_names(b);
            if Arc::ptr_eq(&faces, &on.faces) || faces == on.faces {
                return true;
            }
            let names = Names::of(b);
            self.texts.iter().zip(&on.named).all(|(t, was)| {
                name_on(t, &on.body).is_none_or(|(name, meant)| {
                    let is = names.carry(name);
                    is == *was && !(meant && is == [None; 3])
                })
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use solidcraft_kernel::FaceSurface;

    use solidcraft_doc::manufacture::model::{Stock, ZeroGeometry, ZeroPick};

    use super::super::manufacture_toolpath::tests::{add_op, passes, plate, probe_tool, run};
    use super::super::manufacture_toolpath::{begin_generate, shown_toolpaths};
    use super::*;
    use crate::Session;

    /// The design built again beside the window: the same part, in other bodies.
    fn build_again(s: &mut Session) -> (Body, Body) {
        let part = |s: &Session| s.world_state().unwrap().bodies[0].body.clone();
        let before = part(s);
        s.model = Session::opened((*s.doc).clone(), None).model;
        (before, part(s))
    }

    /// George, 2026-12-25: the toolpaths of a design saved by an earlier Preview were gone once it
    /// was built again beside the window, those made already and the one being made.
    #[test]
    fn a_part_built_again_the_same_keeps_its_toolpaths_and_another_part_does_not() {
        let (mut s, setup) = plate();
        let face = |s: &mut Session| add_op(s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
        let (made, being_made) = (face(&mut s), face(&mut s));
        run(&mut s, "cam.operation.generate", json!({"operation": made}));
        let job = begin_generate(&s, &json!({"operation": being_made})).unwrap();
        let (before, after) = build_again(&mut s);
        assert!(!before.same_shape(&after) && same_part(&before, &after) && same_part(&before, &after), "other bodies, the same part");
        job.run(&std::sync::atomic::AtomicBool::new(false), &|_, _| {}).answer.unwrap();
        assert_eq!(shown(&s), [made, being_made], "both are kept");

        run(&mut s, "solid.cylinder", json!({"diameter": 8, "height": 40, "base": [0, 0, 0], "operation": "cut", "targets": ["Part"]}));
        let cut = s.world_state().unwrap().bodies[0].body.clone();
        assert!(!same_part(&after, &cut) && !same_part(&after, &cut));
        assert!(shown(&s).is_empty(), "a part that changed keeps none");
    }

    /// The plate with two equal holes more in `body` (the plate itself, or a block beside it),
    /// [`AT`] along X. A hole's faces are named after the feature that made it, and features are
    /// numbered in order: one more made first, and deleted, moves each name on by a hole.
    fn two_holes(body: &str, one_deleted_first: bool) -> (Session, String) {
        let (mut s, setup) = plate();
        if body != "Part" {
            run(&mut s, "solid.box", json!({"length": 60, "width": 20, "height": 20, "corner": [0, 50, 0], "operation": "new", "body_name": body}));
        }
        let hole = |s: &mut Session, x: f64| {
            let y = if body == "Part" { 34 } else { 60 };
            let cut = json!({"radius": radius(body), "height": 10, "base": [x, y, 20], "axis": [0, 0, -1], "operation": "cut", "targets": [body]});
            run(s, "solid.cylinder", cut)["feature"].clone()
        };
        if one_deleted_first {
            let extra = hole(&mut s, 20.0);
            run(&mut s, "timeline.delete", json!({"feature": extra}));
        }
        for x in AT {
            hole(&mut s, x);
        }
        (s, setup)
    }

    const AT: [f64; 2] = [40.0, 52.0];

    /// Of those holes: on the block wide enough for the 6 mm probe to go into.
    fn radius(body: &str) -> f64 {
        if body == "Part" { 3.0 } else { 5.0 }
    }

    /// The name of the wall of the hole at `x` in `body`.
    fn wall(s: &Session, body: &str, x: f64) -> String {
        let st = s.world_state().unwrap();
        let b = st.body(body).unwrap();
        let of = radius(body);
        let is = |f| matches!(f, FaceSurface::Cylinder { radius, origin, .. } if (radius - of).abs() < 1e-9 && (origin.x - x).abs() < 1e-9);
        let names = face_names(b);
        let i = (0..names.len()).find(|i| solidcraft_kernel::face_surface(&b.body, *i).is_some_and(is));
        names[i.expect("a hole there")].clone()
    }

    /// Takes the model of `other` in: the same metal in `body`, with the first hole's names on the
    /// second, and says which toolpaths are still current.
    fn left_after(s: &mut Session, other: Session, body: &str) -> Vec<String> {
        assert_eq!(wall(s, body, AT[1]), wall(&other, body, AT[0]), "the name is on the other hole");
        let of = |s: &Session| s.world_state().unwrap().body(body).unwrap().body.clone();
        let before = of(s);
        s.model = other.model;
        assert!(same_part(&before, &of(s)), "the same metal");
        shown(s)
    }

    fn shown(s: &Session) -> Vec<String> {
        shown_toolpaths(s).into_iter().map(|t| t.operation).collect()
    }

    /// The same metal made another way can have a picked face's name on another face: that pick's
    /// toolpath is out of date, for making it again would cut there. So is one with no pick of its
    /// own that reads the stock the first one leaves.
    #[test]
    fn a_picked_hole_whose_name_is_on_an_equal_one_leaves_what_reads_it_out_of_date() {
        let (mut s, setup) = two_holes("Part", false);
        let no_pick = add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
        let picked = format!("Part::{}", wall(&s, "Part", AT[1]));
        let drill = json!({"kind": "three_axis", "strategy": "drill", "holes": [picked], "cycle": {"cycle": "peck", "peck": 2.0}});
        let drilled = add_op(&mut s, &setup, drill);
        let after = json!({"kind": "three_axis", "strategy": "parallel3d", "faces": [], "passes": passes(20.0, 15.0), "angle": 0.0});
        let reads_stock = add_op(&mut s, &setup, after);
        run(&mut s, "cam.operation.generate", json!({"setup": setup}));
        assert_eq!(shown(&s), [no_pick.as_str(), &drilled, &reads_stock]);
        assert_eq!(left_after(&mut s, two_holes("Part", true).0, "Part"), [no_pick]);
    }

    /// A probe's pick has its name apart from its body's, and on the stock no body at all; a corner
    /// is neither a face nor an edge.
    #[test]
    fn a_pick_on_a_fixture_the_stock_or_a_corner_is_held_to_the_same_place() {
        let probe = |pick: Value| json!({"kind": "three_axis", "strategy": "probe", "probe": "bore", "target": [], "picks": [pick]});
        let face = || json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)});
        // Which body stands how in the setup, the operation, and a zero picked on the part.
        let left = |on: &str, corner: bool, kind: &dyn Fn(&str) -> Value| {
            let body = if on == "part" { "Part" } else { "Block" };
            let (mut s, setup) = two_holes(body, false);
            let name = wall(&s, body, AT[1]);
            let st = s.world_state().unwrap();
            let vertex = vertex_names(st.body(body).unwrap()).into_iter().find(|n| n.contains(&name)).expect("a corner of the hole");
            let mfg = Arc::make_mut(&mut s.doc_mut().manufacture);
            match on {
                "stock" => mfg.setups[0].stock = Stock::Body { body: body.into(), also: Vec::new(), tenon: None },
                "design_fixture" => mfg.setups[0].fixture_bodies = vec![body.into()],
                _ => {}
            }
            if corner {
                mfg.setups[0].zero_from = Some(vec![ZeroPick::Part { body: body.into(), geometry: ZeroGeometry::Point { name: vertex } }]);
            }
            let kind = kind(&name);
            let op = if kind["strategy"] == "probe" {
                run(&mut s, "cam.tools.add", json!({"tools": [probe_tool("P")]}));
                let new = json!({"setup": setup, "tool": "P", "kind": kind, "spindle_rpm": 0.0, "cutting_feed": 1016.0, "plunge_feed": 1016.0, "coolant": "off"});
                run(&mut s, "cam.operation.create", new)["operation"].as_str().unwrap().to_string()
            } else {
                add_op(&mut s, &setup, kind)
            };
            run(&mut s, "cam.operation.generate", json!({"operation": op}));
            build_again(&mut s);
            assert_eq!(shown(&s), [op.as_str()], "{on}: the same design built again keeps it");
            left_after(&mut s, two_holes(body, true).0, body).len()
        };
        let axis = |name: &str| json!({"kind": "axis", "name": name});
        assert_eq!(left("design_fixture", false, &|n| probe(json!({"on": "design_fixture", "body": "Block", "geometry": axis(n)}))), 0);
        assert_eq!(left("stock", false, &|n| probe(json!({"on": "stock", "geometry": axis(n)}))), 0);
        assert_eq!(left("part", true, &|_| face()), 0, "a zero on a corner");
        assert_eq!(left("part", false, &|_| face()), 1, "nothing picked");
    }
}
