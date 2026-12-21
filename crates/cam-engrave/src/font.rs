//! SolidCraft's single-line engraving font: each letter is a few strokes the tool follows once,
//! drawn for this crate on a grid where capitals stand 6 units tall and sit on the baseline at
//! y = 0. It is original work for SolidCraft (no other font's outlines or data), and it covers the
//! characters a Haas G47 line takes, so a program for a control without an engraving cycle cuts
//! the same text.
//!
//! A glyph is written as strokes separated by `;`. A stroke is points `x,y` separated by spaces;
//! `(cx,cy,r,a0,a1)` adds the points of an arc about `(cx, cy)` of radius `r` from `a0` to `a1`
//! degrees (counter-clockwise when `a1 > a0`), joined to the stroke's points before and after it.
//! A stroke of one point is a plunge in place (a dot), right for a V-bit engraver.
//!
//! Lowercase letters are drawn as small capitals.

use cad_geom::det::DetMath;
/// Capital height on the font's grid.
pub const CAP_UNITS: f64 = 6.0;
/// Space after every glyph, in grid units.
pub const GAP_UNITS: f64 = 1.5;
/// Lowercase letters are capitals scaled by this much.
pub const SMALL_CAPS: f64 = 0.7;
/// Largest angle an arc chord spans, degrees. At 10 degrees a chord stays within 0.4% of the
/// arc's radius of the arc (r (1 - cos 5 degrees)).
const ARC_STEP_DEG: f64 = 10.0;

/// One glyph: its advance width (before the gap) and its strokes on the grid.
#[derive(Clone, Debug, PartialEq)]
pub struct Glyph {
    pub width: f64,
    pub strokes: Vec<Vec<[f64; 2]>>,
}

/// The characters the font draws, with their width and strokes. Every character here is one a
/// Haas G47 line takes from its comment (see `crate::NATIVE_PUNCTUATION`), so the fallback never
/// meets a character the native cycle would refuse, and the reverse.
const GLYPHS: &[(char, f64, &str)] = &[
    (' ', 3.0, ""),
    ('!', 1.0, "0.5,6 0.5,2; 0.5,0"),
    ('#', 4.0, "1.25,0 1.75,6; 2.75,0 3.25,6; 0,2 4,2; 0,4 4,4"),
    ('$', 4.0, "(2,4.5,1.5,20,270) (2,1.5,1.5,90,-160); 2,-0.5 2,6.5"),
    ('&', 4.0, "4,0 1,4.3 1,5.2 1.75,6 2.5,5.2 2.5,4.6 0,1.5 0,0.8 0.8,0 2.2,0 4,2"),
    ('*', 4.0, "2,1.5 2,4.5; 0.7,2.25 3.3,3.75; 0.7,3.75 3.3,2.25"),
    ('+', 4.0, "0.5,3 3.5,3; 2,1.5 2,4.5"),
    ('-', 4.0, "0.5,3 3.5,3"),
    ('.', 1.0, "0.5,0"),
    ('/', 4.0, "0,0 4,6"),
    ('0', 4.0, "(2,4,2,0,180) 0,2 (2,2,2,180,360) 4,4; 0.6,0.6 3.4,5.4"),
    ('1', 4.0, "0.5,5 2,6 2,0; 0.5,0 3.5,0"),
    ('2', 4.0, "(2,4.2,1.8,167,-30) 0,0 4,0"),
    ('3', 4.0, "(2,4.5,1.5,150,-90) 1.5,3; 2,3 (2,1.5,1.5,90,-150)"),
    ('4', 4.0, "3,0 3,6 0,1.5 4,1.5"),
    ('5', 4.0, "4,6 0.5,6 0.4,3.3 (2,1.9,1.9,132,-150)"),
    ('6', 4.0, "(2,4,2,45,180) 0,2 (2,2,2,180,540)"),
    ('7', 4.0, "0,6 4,6 1.5,0"),
    ('8', 4.0, "(2,4.5,1.5,-90,270); (2,1.5,1.5,90,450)"),
    ('9', 4.0, "(2,4,2,0,360) 4,2 (2,2,2,0,-135)"),
    (':', 1.0, "0.5,1; 0.5,4"),
    ('<', 4.0, "4,5 0,3 4,1"),
    ('=', 4.0, "0.5,2 3.5,2; 0.5,4 3.5,4"),
    ('>', 4.0, "0,5 4,3 0,1"),
    ('?', 4.0, "(2,4.5,1.5,160,-90) 2,2; 2,0"),
    ('@', 5.0, "3.5,4 3.5,2.2 (4.2,2.2,0.7,180,360) 4.9,3 (2.5,3,2.4,0,330); (2.5,3,1,0,360)"),
    ('A', 4.0, "0,0 2,6 4,0; 0.67,2 3.33,2"),
    ('B', 4.5, "0,0 0,6 3,6 (3,4.5,1.5,90,-90) 0,3; 3,3 (3,1.5,1.5,90,-90) 0,0"),
    ('C', 4.0, "(2,4,2,20,180) 0,2 (2,2,2,180,340)"),
    ('D', 4.0, "0,0 0,6 2,6 (2,4,2,90,0) 4,2 (2,2,2,0,-90) 0,0"),
    ('E', 4.0, "4,6 0,6 0,0 4,0; 0,3 3,3"),
    ('F', 4.0, "4,6 0,6 0,0; 0,3 3,3"),
    ('G', 4.0, "(2,4,2,20,180) 0,2 (2,2,2,180,360) 4,3 2.5,3"),
    ('H', 4.0, "0,0 0,6; 4,0 4,6; 0,3 4,3"),
    ('I', 2.0, "1,0 1,6; 0,6 2,6; 0,0 2,0"),
    ('J', 4.0, "4,6 4,2 (2,2,2,0,-180)"),
    ('K', 4.0, "0,0 0,6; 4,6 0,2; 1.33,3.33 4,0"),
    ('L', 4.0, "0,6 0,0 4,0"),
    ('M', 5.0, "0,0 0,6 2.5,2 5,6 5,0"),
    ('N', 4.0, "0,0 0,6 4,0 4,6"),
    ('O', 4.0, "(2,4,2,0,180) 0,2 (2,2,2,180,360) 4,4"),
    ('P', 4.0, "0,0 0,6 2.5,6 (2.5,4.5,1.5,90,-90) 0,3"),
    ('Q', 4.0, "(2,4,2,0,180) 0,2 (2,2,2,180,360) 4,4; 2.5,1.5 4,0"),
    ('R', 4.0, "0,0 0,6 2.5,6 (2.5,4.5,1.5,90,-90) 0,3; 2.5,3 4,0"),
    ('S', 4.0, "(2,4.5,1.5,20,270) (2,1.5,1.5,90,-160)"),
    ('T', 4.0, "0,6 4,6; 2,6 2,0"),
    ('U', 4.0, "0,6 0,2 (2,2,2,180,360) 4,6"),
    ('V', 4.0, "0,6 2,0 4,6"),
    ('W', 5.0, "0,6 1.25,0 2.5,4 3.75,0 5,6"),
    ('X', 4.0, "0,0 4,6; 0,6 4,0"),
    ('Y', 4.0, "0,6 2,3 4,6; 2,3 2,0"),
    ('Z', 4.0, "0,6 4,6 0,0 4,0"),
    ('[', 2.0, "2,6.5 0,6.5 0,-0.5 2,-0.5"),
    (']', 2.0, "0,6.5 2,6.5 2,-0.5 0,-0.5"),
    ('^', 4.0, "0.5,4 2,6 3.5,4"),
    ('_', 4.0, "0,0 4,0"),
    ('`', 2.0, "0.5,6 1.5,5"),
    ('{', 3.0, "(2.5,5.5,1,90,180) 1.5,3.6 0.5,3 1.5,2.4 (2.5,0.5,1,180,270)"),
    ('|', 2.0, "1,-0.5 1,6.5"),
    ('}', 3.0, "(0.5,5.5,1,90,0) 1.5,3.6 2.5,3 1.5,2.4 (0.5,0.5,1,0,-90)"),
    ('~', 4.0, "0,2.5 1,3.5 3,2.5 4,3.5"),
];

/// The glyph for `c` on the font's grid, or `None` when the font has no such character.
/// Lowercase letters come back as small capitals.
pub fn glyph(c: char) -> Option<Glyph> {
    if c.is_ascii_lowercase() {
        let mut g = glyph(c.to_ascii_uppercase())?;
        g.width *= SMALL_CAPS;
        for p in g.strokes.iter_mut().flatten() {
            *p = [p[0] * SMALL_CAPS, p[1] * SMALL_CAPS];
        }
        return Some(g);
    }
    let (_, width, src) = GLYPHS.iter().find(|(ch, _, _)| *ch == c)?;
    Some(Glyph { width: *width, strokes: parse(src) })
}

/// Whether the font draws `c`.
pub fn has_glyph(c: char) -> bool {
    let upper = c.to_ascii_uppercase();
    GLYPHS.iter().any(|(ch, _, _)| *ch == upper)
}

/// Every character the font draws, capitals and lowercase.
pub fn characters() -> impl Iterator<Item = char> {
    GLYPHS.iter().map(|(c, _, _)| *c).chain('a'..='z')
}

fn parse(src: &str) -> Vec<Vec<[f64; 2]>> {
    let mut strokes = Vec::new();
    for stroke in src.split(';') {
        let mut pts: Vec<[f64; 2]> = Vec::new();
        let mut rest = stroke.trim();
        while !rest.is_empty() {
            if let Some(after) = rest.strip_prefix('(') {
                let (inner, tail) = after.split_once(')').unwrap_or((after, ""));
                let n: Vec<f64> = numbers(inner);
                if let [cx, cy, r, a0, a1] = n[..] {
                    push_arc(&mut pts, cx, cy, r, a0, a1);
                }
                rest = tail.trim_start();
            } else {
                let (word, tail) = rest.split_once(' ').unwrap_or((rest, ""));
                if let [x, y] = numbers(word)[..] {
                    push_point(&mut pts, [x, y]);
                }
                rest = tail.trim_start();
            }
        }
        if !pts.is_empty() {
            strokes.push(pts);
        }
    }
    strokes
}

fn numbers(s: &str) -> Vec<f64> {
    s.split(',').filter_map(|t| t.trim().parse::<f64>().ok()).collect()
}

fn push_point(pts: &mut Vec<[f64; 2]>, p: [f64; 2]) {
    let same = pts.last().is_some_and(|q| (q[0] - p[0]).abs() < 1e-9 && (q[1] - p[1]).abs() < 1e-9);
    if !same {
        pts.push(p);
    }
}

fn push_arc(pts: &mut Vec<[f64; 2]>, cx: f64, cy: f64, r: f64, a0: f64, a1: f64) {
    let sweep = a1 - a0;
    let steps = (sweep.abs() / ARC_STEP_DEG).ceil().max(1.0) as usize;
    for i in 0..=steps {
        let a = (a0 + sweep * i as f64 / steps as f64).to_radians();
        push_point(pts, [cx + r * a.det_cos(), cy + r * a.det_sin()]);
    }
}
