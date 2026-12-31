//! What the components of a setup's fixtures and stock are called in the Browser: after the op they
//! are in ("OP50, 6 in vise", "OP50, Bracket soft jaws", "Stock, OP50"), as long as nobody gave them
//! a name of their own.

use solidcraft_doc::manufacture::{Manufacture, model::Setup};

use crate::Session;

/// The most characters a component's name has.
const LONGEST: usize = 128;

/// One component of a setup, what it is called, and what it is called as it is made or was by an
/// earlier version, which didn't say the op.
pub(super) struct Called {
    component: u64,
    name: String,
    plain: Option<String>,
}

/// What the component of setup `setup`'s stock is called.
pub(super) fn stock(setup: &str) -> String {
    format!("Stock, {setup}")
}

/// What the soft jaws of `fixture` are called without their op.
pub(super) fn soft_jaws(setup: &Setup, fixture: &str) -> String {
    format!("{} soft jaws", setup.part_bodies.first().map_or(fixture, String::as_str))
}

/// What every component of `m`'s setups is called. The second of two that would be called alike,
/// two vises of one op, is "OP50, 6 in vise 2".
pub(super) fn of(m: &Manufacture) -> Vec<Called> {
    let mut all: Vec<Called> = Vec::new();
    let mut add = |component: u64, base: String, plain: Option<String>| {
        let mut name: String = base.chars().take(LONGEST).collect();
        let mut n = 2;
        while all.iter().any(|c| c.name == name) {
            let end = format!(" {n}");
            name = base.chars().take(LONGEST - end.len()).chain(end.chars()).collect();
            n += 1;
        }
        all.push(Called { component, name, plain });
    };
    for x in &m.setups {
        for u in &x.workholding {
            if let Some(p) = &u.piece {
                add(p.component, format!("{}, {}", x.name, u.def.called()), Some(u.def.name.clone()));
            }
            if let Some(p) = &u.jaws {
                let plain = soft_jaws(x, &u.def.name);
                add(p.component, format!("{}, {plain}", x.name), Some(plain));
            }
        }
        if let Some(p) = &x.stock_piece {
            add(p.component, stock(&x.name), None);
        }
    }
    all
}

/// Calls the components of the setups after their op as it is now. `was`: what they were called
/// before this step ([`of`]); one with any other name is a person's, and keeps it.
pub(super) fn follow(s: &mut Session, was: &[Called]) {
    let now = of(&s.doc.manufacture);
    let ours = |c: &Called, name: &str| c.plain.as_deref() == Some(name) || was.iter().any(|w| w.component == c.component && w.name == name);
    let new: Vec<(u64, String, String)> = now
        .into_iter()
        .filter_map(|c| {
            let name = &s.doc.components.iter().find(|x| x.id == c.component)?.name;
            (*name != c.name && ours(&c, name)).then(|| (c.component, name.clone(), c.name))
        })
        .collect();
    if new.is_empty() {
        return;
    }
    let doc = s.doc_mut();
    for (component, old, name) in new {
        if let Some(c) = doc.components.iter_mut().find(|c| c.id == component) {
            c.name.clone_from(&name);
        }
        super::component::rename_placements(doc, component, &old, &name);
        // Numbered as it was made beside its double, which now has another name.
        let mut stands = doc.occurrences.iter_mut().filter(|o| o.component == component);
        if let (Some(o), None) = (stands.next(), stands.next())
            && o.name.strip_prefix(&*name).and_then(|n| n.strip_prefix(':')).is_some_and(|n| n.parse::<u32>().is_ok())
        {
            o.name = format!("{name}:1");
        }
    }
}
