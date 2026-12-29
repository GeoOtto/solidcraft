//! The tapped holes a setup's part has and the thread in each, for picking them by their tap (a 2D
//! chamfer's). A hole is known as tapped from a thread marked in the design, from a print's thread
//! callout found on the model, or from a toolpath that taps or thread mills it, in that order. Size
//! alone never says it: a clearance hole can be the next thread's drill size.

use solidcraft_doc::ModelState;
use solidcraft_doc::manufacture::model::{OperationKind, Setup, Strategy, ToolKind};
use solidcraft_geom::Vec3Geom;
use solidcraft_kernel::FaceSurface;

use super::manufacture_toolpath::{RefKind, format_geometry_ref, locate};
use super::manufacture_true_shape::face_surface;
use crate::Session;

/// Two axes this near (mm, and in the cosine of their angle) are one hole's.
const SAME_AXIS: f64 = 1e-3;

/// Two threads whose diameters and pitches are this near (mm) are one: a size typed to four places.
const SAME_THREAD: f64 = 2.6e-3;

/// The holes with one thread.
#[derive(Clone, Debug, PartialEq)]
pub struct TappedHoles {
    /// The thread as a shop says it (`1/4-20`, `M6x1`).
    pub name: String,
    /// Its major diameter and pitch, mm.
    pub major: f64,
    pub pitch: f64,
    /// The holes' walls ("<body>::<face>"), one face of each.
    pub holes: Vec<String>,
}

/// The tapped holes of `setup`'s part bodies, by thread, smallest first.
#[must_use]
pub fn tapped_holes(s: &Session, st: &ModelState, setup: &str) -> Vec<TappedHoles> {
    let Some(setup) = s.doc.manufacture.setup(setup) else { return Vec::new() };
    let mut found = Found { setup, st, known: Vec::new(), out: Vec::new() };
    let marked = st.threads.iter().chain(st.modelled_threads.values().flatten());
    for t in marked.filter(|t| t.internal && setup.part_bodies.contains(&t.body)) {
        let Some(b) = st.body(&t.body) else { continue };
        for face in 0..b.body.face_count() {
            let Some(FaceSurface::Cylinder { origin, axis, radius }) = face_surface(&b.body, face) else { continue };
            let (along, off) = (axis.vec(), t.axis_point - origin);
            let on_it = (t.radius - radius).abs() <= SAME_AXIS
                && t.axis.vec().dot(along).abs() >= 1.0 - SAME_AXIS * SAME_AXIS
                && off.cross(along).len() <= SAME_AXIS;
            if on_it {
                found.add(&t.body, face, t.major_diameter, t.pitch);
            }
        }
    }
    let round = super::print_places::RoundFaces::default();
    for row in s.doc.manufacture.prints.iter().flat_map(|p| &p.rows) {
        let Some(size) = row.size.as_ref().filter(|z| z.kind == "thread" && (row.accepted || z.picked || z.status == "matched")) else { continue };
        let said = row.listed.as_ref().and_then(|f| f.thread.as_deref());
        let (Some(thread), Some(on)) = (said.and_then(|t| solidcraft_doc::read_shop_thread(t).ok()), size.candidates.first()) else { continue };
        for (body, face) in super::print_places::faces_meant(s, &round, row, on) {
            found.add(&body, face, thread.major_diameter, thread.pitch);
        }
    }
    for op in s.doc.manufacture.setups.iter().flat_map(|o| &o.operations) {
        let (OperationKind::ThreeAxis(strategy) | OperationKind::Positional { strategy, .. }) = &op.kind else { continue };
        let Some(tool) = s.doc.manufacture.tool(&op.tool) else { continue };
        let (holes, major, pitch) = match strategy {
            Strategy::Drill { holes, chamfer: None, .. } if tool.kind == ToolKind::Tap => (holes, Some(tool.diameter), tool.thread_pitch),
            Strategy::ThreadMill { holes, internal: true, thread, major_diameter, pitch, .. } => {
                let named = || thread.as_deref().and_then(|t| solidcraft_doc::read_shop_thread(t).ok()).map(|t| t.major_diameter);
                (holes, major_diameter.or_else(named), Some(*pitch))
            }
            _ => continue,
        };
        let (Some(major), Some(pitch)) = (major, pitch) else { continue };
        for reference in holes {
            if let Ok((b, face)) = locate(st, &setup.part_bodies, reference, RefKind::Face) {
                found.add(&b.name, face, major, pitch);
            }
        }
    }
    let mut out = found.out;
    out.sort_by(|a, b| a.major.total_cmp(&b.major).then(b.pitch.total_cmp(&a.pitch)));
    out
}

struct Found<'a> {
    setup: &'a Setup,
    st: &'a ModelState,
    /// The faces of the holes known already, by body: the first thread said of a hole stands.
    known: Vec<(String, usize)>,
    out: Vec<TappedHoles>,
}

impl Found<'_> {
    fn add(&mut self, body: &str, face: usize, major: f64, pitch: f64) {
        let sound = |v: f64| v.is_finite() && v > 0.0;
        if !(sound(major) && sound(pitch) && self.setup.part_bodies.iter().any(|b| b == body))
            || self.known.iter().any(|(b, f)| b == body && *f == face)
        {
            return;
        }
        let Some(b) = self.st.body(body) else { return };
        if !matches!(face_surface(&b.body, face), Some(FaceSurface::Cylinder { .. })) {
            return;
        }
        let Some(reference) = solidcraft_doc::naming::face_names(b).get(face).map(|n| format_geometry_ref(body, n)) else { return };
        self.known.extend(super::manufacture_plane::whole_wall(b, face).into_iter().map(|f| (body.to_string(), f)));
        let same = |t: &&mut TappedHoles| (t.major - major).abs() <= SAME_THREAD && (t.pitch - pitch).abs() <= SAME_THREAD;
        match self.out.iter_mut().find(same) {
            Some(t) => t.holes.push(reference),
            None => self.out.push(TappedHoles { name: thread_words(major, pitch), major, pitch, holes: vec![reference] }),
        }
    }
}

/// A thread by its size as a shop says it: `#10-24`, `1/4-20`, `1 1/2-6`, `M6x1`.
#[must_use]
pub fn thread_words(major: f64, pitch: f64) -> String {
    let near = |a: f64, b: f64| (a - b).abs() <= SAME_THREAD;
    let trim = |v: f64, places: usize| {
        let text = format!("{v:.places$}");
        if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.').to_string() } else { text }
    };
    // Metric first: 12 mm is no inch size, while 25.4 / 1 mm is no whole number of threads.
    let per_inch = 25.4 / pitch;
    let turns = [per_inch.round(), (per_inch * 2.0).round() / 2.0].into_iter().find(|n| *n > 0.0 && near(25.4 / n, pitch));
    let metric = near((pitch * 20.0).round() / 20.0, pitch) && near((major * 10.0).round() / 10.0, major);
    let Some(turns) = turns.filter(|_| !metric) else { return format!("M{}x{}", trim(major, 2), trim(pitch, 3)) };
    let turns = trim(turns, 1);
    if let Some(n) = (0..=12_u32).find(|n| near((0.060 + 0.013 * f64::from(*n)) * 25.4, major)) {
        return format!("#{n}-{turns}");
    }
    let sixteenths = (major / 25.4 * 16.0).round();
    if !(near(sixteenths / 16.0 * 25.4, major) && (1.0..1600.0).contains(&sixteenths)) {
        return format!("{}-{turns}", trim(major / 25.4, 4));
    }
    let (mut over, mut under) = (sixteenths as u32 % 16, 16);
    let whole = sixteenths as u32 / 16;
    while over > 0 && over.is_multiple_of(2) {
        (over, under) = (over / 2, under / 2);
    }
    match (whole, over) {
        (w, 0) => format!("{w}-{turns}"),
        (0, o) => format!("{o}/{under}-{turns}"),
        (w, o) => format!("{w} {o}/{under}-{turns}"),
    }
}

#[cfg(test)]
#[path = "manufacture_tapped_holes_tests.rs"]
mod tests;
