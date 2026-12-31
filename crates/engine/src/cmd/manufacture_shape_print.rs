//! One number for a body's shape that stays the same from one run of the app to the next: what a
//! saved toolpath was made from can be told apart from what the design is now
//! without keeping the body itself.

use std::io;
use std::sync::{Mutex, PoisonError};

use serde::Serialize;
use serde_json::ser::{Formatter, Serializer};
use sha2::{Digest, Sha256};
#[cfg(test)]
use solidcraft_doc::manufacture::model::{MoveKind, Toolpath};
use solidcraft_kernel::{Body, MeshTolerance, WeakBodyIdentity};

/// Lengths are told apart to about .00001 mm, so the last digits of another computer's arithmetic
/// are no change. An odd size on purpose: with a round one a drawing's own dimensions fall half way
/// between two steps (25/64 in is 9.921875 mm), where the last digit does decide.
const LENGTH: f64 = 0.000_009_87;
/// Everything else (directions, angles, knots, weights, places on a face), to a tenth of a
/// billionth: a direction .00001 off moves the far end of a 1 m part .01 mm.
const FINE: f64 = 1e-10;

/// Up to here every whole number is a number of its own.
const EXACT: f64 = 9_007_199_254_740_992.0;

/// The keys of a body's record that hold lengths in mm.
const LENGTHS: &[&str] = &["center", "major_radius", "minor_radius", "origin", "point", "points", "radii", "radius", "radius_at_origin", "tolerance"];

/// Writes JSON with its numbers as counts of [`LENGTH`] or [`FINE`].
#[derive(Default)]
struct Rounded {
    key: String,
    reading_key: bool,
    /// For each object being written, whether it is a profile or in one: a profile is placed by a
    /// matrix that may make it bigger, so its lengths are taken as fine as the rest.
    in_profile: Vec<bool>,
}

impl Formatter for Rounded {
    fn begin_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        let inside = self.in_profile.last().copied().unwrap_or(false) || self.key == "profile";
        self.in_profile.push(inside);
        w.write_all(b"{")
    }

    fn end_object<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        self.in_profile.pop();
        w.write_all(b"}")
    }

    fn begin_object_key<W: ?Sized + io::Write>(&mut self, w: &mut W, first: bool) -> io::Result<()> {
        self.key.clear();
        self.reading_key = true;
        if first { Ok(()) } else { w.write_all(b",") }
    }

    fn end_object_key<W: ?Sized + io::Write>(&mut self, _: &mut W) -> io::Result<()> {
        self.reading_key = false;
        Ok(())
    }

    fn write_string_fragment<W: ?Sized + io::Write>(&mut self, w: &mut W, fragment: &str) -> io::Result<()> {
        if self.reading_key {
            self.key.push_str(fragment);
        }
        w.write_all(fragment.as_bytes())
    }

    fn write_f64<W: ?Sized + io::Write>(&mut self, w: &mut W, value: f64) -> io::Result<()> {
        let length = LENGTHS.contains(&self.key.as_str()) && !self.in_profile.last().copied().unwrap_or(false);
        write_counted(w, value, if length { LENGTH } else { FINE })
    }
}

/// `value` as a count of `step`; one too big to be counted exactly as the number it is.
fn write_counted<W: ?Sized + io::Write>(w: &mut W, value: f64, step: f64) -> io::Result<()> {
    let n = (value / step).round();
    if n.abs() < EXACT { write!(w, "{}", n as i64) } else { write!(w, "x{:016x}", value.to_bits()) }
}

/// The print of anything that can be written as JSON, as 64 hex digits; `None` for what can't.
pub(super) fn print_of(value: &impl Serialize) -> Option<String> {
    let mut hash = Sha256::new();
    value.serialize(&mut Serializer::with_formatter(&mut hash, Rounded::default())).ok()?;
    Some(hex(hash))
}

/// The print of `toolpath`'s moves: where the tool goes, how it stands and how fast. `None` for one
/// that can't be read.
#[cfg(test)]
pub(super) fn moves_print(toolpath: &Toolpath) -> Option<String> {
    let mut hash = Sha256::new();
    for m in &toolpath.moves {
        match &m.kind {
            MoveKind::Rapid => hash.update(b"r"),
            MoveKind::Linear => hash.update(b"l"),
            other => hash.update(print_of(other)?),
        }
        for (values, step) in [(m.to.as_slice(), LENGTH), (m.axis.as_slice(), FINE), (std::slice::from_ref(&m.feed), FINE)] {
            values.iter().for_each(|v| hash.update(counted(*v, step)));
        }
    }
    Some(hex(hash))
}

/// `value` as a count of `step`, in nine bytes that no other count has.
fn counted(value: f64, step: f64) -> [u8; 9] {
    let n = (value / step).round();
    let (kind, bits) = if n.abs() < EXACT { (0, n as i64 as u64) } else { (1, value.to_bits()) };
    let mut out = [kind; 9];
    out.iter_mut().skip(1).zip(bits.to_le_bytes()).for_each(|(o, b)| *o = b);
    out
}

fn hex(hash: Sha256) -> String {
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The print of `text` as it stands.
pub(super) fn text_print(text: &[u8]) -> String {
    let mut hash = Sha256::new();
    hash.update(text);
    hex(hash)
}

/// The print of `text`, as Rust writes a value out for a person: each number in it as fine as a
/// direction, so the last digits of another computer are no change.
pub(super) fn written_print(text: &str) -> String {
    let mut out = Vec::with_capacity(text.len());
    for word in text.split_inclusive(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'))) {
        let end = word.trim_end_matches(|c: char| !(c.is_alphanumeric() || matches!(c, '.' | '-' | '+' | '_')));
        match end.parse::<f64>().ok().filter(|_| end.contains(['.', 'e'])) {
            Some(n) => {
                out.extend(counted(n, FINE));
                out.extend(word.get(end.len()..).unwrap_or_default().as_bytes());
            }
            None => out.extend(word.as_bytes()),
        }
    }
    text_print(&out)
}

/// A body and the print worked out for it.
type Printed = (WeakBodyIdentity, Option<String>);
/// The most kept: the bodies of a few designs.
const MOST_KEPT: usize = 128;
static KEPT: Mutex<Vec<Printed>> = Mutex::new(Vec::new());

/// The print of a mesh body: its triangles are all there is to it, and come as they are whatever is
/// asked, so their numbers go in as the file has them. `None` for an exact body, whose record is its shape.
fn print_of_mesh(body: &Body) -> Option<String> {
    if !body.is_mesh() {
        return None;
    }
    let m = body.mesh(&MeshTolerance::chord(0.05)).ok()?;
    let mut hash = Sha256::new();
    hash.update(b"mesh");
    m.positions.iter().flat_map(|p| [p.x, p.y, p.z]).for_each(|x| hash.update(x.to_le_bytes()));
    m.triangles.iter().flatten().for_each(|i| hash.update(i.to_le_bytes()));
    Some(hex(hash))
}

/// The print of `body`'s shape: its surfaces, curves and corners, where they are and how they join,
/// whatever its name and color. `None` for one that can't be read, which is like no other body, nor
/// like itself. Reading a big body takes a while: not for the window's own thread.
pub(super) fn shape_print(body: &Body) -> Option<String> {
    let kept = || KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, print)) = kept().iter().find(|(b, _)| b.matches(body)) {
        return print.clone();
    }
    let print = if body.is_mesh() { print_of_mesh(body) } else { print_of(body.record()) };
    let mut kept = kept();
    kept.retain(|(b, _)| b.is_alive());
    if kept.len() >= MOST_KEPT {
        kept.remove(0);
    }
    kept.push((body.weak_identity(), print.clone()));
    print
}

#[cfg(test)]
#[path = "manufacture_shape_print_tests.rs"]
mod tests;
