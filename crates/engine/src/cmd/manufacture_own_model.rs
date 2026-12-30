//! The bodies a toolpath machines (`Operation::model`), and the ones of them that can't be used.
//!
//! Two questions, never one: what the cutter goes by at feed is [`model_of`]; what the machine really
//! holds is the setup's `part_bodies`, which the part check, a probe, the stock and the zero read.

use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{BoundaryAround, Finding, FindingKind, Operation, OperationKind, Setup, Strategy, Toolpath};

/// What a toolpath is made from.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ModelOf {
    /// The bodies, by name: the setup's part first, then those added to it.
    pub bodies: Vec<String>,
    /// Whether they are the setup's part and nothing else.
    pub is_part: bool,
    /// The bodies named that can't be used, each with why.
    pub left_out: Vec<(String, String)>,
}

impl ModelOf {
    /// Whether every body of `part` is among those machined.
    pub(super) fn bodies_hold(&self, part: &[String]) -> bool {
        part.iter().all(|b| self.bodies.contains(b))
    }
}

/// Those of `references` that may be on a body in `model`. One that names another body is left out,
/// with a red line for that body in `out`: a like-named face of a body in the model isn't what was picked.
pub(super) fn picks_in(model: &ModelOf, references: &[String], out: &mut Vec<Finding>) -> Vec<String> {
    let body_of =
        |r: &String| super::manufacture_toolpath::parse_geometry_ref(r).0.filter(|b| !model.bodies.iter().any(|m| m == b)).map(String::from);
    let mut kept = Vec::with_capacity(references.len());
    for reference in references {
        let Some(body) = body_of(reference) else {
            kept.push(reference.clone());
            continue;
        };
        let why = format!("a pick is on {body}, which isn't one of its bodies, so that pick is left out");
        let kind = FindingKind::ModelBodyLeftOut { body, why };
        if !out.iter().any(|f| f.kind == kind) {
            out.push(Finding { at: [0.0; 3], kind });
        }
    }
    kept
}

/// The bodies `op` machines in `setup`. The setup's part where it names none of its own, and for what
/// measures or marks the real part (a probe, a scribe). With a body in place of the part that can't be
/// used, the part is machined and kept off as well: nothing missing ever lets the cutter reach further.
pub(super) fn model_of(st: &ModelState, setup: &Setup, op: &Operation) -> ModelOf {
    let part = || setup.part_bodies.clone();
    let Some(own) = op.model.as_ref().filter(|_| takes_model(&op.kind)) else {
        return ModelOf { bodies: part(), is_part: true, left_out: Vec::new() };
    };
    let mut left_out = Vec::new();
    let mut found = Vec::new();
    for name in &own.bodies {
        match unusable(st, setup, name) {
            Some(why) => left_out.push((name.clone(), why)),
            None => found.push(name.clone()),
        }
    }
    let mut bodies = if own.in_place && left_out.is_empty() { Vec::new() } else { part() };
    found.retain(|n| !bodies.contains(n));
    bodies.extend(found);
    ModelOf { is_part: bodies == setup.part_bodies, bodies, left_out }
}

/// The bodies the picks and heights of `op` go by: [`model_of`]'s where it is made from them.
pub(super) fn machined(st: &ModelState, setup: &Setup, op: &Operation) -> Vec<String> {
    made_from(st, setup, op).bodies
}

/// [`machined`] by a form's `kind`, not saved yet, of the operation `editing`.
pub(super) fn machined_in_form(st: &ModelState, setup: &Setup, editing: Option<&str>, kind: &OperationKind) -> Vec<String> {
    match setup.operations.iter().find(|o| Some(o.id.as_str()) == editing) {
        Some(o) if o.model.is_some() => machined(st, setup, &Operation { kind: kind.clone(), ..o.clone() }),
        _ => setup.part_bodies.clone(),
    }
}

/// The bodies `op` is made from: [`model_of`]'s where a toolpath of its kind reads them, else the part.
pub(super) fn made_from(st: &ModelState, setup: &Setup, op: &Operation) -> ModelOf {
    if read_by(&op.kind) { model_of(st, setup, op) } else { ModelOf { bodies: setup.part_bodies.clone(), is_part: true, left_out: Vec::new() } }
}

/// `strategy`, a 2.5D one, with only the picks that may be on a body in `model`, and a red line for
/// the others ([`picks_in`]).
///
/// # Errors
/// None of its picks is left: with nothing picked some strategies cut the whole stock.
pub(super) fn picked_on(st: &ModelState, model: &ModelOf, strategy: &Strategy) -> Result<(Strategy, Vec<Finding>), String> {
    let mut on = strategy.clone();
    let mut out = Vec::new();
    let picks = match &mut on {
        Strategy::Contour2d { silhouette: Some(BoundaryAround::Faces { faces: p }), .. } => p,
        Strategy::Pocket2d { faces: p, .. }
        | Strategy::Adaptive2d { faces: p, .. }
        | Strategy::Contour2d { edges: p, .. }
        | Strategy::Slot { edges: p, .. }
        | Strategy::Chamfer2d { edges: p, .. }
        | Strategy::Drill { holes: p, .. }
        | Strategy::ThreadMill { holes: p, .. }
        | Strategy::Bore { holes: p, .. }
        | Strategy::Trace { curves: p, .. }
        | Strategy::Face { outline: p, .. } => p,
        _ => return Ok((on, out)),
    };
    let had = picks.len();
    // A curve that came in beside the part (a trace's) is on no body, so it goes with every model.
    let on_a_body = |r: &String| super::manufacture_toolpath::parse_geometry_ref(r).0.is_none_or(|b| st.body(b).is_some());
    picks.retain(|r| !on_a_body(r) || !picks_in(model, std::slice::from_ref(r), &mut out).is_empty());
    if picks.is_empty() && had > 0 && !matches!(&on, Strategy::Trace { sketch_curves, .. } if !sketch_curves.is_empty()) {
        return Err("none of its picks is on a body in this toolpath's model".into());
    }
    Ok((on, out))
}

/// [`machined`] for the operation `op` of `setup` as it is saved; the setup's part for one not saved yet.
pub(super) fn machined_by(st: &ModelState, setup: &Setup, op: Option<&str>) -> Vec<String> {
    let saved = op.and_then(|id| setup.operations.iter().find(|o| o.id == id));
    saved.map_or_else(|| setup.part_bodies.clone(), |o| machined(st, setup, o))
}

/// Whether an operation of this kind can have a model of its own.
pub(super) fn takes_model(kind: &OperationKind) -> bool {
    match kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => {
            !matches!(s, Strategy::Probe(_) | Strategy::Scribe { .. } | Strategy::ManualNc(_) | Strategy::Locked(_))
        }
        OperationKind::MultiAxis(_) => false,
    }
}

/// Why the body `name` can't be machined in `setup`: gone, a mesh, one of its fixtures, or its stock.
pub(super) fn unusable(st: &ModelState, setup: &Setup, name: &str) -> Option<String> {
    let Some(b) = st.body(name) else { return Some(format!("{name} is not in the design any more")) };
    if b.body.is_mesh() {
        return Some(format!("{name} is a mesh, and only solid bodies can be machined"));
    }
    if setup.fixture_bodies.iter().any(|f| f == name) {
        return Some(format!("{name} is one of the setup's fixtures"));
    }
    if setup.stock.bodies().iter().any(|s| s == name) {
        return Some(format!("{name} is the setup's stock"));
    }
    None
}

/// Whether a toolpath of this kind is made from its own model. The ones that aren't yet are made from
/// the setup's part whatever they name, and say so in red.
fn read_by(kind: &OperationKind) -> bool {
    match kind {
        OperationKind::ThreeAxis(s) | OperationKind::Positional { strategy: s, .. } => matches!(
            s,
            Strategy::Adaptive3d { .. }
                | Strategy::Parallel3d { .. }
                | Strategy::SteepShallow3d { .. }
                | Strategy::Contour3d { .. }
                | Strategy::Flow3d { .. }
                | Strategy::Blend3d { .. }
                | Strategy::Face { .. }
                | Strategy::Contour2d { .. }
                | Strategy::Slot { .. }
                | Strategy::Chamfer2d { .. }
                | Strategy::Pocket2d { .. }
                | Strategy::Adaptive2d { .. }
                | Strategy::Drill { .. }
                | Strategy::ThreadMill { .. }
                | Strategy::Bore { .. }
                | Strategy::Trace { .. }
        ),
        OperationKind::MultiAxis(_) => false,
    }
}

/// The red lines on a toolpath that isn't made from the model it names, or not from all of it.
pub(super) fn findings(op: &Operation, model: &ModelOf) -> Vec<Finding> {
    let Some(own) = op.model.as_ref().filter(|_| takes_model(&op.kind)) else { return Vec::new() };
    let red = |body: &str, why: String| Finding { at: [0.0; 3], kind: FindingKind::ModelBodyLeftOut { body: body.to_string(), why } };
    let mut out = Vec::new();
    if !read_by(&op.kind) {
        out.push(red("", "it isn't used for this toolpath yet, so the setup's part is machined".into()));
    }
    let then = if own.in_place { "the setup's part is machined and kept off too" } else { "the toolpath is made without it" };
    out.extend(model.left_out.iter().map(|(name, why)| red(name, format!("{why}, so {then}"))));
    // On the row and the sheet too, for whoever runs it: the cutter may go into the part.
    if own.in_place && !model.is_part && model.left_out.is_empty() && read_by(&op.kind) {
        out.push(Finding { at: [0.0; 3], kind: FindingKind::note(format!("Made from {}{INSTEAD}", model.bodies.join(", ").replace("{}", "")), &[]) });
    }
    out
}

/// How the line on a toolpath made from bodies in place of the part ends.
const INSTEAD: &str = " instead of the setup's part";

/// Post's lines for those of `toolpaths` made from other bodies in place of the part.
pub(super) fn in_place_lines(setup: &Setup, toolpaths: &[(String, std::sync::Arc<Toolpath>)]) -> Vec<String> {
    let said = |t: &Toolpath| {
        t.findings
            .iter()
            .find_map(|f| if let FindingKind::Note { text, .. } = &f.kind { text.ends_with(INSTEAD).then(|| text.clone()) } else { None })
    };
    let name = |id: &String| setup.operations.iter().find(|o| o.id == *id).map_or_else(|| id.clone(), |o| o.name.clone());
    toolpaths.iter().filter_map(|(id, t)| said(t).map(|text| format!("{}: {text}", name(id)))).collect()
}

/// An operation given a model it can't have is refused where it is set; one already saved is made
/// from the part.
pub(super) fn check(st: &ModelState, setup: &Setup, op: &Operation) -> Result<(), String> {
    let Some(own) = &op.model else { return Ok(()) };
    if !takes_model(&op.kind) {
        return Err("`model`: this operation always works on the setup's part".into());
    }
    own.bodies.iter().find_map(|n| unusable(st, setup, n)).map_or(Ok(()), |why| Err(format!("`model.bodies`: {why}")))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::manufacture_toolpath::tests::{add_op, passes, plate, run};
    use super::*;

    #[test]
    fn a_missing_body_never_takes_the_part_away() {
        let (mut s, setup) = plate();
        for (name, x) in [("Foot", 60.0), ("Lug", 80.0)] {
            run(&mut s, "solid.box", json!({"length": 4, "width": 4, "height": 4, "corner": [x, 0, 0], "operation": "new", "body_name": name}));
        }
        add_op(&mut s, &setup, json!({"kind": "three_axis", "strategy": "face", "passes": passes(21.0, 20.0)}));
        let st = s.world_state().unwrap();
        let su = s.doc.manufacture.setups[0].clone();
        let of = |bodies: &[&str], in_place: bool| {
            let mut op = su.operations[0].clone();
            op.model = Some(solidcraft_doc::manufacture::model::OwnModel { bodies: bodies.iter().map(|b| b.to_string()).collect(), in_place });
            model_of(&st, &su, &op)
        };
        assert!(model_of(&st, &su, &su.operations[0]).is_part);
        assert_eq!(of(&["Foot"], false).bodies, ["Part", "Foot"], "the part keeps its place");
        assert_eq!(of(&["Foot", "Lug"], true).bodies, ["Foot", "Lug"]);
        // One of two in place of the part is gone: the part is kept off as well.
        let one_gone = of(&["Foot", "Gone"], true);
        assert_eq!(one_gone.bodies, ["Part", "Foot"]);
        assert_eq!(one_gone.left_out.len(), 1);
        assert!(of(&["Gone"], true).is_part);
        // Faces picked for a contour to go round are asked for like any other pick, and followed.
        let round = json!({"what": "faces", "faces": ["Foot::top", "Lug::top"]});
        let kind =
            json!({"kind": "three_axis", "strategy": "contour2d", "edges": [], "side": "outside", "silhouette": round, "passes": passes(4.0, 0.0)});
        let mut op = su.operations[0].clone();
        op.kind = serde_json::from_value(kind).unwrap();
        assert_eq!(super::super::manufacture_boundary::bodies_read(&op), ["Foot", "Lug"]);
        let (on, said) = picked_on(&st, &of(&["Foot"], false), op.kind.strategy().unwrap()).unwrap();
        assert!(matches!(on, Strategy::Contour2d { silhouette: Some(BoundaryAround::Faces { faces }), .. } if faces == ["Foot::top"]));
        assert_eq!(said.len(), 1);
        // The part named beside its own body is there once.
        assert_eq!(of(&["Part", "Foot"], false).bodies, ["Part", "Foot"]);
    }
}
