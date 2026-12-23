//! A thread milling operation's thread by its name (`6-32 UNC-3B`, `M8x1.25-6H`), read through the
//! app's thread service: the name gives the major diameter when the operation leaves it blank, so
//! it is never worked out from the drilled hole, and a name that doesn't say what the operation
//! cuts is noted. The form fills the numbers itself; an operation made by a command may carry the
//! name alone.

use std::borrow::Cow;

use solidcraft_doc::manufacture::model::{Finding, FindingKind, Operation, OperationKind, Strategy, ThreadHand};

/// How far apart two pitches may be (mm) and still be one: a pitch typed to four places in inches.
const SAME_PITCH: f64 = 0.0026;

/// `op` with the sizes its thread's name gives filled in, and the notes on that name. Any other
/// operation, and a thread with no name, comes back as it is.
pub(super) fn sized(op: &Operation) -> (Cow<'_, Operation>, Vec<Finding>) {
    let mut out = Cow::Borrowed(op);
    let mut notes = Vec::new();
    let (OperationKind::ThreeAxis(strategy) | OperationKind::Positional { strategy, .. }) = &op.kind else { return (out, notes) };
    let Strategy::ThreadMill { thread: Some(name), pitch, hand, starts, major_diameter, .. } = strategy else { return (out, notes) };
    let mut note = |text: String, lengths: &[f64]| notes.push(Finding { at: [0.0; 3], kind: FindingKind::note(text, lengths) });
    let name = name.trim();
    // A name is free text and the note's lengths are its `{}`: none of its own may stand for one.
    let shown = name.replace(['{', '}'], "");
    let Ok(read) = solidcraft_doc::read_shop_thread(name) else {
        note(
            format!("\"{shown}\" is not a thread size Millmold knows, so nothing is taken from the name: check the pitch and the major diameter"),
            &[],
        );
        return (out, notes);
    };
    if (read.pitch - pitch).abs() > SAME_PITCH {
        note(format!("{shown} has a pitch of {{}}, and this operation cuts a pitch of {{}}"), &[read.pitch, *pitch]);
    }
    if read.left_hand != (*hand == ThreadHand::Left) {
        let (is, cuts) = if read.left_hand { ("left", "right") } else { ("right", "left") };
        note(format!("{shown} is a {is}-hand thread, and this operation cuts a {cuts}-hand one"), &[]);
    }
    if read.starts != *starts {
        note(format!("{shown} has {} starts, and this operation cuts {starts}", read.starts), &[]);
    }
    match major_diameter {
        Some(given) if (given - read.major_diameter).abs() > SAME_PITCH => {
            note(format!("{shown} has a major diameter of {{}}, and this operation cuts {{}}"), &[read.major_diameter, *given]);
        }
        Some(_) => {}
        None => {
            if let OperationKind::ThreeAxis(strategy) | OperationKind::Positional { strategy, .. } = &mut out.to_mut().kind
                && let Strategy::ThreadMill { major_diameter, .. } = strategy
            {
                *major_diameter = Some(read.major_diameter);
            }
        }
    }
    (out, notes)
}

#[cfg(test)]
#[path = "manufacture_thread_name_tests.rs"]
mod tests;
