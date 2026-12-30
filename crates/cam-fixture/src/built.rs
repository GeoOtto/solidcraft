//! Fixtures built from other fixtures: a riser with two vises, each with its own jaws, saved and
//! picked as one (George, 2026-12-22; plan "Fixtures built from fixtures").
//!
//! A built fixture is a recipe ([`BuiltFixture`]): library fixtures, and other built fixtures, by
//! id, each on a joint point of another piece. [`expand`] turns it into ordinary uses for a setup's
//! workholding, so everything that reads workholding reads these too; [`from_uses`] makes one from
//! what stands in a setup. One file each, in the library folder's [`FOLDER`].

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use solidcraft_cam_model::{FixtureConfig, FixtureGroup, FixtureLibrary, FixtureUse, Frame, Mount, Opening, QuarterTurn};

use crate::place::{self, Placement};

/// The folder, inside the library's, that holds the built fixtures.
pub const FOLDER: &str = "built";
/// The file's format tag.
pub const FORMAT: &str = "millmold-built-fixture";
/// The file's version. A reader refuses a higher one; fields may be added within it.
pub const VERSION: u32 = 1;
/// The largest file read, in bytes.
pub const MAX_FILE_BYTES: usize = 1024 * 1024;
/// The most single fixtures one built fixture may come to, nested ones counted.
pub const MAX_PIECES: usize = 50;
/// The longest use id a setup takes, in bytes.
const MAX_USE_ID: usize = 64;
/// The longest name [`from_uses`] gives a piece: short enough that one inside another still fits.
const MAX_PIECE_NAME: usize = 24;
/// How deep built fixtures may stand inside one another.
pub const MAX_DEPTH: usize = 8;
/// A joint point has moved when its origin is further than this from where it was, mm.
const JOINT_TOL: f64 = 1e-6;

/// What a piece is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PieceOf {
    /// A library fixture, by id.
    Fixture(String),
    /// Another built fixture, by id.
    Built(String),
}

/// One piece of a built fixture.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    /// Its own name in the recipe; what stands on it names it. A piece inside a built piece is
    /// named `<piece>/<its piece>`.
    pub id: String,
    pub of: PieceOf,
    /// How it is set up. The first piece stands on the table and has no `on`; every other has one,
    /// naming another piece. Of a built piece only `on` is read: its own pieces keep theirs.
    pub config: FixtureConfig,
    /// The joint point it stands on, as it was when this was saved. It says which joint point was
    /// meant when the library's fixture gained or lost some since. `None` for a free place.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joint: Option<Frame>,
}

/// A number asked of ProShop and not answered yet. Its times are written as
/// [`crate::saved::is_time`] says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Asked {
    /// The number of a record ProShop has already; `None` asks for a new record.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub existing: Option<String>,
    /// When it first asked for anything: a new record is marked with it, so asking for one again,
    /// even after asking for another number, never makes a second.
    pub first: String,
    /// When this was asked: only the saves from then on ask it, so only their answers are its own.
    pub since: String,
    /// The last save that asked it. A problem ProShop had with an earlier one is not the answer
    /// to it: that one is still to come.
    pub last: String,
}

/// A fixture built from fixtures, as its file holds it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BuiltFixture {
    pub format: String,
    pub version: u32,
    pub id: String,
    pub name: String,
    /// Its record page in ProShop (`https://` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proshop: Option<String>,
    /// Its fixture number in ProShop, as ProShop answered it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    /// What it asked ProShop for and has no answer to yet. Every save repeats it, since the file
    /// the earlier record names has changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<Asked>,
    /// The bottom one first.
    pub pieces: Vec<Piece>,
}

/// A built fixture's uses, ready for a setup.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Expanded {
    /// The bottom one first, with no place yet. Every one with a seat is idle: the caller says
    /// which holds the stock.
    pub uses: Vec<FixtureUse>,
    /// What came in differently from how it was saved, in plain words.
    pub notes: Vec<String>,
}

fn named(what: &str, s: &str) -> Result<(), String> {
    if s.trim().is_empty() || s.chars().count() > 500 || s.chars().any(char::is_control) {
        return Err(format!("{what} must be text of 1 to 500 characters"));
    }
    Ok(())
}

/// The recipe alone: its ids, and that every piece but the first stands on another. Whether the
/// pieces exist is [`expand`]'s to say.
///
/// # Errors
/// What is wrong, in plain words.
pub fn check(b: &BuiltFixture) -> Result<(), String> {
    if b.format != FORMAT {
        return Err(format!("not a built fixture (its format is {:?})", b.format));
    }
    if b.version > VERSION {
        return Err("it was saved by a newer build".into());
    }
    if !id_is_valid(&b.id) {
        return Err("its id must be lower-case letters, digits and dashes, 64 at most".into());
    }
    named("its name", &b.name)?;
    if b.proshop.as_deref().is_some_and(|l| !crate::edit::proshop_link_is_valid(l)) {
        return Err("its ProShop link must start with https://".into());
    }
    if let Some(n) = &b.number {
        named("its fixture number", n)?;
    }
    if let Some(a) = &b.asked {
        if [&a.first, &a.since, &a.last].into_iter().any(|t| !crate::saved::is_time(t)) {
            return Err("the time it asked for a number is not written as 2026-12-22T14:05:09Z".into());
        }
        if let Some(n) = &a.existing {
            named("the fixture number it asked for", n)?;
        }
    }
    if b.pieces.is_empty() || b.pieces.len() > MAX_PIECES {
        return Err(format!("it must have 1 to {MAX_PIECES} pieces"));
    }
    for (i, p) in b.pieces.iter().enumerate() {
        if !id_is_valid(&p.id) {
            return Err(format!("piece {:?}: its id must be lower-case letters, digits and dashes, 64 at most", p.id));
        }
        if b.pieces.iter().take(i).any(|o| o.id == p.id) {
            return Err(format!("two pieces are named `{}`", p.id));
        }
        match (&p.config.on, i) {
            (Some(_), 0) => return Err(format!("`{}` is the bottom piece, so it can't stand on another", p.id)),
            (None, 1..) => return Err(format!("`{}` stands on nothing", p.id)),
            _ => {}
        }
        if let Some(at) = p.config.on.as_ref().and_then(|m| m.at.as_ref()).or(p.joint.as_ref()) {
            place::rigid(at, "piece's place").map_err(|e| e.0)?;
        }
    }
    Ok(())
}

/// An id that is safe as a file name on every PC: `two-v562m-on-4816`.
#[must_use]
pub fn id_is_valid(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && !id.starts_with('-')
        && !id.ends_with('-')
}

/// Reads one file.
///
/// # Errors
/// What is wrong with it, in plain words.
pub fn read(bytes: &[u8]) -> Result<BuiltFixture, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err("the file is too large to be a built fixture".into());
    }
    let b: BuiltFixture = serde_json::from_slice(bytes).map_err(|e| format!("not a built fixture: {e}"))?;
    check(&b)?;
    Ok(b)
}

/// The file's text.
///
/// # Errors
/// [`check`]'s, so nothing is written that would not read back.
pub fn write(b: &BuiltFixture) -> Result<String, String> {
    check(b)?;
    serde_json::to_string_pretty(b).map(|s| s + "\n").map_err(|e| e.to_string())
}

struct Expander<'a> {
    built: &'a [BuiltFixture],
    library: &'a FixtureLibrary,
    group: FixtureGroup,
    /// The built fixtures being opened, outermost first: one inside itself would never end.
    open: Vec<&'a str>,
    /// Pieces left out, by path: what stands on them goes too.
    left_out: BTreeSet<String>,
    /// Pieces read so far, in or left out: a recipe nested in itself many ways ends here.
    read: usize,
    out: Expanded,
}

impl<'a> Expander<'a> {
    /// Adds `b`'s pieces. `prefix` is the path in front of their ids; `on` is what `b` itself stands on.
    fn add(&mut self, b: &'a BuiltFixture, prefix: &str, on: Option<&Mount>) -> Result<(), String> {
        if self.open.contains(&b.id.as_str()) {
            return Err(format!("the built fixture `{}` is inside itself", b.id));
        }
        if self.open.len() >= MAX_DEPTH {
            return Err(format!("built fixtures stand inside one another more than {MAX_DEPTH} deep"));
        }
        self.open.push(&b.id);
        for p in &b.pieces {
            let path = format!("{prefix}{}", p.id);
            self.read += 1;
            // A built piece counts beside the pieces in it, so allow for the levels.
            if self.read > MAX_PIECES * 2 {
                return Err(format!("it comes to more than {MAX_PIECES} fixtures"));
            }
            if path.len() > MAX_USE_ID {
                return Err(format!("its pieces stand inside one another too deep: `{path}` is a longer name than a setup can keep"));
            }
            // Names in the recipe are its own: from the outside they start with where it is.
            let on = match &p.config.on {
                Some(m) => Some(Mount { fixture: format!("{prefix}{}", m.fixture), ..m.clone() }),
                None => on.cloned(),
            };
            if let Some(m) = &on
                && self.left_out.contains(&m.fixture)
            {
                self.leave_out(path, "what it stands on is not in");
                continue;
            }
            let on = self.on_joint(&path, on, p.joint.as_ref());
            match &p.of {
                PieceOf::Built(id) => match self.built.iter().find(|o| &o.id == id) {
                    Some(inner) => self.add(inner, &format!("{path}/"), on.as_ref())?,
                    None => self.leave_out(path, &format!("the library has no built fixture `{id}`")),
                },
                PieceOf::Fixture(id) => match self.library.fixtures.iter().find(|f| &f.id == id) {
                    Some(def) => {
                        self.out.uses.push(FixtureUse {
                            id: path,
                            def: def.clone(),
                            config: FixtureConfig { on, ..p.config.clone() },
                            at: None,
                            offset: None,
                            idle: def.seat.is_some(),
                            group: Some(self.group.clone()),
                            joined: None, joint: None,
                            piece: None,
                            jaws: None,
                        });
                        if self.out.uses.len() > MAX_PIECES {
                            return Err(format!("it comes to more than {MAX_PIECES} fixtures"));
                        }
                    }
                    None => self.leave_out(path, &format!("the library has no fixture `{id}`")),
                },
            }
        }
        self.open.pop();
        Ok(())
    }

    fn leave_out(&mut self, path: String, why: &str) {
        self.out.notes.push(format!("`{path}` was left out: {why}"));
        self.left_out.insert(path);
    }

    /// `on` as the library's fixture has it now. A joint point is known by where it was when this
    /// was saved, never by its number, which changes when another is taken out. One that is no
    /// longer there leaves the piece at its saved place, and that is said.
    fn on_joint(&mut self, path: &str, on: Option<Mount>, saved: Option<&Frame>) -> Option<Mount> {
        let mut m = on?;
        let (None, Some(was)) = (&m.at, saved) else { return Some(m) };
        let Some(parent) = self.out.uses.iter().find(|u| u.id == m.fixture) else { return Some(m) };
        let same = |now: &Frame| {
            let near = |a: &[f64; 3], b: &[f64; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= JOINT_TOL);
            near(&now.origin, &was.origin) && near(&now.x_axis, &was.x_axis) && near(&now.z_axis, &was.z_axis)
        };
        let joints = &parent.def.stations;
        if (m.station as usize).checked_sub(1).and_then(|k| joints.get(k)).is_some_and(same) {
            return Some(m);
        }
        match joints.iter().position(same).and_then(|k| u32::try_from(k + 1).ok()) {
            Some(now) => m.station = now,
            None => {
                self.out
                    .notes
                    .push(format!("`{path}`: the joint point it stood on is no longer on {}, so it stands where it was saved", parent.def.name));
                (m.station, m.at) = (0, Some(*was));
            }
        }
        Some(m)
    }
}

/// The uses of the built fixture `id`, picked into a setup as `group` (its name in the setup, from
/// [`FixtureUse::next_id`], so the ids of two picks never meet). A piece the library lacks is left
/// out with what stands on it, and said.
///
/// # Errors
/// There is no such built fixture, it is inside itself, too large, or none of it is left.
pub fn expand(id: &str, built: &[BuiltFixture], library: &FixtureLibrary, group: &str) -> Result<Expanded, String> {
    let b = built.iter().find(|b| b.id == id).ok_or_else(|| format!("the library has no built fixture `{id}`"))?;
    let group = FixtureGroup { id: group.into(), assembly: b.id.clone(), name: b.name.clone(), proshop: b.proshop.clone() };
    let prefix = format!("{}/", group.id);
    let mut e = Expander { built, library, group, open: Vec::new(), left_out: BTreeSet::new(), read: 0, out: Expanded::default() };
    e.add(b, &prefix, None)?;
    if e.out.uses.is_empty() {
        return Err(format!("none of `{id}` could be brought in: {}", e.out.notes.join("; ")));
    }
    Ok(e.out)
}

/// What a use keeps in a recipe: its jaws and turn, not how it held one job's stock.
fn kept(config: &FixtureConfig, on: Option<Mount>) -> FixtureConfig {
    FixtureConfig { opening: Opening::default(), grip: None, parallels: None, on, ..config.clone() }
}

/// A built fixture from the uses `ids` of a setup, where `placement` is that setup's. The one the
/// others stand on comes first; a piece standing loose is kept where it is against that one. A
/// picked built fixture whose pieces are all in `ids` and unchanged goes in as one piece.
///
/// # Errors
/// Nothing was picked, a use is not in the setup or not placed, or [`check`]'s.
pub fn from_uses(
    head: (&str, &str, Option<&str>),
    ids: &[&str],
    workholding: &[FixtureUse],
    placement: &Placement,
    built: &[BuiltFixture],
    library: &FixtureLibrary,
) -> Result<BuiltFixture, String> {
    let mut picked: Vec<&FixtureUse> = Vec::new();
    for id in ids {
        let u = workholding.iter().find(|u| u.use_id() == *id).ok_or_else(|| format!("fixture `{id}` is not in this setup"))?;
        if !picked.iter().any(|p| p.use_id() == u.use_id()) {
            picked.push(u);
        }
    }
    let has = |id: &str| picked.iter().any(|u| u.use_id() == id);
    let parent = |u: &FixtureUse| u.config.on.as_ref().filter(|m| has(&m.fixture)).cloned();
    // Bottom first, then what stands on what is already in.
    let bottoms: Vec<&FixtureUse> = picked.iter().copied().filter(|u| parent(u).is_none()).collect();
    // The bottom piece is the one most stand on, the first of them when they are even.
    let carries = |u: &FixtureUse| picked.iter().filter(|o| parent(o).is_some_and(|m| m.fixture == u.use_id())).count();
    let most = bottoms.iter().map(|u| carries(u)).max().unwrap_or(0);
    let bottom = *bottoms.iter().find(|u| carries(u) == most).ok_or("no fixture is picked, or they stand on each other in a ring")?;
    let mut order = vec![bottom];
    order.extend(bottoms.iter().copied().filter(|u| u.use_id() != bottom.use_id()));
    let mut at = 0;
    while let Some(under) = order.get(at).map(|u| u.use_id()) {
        order.extend(picked.iter().copied().filter(|u| parent(u).is_some_and(|m| m.fixture == under)));
        at += 1;
    }
    if order.len() != picked.len() {
        return Err("some of the fixtures stand on each other in a ring".into());
    }

    // Groups that go in whole.
    let whole = |g: &FixtureGroup| -> bool {
        let mine: Vec<&FixtureUse> = picked.iter().copied().filter(|u| u.group.as_ref().is_some_and(|o| o.id == g.id)).collect();
        let Ok(as_saved) = expand(&g.assembly, built, library, &g.id) else { return false };
        mine.len() < picked.len()
            && as_saved.notes.is_empty()
            && as_saved.uses.len() == mine.len()
            && as_saved.uses.iter().enumerate().all(|(i, s)| {
                mine.iter().any(|u| {
                    u.use_id() == s.use_id()
                        && u.def.id == s.def.id
                        && if i == 0 { kept(&u.config, None) == kept(&s.config, None) } else { kept(&u.config, u.config.on.clone()) == s.config }
                })
            })
    };
    let mut pieces: Vec<Piece> = Vec::new();
    // Use id -> its name in the recipe.
    let mut names: Vec<(&str, String)> = Vec::new();
    let mut groups: Vec<&str> = Vec::new();
    let loose = |u: &FixtureUse| -> Result<Mount, String> {
        let world = |f: Option<Frame>| f.ok_or_else(|| format!("fixture `{}` is not placed", u.use_id()));
        let mount = world(place::mount_place(workholding, placement, u.use_id()))?;
        let under = world(placement.fixtures.iter().find(|f| f.id == bottom.use_id()).map(|f| f.frame))?;
        let rigid = |f: &Frame| place::rigid(f, "place").map_err(|e| e.0);
        let free = place::frame_of(&rigid(&mount)?.then(&rigid(&under)?.inverse()));
        Ok(Mount { fixture: bottom.use_id().to_string(), station: 0, turn: QuarterTurn::R0, at: Some(free) })
    };
    for u in &order {
        let group = u.group.as_ref().filter(|g| whole(g));
        if let Some(g) = group {
            if groups.contains(&g.id.as_str()) {
                continue;
            }
            groups.push(&g.id);
        }
        let on = if u.use_id() == bottom.use_id() {
            None
        } else {
            let m = match parent(u) {
                Some(m) => m,
                None => loose(u)?,
            };
            Some(m)
        };
        let joint = on.as_ref().filter(|m| m.at.is_none()).and_then(|m| {
            let p = picked.iter().find(|p| p.use_id() == m.fixture)?;
            p.def.stations.get((m.station as usize).checked_sub(1)?).copied()
        });
        let on = match on {
            None => None,
            Some(m) => {
                let fixture = names.iter().find(|(id, _)| *id == m.fixture).map(|(_, n)| n.clone());
                Some(Mount { fixture: fixture.ok_or_else(|| format!("what `{}` stands on is not in the built fixture", u.use_id()))?, ..m })
            }
        };
        let (of, wanted) = match group {
            Some(g) => (PieceOf::Built(g.assembly.clone()), g.assembly.as_str()),
            None => (PieceOf::Fixture(u.def.id.clone()), u.def.id.as_str()),
        };
        let taken: Vec<&str> = pieces.iter().map(|p| p.id.as_str()).collect();
        let id = FixtureUse::next_id(&short(&plain_id(wanted), MAX_PIECE_NAME), &taken);
        match group {
            Some(g) => {
                let inside = format!("{}/", g.id);
                for o in picked.iter().filter(|o| o.group.as_ref().is_some_and(|x| x.id == g.id)) {
                    let rest = o.use_id().strip_prefix(&inside).unwrap_or(o.use_id());
                    names.push((o.use_id(), format!("{id}/{rest}")));
                }
            }
            None => names.push((u.use_id(), id.clone())),
        }
        pieces.push(Piece { id, of, config: kept(&u.config, on), joint });
    }
    let (id, name, proshop) = head;
    let b = BuiltFixture {
        format: FORMAT.into(),
        version: VERSION,
        id: id.into(),
        name: name.into(),
        proshop: proshop.map(Into::into),
        number: None,
        asked: None,
        pieces,
    };
    check(&b)?;
    Ok(b)
}

/// The first `most` bytes of the plain id `id`, not ending in a dash.
fn short(id: &str, most: usize) -> String {
    let cut = id.get(..most).unwrap_or(id).trim_end_matches('-');
    if cut.is_empty() { "fixture".into() } else { cut.into() }
}

/// `text` as an id: lower case, every run of anything else one dash.
#[must_use]
pub fn plain_id(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().map(|c| c.to_ascii_lowercase()) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(56);
    let out = out.trim_end_matches('-');
    if out.is_empty() { "fixture".into() } else { out.into() }
}
