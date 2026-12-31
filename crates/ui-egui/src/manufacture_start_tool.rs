//! The tool a new toolpath starts on: the best of its type in the setup's machine, whether or not
//! the job uses it yet. What is best is [`StrategyChoice::kinds`]' order; change it there.

use solidcraft_engine::doc::manufacture::Manufacture;
use solidcraft_engine::doc::manufacture::model::{Machine, Tool, ToolKind};

use crate::SolveApp;
use crate::manufacture_operation_form::{DRILL_FITS, OperationForm, StrategyChoice, take_library_tool, tools_for};
use crate::manufacture_operation_layout::Choosing;
use crate::manufacture_tool_choice::{Picked, in_cart, offered};
use crate::manufacture_tool_shelf::ShopTool;
use crate::manufacture_window::{Form, ManufactureWindow};

/// The [`crate::manufacture_tool_shelf::rank`] of the last library that counts as in the machine:
/// not the one of tools taken out of it.
const IN_MACHINE: u8 = 1;

/// The machine of the setup `setup`.
pub(crate) fn machine_of<'a>(p: &'a Manufacture, setup: &str) -> Option<&'a Machine> {
    let id = p.setup(setup)?.machine.as_ref()?;
    p.machines.iter().find(|m| m.id == *id)
}

/// The best tool in `machine` for `strategy`: the first kind there is one of, of that kind one the
/// job has, else the lowest T number in the machine's own library. A library tool whose number the
/// job has given to another one is passed over: in the job it would get a number that is another
/// pocket. `None` with nothing of the right type in the machine.
pub(crate) fn best(p: &Manufacture, setup: &str, machine: &Machine, shop: &[ShopTool], strategy: StrategyChoice) -> Option<Picked> {
    let place = |tool: &Tool| strategy.kinds().iter().position(|kinds| kinds.contains(&tool.kind));
    let (suited, _) = tools_for(p, setup, strategy);
    let job = suited.into_iter().filter_map(|t| Some((place(t)?, t))).min_by_key(|(at, _)| *at);
    let free = |t: &ShopTool| strategy.suits(&t.tool) && p.tools.iter().all(|x| x.number != t.tool.number);
    let library = offered(shop, p, Some(machine), strategy, free)
        .into_iter()
        .filter(|(rank, _)| *rank <= IN_MACHINE)
        .filter_map(|(rank, t)| Some((place(&t.tool)?, rank, t)))
        .min_by_key(|(at, rank, t)| (*at, *rank, t.tool.number));
    match (job, library) {
        (Some((ours, t)), Some((theirs, ..))) if ours <= theirs => Some(Picked::Job(t.id.clone())),
        (_, Some((_, _, t))) => Some(Picked::Shop(crate::manufacture_tool_picker::linked(&t.record, &t.library))),
        (Some((_, t)), None) => Some(Picked::Job(t.id.clone())),
        (None, None) => None,
    }
}

/// Puts a new toolpath on the [`best`] tool in its machine, once: as soon as its type is picked and
/// the libraries are read. Never after the person picked a tool, or typed a value beside one that
/// can make the cut, and with no machine it stays on the job's own. While the shop's folder is being
/// looked for, as after the start of the app, it takes the job's best and the machine's once found.
pub(crate) fn settle(app: &mut SolveApp, program: &serde_json::Value, form: &mut OperationForm) {
    if !form.tool_to_start || form.choosing != Choosing::No || form.library.reading() {
        return;
    }
    if form.library.looking && form.tool_early {
        return;
    }
    form.tool_early = form.library.looking;
    form.tool_to_start = form.library.looking;
    let doc = app.session.doc.clone();
    let p = &doc.manufacture;
    let cuts = p.tool(&form.tool).is_some_and(|t| form.strategy.starts_on(t));
    if form.editing.is_some() || cuts && form.mine.any_typed() {
        form.tool_to_start = false;
        return;
    }
    let Some(machine) = machine_of(p, &form.setup) else { return };
    match best(p, &form.setup, machine, &form.library.tools, form.strategy) {
        Some(Picked::Job(id)) if id != form.tool => {
            if let Some(tool) = p.tool(&id) {
                form.take_tool(&doc, tool);
            }
        }
        Some(Picked::Shop(tool)) => {
            lend(app, program, form, tool);
        }
        Some(Picked::Job(_) | Picked::Edit(_)) | None => {}
    }
}

/// Puts the form on a tool of the shop's nobody picked. One that can't go in the job leaves the
/// form's own tool, which is not lent: closing the form never takes it out.
fn lend(app: &mut SolveApp, program: &serde_json::Value, form: &mut OperationForm, tool: serde_json::Value) {
    let before = form.tool.clone();
    take_library_tool(app, program, form, tool);
    if form.tool != before {
        form.tool_lent = app.session.doc.manufacture.tool(&form.tool).cloned();
    }
}

/// Puts a new drilling whose tool nobody picked on the drill of the holes picked by hand, once for
/// each size: the job's of the lowest T number, else the one on the drill cart, else the one in the
/// setup's machine. Holes of more than one size, or drawn at their thread's outside, name no drill,
/// and none of their size leaves the tool there is and says so: the nearest is never taken.
pub(crate) fn drill_for_holes(app: &mut SolveApp, program: &serde_json::Value, form: &mut OperationForm) {
    let new = form.strategy == StrategyChoice::Drill && form.editing.is_none() && form.kept_kind.is_none() && !form.hole_chamfer;
    if !new || form.tool_by_hand || form.auto_holes || form.geometry.is_empty() || form.tool_to_start || form.library.reading() {
        return;
    }
    let of = |r: &String| form.diameters.iter().find(|(d, _)| d == r).map(|(_, mm)| *mm);
    let Some(sizes) = form.geometry.iter().map(of).collect::<Option<Vec<f64>>>() else { return };
    let Some(size) = sizes.first().copied().filter(|size| sizes.iter().all(|mm| (mm - size).abs() <= DRILL_FITS)) else {
        form.drilled_size = None;
        return;
    };
    if form.drilled_size.is_some_and(|last| (last - size).abs() <= DRILL_FITS) {
        return;
    }
    form.drilled_size = Some(size);
    let drills = |t: &Tool| t.kind == ToolKind::Drill && (t.diameter - size).abs() <= DRILL_FITS;
    let doc = app.session.doc.clone();
    let p = &doc.manufacture;
    if p.tool(&form.tool).is_some_and(drills) || form.mine.any_typed() {
        return;
    }
    let as_drilled = app
        .session
        .world_state()
        .is_ok_and(|st| form.geometry.iter().all(|r| solidcraft_engine::cmd::manufacture_tap_holes::drawn_as_drilled(&st, r, size)));
    if !as_drilled {
        return;
    }
    let (suited, _) = tools_for(p, &form.setup, form.strategy);
    if let Some(tool) = suited.into_iter().filter(|t| drills(t)).min_by_key(|t| t.number) {
        form.take_tool(&doc, tool);
        return;
    }
    let machine = machine_of(p, &form.setup);
    let cart = form.shop.as_ref().map(|s| s.drill_cart.clone()).unwrap_or_default();
    // A drill off the cart goes in whatever pocket is free.
    let free = |t: &ShopTool| drills(&t.tool) && (in_cart(t, &cart) || p.tools.iter().all(|x| x.number != t.tool.number));
    let shop = form.library.tools.clone();
    let its = offered(&shop, p, machine, form.strategy, free).into_iter().filter(|(rank, t)| in_cart(t, &cart) || *rank <= IN_MACHINE);
    if let Some((_, t)) = its.min_by_key(|(rank, t)| (!in_cart(t, &cart), *rank, t.tool.number)) {
        lend(app, program, form, crate::manufacture_tool_picker::linked(&t.record, &t.library));
        return;
    }
    let size = crate::length_input::shown(&doc, size);
    form.note = Some(if cart.is_empty() {
        tr!("ui.cam_op_no_drill_for_holes", size = &size).to_string()
    } else {
        tr!("ui.cam_op_no_drill_for_holes_cart", size = &size).to_string()
    });
}

/// Takes the tools [`settle`] put in the job out of it again where no toolpath was saved with them
/// and no open form is on them: a form canceled leaves nothing behind. One changed since stays.
pub(crate) fn give_back(app: &mut SolveApp, w: &mut ManufactureWindow) {
    let forms = || w.form.iter().chain(w.open_forms.forms());
    let lent = forms().filter_map(|f| if let Form::Operation(f) = f { f.tool_lent.clone() } else { None });
    let new: Vec<Tool> = lent.filter(|t| w.lent.iter().all(|x| x.id != t.id)).collect();
    w.lent.extend(new);
    if w.lent.is_empty() {
        return;
    }
    let held: Vec<String> =
        w.form.iter().chain(w.open_forms.forms()).filter_map(|f| if let Form::Operation(f) = f { Some(f.tool.clone()) } else { None }).collect();
    let mut gone = Vec::new();
    w.lent.retain(|t| {
        if held.contains(&t.id) {
            return true;
        }
        let p = &app.session.doc.manufacture;
        if p.tool(&t.id) == Some(t) && p.operations_using_tool(&t.id).is_empty() {
            gone.push(t.id.clone());
        }
        false
    });
    for id in gone {
        if let Err(e) = app.run("cam.tool.remove", serde_json::json!({ "tool": id })) {
            w.error = Some(e);
        }
    }
}

#[cfg(test)]
#[path = "manufacture_start_tool_tests.rs"]
mod tests;
