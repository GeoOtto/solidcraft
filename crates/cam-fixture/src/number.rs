//! A built fixture's number in ProShop (George, 2026-12-22: "save that as a fixture number in
//! proshop"): what a save asks for, and which answer is its own. Millmold leaves a record
//! ([`crate::saved`]) and reads the answer ([`crate::answers`]); it never writes to ProShop.

use solidcraft_cam_model::FixtureLibrary;

use crate::answers::{Answer, latest_for};
use crate::built::{self, Asked, BuiltFixture, PieceOf};
use crate::saved::{self, FixtureSaved, NumberAsk, Piece};

/// The number wanted for a fixture being saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    /// ProShop's next number, on a new record.
    New,
    /// The number of a record ProShop already has.
    Existing(String),
}

/// Carries the ProShop side of the fixture being replaced over to `made`, and notes what this save
/// asks for, else what the old one still waits for. A link given with the save wins over the old
/// one, and over what was asked.
///
/// # Errors
/// A new number for a fixture that has one.
pub fn carry(made: &mut BuiltFixture, old: Option<&BuiltFixture>, wanted: Option<&Wanted>, now: &str) -> Result<(), String> {
    let before = old.and_then(|o| o.asked.as_ref());
    if let Some(old) = old.filter(|o| made.proshop.is_none() || made.proshop == o.proshop) {
        made.proshop.clone_from(&old.proshop);
        made.number.clone_from(&old.number);
        made.asked = before.map(|a| Asked { last: now.into(), ..a.clone() });
    }
    let existing = match wanted {
        None => return Ok(()),
        Some(Wanted::New) if made.proshop.is_some() => {
            return Err("it has a ProShop record already, so it can't ask for a new number".into());
        }
        Some(Wanted::New) => None,
        Some(Wanted::Existing(n)) => Some(n.trim().to_string()),
    };
    let first = before.map_or(now, |a| a.first.as_str()).to_string();
    made.asked = Some(Asked { existing, first, since: now.into(), last: now.into() });
    Ok(())
}

/// Gives `b` the number and link of `answer`, and it waits no longer; `false` for an answer that
/// gives none.
pub fn take(b: &mut BuiltFixture, answer: &Answer) -> bool {
    let Some((number, link)) = answer.linked() else { return false };
    (b.number, b.proshop, b.asked) = (Some(number.into()), Some(link.into()), None);
    true
}

/// The record to leave for ProShop with a save of `made`, whose file's text hashes to `sha256`.
/// `None`: it waits for nothing. One that waits asks the same again on every save: the file its
/// earlier record names has changed.
#[must_use]
pub fn record(
    made: &BuiltFixture,
    all: &[BuiltFixture],
    library: &FixtureLibrary,
    sha256: String,
    replaced: bool,
    now: &str,
) -> Option<FixtureSaved> {
    let asked = made.asked.as_ref()?;
    let number = match &asked.existing {
        Some(n) => NumberAsk::Existing { fixture_number: n.clone() },
        None => saved::new_record(&made.id, &asked.first, &made.name),
    };
    Some(FixtureSaved {
        format: saved::FORMAT.into(),
        version: saved::VERSION,
        fixture: made.id.clone(),
        name: made.name.clone(),
        proshop: made.proshop.clone(),
        model: format!("{}/{}.json", built::FOLDER, made.id),
        sha256,
        replaced,
        saved: now.into(),
        built: true,
        number: Some(number),
        pieces: pieces(made, all, library),
    })
}

/// What `b` stands on and carries, one level down, each once with how many.
fn pieces(b: &BuiltFixture, all: &[BuiltFixture], library: &FixtureLibrary) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    for p in &b.pieces {
        let (id, found) = match &p.of {
            PieceOf::Fixture(id) => (id, library.fixtures.iter().find(|d| d.id == *id).map(|d| (&d.name, &d.proshop))),
            PieceOf::Built(id) => (id, all.iter().find(|d| d.id == *id).map(|d| (&d.name, &d.proshop))),
        };
        if let Some(had) = out.iter_mut().find(|o| o.fixture == *id) {
            had.count += 1;
            continue;
        }
        let name = found.map_or(id, |f| f.0).clone();
        let link = found.and_then(|f| f.1.clone()).filter(|l| crate::edit::proshop_link_is_valid(l));
        out.push(Piece { fixture: id.clone(), name, proshop: link, count: 1 });
    }
    out
}

/// ProShop's answer to what `b` asks: to its saves from that ask on. An answer to an earlier ask,
/// or to a deleted fixture of the same id, is never taken for it, nor a problem with a save it has
/// been saved again since.
#[must_use]
pub fn answer<'a>(b: &BuiltFixture, answers: &'a [Answer]) -> Option<&'a Answer> {
    // As `saved::file_name` writes the time.
    let written = |t: &str| t.chars().filter(|c| *c != ':').collect::<String>();
    let asked = b.asked.as_ref()?;
    let (since, last) = (written(&asked.since), written(&asked.last));
    let ours = |a: &&Answer| a.fixture == b.id && a.record >= *if a.problem.is_some() { &last } else { &since };
    let own: Vec<String> = answers.iter().filter(ours).map(|a| a.record.clone()).collect();
    latest_for(answers, &b.id, &own)
}

#[cfg(test)]
#[path = "number_tests.rs"]
mod tests;
