//! ISO 286 limits and fits: the standard tolerance of a grade, the deviations of a hole or shaft
//! tolerance class (`25 H7`, `25 g6`), and what a fit (`25 H7/g6`) gives.
//!
//! Sizes are in millimetres, as the standard works; an inch size is converted with
//! [`mm_from_inch`] and the answer shown in both. Deviations come back in micrometres.
//!
//! The rules are ISO 286-1:2010's: a hole's deviations A to H mirror the shaft's, js and JS are
//! ±IT/2, K, M and N at IT8 and finer and P to ZC at IT7 and finer take the Δ rule
//! (ES = -ei + Δ, Δ = ITn - IT(n-1) of the size's step), coarser grades the shaft's value
//! mirrored. Every value the standard gives as a table is in [`table`] with its source. A size,
//! grade or class the standard does not cover is refused by name, never extrapolated.

mod table;

use std::fmt;

use table::{DEVIATIONS_UP_TO, INTERMEDIATE_STEPS, MAIN_STEPS};

/// Millimetres in an inch.
pub const MM_PER_INCH: f64 = 25.4;

/// The largest size (mm) any ISO 286 value covers.
pub const LARGEST_SIZE: f64 = 3150.0;

/// An inch size in millimetres.
pub fn mm_from_inch(inch: f64) -> f64 {
    inch * MM_PER_INCH
}

/// A length in micrometres as inches.
pub fn inch_from_um(um: f64) -> f64 {
    um / 1000.0 / MM_PER_INCH
}

/// Why a value could not be given.
#[derive(Clone, Debug, PartialEq)]
pub enum FitsError {
    /// The size is not a positive number up to 3150 mm.
    Size { mm: f64 },
    /// The text is not a tolerance class (`H7`, `g6`) or a fit (`H7/g6`).
    Unreadable { text: String },
    /// The standard gives no value for this class, grade or size; `why` names the limit.
    NotInStandard { class: String, mm: f64, why: &'static str },
}

impl fmt::Display for FitsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Size { mm } => write!(f, "size {mm} mm is not a positive size up to {LARGEST_SIZE} mm"),
            Self::Unreadable { text } => {
                write!(f, "\"{text}\" is not a tolerance class like H7 or g6, or a fit like H7/g6")
            }
            Self::NotInStandard { class, mm, why } => write!(f, "ISO 286 gives no {class} at {mm} mm: {why}"),
        }
    }
}

impl std::error::Error for FitsError {}

pub type Result<T> = std::result::Result<T, FitsError>;

/// A standard tolerance grade: IT01, IT0, IT1 to IT18.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Grade {
    It01,
    It0,
    It(u8),
}

impl Grade {
    /// The grade's number for the Δ rule and the grade tests; IT0 is 0 and IT01 is -1.
    fn number(self) -> i32 {
        match self {
            Self::It01 => -1,
            Self::It0 => 0,
            Self::It(n) => i32::from(n),
        }
    }
}

impl fmt::Display for Grade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::It01 => f.write_str("01"),
            Self::It0 => f.write_str("0"),
            Self::It(n) => write!(f, "{n}"),
        }
    }
}

/// Whether a class is a hole (capital letters) or a shaft (lower case).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    Hole,
    Shaft,
}

/// The fundamental deviation letters, in the standard's order.
const LETTERS: [&str; 28] = [
    "a", "b", "c", "cd", "d", "e", "ef", "f", "fg", "g", "h", "js", "j", "k", "m", "n", "p", "r", "s", "t", "u", "v", "x", "y", "z", "za", "zb", "zc",
];

/// A tolerance class: a letter (or two) and a grade, `H7` for a hole or `g6` for a shaft.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Class {
    pub feature: Feature,
    /// The letter in lower case, one of the standard's 28.
    letter: &'static str,
    pub grade: Grade,
}

impl Class {
    /// Reads `H7`, `g6`, `JS7`, `zc11`, `h01`. Letters are all capitals (hole) or all lower case
    /// (shaft).
    pub fn parse(text: &str) -> Result<Self> {
        let unreadable = || FitsError::Unreadable { text: text.chars().take(16).collect() };
        let text = text.trim();
        if text.len() > 5 || !text.is_ascii() {
            return Err(unreadable());
        }
        let code = text.trim_end_matches(|c: char| c.is_ascii_digit());
        let digits = text.get(code.len()..).ok_or_else(unreadable)?;
        let feature = if !code.is_empty() && code.chars().all(|c| c.is_ascii_uppercase()) {
            Feature::Hole
        } else if !code.is_empty() && code.chars().all(|c| c.is_ascii_lowercase()) {
            Feature::Shaft
        } else {
            return Err(unreadable());
        };
        let lower = code.to_ascii_lowercase();
        let letter = LETTERS.iter().find(|l| **l == lower).copied().ok_or_else(unreadable)?;
        let grade = match digits {
            "01" => Grade::It01,
            "0" => Grade::It0,
            _ if digits.starts_with('0') => return Err(unreadable()),
            _ => match digits.parse::<u8>() {
                Ok(n @ 1..=18) => Grade::It(n),
                _ => return Err(unreadable()),
            },
        };
        Ok(Self { feature, letter, grade })
    }

    /// The letter as written: capitals for a hole.
    pub fn letter(&self) -> String {
        match self.feature {
            Feature::Hole => self.letter.to_ascii_uppercase(),
            Feature::Shaft => self.letter.to_string(),
        }
    }
}

impl fmt::Display for Class {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", self.letter(), self.grade)
    }
}

/// The upper and lower deviation of a class at a size, in micrometres from the size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Deviations {
    pub upper: f64,
    pub lower: f64,
}

impl Deviations {
    /// The largest and smallest sizes (mm) at `mm`.
    pub fn limits(&self, mm: f64) -> (f64, f64) {
        (mm + self.upper / 1000.0, mm + self.lower / 1000.0)
    }
}

fn check_size(mm: f64) -> Result<()> {
    if mm.is_finite() && mm > 0.0 && mm <= LARGEST_SIZE { Ok(()) } else { Err(FitsError::Size { mm }) }
}

/// The index of the step `mm` falls in: over the step before, up to and including its own limit.
fn step(steps: &[f64], mm: f64) -> Option<usize> {
    steps.iter().position(|limit| mm <= *limit)
}

/// The standard tolerance (µm) of a grade at a size.
pub fn standard_tolerance(grade: Grade, mm: f64) -> Result<f64> {
    check_size(mm)?;
    let refuse = |why| FitsError::NotInStandard { class: format!("IT{grade}"), mm, why };
    let main = step(&MAIN_STEPS, mm).ok_or_else(|| refuse("the largest size is 3150 mm"))?;
    match grade {
        Grade::It01 | Grade::It0 => {
            let row = &table::FINEST[usize::from(grade == Grade::It0)];
            row.values.get(main).copied().flatten().ok_or_else(|| refuse("IT01 and IT0 are given up to 500 mm only"))
        }
        Grade::It(n @ 1..=11) => {
            let row = table::STANDARD.get(usize::from(n - 1)).ok_or_else(|| refuse("no value"))?;
            row.values.get(main).copied().flatten().ok_or_else(|| refuse("no value"))
        }
        Grade::It(n @ 12..=18) => {
            if mm <= 1.0 && n >= 14 {
                return Err(refuse("IT14 to IT18 are not used up to 1 mm"));
            }
            Ok(10.0 * standard_tolerance(Grade::It(n - 5), mm)?)
        }
        Grade::It(_) => Err(refuse("grades run from IT01 to IT18")),
    }
}

fn row_value(rows: &[table::Row], name: &str, index: usize) -> Option<f64> {
    rows.iter().find(|r| r.name == name)?.values.get(index).copied().flatten()
}

/// A shaft's fundamental deviation by its letter: es for a to h (negative or 0), ei for j to zc.
/// js has none (its deviations are ±IT/2) and j is read by grade, so neither comes here.
fn shaft_fundamental(letter: &str, grade: Grade, mm: f64, refuse: &dyn Fn(&'static str) -> FitsError) -> Result<f64> {
    if letter == "h" {
        return Ok(0.0);
    }
    if mm > DEVIATIONS_UP_TO {
        return Err(refuse("the deviation tables here go up to 500 mm"));
    }
    let row = step(&INTERMEDIATE_STEPS, mm).ok_or_else(|| refuse("the deviation tables here go up to 500 mm"))?;
    if matches!(letter, "a" | "b") && mm <= 1.0 {
        return Err(refuse("a and b are not used up to 1 mm"));
    }
    if let Some(es) = row_value(table::SHAFT_UPPER, letter, row) {
        return Ok(-es);
    }
    if matches!(letter, "cd" | "ef" | "fg") {
        return Err(refuse("cd, ef and fg are given up to 10 mm only"));
    }
    if letter == "k" && !(4..=7).contains(&grade.number()) {
        return Ok(0.0);
    }
    row_value(table::SHAFT_LOWER, letter, row).ok_or_else(|| refuse("the standard leaves this size empty for the letter"))
}

/// The size step's main index for the j rows.
fn main_step_to_500(mm: f64) -> Option<usize> {
    if mm > DEVIATIONS_UP_TO { None } else { step(&MAIN_STEPS, mm) }
}

/// The upper and lower deviations (µm) of a class at a size.
pub fn deviations(class: Class, mm: f64) -> Result<Deviations> {
    check_size(mm)?;
    let name = class.to_string();
    let refuse = |why: &'static str| FitsError::NotInStandard { class: name.clone(), mm, why };
    let it = standard_tolerance(class.grade, mm)?;
    let n = class.grade.number();
    let letter = class.letter;
    if letter == "js" {
        return Ok(Deviations { upper: it / 2.0, lower: -it / 2.0 });
    }
    match class.feature {
        Feature::Shaft => {
            if letter == "j" {
                let main = main_step_to_500(mm).ok_or_else(|| refuse("the j values go up to 500 mm"))?;
                let name = match n {
                    5 | 6 => "j5 j6",
                    7 => "j7",
                    8 => "j8",
                    _ => return Err(refuse("j is given for grades 5 to 8 only")),
                };
                let ei = -row_value(table::SHAFT_J, name, main).ok_or_else(|| refuse("j8 is given up to 3 mm only"))?;
                return Ok(Deviations { upper: ei + it, lower: ei });
            }
            let fundamental = shaft_fundamental(letter, class.grade, mm, &refuse)?;
            if is_upper_letter(letter) {
                Ok(Deviations { upper: fundamental, lower: fundamental - it })
            } else {
                Ok(Deviations { upper: fundamental + it, lower: fundamental })
            }
        }
        Feature::Hole => {
            if letter == "j" {
                let main = main_step_to_500(mm).ok_or_else(|| refuse("the J values go up to 500 mm"))?;
                let name = match n {
                    6 => "J6",
                    7 => "J7",
                    8 => "J8",
                    _ => return Err(refuse("J is given for grades 6 to 8 only")),
                };
                let row = table::HOLE_J.iter().find(|r| r.name == name).ok_or_else(|| refuse("no value"))?;
                let es = row.values.get(main).copied().flatten().ok_or_else(|| refuse("no value"))?;
                return Ok(Deviations { upper: es, lower: es - it });
            }
            if is_upper_letter(letter) {
                // A to H: EI = -es of the shaft letter.
                let ei = -shaft_fundamental(letter, class.grade, mm, &refuse)?;
                return Ok(Deviations { upper: ei + it, lower: ei });
            }
            let es = hole_upper(letter, class.grade, mm, &refuse)?;
            Ok(Deviations { upper: es, lower: es - it })
        }
    }
}

/// Whether a letter's fundamental deviation is the upper one for a shaft (a to h).
fn is_upper_letter(letter: &str) -> bool {
    LETTERS.iter().position(|l| *l == letter).is_some_and(|i| i <= 10)
}

/// The upper deviation ES of a hole K to ZC.
fn hole_upper(letter: &str, grade: Grade, mm: f64, refuse: &dyn Fn(&'static str) -> FitsError) -> Result<f64> {
    let n = grade.number();
    let mirrored = -shaft_fundamental(letter, Grade::It(7), mm, refuse)?;
    // The grades the Δ rule covers: K, M, N up to IT8, P to ZC up to IT7.
    let delta_up_to = if matches!(letter, "k" | "m" | "n") { 8 } else { 7 };
    if n > delta_up_to {
        return match letter {
            "k" if mm <= 3.0 => Ok(0.0),
            "k" => Err(refuse("K coarser than IT8 is given up to 3 mm only")),
            "n" if mm <= 1.0 => Err(refuse("N coarser than IT8 is not used up to 1 mm")),
            "n" if mm <= 3.0 => Ok(-4.0),
            "n" => Ok(0.0),
            _ => Ok(mirrored),
        };
    }
    if letter == "m" && n == 6 && mm > 250.0 && mm <= 315.0 {
        return Ok(table::M6_250_315);
    }
    if mm <= 3.0 {
        return Ok(mirrored);
    }
    if n < 3 {
        return Err(refuse("Δ is given for grades 3 to 8 only"));
    }
    let delta = standard_tolerance(grade, mm)? - standard_tolerance(Grade::It(u8::try_from(n - 1).unwrap_or(0)), mm)?;
    Ok(mirrored + delta)
}

/// The rows of values entered from the standard, by name (`IT7`, `g`, `J7`), with the table each
/// came from, for a calculator to say where a number is from.
pub fn sources() -> impl Iterator<Item = (&'static str, &'static str)> {
    table::all_rows().map(|row| (row.name, row.source))
}

/// Clearance, transition or interference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FitKind {
    /// The hole is always larger than the shaft.
    Clearance,
    /// Either may be larger.
    Transition,
    /// The shaft is always larger than the hole.
    Interference,
}

/// What a hole and a shaft at one size give.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    pub hole: Deviations,
    pub shaft: Deviations,
    pub kind: FitKind,
    /// The largest clearance (µm): largest hole less smallest shaft. Negative is interference.
    pub max_clearance: f64,
    /// The smallest clearance (µm): smallest hole less largest shaft. Negative is interference.
    pub min_clearance: f64,
}

/// Reads `H7/g6` into the hole's and the shaft's class.
pub fn parse_fit(text: &str) -> Result<(Class, Class)> {
    let unreadable = || FitsError::Unreadable { text: text.chars().take(16).collect() };
    let (hole, shaft) = text.split_once('/').ok_or_else(unreadable)?;
    let (hole, shaft) = (Class::parse(hole)?, Class::parse(shaft)?);
    if hole.feature != Feature::Hole || shaft.feature != Feature::Shaft {
        return Err(unreadable());
    }
    Ok((hole, shaft))
}

/// The fit of a hole class and a shaft class at a size.
pub fn fit(hole: Class, shaft: Class, mm: f64) -> Result<Fit> {
    let (h, s) = (deviations(hole, mm)?, deviations(shaft, mm)?);
    let max_clearance = h.upper - s.lower;
    let min_clearance = h.lower - s.upper;
    let kind = if min_clearance >= 0.0 {
        FitKind::Clearance
    } else if max_clearance <= 0.0 {
        FitKind::Interference
    } else {
        FitKind::Transition
    };
    Ok(Fit { hole: h, shaft: s, kind, max_clearance, min_clearance })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_entered_row_names_its_source() {
        for row in table::all_rows() {
            assert!(row.source.starts_with("ISO 286-1:2010"), "{} has no source", row.name);
            assert!(row.values.iter().flatten().all(|v| v.is_finite() && *v >= 0.0), "{}", row.name);
        }
        for row in table::STANDARD {
            assert_eq!(row.values.len(), MAIN_STEPS.len(), "{}", row.name);
        }
        for row in table::SHAFT_UPPER.iter().chain(table::SHAFT_LOWER) {
            let full = !matches!(row.name, "cd" | "ef" | "fg");
            assert!(!full || row.values.len() == INTERMEDIATE_STEPS.len(), "{}", row.name);
        }
    }
}
