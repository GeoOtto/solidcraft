//! A built fixture's number in ProShop (George, 2026-12-22: "save that as a fixture number in
//! proshop"): what a save asks for, and which answer is its own. Millmold leaves a record
//! ([`crate::saved`]) and reads the answer ([`crate::answers`]); it never writes to ProShop.

use solidcraft_cam_model::FixtureLibrary;

use crate::answers::{Answer, latest_for};
use crate::built::{self, BuiltFixture, PieceOf};
use crate::saved::{self, FixtureSaved, NumberAsk, Piece};

/// The number wanted for a fixture being saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    /// ProShop's next number, on a new record.
    New,
    /// The number of a record ProShop already has.
    Existing(String),
}

/// Carries the ProShop side of the fixture being replaced over to `made`, and notes when it first
/// asked. A link given with the save wins over the old one.
///
/// # Errors
/// A new number for a fixture that has one.
pub fn carry(made: &mut BuiltFixture, old: Option<&BuiltFixture>, wanted: Option<&Wanted>, now: &str) -> Result<(), String> {
    if let Some(old) = old {
        if made.proshop.is_none() || made.proshop == old.proshop {
            made.proshop.clone_from(&old.proshop);
            made.number.clone_from(&old.number);
        }
        made.asked.clone_from(&old.asked);
    }
    if wanted == Some(&Wanted::New) && made.proshop.is_some() {
        return Err("it has a ProShop record already, so it can't ask for a new number".into());
    }
    if wanted.is_some() && made.asked.is_none() {
        made.asked = Some(now.into());
    }
    Ok(())
}

/// The record to leave for ProShop with a save of `made`, whose file's text hashes to `sha256`.
/// `None`: it asks nothing. A fixture still waiting for its number asks again on every save: the
/// file its earlier record names has changed.
#[must_use]
pub fn record(
    made: &BuiltFixture,
    wanted: Option<&Wanted>,
    all: &[BuiltFixture],
    library: &FixtureLibrary,
    sha256: String,
    replaced: bool,
    now: &str,
) -> Option<FixtureSaved> {
    let first = made.asked.as_deref()?;
    let number = match wanted {
        Some(Wanted::Existing(n)) => NumberAsk::Existing { fixture_number: n.trim().into() },
        Some(Wanted::New) => saved::new_record(&made.id, first, &made.name),
        None if made.proshop.is_none() => saved::new_record(&made.id, first, &made.name),
        None => return None,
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

/// ProShop's answer to `b`'s own saves: those from the first that asked on. A fixture of the same
/// id deleted before that is never taken for it.
#[must_use]
pub fn answer<'a>(b: &BuiltFixture, answers: &'a [Answer]) -> Option<&'a Answer> {
    // As `saved::file_name` writes the time.
    let first: String = b.asked.as_deref()?.chars().filter(|c| *c != ':').collect();
    let own: Vec<String> = answers.iter().filter(|a| a.fixture == b.id && a.record.as_str() >= first.as_str()).map(|a| a.record.clone()).collect();
    latest_for(answers, &b.id, &own)
}

#[cfg(test)]
#[path = "number_tests.rs"]
mod tests;
