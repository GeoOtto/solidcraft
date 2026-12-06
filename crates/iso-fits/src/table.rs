//! The values ISO 286 gives that are entered here by hand, all in one place, each row with its source.
//!
//! Every number is in micrometres. The standard's own tables are the source; where one of its
//! formulas reproduces a row, `tests/fits.rs` derives that row again and says so, and where none
//! does (the smallest sizes, `j`, the `p` and `s` allowances, `c` below 40 mm) the row stands on
//! the table alone. Cross-checks against a second published copy are listed in that test file.
//!
//! Two kinds of size step are used, as in the standard:
//! - the *main* steps (ISO 286-1:2010, Table 1), for the standard tolerances and the letters whose
//!   deviation changes only at a main step;
//! - the *intermediate* steps (ISO 286-1:2010, Tables 2 and 3), for a, b, c and r to zc.
//!
//! A step is "over the lower limit, up to and including the upper"; the first starts at 0.

/// A row of values with the source it was entered from.
pub(crate) struct Row {
    pub name: &'static str,
    pub source: &'static str,
    pub values: &'static [Option<f64>],
}

/// The upper limits of the main steps (mm), up to 3150 mm.
pub(crate) const MAIN_STEPS: [f64; 21] =
    [3.0, 6.0, 10.0, 18.0, 30.0, 50.0, 80.0, 120.0, 180.0, 250.0, 315.0, 400.0, 500.0, 630.0, 800.0, 1000.0, 1250.0, 1600.0, 2000.0, 2500.0, 3150.0];

/// The upper limits of the intermediate steps (mm), up to 500 mm.
pub(crate) const INTERMEDIATE_STEPS: [f64; 25] = [
    3.0, 6.0, 10.0, 14.0, 18.0, 24.0, 30.0, 40.0, 50.0, 65.0, 80.0, 100.0, 120.0, 140.0, 160.0, 180.0, 200.0, 225.0, 250.0, 280.0, 315.0, 355.0,
    400.0, 450.0, 500.0,
];

/// The largest size (mm) the deviation rows below cover.
pub(crate) const DEVIATIONS_UP_TO: f64 = 500.0;

const N: Option<f64> = None;

macro_rules! row {
    ($name:literal, $source:literal, [$($v:expr),* $(,)?]) => {
        Row { name: $name, source: $source, values: &[$(Some($v as f64)),*] }
    };
}

/// Standard tolerances IT1 to IT11 (µm) for the 21 main steps. IT12 to IT18 are ten times the
/// grade five below (IT12 = 10 IT7 and so on), as the standard's own table is built.
pub(crate) const STANDARD: &[Row] = &[
    row!("IT1", "ISO 286-1:2010 Table 1", [0.8, 1, 1, 1.2, 1.5, 1.5, 2, 2.5, 3.5, 4.5, 6, 7, 8, 9, 10, 11, 13, 15, 18, 22, 26]),
    row!("IT2", "ISO 286-1:2010 Table 1", [1.2, 1.5, 1.5, 2, 2.5, 2.5, 3, 4, 5, 7, 8, 9, 10, 11, 13, 15, 18, 21, 25, 30, 36]),
    row!("IT3", "ISO 286-1:2010 Table 1", [2, 2.5, 2.5, 3, 4, 4, 5, 6, 8, 10, 12, 13, 15, 16, 18, 21, 24, 29, 35, 41, 50]),
    row!("IT4", "ISO 286-1:2010 Table 1", [3, 4, 4, 5, 6, 7, 8, 10, 12, 14, 16, 18, 20, 22, 25, 28, 33, 39, 46, 55, 68]),
    row!("IT5", "ISO 286-1:2010 Table 1", [4, 5, 6, 8, 9, 11, 13, 15, 18, 20, 23, 25, 27, 32, 36, 40, 47, 55, 65, 78, 96]),
    row!("IT6", "ISO 286-1:2010 Table 1", [6, 8, 9, 11, 13, 16, 19, 22, 25, 29, 32, 36, 40, 44, 50, 56, 66, 78, 92, 110, 135]),
    row!("IT7", "ISO 286-1:2010 Table 1", [10, 12, 15, 18, 21, 25, 30, 35, 40, 46, 52, 57, 63, 70, 80, 90, 105, 125, 150, 175, 210]),
    row!("IT8", "ISO 286-1:2010 Table 1", [14, 18, 22, 27, 33, 39, 46, 54, 63, 72, 81, 89, 97, 110, 125, 140, 165, 195, 230, 280, 330]),
    row!("IT9", "ISO 286-1:2010 Table 1", [25, 30, 36, 43, 52, 62, 74, 87, 100, 115, 130, 140, 155, 175, 200, 230, 260, 310, 370, 440, 540]),
    row!("IT10", "ISO 286-1:2010 Table 1", [40, 48, 58, 70, 84, 100, 120, 140, 160, 185, 210, 230, 250, 280, 320, 360, 420, 500, 600, 700, 860]),
    row!("IT11", "ISO 286-1:2010 Table 1", [60, 75, 90, 110, 130, 160, 190, 220, 250, 290, 320, 360, 400, 440, 500, 560, 660, 780, 920, 1100, 1350]),
];

/// IT0 and IT01 (µm), main steps up to 500 mm only; the standard gives no values above.
pub(crate) const FINEST: &[Row] = &[
    row!("IT01", "ISO 286-1:2010 Annex A, Table A.1", [0.3, 0.4, 0.4, 0.5, 0.6, 0.6, 0.8, 1, 1.2, 2, 2.5, 3, 4]),
    row!("IT0", "ISO 286-1:2010 Annex A, Table A.1", [0.5, 0.6, 0.6, 0.8, 1, 1, 1.2, 1.5, 2, 3, 4, 5, 6]),
];

/// Shaft upper deviations es for a to h, entered as the size of the (negative) deviation, on the
/// 25 intermediate steps. cd, ef and fg are given only up to 10 mm.
pub(crate) const SHAFT_UPPER: &[Row] = &[
    row!(
        "a",
        "ISO 286-1:2010 Table 2",
        [270, 270, 280, 290, 290, 300, 300, 310, 320, 340, 360, 380, 410, 460, 520, 580, 660, 740, 820, 920, 1050, 1200, 1350, 1500, 1650]
    ),
    row!(
        "b",
        "ISO 286-1:2010 Table 2",
        [140, 140, 150, 150, 150, 160, 160, 170, 180, 190, 200, 220, 240, 260, 280, 310, 340, 380, 420, 480, 540, 600, 680, 760, 840]
    ),
    row!(
        "c",
        "ISO 286-1:2010 Table 2",
        [60, 70, 80, 95, 95, 110, 110, 120, 130, 140, 150, 170, 180, 200, 210, 230, 240, 260, 280, 300, 330, 360, 400, 440, 480]
    ),
    Row { name: "cd", source: "ISO 286-1:2010 Table 2", values: &[Some(34.0), Some(46.0), Some(56.0)] },
    row!(
        "d",
        "ISO 286-1:2010 Table 2",
        [20, 30, 40, 50, 50, 65, 65, 80, 80, 100, 100, 120, 120, 145, 145, 145, 170, 170, 170, 190, 190, 210, 210, 230, 230]
    ),
    row!(
        "e",
        "ISO 286-1:2010 Table 2",
        [14, 20, 25, 32, 32, 40, 40, 50, 50, 60, 60, 72, 72, 85, 85, 85, 100, 100, 100, 110, 110, 125, 125, 135, 135]
    ),
    Row { name: "ef", source: "ISO 286-1:2010 Table 2", values: &[Some(10.0), Some(14.0), Some(18.0)] },
    row!("f", "ISO 286-1:2010 Table 2", [6, 10, 13, 16, 16, 20, 20, 25, 25, 30, 30, 36, 36, 43, 43, 43, 50, 50, 50, 56, 56, 62, 62, 68, 68]),
    Row { name: "fg", source: "ISO 286-1:2010 Table 2", values: &[Some(4.0), Some(6.0), Some(8.0)] },
    row!("g", "ISO 286-1:2010 Table 2", [2, 4, 5, 6, 6, 7, 7, 9, 9, 10, 10, 12, 12, 14, 14, 14, 15, 15, 15, 17, 17, 18, 18, 20, 20]),
    row!("h", "ISO 286-1:2010 Table 2", [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
];

/// Shaft lower deviations ei for k to zc (positive, µm), on the 25 intermediate steps. k is the
/// value for grades IT4 to IT7 (it is 0 for the other grades). A step the standard leaves empty
/// (t below 24 mm, v below 14 mm, y below 18 mm) is `None`.
pub(crate) const SHAFT_LOWER: &[Row] = &[
    row!("k", "ISO 286-1:2010 Table 2", [0, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 3, 3, 3, 3, 3, 4, 4, 4, 4, 4, 4, 4, 5, 5]),
    row!("m", "ISO 286-1:2010 Table 2", [2, 4, 6, 7, 7, 8, 8, 9, 9, 11, 11, 13, 13, 15, 15, 15, 17, 17, 17, 20, 20, 21, 21, 23, 23]),
    row!("n", "ISO 286-1:2010 Table 2", [4, 8, 10, 12, 12, 15, 15, 17, 17, 20, 20, 23, 23, 27, 27, 27, 31, 31, 31, 34, 34, 37, 37, 40, 40]),
    row!("p", "ISO 286-1:2010 Table 2", [6, 12, 15, 18, 18, 22, 22, 26, 26, 32, 32, 37, 37, 43, 43, 43, 50, 50, 50, 56, 56, 62, 62, 68, 68]),
    row!("r", "ISO 286-1:2010 Table 2", [10, 15, 19, 23, 23, 28, 28, 34, 34, 41, 43, 51, 54, 63, 65, 68, 77, 80, 84, 94, 98, 108, 114, 126, 132]),
    row!(
        "s",
        "ISO 286-1:2010 Table 2",
        [14, 19, 23, 28, 28, 35, 35, 43, 43, 53, 59, 71, 79, 92, 100, 108, 122, 130, 140, 158, 170, 190, 208, 232, 252]
    ),
    Row {
        name: "t",
        source: "ISO 286-1:2010 Table 2",
        values: &[
            N,
            N,
            N,
            N,
            N,
            N,
            Some(41.0),
            Some(48.0),
            Some(54.0),
            Some(66.0),
            Some(75.0),
            Some(91.0),
            Some(104.0),
            Some(122.0),
            Some(134.0),
            Some(146.0),
            Some(166.0),
            Some(180.0),
            Some(196.0),
            Some(218.0),
            Some(240.0),
            Some(268.0),
            Some(294.0),
            Some(330.0),
            Some(360.0),
        ],
    },
    row!(
        "u",
        "ISO 286-1:2010 Table 2",
        [18, 23, 28, 33, 33, 41, 48, 60, 70, 87, 102, 124, 144, 170, 190, 210, 236, 258, 284, 315, 350, 390, 435, 490, 540]
    ),
    Row {
        name: "v",
        source: "ISO 286-1:2010 Table 2",
        values: &[
            N,
            N,
            N,
            N,
            Some(39.0),
            Some(47.0),
            Some(55.0),
            Some(68.0),
            Some(81.0),
            Some(102.0),
            Some(120.0),
            Some(146.0),
            Some(172.0),
            Some(202.0),
            Some(228.0),
            Some(252.0),
            Some(284.0),
            Some(310.0),
            Some(340.0),
            Some(385.0),
            Some(425.0),
            Some(475.0),
            Some(530.0),
            Some(595.0),
            Some(660.0),
        ],
    },
    row!(
        "x",
        "ISO 286-1:2010 Table 2",
        [20, 28, 34, 40, 45, 54, 64, 80, 97, 122, 146, 178, 210, 248, 280, 310, 350, 385, 425, 475, 525, 590, 660, 740, 820]
    ),
    Row {
        name: "y",
        source: "ISO 286-1:2010 Table 2",
        values: &[
            N,
            N,
            N,
            N,
            N,
            Some(63.0),
            Some(75.0),
            Some(94.0),
            Some(114.0),
            Some(144.0),
            Some(174.0),
            Some(214.0),
            Some(254.0),
            Some(300.0),
            Some(340.0),
            Some(380.0),
            Some(425.0),
            Some(470.0),
            Some(520.0),
            Some(580.0),
            Some(650.0),
            Some(730.0),
            Some(820.0),
            Some(920.0),
            Some(1000.0),
        ],
    },
    row!(
        "z",
        "ISO 286-1:2010 Table 2",
        [26, 35, 42, 50, 60, 73, 88, 112, 136, 172, 210, 258, 310, 365, 415, 465, 520, 575, 640, 710, 790, 900, 1000, 1100, 1250]
    ),
    row!(
        "za",
        "ISO 286-1:2010 Table 2",
        [32, 42, 52, 64, 77, 98, 118, 148, 180, 226, 274, 335, 400, 470, 535, 600, 670, 740, 820, 920, 1000, 1150, 1300, 1450, 1600]
    ),
    row!(
        "zb",
        "ISO 286-1:2010 Table 2",
        [40, 50, 67, 90, 108, 136, 160, 200, 242, 300, 360, 445, 525, 620, 700, 780, 880, 960, 1050, 1200, 1300, 1500, 1650, 1850, 2100]
    ),
    row!(
        "zc",
        "ISO 286-1:2010 Table 2",
        [60, 80, 97, 130, 150, 188, 218, 274, 325, 405, 480, 585, 690, 800, 900, 1000, 1150, 1250, 1350, 1550, 1700, 1900, 2100, 2400, 2600]
    ),
];

/// Shaft j: lower deviation ei (entered as its size, negative) on the 13 main steps up to 500 mm.
/// j8 is given only up to 3 mm.
pub(crate) const SHAFT_J: &[Row] = &[
    row!("j5 j6", "ISO 286-1:2010 Table 2", [2, 2, 2, 3, 4, 5, 7, 9, 11, 13, 16, 18, 20]),
    row!("j7", "ISO 286-1:2010 Table 2", [4, 4, 5, 6, 8, 10, 12, 15, 18, 21, 26, 28, 32]),
    Row { name: "j8", source: "ISO 286-1:2010 Table 2", values: &[Some(6.0)] },
];

/// Hole J: upper deviation ES (positive) on the 13 main steps up to 500 mm.
pub(crate) const HOLE_J: &[Row] = &[
    row!("J6", "ISO 286-1:2010 Table 3", [2, 5, 5, 6, 8, 10, 13, 16, 18, 22, 25, 29, 33]),
    row!("J7", "ISO 286-1:2010 Table 3", [4, 6, 8, 10, 12, 14, 18, 22, 26, 30, 36, 39, 43]),
    row!("J8", "ISO 286-1:2010 Table 3", [6, 10, 12, 15, 20, 24, 28, 34, 41, 47, 55, 60, 66]),
];

/// The one value Table 3 gives outside its rule: M6 over 250 up to 315 mm has ES = -9 µm, not
/// the -11 µm the Δ rule gives (ISO 286-1:2010 Table 3, footnote).
pub(crate) const M6_250_315: f64 = -9.0;

/// Every hand-entered row, for the test that each carries a source.
pub(crate) fn all_rows() -> impl Iterator<Item = &'static Row> {
    STANDARD.iter().chain(FINEST).chain(SHAFT_UPPER).chain(SHAFT_LOWER).chain(SHAFT_J).chain(HOLE_J)
}
