//! The tool a new toolpath starts on: the best of its type in the setup's machine, whether or not
//! the job uses it yet. What is best is [`StrategyChoice::kinds`]' order; change it there.

use solidcraft_engine::doc::manufacture::Manufacture;
use solidcraft_engine::doc::manufacture::model::{Machine, Tool};

use crate::SolveApp;
use crate::manufacture_operation_form::{OperationForm, StrategyChoice, take_library_tool, tools_for};
use crate::manufacture_operation_layout::Choosing;
use crate::manufacture_tool_choice::{Picked, offered};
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
            let before = form.tool.clone();
            take_library_tool(app, program, form, tool);
            if form.tool != before {
                form.tool_lent = app.session.doc.manufacture.tool(&form.tool).cloned();
            }
        }
        Some(Picked::Job(_) | Picked::Edit(_)) | None => {}
    }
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
