//! The curves imported files give on their own (scribe lines, marking and layout curves), drawn
//! in the viewport. What is drawn is a polyline near each curve, for looking at only: picking
//! and anything else that decides reads the exact curve (`solidcraft_engine::doc::import_curves`).

use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, PoisonError};

use solidcraft_engine::doc::{Document, FeatureKind};

/// How far a drawn chord may be from its curve (mm).
const CHORD: f64 = 0.01;
/// Most points all the imported curves of one design are drawn with.
const MAX_POINTS: usize = 400_000;

/// One curve as drawn: its points in the design's frame, and the colour its file gives it.
pub(crate) struct Drawn {
    /// How the curve is named elsewhere (`<feature id>::<name>`), as `model.curve_at` answers it.
    #[expect(dead_code, reason = "read by the Scribe form when it highlights the curves picked")]
    pub reference: String,
    pub color: Option<[f32; 3]>,
    pub points: Vec<[f32; 3]>,
}

type Kept = Option<(u64, Arc<Vec<Drawn>>)>;

/// The last design's curves as drawn: a camera move draws them again without reading them again.
static KEPT: Mutex<Kept> = Mutex::new(None);

/// What the drawn curves depend on: which imports show, the text each was read from, and
/// where its component is placed.
fn key(doc: &Document) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for id in doc.curve_owners() {
        let Some(f) = doc.feature(id) else { continue };
        let FeatureKind::Import { step, records, body_index, .. } = &f.kind else { continue };
        (id, step.as_ptr() as usize, step.len(), records.is_some(), body_index).hash(&mut h);
        for v in doc.component_transform(f.component).iter().flatten() {
            v.to_bits().hash(&mut h);
        }
    }
    h.finish()
}

/// The design's imported curves as drawn. Hidden curves are left out. An import that cannot be
/// read for its curves draws none (`model.curves` says why).
pub(crate) fn drawn(doc: &Document) -> Arc<Vec<Drawn>> {
    let key = key(doc);
    if let Some((kept, drawn)) = KEPT.lock().unwrap_or_else(PoisonError::into_inner).as_ref()
        && *kept == key
    {
        return drawn.clone();
    }
    let mut out = Vec::new();
    let mut budget = MAX_POINTS;
    'owners: for id in doc.curve_owners() {
        let Ok(curves) = doc.import_curves(id) else { continue };
        for c in curves.iter().filter(|c| !c.curve.hidden) {
            let points: Vec<[f32; 3]> = c.curve.points(CHORD).into_iter().map(|p| p.map(|v| v as f32)).collect();
            if points.len() < 2 {
                continue;
            }
            if points.len() > budget {
                break 'owners;
            }
            budget -= points.len();
            out.push(Drawn { reference: c.reference(), color: c.curve.color, points });
        }
    }
    let drawn = Arc::new(out);
    *KEPT.lock().unwrap_or_else(PoisonError::into_inner) = Some((key, drawn.clone()));
    drawn
}
