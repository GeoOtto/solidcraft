//! `print.compare_places`: where each dimension of a print goes when the print's dimensions are
//! settled together (`solidcraft_feature_print_dims`), beside where today's matching, one at a time,
//! puts it. The command only lists: nothing on the model or the print changes. Accepting takes a
//! dimension's place from here ([`together`]) when its own line or what its view counts from tells it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use serde_json::Value;
use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture_print::{LaidView, PrintAnnotation, PrintFace, PrintRecord, PrintRow, PrintSize, says_typical};
use solidcraft_feature_print_dims::{Answer, Dim, Drawn, Place, Waits, Why, settle, sharing};

use super::CommandSpec;
use super::print_faces::{Could, Stands, called_out};
use super::print_progress::{self, PRINT_STOPPED};
use crate::params::bad;
use crate::schema::print_features::{PrintLaidRowsParams, PrintPlaceSaid, PrintPlaceSeen, PrintSettled, PrintSettledRow};
use crate::schema::{TypedContract, output_schema_for};
use crate::{EngineError, Result, Session};

const CMD: &str = "print.compare_places";
const CONTRACT: TypedContract<PrintLaidRowsParams> = TypedContract::new();

pub static COMMANDS: &[CommandSpec] = &[CommandSpec::new(CMD, "Compare Print Places", crate::checked!("print.compare_places", compare_places))
    .icon("measure")
    .noundo()
    .read_only()
    .contract(&CONTRACT)
    .output(output_schema_for::<PrintSettled>)
    .params(
        "plane (the print's) → rows: [{number, text, status, today?, count?, together?, why, person?, left?, with?, lines?, seen?}], today and together (how many rows \
         each puts somewhere), reasons (rows for each why), sharing (rows of different sizes put at one place of one view), places: [{number, what \
         (length|round), size, from?, to?, along?, center?}], mm: the places on the part each callout goes to by today's matching and by settling a view's dimensions together, \
         by their numbers in `places`; none where it waits for a person; `person` is what they check whatever its place. Where one waits, `lines` are its own lines and `seen` its places on its view, from the middle of its words in letters. Only a list: nothing changes.",
    )];

fn compare_places(s: &mut Session, p: &Value) -> Result<Value> {
    let request: PrintLaidRowsParams = crate::schema::read(CMD, p)?;
    let record = s.doc.manufacture.prints.iter().find(|r| r.plane == request.plane);
    let record = record.ok_or_else(|| bad(CMD, format!("no print on annotation plane {}", request.plane)))?;
    let settled = settled(s, record);
    if print_progress::stopped() {
        return Err(bad(CMD, PRINT_STOPPED));
    }
    serde_json::to_value(settled).map_err(|e| EngineError::Other(e.to_string()))
}

/// The places of a print's dimensions, each once, numbered from 0.
#[derive(Default)]
struct Numbered {
    places: Vec<Stands>,
    /// Those of about one size, by it.
    by_size: HashMap<i64, Vec<u32>>,
}

impl Numbered {
    /// A size's drawer, wider than two equal ones can be apart.
    fn drawer(stands: &Stands) -> i64 {
        #[allow(clippy::cast_possible_truncation, reason = "a part's size in hundredths of a millimeter")]
        let at = (stands.size() * 100.0).round() as i64;
        at
    }

    fn of(&mut self, stands: &Stands) -> Option<u32> {
        let drawer = Self::drawer(stands);
        let near = (drawer - 1..=drawer + 1).filter_map(|d| self.by_size.get(&d)).flatten();
        let same = |n: &&u32| usize::try_from(**n).ok().and_then(|n| self.places.get(n)).is_some_and(|p| p.is(stands));
        if let Some(n) = near.into_iter().find(same) {
            return Some(*n);
        }
        let n = u32::try_from(self.places.len()).ok()?;
        self.places.push(*stands);
        self.by_size.entry(drawer).or_default().push(n);
        Some(n)
    }
}

/// The print with its accepted rows kept to the faces they were accepted on. An accepted row never
/// moves, and tells the others where it stands: one whose faces the part no longer has waits, and
/// one accepted with nothing to say which place it is for tells nothing.
fn with_accepted(s: &Session, record: &PrintRecord) -> PrintRecord {
    let mut record = record.clone();
    let Ok(st) = s.world_state() else { return record };
    let mut names: HashMap<String, Arc<Vec<String>>> = HashMap::new();
    // A changed model numbers its faces anew, so one is looked up by its name, where it was kept.
    let mut found = |f: &mut PrintFace| {
        let Some(name) = &f.name else { return true };
        let of = names.entry(f.body.clone()).or_insert_with(|| st.body(&f.body).map(solidcraft_doc::naming::face_names).unwrap_or_default());
        let Some(at) = of.iter().position(|n| n == name) else { return false };
        f.index = at;
        true
    };
    // One kept as a note is on no faces of its own.
    let on_faces = |r: &&mut PrintRow| r.accepted && !matches!(r.annotation, None | Some(PrintAnnotation::Note { .. }));
    for row in record.rows.iter_mut().filter(on_faces) {
        let Some(size) = row.size.as_mut() else { continue };
        size.candidates.truncate(1);
        size.by_hand = true;
        let Some(first) = size.candidates.first_mut() else { continue };
        if !first.faces.iter_mut().all(&mut found) {
            // Nothing of the old place is looked for: another face may stand there now.
            first.faces.clear();
            first.at.clear();
        }
    }
    record
}

/// A print's dimensions with every place each could be for, those numbered over the whole print.
struct Gathered {
    numbered: Numbered,
    /// Each one's row number, places and their numbers, in the order of `dims`.
    could: Vec<(u32, Could, Vec<Option<u32>>)>,
    dims: Vec<Dim>,
}

/// `record` as [`with_accepted`] gives it. Ends early when a person presses Stop: the caller asks.
fn gather(s: &Session, record: &PrintRecord) -> Gathered {
    let mut all = Gathered { numbered: Numbered::default(), could: Vec::new(), dims: Vec::new() };
    for (number, view, could) in super::print_views::could_be(s, record) {
        if print_progress::stopped() {
            break;
        }
        let Some(row) = record.rows.iter().find(|r| r.number == number) else { continue };
        let ids: Vec<Option<u32>> = could.places.iter().map(|p| all.numbered.of(&p.stands)).collect();
        all.dims.push(dim(row, view, &could, &ids));
        all.could.push((number, could, ids));
    }
    all
}

/// What the whole print says of where a dimension goes.
pub(super) enum Together {
    /// Its own line ends there, or its view counts from there to its line.
    At(Stands),
    /// It and these others can't all be where their lines put them.
    Clash(Vec<u32>),
}

/// A print's answers with what they were worked out from.
struct Kept {
    part: Weak<ModelState>,
    plane: u64,
    laid: Vec<LaidView>,
    print_lines: bool,
    /// The rows then waiting, as they were read and picked.
    rows: Vec<Waiting>,
    told: Rc<HashMap<u32, Together>>,
}

thread_local! {
    /// The answers for the print looked at last, for the list to show without working them out.
    static KEPT: RefCell<Option<Kept>> = const { RefCell::new(None) };
}

/// [`Together`] of each dimension the print's lines tell one place or a clash of, by its number.
/// Kept for [`together_kept`].
pub(super) fn together(s: &Session, record: &PrintRecord) -> Rc<HashMap<u32, Together>> {
    let all = gather(s, &with_accepted(s, record));
    let of = |(dim, answer): (&Dim, Answer)| {
        let told = match answer {
            Answer::At { places, why: Why::Drawn | Why::Counted } => {
                let [one] = places[..] else { return None };
                Together::At(*all.numbered.places.get(usize::try_from(one).ok()?)?)
            }
            Answer::Waits { why: Waits::Clash(with), .. } => Together::Clash(with.into_iter().filter(|n| *n != dim.number).collect()),
            _ => return None,
        };
        Some((dim.number, told))
    };
    let told: Rc<HashMap<_, _>> = Rc::new(all.dims.iter().zip(settle(&all.dims)).filter_map(of).collect());
    if let Ok(st) = s.world_state()
        && !print_progress::stopped()
    {
        let kept = Kept {
            part: Arc::downgrade(&st),
            plane: record.plane,
            laid: record.laid.clone(),
            print_lines: record.print_lines,
            rows: waiting(record).map(Waiting::of).collect(),
            told: told.clone(),
        };
        KEPT.with(|k| *k.borrow_mut() = Some(kept));
    }
    told
}

/// What a waiting row's answer comes from.
#[derive(PartialEq)]
struct Waiting {
    number: u32,
    text: String,
    on_page: (Option<u32>, Option<[f64; 4]>),
    /// Read from a scan, left off.
    scan: bool,
    left_off: bool,
    pointed: Option<PrintFace>,
    /// Its sizes and the faces they, or a person's pick, were measured on.
    size: Option<PrintSize>,
}

impl Waiting {
    fn of(row: &PrintRow) -> Self {
        Self {
            number: row.number,
            text: row.text.clone(),
            on_page: (row.page, row.area),
            scan: row.scan,
            left_off: row.left_off,
            pointed: row.pointed.clone(),
            size: row.size.clone(),
        }
    }

    fn is(&self, row: &PrintRow) -> bool {
        let read = self.number == row.number && self.text == row.text && self.on_page == (row.page, row.area);
        read && self.scan == row.scan && self.left_off == row.left_off && self.pointed == row.pointed && self.size == row.size
    }
}

fn waiting(record: &PrintRecord) -> impl Iterator<Item = &PrintRow> {
    record.rows.iter().filter(|r| !r.accepted)
}

/// The last answers of [`together`], when they are of this print on this part, laid as it was.
/// Accepting a row leaves the others' own lines as they are, so it doesn't end them; a waiting one
/// read or picked anew does.
pub(super) fn together_kept(s: &Session, record: &PrintRecord) -> Option<Rc<HashMap<u32, Together>>> {
    let st = s.world_state().ok()?;
    KEPT.with(|k| {
        let k = k.borrow();
        let kept = k.as_ref()?;
        let same = kept.plane == record.plane
            && kept.print_lines == record.print_lines
            && kept.laid == record.laid
            && kept.rows.iter().all(|k| record.rows.iter().any(|r| r.accepted && r.number == k.number || k.is(r)))
            && waiting(record).all(|r| kept.rows.iter().any(|k| k.number == r.number))
            && kept.part.upgrade().is_some_and(|part| Arc::ptr_eq(&part, &st));
        same.then(|| kept.told.clone())
    })
}

fn settled(s: &Session, record: &PrintRecord) -> PrintSettled {
    let record = &with_accepted(s, record);
    let Gathered { numbered, could, dims } = gather(s, record);
    let by_itself = |(number, could, ids): &(u32, Could, Vec<Option<u32>>)| {
        let row = record.rows.iter().find(|r| r.number == *number)?;
        Some((row, goes_today(row, could, ids), seen(could, ids)))
    };
    let today: Vec<_> = could.iter().filter_map(by_itself).collect();
    let answers = settle(&dims);
    let sharing = sharing(&dims, &answers);
    let rows = today.into_iter().zip(answers).map(|((row, today, seen), answer)| {
        let picked = matches!(answer, Answer::At { why: Why::Picked, .. });
        let (together, left, why, with) = match answer {
            Answer::At { places, why: Why::Picked } if row.accepted => (places, Vec::new(), "accepted there", Vec::new()),
            Answer::At { places, why } => (places, Vec::new(), at_word(why), Vec::new()),
            Answer::Waits { left, why } => {
                let word = if row.accepted && why == Waits::Nowhere { "what it was accepted on is gone" } else { waits_word(&why) };
                (Vec::new(), left, word, if let Waits::Clash(with) = why { with } else { Vec::new() })
            }
        };
        let status = row.size.as_ref().map(|z| z.status.clone()).unwrap_or_default();
        let count = row.size.as_ref().map(|z| called_out(z, z.candidates.first())).filter(|n| *n > 1);
        // A note for more holes than the part has is at all there are: the rest are missing, there or
        // on the print. Holes on one axis are one place here, so today's places count too. Lengths
        // from a round part's axis are one place whatever their number: never short.
        let round = |n: &u32| usize::try_from(*n).ok().and_then(|n| numbered.places.get(n)).is_some_and(|p| matches!(p, Stands::Round(_)));
        let candidate = row.size.as_ref().and_then(|z| z.candidates.first());
        let found = together.len().max(candidate.map_or(0, |c| c.places.len()));
        let short = count.filter(|n| !picked && together.first().is_some_and(round) && usize::try_from(*n).is_ok_and(|n| found < n));
        let short = short.map(|n| format!("{found} of {n} found"));
        let person: Vec<String> = for_a_person(row).map(str::to_owned).chain(short).collect();
        let person = (!person.is_empty()).then(|| person.join("; "));
        // What the print shows of it, for a person to find out why nothing tells which.
        let (lines, seen) = if left.is_empty() { Default::default() } else { seen };
        let text = row.text.clone();
        PrintSettledRow { number: row.number, text, status, today, count, together, why: why.to_owned(), person, left, with, lines, seen }
    });
    let rows: Vec<_> = rows.collect();
    let placed = |of: fn(&PrintSettledRow) -> &[u32]| rows.iter().filter(|r| !of(r).is_empty()).count();
    let (today, together) = (placed(|r| &r.today), placed(|r| &r.together));
    let mut reasons = std::collections::BTreeMap::new();
    rows.iter().for_each(|r| *reasons.entry(r.why.clone()).or_default() += 1);
    PrintSettled { rows, today, together, reasons, sharing, places: numbered.places.iter().zip(0..).map(|(p, n)| said(p, n)).collect() }
}

/// A row's own lines on its view, and where the lengths it could be for are there.
fn seen(could: &Could, ids: &[Option<u32>]) -> (Vec<[[f64; 2]; 2]>, Vec<PrintPlaceSeen>) {
    let place = |(p, id): (&super::print_faces::CouldBe, &Option<u32>)| {
        let (ends, at_zero) = p.seen?;
        Some(PrintPlaceSeen { place: (*id)?, ends, at_zero })
    };
    (could.lines.clone(), could.places.iter().zip(ids).filter_map(place).collect())
}

/// The places today's matching accepts a row at by itself; none where it waits.
fn goes_today(row: &PrintRow, could: &Could, ids: &[Option<u32>]) -> Vec<u32> {
    if row.size.as_ref().is_some_and(|z| z.status == "several" && !z.picked) {
        return Vec::new();
    }
    let known = |k: usize| could.places.get(k).is_some_and(|p| !p.beside);
    if let Some(told) = could.told.filter(|k| known(*k)) {
        return ids.get(told).copied().flatten().into_iter().collect();
    }
    let ids: Vec<Option<u32>> = ids.iter().enumerate().filter(|(k, _)| known(*k)).map(|(_, id)| *id).collect();
    let elsewhere = !ids.is_empty() && could.places.iter().filter(|p| !p.beside).all(|p| p.elsewhere);
    let count = row.size.as_ref().map_or(1, |z| called_out(z, z.candidates.first()));
    if elsewhere || could.cut || u32::try_from(ids.len()).is_ok_and(|n| n > count) {
        return Vec::new();
    }
    ids.iter().copied().flatten().collect()
}

/// What a person checks on a row whatever its place is: Accept all leaves it for them.
fn for_a_person(row: &PrintRow) -> impl Iterator<Item = &'static str> {
    let outside = row.size.as_ref().is_some_and(|z| z.status == "outside");
    let checks = [
        (row.scan, "read from a scan"),
        (outside, "outside the print's limits"),
        (row.asks_count(), "TYP with no count"),
        (row.tolerance_left().is_some(), "another tolerance on the print"),
    ];
    checks.into_iter().filter_map(|(is, what)| is.then_some(what))
}

fn dim(row: &PrintRow, view: Option<u64>, could: &Could, ids: &[Option<u32>]) -> Dim {
    let place = |(p, id): (&super::print_faces::CouldBe, &Option<u32>)| {
        let drawn = match (p.drawn, p.elsewhere) {
            (true, _) => Drawn::Here,
            (_, true) => Drawn::Elsewhere,
            _ => Drawn::Silent,
        };
        Some(Place { id: (*id)?, drawn, counted: p.counted })
    };
    let places: Vec<Place> = could.places.iter().zip(ids).filter_map(place).collect();
    let size = row.size.as_ref();
    let count = size.map_or(1, |z| called_out(z, z.candidates.first()));
    // Measured between faces a person picked: those alone are its places.
    let told = row.one_of.is_none() || !row.accepted;
    let picked = size.filter(|z| z.by_hand && told).and_then(|_| if let [one] = places[..] { Some(one.id) } else { None });
    let words = || row.text.split(|c: char| !c.is_alphanumeric());
    Dim {
        number: row.number,
        view,
        size: size.and_then(|z| z.nominal.or_else(|| z.candidates.first().map(|c| c.size))).unwrap_or_default(),
        count: usize::try_from(count).unwrap_or(1),
        // One off its size, or read from a picture, may be misread: it tells nothing of others.
        again: count > 1
            || !told
            || row.scan
            || size.is_some_and(|z| z.status == "outside")
            || row.text.trim_start().starts_with('(')
            || words().any(|w| w.eq_ignore_ascii_case("REF")),
        typical: says_typical(&row.text),
        cut: could.cut,
        picked,
        places,
    }
}

fn at_word(why: Why) -> &'static str {
    match why {
        Why::Picked => "a person picked it",
        Why::Drawn => "its line ends there",
        Why::Counted => "counted from where its view counts",
        Why::Only => "the only place of its size",
        Why::All => "for every place of its size",
    }
}

fn waits_word(why: &Waits) -> &'static str {
    match why {
        Waits::Nowhere => "no place of its size where its line is",
        Waits::Which => "nothing tells which",
        Waits::Left => "the only place left, the likely one first",
        Waits::Clash(_) => "clashes",
    }
}

fn said(stands: &Stands, number: u32) -> PrintPlaceSaid {
    let size = stands.size();
    match stands {
        Stands::Length(way, [lo, hi]) => {
            PrintPlaceSaid { number, what: "length".into(), size, along: Some((*way).into()), from: Some(*lo), to: Some(*hi), center: None }
        }
        Stands::Round(rim) => {
            PrintPlaceSaid { number, what: "round".into(), size, along: Some(rim.axis.into()), from: None, to: None, center: Some(rim.center.into()) }
        }
    }
}
