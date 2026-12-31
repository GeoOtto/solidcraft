//! A library vise, riser or plate that a person changed in the design, put in the library: as a new
//! fixture, or for the one it was. Only when it is asked for: the design's own copy never writes there.
//!
//! The changed bodies keep the library file's axes whatever the setup does with the jaws
//! ([`super::manufacture_fixture_from_file`]), so the new file is the old one with those bodies in
//! place of the ones they were. The old file stays: jobs saved before name it. What the library says in
//! numbers of the fixture (where the jaws hold, their floor and height, its named places) was
//! measured on the old bodies, so a change that moved any of it is refused.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use solidcraft_cam_fixture as fixture;
use solidcraft_cam_fixture::place::{SeatLine, frame_of, rigid, seat_lines};
use solidcraft_doc::manufacture::model::{ChangedPart, DatumKind, FixtureDatum, FixtureDef, FixturePart, JawSet, ModelRef, PartRole, PieceRead};
use solidcraft_kernel::{Body, ExportBody, ExportProduct, StepHeader, StepImport};
use solidcraft_math::Vec3;

use super::CommandSpec;
use super::manufacture_fixture_edit::{add_new, change_library, keep_model};
use super::manufacture_fixture_from_file::{SAME_PLACE, changed_parts, face_moved};
use super::manufacture_fixture_piece::{ROLLED_BACK, flat_faces, kept, placement, rolled_back};
use super::manufacture_fixture_solids::{can_replace, frame_matrix, read_model_for_picture, same_but_bodies, same_fixture, sha256_hex};
use super::manufacture_fixtures::read_library;
use super::manufacture_new_plate::{file_for, id_for};
use super::manufacture_same_part::same_part;
use crate::params::bad;
use crate::schema::manufacture_fixtures::*;
use crate::schema::{TypedContract, output_schema_for};
use crate::{Result, Session};

const CMD: &str = "cam.fixtures.changed_to_library";
const CHANGED: TypedContract<FixtureChangedToLibraryParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] =
    &[CommandSpec::new("cam.fixtures.changed_to_library", "Save Fixture to the Library", crate::checked!("cam.fixtures.changed_to_library", save))
        .icon("save")
        .contract(&CHANGED)
        .output(output_schema_for::<FixtureChangedInLibrary>)
        .noundo()
        .doc_only()
        .params("folder; setup; fixture: its id in the setup; name (a new fixture) or replace: true (for every job) → fixture: the library's, replaced, bottom_gone, points_gone, made_from_older")];

type Words<T> = std::result::Result<T, String>;

/// A part of the fixture a person changed, with its bodies as they are now.
struct Part {
    changed: ChangedPart,
    now: Arc<StepImport>,
    /// The jaw it is on: the moving one, or the fixed. `None`: the fixture itself.
    jaw: Option<bool>,
}

/// A changed fixture as the design has it, ready to be written on any thread: reading a real vise and
/// writing it takes seconds.
pub struct Changed {
    folder: PathBuf,
    def: FixtureDef,
    parts: Vec<Part>,
}

/// Fixture `use_id` of setup `setup` as a person changed it, for [`Changed::save`].
///
/// # Errors
/// Nobody changed it, or it can't be told what it is now, in words.
pub fn changed(s: &Session, folder: &str, setup: &str, use_id: &str) -> Words<Changed> {
    let at = s.doc.manufacture.setup(setup).ok_or_else(|| format!("no setup {setup:?}"))?;
    if rolled_back(s) {
        return Err(ROLLED_BACK.into());
    }
    let now = super::manufacture_stock_joint::follow(s, at);
    let u = now.workholding.iter().find(|u| u.use_id() == use_id).ok_or_else(|| format!("the setup has no fixture {use_id:?}"))?;
    let piece = u.piece.as_ref().filter(|p| p.is_from_file()).ok_or("it isn't a library fixture that is in the design")?;
    if let Some(PieceRead::Lost { why }) = &piece.read {
        return Err(why.clone());
    }
    let changed = changed_parts(u);
    if changed.is_empty() {
        return Err("nobody changed it in the design: the library has it already".into());
    }
    let fitted = placement(s, &now).and_then(|p| p.fixtures.into_iter().find(|f| f.id == use_id)).and_then(|f| f.jaw_set);
    let on = u.def.jaw_sets.iter().find(|j| Some(&j.name) == fitted.as_ref());
    let own: Vec<u64> = piece.components().collect();
    if let Some(o) = s.doc.occurrences.iter().find(|o| own.contains(&o.parent) && !own.contains(&o.component)) {
        return Err(format!("the component {:?} was put in it, and only its own bodies are saved: move that one's bodies into it first", o.name));
    }
    let part = |c: &ChangedPart| {
        if let Some(why) = &c.doubt {
            return Err(why.clone());
        }
        if c.set.is_some() && on.is_some_and(|j| j.pair.is_some()) {
            return Err("two different jaws are on it: put the changed one on both sides first, so you see what is saved".into());
        }
        if let Some(set) = c.set.as_ref().filter(|s| Some(*s) != fitted.as_ref()) {
            return Err(format!("its {set} jaws were changed too: fit them first, so you see what is saved"));
        }
        // Jaws of its own that the fitted ones took the place of.
        if let Some(set) = on.filter(|j| c.set.is_none() && c.names.iter().any(|n| j.replaces.contains(n))) {
            return Err(format!("the jaws under its {} jaws were changed too: take those off first, so you see what is saved", set.name));
        }
        let import = c.model.as_ref().and_then(kept).unwrap_or_else(|| Err("it was not read".into()))?;
        let is = |m: &&solidcraft_doc::manufacture::model::PieceChild| m.names == c.names && m.made == c.made && m.set == c.set;
        Ok(Part { changed: c.clone(), now: import, jaw: piece.moving.iter().find(is).map(|m| m.moves) })
    };
    let parts = changed.iter().map(part).collect::<Words<Vec<Part>>>()?;
    Ok(Changed { folder: PathBuf::from(folder), def: u.def.clone(), parts })
}

/// A model file of the fixture's and its bodies, in the file's order.
struct File {
    was: ModelRef,
    bodies: Vec<InFile>,
    /// Whether a person changed one of them.
    new: bool,
}

struct InFile {
    name: String,
    body: Body,
    color: Option<[f32; 3]>,
}

/// What the library has now.
pub struct Saved {
    pub def: FixtureDef,
    pub replaced: bool,
    /// Its bottom, and its joint points from 1, that have no flat face any more.
    pub bottom_gone: bool,
    pub points_gone: Vec<u32>,
    /// It was saved as a new one and the one it was is another in the library since: the new one has
    /// the numbers of the setup's copy, not the library's of now.
    pub made_from_older: bool,
}

/// Whether the library's `now` differs from the setup's `copy` only in the bodies of its model files.
pub fn only_other_bodies(now: &FixtureDef, copy: &FixtureDef) -> bool {
    !same_fixture(now, copy) && same_but_bodies(now, copy)
}

impl Changed {
    /// Writes it in the library as a new fixture called `name`, or (`None`) for the one it was.
    ///
    /// # Errors
    /// What the library says of it isn't true any more, or it can't be written, in words. The library is
    /// then as it was; a model file that was written already is one no fixture names.
    pub fn save(self, name: Option<&str>) -> Result<Saved> {
        let words = |e: String| bad(CMD, e);
        let name = name.map(str::trim);
        if name.is_some_and(str::is_empty) {
            return Err(words("give the new fixture a name".into()));
        }
        let folder = self.folder.to_string_lossy().into_owned();
        let library = read_library(CMD, &folder, false)?.imported.library.fixtures;
        let of_now = library.iter().find(|f| f.id == self.def.id);
        let made_from_older = name.is_some() && of_now.is_some_and(|now| !can_replace(now, &self.def));
        let mut def = self.def.clone();
        match name {
            // A name taken already is numbered, never refused.
            Some(name) => {
                let free = |n: &String| !library.iter().any(|f| f.name.trim().eq_ignore_ascii_case(n));
                let mut names = std::iter::once(name.to_string()).chain((2..=library.len() + 2).map(|k| format!("{name} ({k})")));
                def.name = names.find(free).ok_or_else(|| words(format!("the library already has a fixture named {name:?}")))?;
                def.id = id_for(&def.name, &library.iter().map(|f| f.id.as_str()).collect::<Vec<_>>());
                def.source = "Changed in Millmold".into();
                (def.nickname, def.proshop) = (None, None);
            }
            None => still_the_same(of_now, &self.def).map(|now| def = now.clone()).map_err(words)?,
        }
        let mut files = self.files().map_err(words)?;
        let was = Whole::of(&self.def, &files);
        for part in &self.parts {
            put_in(&mut def, &mut files, part).map_err(words)?;
        }
        def.parts.retain(|p| !p.bodies.is_empty());
        let now = Whole::of(&def, &files);
        still_true(&self.def, &was, &now).map_err(words)?;
        let (bottom_gone, points_gone) = faces_gone(&def, &was, &now);
        let texts = files.iter().filter(|f| f.new).map(|f| Ok((f.was.clone(), self.text(&def, f)?))).collect::<Words<Vec<_>>>().map_err(words)?;
        let named = |sha: &str, path: String| ModelRef { path, sha256: sha.to_string() };
        // Held to the library's rules before anything is written.
        let mut trial = def.clone();
        for (was, (file, sha, _)) in &texts {
            point_at(&mut trial, was, &named(sha, format!("vises/{file}")), &self.parts);
        }
        fixture::check_fixture(&trial).map_err(|e| words(e.to_string()))?;
        for (was, (file, sha, text)) in &texts {
            let path = keep_model(CMD, &self.folder, def.kind, file, text.as_bytes())?.0;
            point_at(&mut def, was, &named(sha, path), &self.parts);
        }
        if name.is_some() {
            add_new(CMD, &folder, &def)?;
        } else {
            let new = &def;
            def = change_library(CMD, &folder, |library| {
                let old = library.fixtures.iter_mut().find(|f| f.id == new.id);
                still_the_same(old.as_deref(), &self.def)?;
                let old = old.ok_or_else(gone)?;
                // Its name, nickname and saved setups may be another PC's of a moment ago.
                let now = FixtureDef { model: new.model.clone(), parts: new.parts.clone(), jaw_sets: new.jaw_sets.clone(), ..old.clone() };
                *old = now.clone();
                Ok(now)
            })?;
        }
        Ok(Saved { def, replaced: name.is_none(), bottom_gone, points_gone, made_from_older })
    }

    /// The fixture's model files, as the library has them.
    fn files(&self) -> Words<Vec<File>> {
        let mut out: Vec<File> = Vec::new();
        let sets = self.def.jaw_sets.iter().filter_map(|j| j.model.as_ref());
        for m in std::iter::once(&self.def.model).chain(sets) {
            if out.iter().any(|f| f.was == *m) {
                continue;
            }
            let import = read_model_for_picture(&self.folder, m).ok_or_else(|| format!("{:?} can't be read from the fixture library now", m.path))?;
            if import.bodies.iter().any(|b| b.refused.is_some()) {
                return Err(format!("{:?} has a body that can't be read whole, so it can't be written again", m.path));
            }
            let bodies = import.bodies.iter().map(|b| InFile { name: b.name.clone(), body: b.body.clone(), color: b.color }).collect();
            out.push(File { was: m.clone(), bodies, new: false });
        }
        Ok(out)
    }

    /// `file` of `def` as a STEP file: its name, its hash and its text, read back and held to its bodies.
    fn text(&self, def: &FixtureDef, file: &File) -> Words<(String, String, String)> {
        let set = def.jaw_sets.iter().find(|j| j.model.as_ref() == Some(&file.was)).filter(|_| file.was != self.def.model);
        let title = set.map_or_else(|| def.name.clone(), |j| format!("{} {}", def.name, j.name));
        let bodies = file.bodies.iter().map(|b| ExportBody { name: b.name.clone(), body: &b.body, color: b.color }).collect();
        let product = ExportProduct { name: title.clone(), bodies, children: Vec::new() };
        // Nothing of the job goes in a file every PC shares.
        let header = StepHeader { file_name: title.clone(), ..StepHeader::default() };
        let text = solidcraft_kernel::step_export_products(&[product], 0, &header).map_err(|e| e.to_string())?;
        let back = solidcraft_kernel::step_import_shared(&text).map_err(|e| e.to_string())?;
        let same = back.bodies.len() == file.bodies.len()
            && back.bodies.iter().zip(&file.bodies).all(|(a, b)| a.name == b.name && a.refused.is_none() && as_written(&a.body, &b.body));
        if !same {
            return Err("its new file doesn't read back as the same bodies, so nothing was saved".into());
        }
        let name = file_for(&title).ok_or("give it a name with letters or digits")?;
        Ok((name, sha256_hex(text.as_bytes()), text))
    }
}

/// Whether `back`, read from the new file, is `body`.
fn as_written(back: &Body, body: &Body) -> bool {
    if same_part(back, body) {
        return true;
    }
    let near = |a: f64, b: f64, by: f64| (a - b).abs() <= by;
    let (Ok(a), Ok(b)) = (back.exact_bounds(), body.exact_bounds()) else { return false };
    let corners = [(a.min.x, b.min.x), (a.min.y, b.min.y), (a.min.z, b.min.z), (a.max.x, b.max.x), (a.max.y, b.max.y), (a.max.z, b.max.z)];
    let (Some(va), Some(vb)) = (back.volume_at(0.0), body.volume_at(0.0)) else { return false };
    back.face_count() == body.face_count() && corners.iter().all(|(a, b)| near(*a, *b, WRITTEN)) && near(va, vb, WRITTEN * vb.abs().max(1.0))
}

/// How far a number may move by being written and read, mm (and of a volume, for one of 1).
const WRITTEN: f64 = 1e-6;

fn gone() -> String {
    "it was removed from the fixture library meanwhile: save it as a new one".into()
}

/// The library's entry `now`, when it is still the fixture `copy` that the setup was made with.
fn still_the_same<'a>(now: Option<&'a FixtureDef>, copy: &FixtureDef) -> Words<&'a FixtureDef> {
    let now = now.ok_or_else(gone)?;
    if !can_replace(now, copy) {
        return Err(
            "the library's one was changed since this setup got it: save yours as a new one, or use the library's copy and change that".into()
        );
    }
    Ok(now)
}

/// Points what `def` took from the file `was` at `new`. A jaw set with a file of its own that nobody
/// changed keeps it, also when another set, changed, had the same one.
fn point_at(def: &mut FixtureDef, was: &ModelRef, new: &ModelRef, parts: &[Part]) {
    let own = |j: &JawSet| parts.iter().any(|p| p.changed.set.as_ref() == Some(&j.name));
    for j in def.jaw_sets.iter_mut().filter(|j| j.model.as_ref() == Some(was) && own(j)) {
        j.model = Some(new.clone());
    }
    if def.model == *was {
        def.model = new.clone();
    }
}

/// Puts the changed bodies of `part` in its file in place of those it had, and what was taken off or
/// added in the lists of `def` that name the file's bodies.
fn put_in(def: &mut FixtureDef, files: &mut [File], part: &Part) -> Words<()> {
    let c = &part.changed;
    let file = files.iter_mut().find(|f| f.was.sha256 == c.made).ok_or("it was brought in from another file than the library names now")?;
    file.new = true;
    let mut added = Vec::new();
    let mut colors = None;
    for (name, b) in c.bodies.iter().zip(&part.now.bodies) {
        match file.bodies.iter_mut().find(|f| f.name == *name && c.names.contains(name)) {
            Some(f) => {
                f.body = b.body.clone();
                colors = colors.or(f.color);
            }
            None => added.push(b.body.clone()),
        }
    }
    let off: Vec<&String> = c.names.iter().filter(|n| !c.bodies.contains(n)).collect();
    file.bodies.retain(|f| !off.contains(&&f.name));
    let mut new = Vec::new();
    for body in added {
        // Not the name it has in the design, which can say whose job it is.
        let name = (1..).map(|k| format!("Added {k}")).find(|n| !file.bodies.iter().any(|f| f.name == *n)).unwrap_or_default();
        file.bodies.push(InFile { name: name.clone(), body, color: colors });
        new.push(name);
    }
    let own_file = |j: &JawSet| j.model.is_some();
    // Which lists name this file's bodies: the fixture's own, or those of the one set with this file.
    let of_set = c.set.as_ref().and_then(|n| def.jaw_sets.iter().position(|j| j.name == *n && own_file(j)));
    if of_set.is_none() {
        def.parts.iter_mut().for_each(|p| p.bodies.retain(|b| !off.contains(&b)));
    }
    for (_, j) in def.jaw_sets.iter_mut().enumerate().filter(|(i, j)| if own_file(j) { of_set == Some(*i) } else { of_set.is_none() }) {
        j.fixed_bodies.retain(|b| !off.contains(&b));
        j.moving_bodies.retain(|b| !off.contains(&b));
    }
    if of_set.is_none() {
        // What was added to a jaw goes off with it when a set takes its place.
        let with_it = if part.jaw.is_some() && c.set.is_none() { new.as_slice() } else { &[] };
        for j in &mut def.jaw_sets {
            if j.replaces.iter().any(|b| c.names.contains(b)) {
                j.replaces.extend(with_it.iter().cloned());
            }
            j.replaces.retain(|b| !off.contains(&b));
        }
    }
    if new.is_empty() {
        return Ok(());
    }
    if let Some(set) = &c.set {
        let j = def.jaw_sets.iter_mut().find(|j| j.name == *set).ok_or_else(|| format!("the library's fixture has no {set} jaws any more"))?;
        if part.jaw == Some(true) { &mut j.moving_bodies } else { &mut j.fixed_bodies }.extend(new);
        return Ok(());
    }
    let role = match part.jaw {
        Some(true) => PartRole::MovingJaw,
        Some(false) => PartRole::FixedJaw,
        None => PartRole::Base,
    };
    // The one its other bodies are in, else one that moves as it does.
    let its = def.parts.iter().position(|p| p.bodies.iter().any(|b| c.names.contains(b)));
    match its.or_else(|| def.parts.iter().position(|p| p.role == role)).and_then(|i| def.parts.get_mut(i)) {
        Some(p) => p.bodies.extend(new),
        None => def.parts.push(FixturePart { name: "added".into(), bodies: new, role }),
    }
    Ok(())
}

/// A fixture's bodies in its own axes: what is there with each jaw set fitted, and with none.
struct Whole {
    fitted: Vec<Words<Fitted>>,
}

#[derive(Clone, Default)]
struct Fitted {
    moving: Vec<Body>,
    still: Vec<Body>,
}

impl Fitted {
    fn all(&self) -> Vec<Body> {
        self.still.iter().chain(&self.moving).cloned().collect()
    }
}

impl Whole {
    /// The one with no jaw set fitted first, then each set in the order of `def`.
    fn of(def: &FixtureDef, files: &[File]) -> Whole {
        Whole { fitted: std::iter::once(None).chain(def.jaw_sets.iter().map(Some)).map(|set| fitted(def, set, files)).collect() }
    }
}

fn fitted(def: &FixtureDef, set: Option<&JawSet>, files: &[File]) -> Words<Fitted> {
    let find = |model: &ModelRef, name: &str| {
        let file = files.iter().find(|f| f.was == *model);
        file.and_then(|f| f.bodies.iter().find(|b| b.name == name)).map(|b| b.body.clone()).ok_or_else(|| format!("{name:?} is not in its file"))
    };
    let mut out = Fitted::default();
    let plates = |b: &&String| def.jaw_sets.iter().any(|j| j.model.is_none() && (j.fixed_bodies.contains(b) || j.moving_bodies.contains(b)));
    for p in &def.parts {
        for b in p.bodies.iter().filter(|b| !set.is_some_and(|s| s.replaces.contains(b)) && !plates(b)) {
            if p.role == PartRole::MovingJaw { &mut out.moving } else { &mut out.still }.push(find(&def.model, b)?);
        }
    }
    let Some(set) = set else { return Ok(out) };
    let at = match (&set.model, &set.frame) {
        (Some(_), Some(f)) => Some(frame_matrix(&frame_of(&rigid(f, "jaw set").map_err(|e| e.0)?))),
        _ => None,
    };
    for (names, moving) in [(&set.fixed_bodies, false), (&set.moving_bodies, true)] {
        for b in names {
            let body = find(set.model.as_ref().unwrap_or(&def.model), b)?;
            let body = match at {
                Some(at) => solidcraft_kernel::transform_matrix(&body, at).map_err(|e| e.to_string())?,
                None => body,
            };
            if moving { &mut out.moving } else { &mut out.still }.push(body);
        }
    }
    Ok(out)
}

/// Whether every number the library has of `def` that was measured on its bodies, `was`, is still so on
/// them as they are, `now`: where the jaws hold with each set fitted, from their floor to their top and from
/// end to end, and its named places.
fn still_true(def: &FixtureDef, was: &Whole, now: &Whole) -> Words<()> {
    let sets = std::iter::once(None).chain(def.jaw_sets.iter().map(Some));
    for ((set, was), now) in sets.zip(&was.fitted).zip(&now.fitted) {
        let Some(seat) = set.and_then(|s| s.seat).or(def.seat) else { continue };
        let (was, now) = (was.as_ref().map_err(Clone::clone)?, now.as_ref().map_err(Clone::clone)?);
        let lines = seat_lines(&seat, def.slide.as_ref(), set.and_then(|s| s.grip_inset).unwrap_or(0.0)).map_err(|e| e.0)?;
        if let Some(l) = lines.iter().find(|l| moved(l, was, now)) {
            let with = set.map(|s| format!(" with the {} jaws fitted", s.name)).unwrap_or_default();
            let what = if l.moving.is_none() { "what the stock sits on isn't" } else { "a jaw's holding face isn't" };
            return Err(format!("{what} where the library says{with}, so its numbers would be wrong. This can't be saved yet"));
        }
    }
    let every = |w: &Whole| -> Vec<Words<Vec<Body>>> { w.fitted.iter().map(|f| f.as_ref().map(Fitted::all).map_err(Clone::clone)).collect() };
    for (was, now) in every(was).into_iter().zip(every(now)) {
        let (was, now) = (was?, now?);
        if let Some(d) = def.datums.iter().find(|d| place_moved(d, &was, &now)) {
            return Err(format!("its named place {:?} isn't where the library says any more. This can't be saved yet", d.name));
        }
    }
    Ok(())
}

fn hit(bodies: &[&Body], from: [f64; 3], toward: [f64; 3]) -> Option<f64> {
    let v = |a: [f64; 3]| Vec3::new(a[0], a[1], a[2]);
    bodies.iter().filter_map(|b| b.raycast_face(v(from), v(toward))).map(|(far, _)| far).min_by(f64::total_cmp)
}

/// Whether what `line` meets first isn't where it was.
fn moved(line: &SeatLine, was: &Fitted, now: &Fitted) -> bool {
    let of = |f: &Fitted| {
        let bodies: Vec<&Body> = match line.moving {
            Some(true) => f.moving.iter().collect(),
            Some(false) => f.still.iter().collect(),
            None => f.still.iter().chain(&f.moving).collect(),
        };
        hit(&bodies, line.from, line.toward)
    };
    match (of(was), of(now)) {
        (Some(was), Some(now)) => (was - now).abs() >= SAME_PLACE,
        (None, None) => false,
        _ => true,
    }
}

/// How far round a named hole's middle its wall is looked for, mm.
const HOLE_WALL: f64 = 100.0;

/// Whether the metal the named place `d` was put on moved.
fn place_moved(d: &FixtureDatum, was: &[Body], now: &[Body]) -> bool {
    let Ok(at) = rigid(&d.frame, "datum") else { return true };
    let arr = |v: Vec3| [v.x, v.y, v.z];
    if face_moved((arr(at.shift), arr(at.z)), was, now).is_some() {
        return true;
    }
    if d.kind == DatumKind::Plane {
        return false;
    }
    // A hole or a corner: what stands round it, just in and just out of it.
    let (was, now): (Vec<&Body>, Vec<&Body>) = (was.iter().collect(), now.iter().collect());
    [-1.0, 0.0, 1.0].iter().any(|up| {
        [at.x, at.y, at.x * -1.0, at.y * -1.0].iter().any(|d| {
            let from = arr(at.shift + at.z * *up);
            let near = |b: &[&Body]| hit(b, from, arr(*d)).filter(|far| *far <= HOLE_WALL);
            match (near(&was), near(&now)) {
                (Some(a), Some(b)) => (a - b).abs() >= SAME_PLACE,
                (None, None) => false,
                _ => true,
            }
        })
    })
}

/// Whether the bottom of `def` has no flat face any more, and which of its joint points, from 1.
fn faces_gone(def: &FixtureDef, was: &Whole, now: &Whole) -> (bool, Vec<u32>) {
    let flat = |w: &Whole| w.fitted.iter().filter_map(|f| f.as_ref().ok()).flat_map(|f| flat_faces(f.still.iter())).collect::<Vec<_>>();
    let (was, now) = (flat(was), flat(now));
    let gone = |at| fixture::on_a_flat_face(at, &was) && !fixture::on_a_flat_face(at, &now);
    let points = (1..).zip(&def.stations).filter(|(_, at)| gone(at)).map(|(n, _)| n).collect();
    (def.mounts.first().is_some_and(gone), points)
}

fn save(s: &mut Session, p: &Value) -> Result<Value> {
    let r: FixtureChangedToLibraryParams = crate::schema::read(CMD, p)?;
    if r.name.is_some() == r.replace {
        return Err(bad(CMD, "give a `name` for a new fixture, or `replace`: true"));
    }
    super::manufacture_fixtures::library_path(CMD, &r.folder)?;
    let saved = changed(s, &r.folder, &r.setup, &r.fixture).map_err(|e| bad(CMD, e))?.save(r.name.as_deref())?;
    Ok(json!({ "fixture": saved.def, "replaced": saved.replaced, "bottom_gone": saved.bottom_gone, "points_gone": saved.points_gone,
        "made_from_older": saved.made_from_older }))
}

#[cfg(test)]
#[path = "manufacture_fixture_to_library_tests.rs"]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests;
