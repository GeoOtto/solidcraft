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
#[cfg(not(target_arch = "wasm32"))]
const TRIES_FOR_A_NEW_FILE: usize = 4;

type Read = Result<Option<PartStock>, String>;

/// What ProShop has for the part, for one setup form.
#[derive(Clone, Debug, Default)]
pub struct PartStockFields {
    /// The file as read; empty until the drive answers. `None`: not asked for.
    slot: Option<Arc<OnceLock<Read>>>,
    /// The drive was asked, so an empty slot means it hasn't answered yet.
    asked: bool,
    /// The job the design was opened for: the Work Order's own rows come before the part's.
    job: JobContext,
    /// The row picked when several fit the stock's shape: 0 none yet, else its place plus one.
    pub picked: usize,
}

impl PartialEq for PartStockFields {
    fn eq(&self, other: &Self) -> bool {
        let same = match (&self.slot, &other.slot) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        same && self.picked == other.picked && self.job == other.job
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
        if self.slot.is_some() {
            return;
        }
        let slot = Arc::new(OnceLock::new());
        self.slot = Some(slot.clone());
        self.job.clone_from(&app.session.cam_job);
        let Some(path) = solidcraft_engine::cmd::manufacture_output::part_stock_file(&app.session, &app.preferences.cam_customers_folder) else {
            return;
        };
        // No threads and no drive in the browser.
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.asked = true;
            let ctx = ctx.clone();
            let spawned = std::thread::Builder::new().name("part stock file".into()).spawn(move || {
                let mut read = part_stock::read(&path);
                // ProShop's side writes the file as it opens the design, so it can land after.
                for _ in 0..TRIES_FOR_A_NEW_FILE {
                    if !matches!(read, Ok(None)) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    read = part_stock::read(&path);
                }
                let _ = slot.set(read);
                ctx.request_repaint();
            });
            if let Err(e) = spawned
                && let Some(slot) = &self.slot
            {
                let _ = slot.set(Err(e.to_string()));
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (ctx, path);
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
        let _ = slot.set(read);
        Self { slot: Some(Arc::new(slot)), ..Self::default() }
    }

    fn read(&self) -> Option<&Read> {
        self.slot.as_ref().and_then(|s| s.get())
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
    pub fn key(&self) -> (bool, usize) {
        (self.read().is_some(), self.picked)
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
        let day = stock.read_at.get(..10).unwrap_or(&stock.read_at);
        words.push('\n');
        words.push_str(&tr!("ui.cam.stock_proshop_read", part = &stock.part, day = day));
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
