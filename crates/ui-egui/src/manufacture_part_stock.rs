//! A fixed-size stock's boxes filled with the size ProShop has for the part (George, 2026-12-23:
//! "they should fill from proshop"), read from the small file the shop's tools leave beside the
//! part (`cam-sheet/PART-STOCK.md`). The drive is read once, beside the window; nothing waits on
//! it, and with no file the part's own size is used as before. A size typed over stays.

use std::sync::{Arc, OnceLock};

use solidcraft_engine::cmd::manufacture_output::JobContext;
use solidcraft_engine::cmd::manufacture_output::part_stock::{self, PartStock, RowsFrom, StockRow, StockShape};

use crate::SolveApp;
use crate::manufacture_stock::StockType;

/// How many times, 2 seconds apart, a file that isn't there is looked for again.
const TRIES_FOR_A_NEW_FILE: usize = 4;

type Read = Result<Option<PartStock>, String>;

/// What the drive answered: the file, and with no file whether the folder of all the customers
/// could be seen at all.
#[derive(Clone, Debug)]
struct Answer {
    read: Read,
    away: Option<String>,
}

impl Answer {
    #[cfg(not(target_arch = "wasm32"))]
    fn of(path: &std::path::Path) -> Self {
        let read = part_stock::read(path);
        // The file is in a folder of the part's, in the customer's, in the shop's.
        let customers = path.ancestors().nth(4).filter(|_| !matches!(read, Ok(Some(_))));
        Self { away: customers.filter(|c| !c.is_dir()).map(|c| c.display().to_string()), read }
    }
}

/// Where the button that gets ProShop's sizes stands.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Asked {
    #[default]
    No,
    /// Pressed, and the drive hasn't answered.
    Waits,
    /// Answered: the sizes go in the boxes, typed or not.
    Take,
    /// Settled: what there wasn't is said until it is pressed again.
    Done,
}

/// What ProShop has for the part, for one setup form.
#[derive(Clone, Debug, Default)]
pub struct PartStockFields {
    /// The file as read; empty until the drive answers. `None`: not asked for.
    slot: Option<Arc<OnceLock<Answer>>>,
    /// The drive was asked, so an empty slot means it hasn't answered yet.
    asked: bool,
    /// The job the design was opened for: the Work Order's own rows come before the part's.
    job: JobContext,
    /// The row picked when several fit the stock's shape: 0 none yet, else its place plus one.
    pub picked: usize,
    /// The button to get the sizes, and how often it was pressed.
    button: Asked,
    presses: usize,
    /// No path to look at: the design is in no part's folder.
    no_folder: bool,
}

impl PartialEq for PartStockFields {
    fn eq(&self, other: &Self) -> bool {
        let same = match (&self.slot, &other.slot) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        same && (self.picked, self.button, self.presses) == (other.picked, other.button, other.presses) && self.job == other.job
    }
}

/// Sizes in mm that ProShop gives the boxes of the picked stock type. `None`: it has none.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Given {
    pub size: [Option<f64>; 3],
    pub diameter: Option<f64>,
    pub length: Option<f64>,
    pub inner_diameter: Option<f64>,
}

impl PartStockFields {
    /// Starts reading the part's file, once. Only the first setup is cut from the stock as bought;
    /// the caller leaves later ones out.
    pub fn start(&mut self, app: &SolveApp, ctx: &egui::Context) {
        if self.slot.is_none() {
            self.look(app, ctx, TRIES_FOR_A_NEW_FILE);
        }
    }

    /// Reads the file again because the person asked for its sizes.
    pub fn get(&mut self, app: &SolveApp, ctx: &egui::Context) {
        self.look(app, ctx, 0);
        (self.picked, self.button) = (0, Asked::Waits);
        self.presses += 1;
    }

    fn look(&mut self, app: &SolveApp, ctx: &egui::Context, tries: usize) {
        let slot = Arc::new(OnceLock::new());
        self.slot = Some(slot.clone());
        self.job.clone_from(&app.session.cam_job);
        let path = solidcraft_engine::cmd::manufacture_output::part_stock_file(&app.session, &app.preferences.cam_customers_folder);
        (self.asked, self.no_folder) = (false, path.is_none());
        let Some(path) = path else { return };
        // No threads and no drive in the browser.
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.asked = true;
            let ctx = ctx.clone();
            let spawned = std::thread::Builder::new().name("part stock file".into()).spawn(move || {
                let mut read = Answer::of(&path);
                // ProShop's side writes the file as it opens the design, so it can land after.
                for _ in 0..tries {
                    if !matches!(read.read, Ok(None)) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    read = Answer::of(&path);
                }
                let _ = slot.set(read);
                ctx.request_repaint();
            });
            if let Err(e) = spawned
                && let Some(slot) = &self.slot
            {
                let _ = slot.set(Answer { read: Err(e.to_string()), away: None });
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (ctx, path, tries);
    }

    /// The form as if the file was asked for and the drive hasn't answered.
    #[cfg(test)]
    pub fn still_reading() -> Self {
        Self { slot: Some(Arc::new(OnceLock::new())), asked: true, ..Self::default() }
    }

    /// The form as if the file had been read already.
    #[cfg(test)]
    pub fn as_read(read: Read) -> Self {
        let slot = OnceLock::new();
        let _ = slot.set(Answer { read, away: None });
        Self { slot: Some(Arc::new(slot)), ..Self::default() }
    }

    fn read(&self) -> Option<&Read> {
        self.slot.as_ref().and_then(|s| s.get()).map(|a| &a.read)
    }

    /// Whether the button was pressed and the drive hasn't answered.
    pub fn getting(&self) -> bool {
        self.button == Asked::Waits && self.reading()
    }

    /// The type of stock to go to once the button's answer is in: `t`, or the one ProShop's rows are
    /// of when none is of `t`'s shape.
    pub fn answered(&mut self, t: StockType) -> Option<StockType> {
        if self.button != Asked::Waits || self.reading() {
            return None;
        }
        self.button = Asked::Take;
        let others = [StockType::FixedBox, StockType::FixedCylinder, StockType::FixedTube];
        std::iter::once(t).chain(others).find(|t| !self.rows(*t).is_empty())
    }

    /// Whether the sizes just gotten go in every box, once.
    pub fn take(&mut self) -> bool {
        let take = self.button == Asked::Take;
        if take {
            self.button = Asked::Done;
        }
        take
    }

    /// Why a press found nothing for the boxes.
    pub fn nothing(&self) -> Option<String> {
        if !matches!(self.button, Asked::Take | Asked::Done) {
            return None;
        }
        if self.no_folder {
            return Some(tr!("ui.cam.stock_proshop_no_folder").to_string());
        }
        let answer = self.slot.as_ref().and_then(|s| s.get())?;
        if let Some(folder) = &answer.away {
            return Some(tr!("ui.cam.stock_proshop_away", folder = folder).to_string());
        }
        let stock = match &answer.read {
            Err(why) => return Some(tr!("ui.cam.stock_proshop_error", why = why).to_string()),
            Ok(None) => return Some(tr!("ui.cam.stock_proshop_none").to_string()),
            Ok(Some(stock)) => stock,
        };
        let theirs = self.job.part_number.as_deref().is_some_and(|p| !p.trim().eq_ignore_ascii_case(stock.part.trim()));
        if theirs && !stock.part.is_empty() {
            return Some(tr!("ui.cam.stock_proshop_other_part", part = &stock.part).to_string());
        }
        let rows = stock.rows_for(&self.job).1;
        let sized = |r: &StockRow| !matches!(r.shape, StockShape::Other) && given(r, [1.0; 3]) != Given::default();
        match rows.first() {
            None => Some(tr!("ui.cam.stock_proshop_none").to_string()),
            Some(row) if !rows.iter().any(sized) => Some(tr!("ui.cam.stock_proshop_unread", row = &row.words()).to_string()),
            Some(_) => None,
        }
    }

    /// The day ProShop's sizes for `t` were read, as the shop writes it.
    pub fn day(&self, t: StockType) -> Option<String> {
        let Some(Ok(Some(stock))) = self.read() else { return None };
        (!self.rows(t).is_empty()).then(|| day(&stock.read_at)).filter(|d| !d.is_empty())
    }

    /// Why a file that is there could not be used.
    pub fn error(&self) -> Option<&str> {
        self.read().and_then(|r| r.as_ref().err()).map(String::as_str)
    }

    /// Whether the drive still has to answer.
    pub fn reading(&self) -> bool {
        self.asked && self.read().is_none()
    }

    /// Whether ProShop has any stock row for the job.
    pub fn has_rows(&self) -> bool {
        matches!(self.read(), Some(Ok(Some(stock))) if !stock.rows_for(&self.job).1.is_empty())
    }

    /// The type of a stock of ProShop's size, when it has one row and is sure of it. `None` leaves
    /// the choice to the person.
    pub fn only_type(&self) -> Option<StockType> {
        let Some(Ok(Some(stock))) = self.read() else { return None };
        match stock.rows_for(&self.job).1 {
            [only] if only.sure => match only.shape {
                StockShape::Box { .. } => Some(StockType::FixedBox),
                StockShape::Round { .. } => Some(StockType::FixedCylinder),
                StockShape::Tube { .. } => Some(StockType::FixedTube),
                StockShape::Other => None,
            },
            _ => None,
        }
    }

    /// ProShop's rows of the shape `t` is.
    pub fn rows(&self, t: StockType) -> Vec<&StockRow> {
        let Some(Ok(Some(stock))) = self.read() else { return Vec::new() };
        let fits = |r: &&StockRow| {
            matches!(
                (t, r.shape),
                (StockType::FixedBox | StockType::FixedDovetail, StockShape::Box { .. })
                    | (StockType::FixedCylinder, StockShape::Round { .. })
                    | (StockType::FixedTube, StockShape::Tube { .. })
            )
        };
        stock.rows_for(&self.job).1.iter().filter(fits).collect()
    }

    /// Whether the programmer has to say which row it is: several fit, or ProShop's side wasn't
    /// sure how to read the only one.
    pub fn asks(&self, t: StockType) -> bool {
        match self.rows(t).as_slice() {
            [] => false,
            [only] => !only.sure,
            _ => true,
        }
    }

    /// The row the boxes fill from: the only one when it is sure, or the one picked. Otherwise
    /// nothing, so a wrong one is never filled in by itself.
    pub fn row(&self, t: StockType) -> Option<&StockRow> {
        let rows = self.rows(t);
        match rows.as_slice() {
            [only] if only.sure => Some(only),
            _ => self.picked.checked_sub(1).and_then(|i| rows.get(i).copied()),
        }
    }

    /// What the sizes come from, so they are filled again when it changes.
    pub fn key(&self) -> (bool, usize, usize) {
        (self.read().is_some(), self.picked, self.presses)
    }

    /// The row's words, when it was read, and anything ProShop's side wasn't sure of, for the
    /// hover on a box it filled.
    pub fn source(&self, t: StockType) -> Option<String> {
        let row = self.row(t)?;
        let Some(Ok(Some(stock))) = self.read() else { return None };
        // The Work Order's row is the one that gets ordered, so the Part's in its place is said.
        let instead = self.job.work_order.is_some() && stock.rows_for(&self.job).0 == RowsFrom::Part;
        let mut words = if instead {
            tr!("ui.cam.stock_from_proshop_part", row = &row.words()).to_string()
        } else {
            tr!("ui.cam.stock_from_proshop", row = &row.words()).to_string()
        };
        // The part and the day say whose size it is and how old: a file ProShop could not write
        // again stays as it was. "2026-12-23" of "2026-12-23T09:40:00-05:00" is enough.
        let day = day(&stock.read_at);
        words.push('\n');
        words.push_str(&tr!("ui.cam.stock_proshop_read", part = &stock.part, day = &day));
        if !row.parts_per_length.is_empty() {
            words.push('\n');
            words.push_str(&tr!("ui.cam.stock_proshop_per_length", count = &row.parts_per_length));
        }
        if !row.sure {
            for note in &row.notes {
                words.push('\n');
                words.push_str(note);
            }
        }
        Some(words)
    }
}

/// `2026-12-23T09:40:00-05:00` as `12/23/2026`; anything else as it is.
fn day(read_at: &str) -> String {
    let date = read_at.get(..10).unwrap_or(read_at);
    match date.split('-').collect::<Vec<_>>().as_slice() {
        [y, m, d] if [y, m, d].iter().all(|n| n.parse::<u32>().is_ok()) => format!("{}/{}/{y}", m.trim_start_matches('0'), d.trim_start_matches('0')),
        _ => date.to_string(),
    }
}

/// `row`'s sizes for a stock around a part needing `part` (mm along the setup's X, Y and Z).
/// ProShop doesn't say which way a block sits, so its sides go to the part's biggest to biggest.
/// The sizes themselves are never changed.
pub fn given(row: &StockRow, part: [f64; 3]) -> Given {
    match row.shape {
        StockShape::Box { height, width, length } => Given { size: sides([height, width, length], part), ..Given::default() },
        StockShape::Round { diameter, length } => Given { diameter, length, ..Given::default() },
        StockShape::Tube { diameter, wall, length } => {
            Given { diameter, length, inner_diameter: diameter.zip(wall).map(|(d, w)| d - 2.0 * w), ..Given::default() }
        }
        StockShape::Other => Given::default(),
    }
}

/// `stock`'s sides put along the part's: the way round with the least left over, one that is too
/// small counting far more. With all three known that is biggest to biggest.
fn sides(stock: [Option<f64>; 3], part: [f64; 3]) -> [Option<f64>; 3] {
    const WAYS: [[usize; 3]; 6] = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
    let turned = |way: [usize; 3]| way.map(|i| stock.get(i).copied().flatten());
    let left_over = |sides: &[Option<f64>; 3]| -> f64 {
        let one = |(s, p): (&Option<f64>, f64)| s.map_or(0.0, |s| (s - p) * (s - p) * if s < p { 1000.0 } else { 1.0 });
        sides.iter().zip(part).map(one).sum()
    };
    WAYS.map(turned).into_iter().min_by(|a, b| left_over(a).total_cmp(&left_over(b))).unwrap_or(stock)
}

#[cfg(test)]
#[path = "manufacture_part_stock_tests.rs"]
mod tests;
