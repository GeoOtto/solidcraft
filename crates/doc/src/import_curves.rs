//! The curves an imported file gives on their own, outside any solid: scribe lines, marking
//! and layout curves ([`kernel::ImportedCurve`]).
//!
//! They belong to the Import feature that read the file and are read from it when asked for,
//! through the kernel's cache of recent imports: nothing later in the timeline changes them, so
//! the model state does not carry them. Each has a name that stays the same while the file
//! does, and other features and machining operations name a curve as `<feature id>::<name>`.

use crate::assembly::{apply_point, mat_mul};
use crate::{DocError, Document, FeatureKind, Result, kernel};
use solidcore_record::Vec3;

/// What parts a curve's owner from its name in a reference. A name may hold it too: the
/// reference splits at the last one.
pub const CURVE_REF_SEPARATOR: &str = "::";

/// One curve of an Import feature, placed in the design.
#[derive(Clone, Debug, PartialEq)]
pub struct DesignCurve {
    /// The Import feature that owns it.
    pub feature: u64,
    /// Its name within that feature ([`curve_names`]).
    pub name: String,
    /// The curve as read, `transform` and `ends` carried into the design's frame (the feature's
    /// component placement applied), so [`kernel::ImportedCurve::points`] gives design points.
    pub curve: kernel::ImportedCurve,
}

impl DesignCurve {
    /// How other features name it: `<feature id>::<name>`.
    pub fn reference(&self) -> String {
        format_curve_ref(self.feature, &self.name)
    }
}

/// `<owner>::<name>`.
pub fn format_curve_ref(owner: u64, name: &str) -> String {
    format!("{owner}{CURVE_REF_SEPARATOR}{name}")
}

/// A curve reference's owner (when it names one) and the curve's name. `7::SCRIBE-1` is curve
/// `SCRIBE-1` of feature 7; a text with no separator, or whose owner is not a feature id, is a
/// bare name, to be looked for in every owner the asker allows.
pub fn parse_curve_ref(text: &str) -> (Option<u64>, &str) {
    match text.rsplit_once(CURVE_REF_SEPARATOR) {
        Some((owner, name)) => match owner.parse() {
            Ok(owner) => (Some(owner), name),
            Err(_) => (None, text),
        },
        None => (None, text),
    }
}

/// The names of an import's curves, one each, in order. A curve keeps the name the file gives
/// it when it has one that no other curve of the file shares; else it is named after the file's
/// own record of it (`#905`), and a record the file places more than once is told apart by its
/// place in the file's order (`#905~2`). The same file gives the same names every time.
pub fn curve_names(curves: &[kernel::ImportedCurve]) -> Vec<String> {
    use std::collections::HashMap;
    fn own(c: &kernel::ImportedCurve) -> Option<&str> {
        let name = c.name.trim();
        (!name.is_empty() && !name.starts_with('#') && name.len() <= 128 && !name.chars().any(char::is_control)).then_some(name)
    }
    let mut shared: HashMap<&str, usize> = HashMap::new();
    for name in curves.iter().filter_map(own) {
        *shared.entry(name).or_default() += 1;
    }
    let mut placed: HashMap<u64, usize> = HashMap::new();
    curves
        .iter()
        .map(|c| match own(c).filter(|name| shared.get(name) == Some(&1)) {
            Some(name) => name.to_string(),
            None => {
                let n = placed.entry(c.source_item).or_default();
                *n += 1;
                if *n == 1 { format!("#{}", c.source_item) } else { format!("#{}~{n}", c.source_item) }
            }
        })
        .collect()
}

impl Document {
    /// The Import features whose curves show now: not suppressed, and before the timeline
    /// marker. A feature listed here may still have no curves.
    pub fn curve_owners(&self) -> Vec<u64> {
        let end = self.marker.unwrap_or(self.features.len()).min(self.features.len());
        self.features.iter().take(end).filter(|f| !f.suppressed && matches!(f.kind, FeatureKind::Import { .. })).map(|f| f.id).collect()
    }

    /// The curves of Import feature `feature`, placed in the design. Empty for a feature that
    /// is suppressed or rolled back; an error for one that is no Import or whose file cannot be
    /// read.
    pub fn import_curves(&self, feature: u64) -> Result<Vec<DesignCurve>> {
        let index = self.feature_index(feature).ok_or_else(|| DocError::Unknown(format!("feature {feature}")))?;
        let f = self.features.get(index).ok_or_else(|| DocError::Unknown(format!("feature {feature}")))?;
        let FeatureKind::Import { step, records, body_index, .. } = &f.kind else {
            return Err(DocError::Invalid(format!("feature {feature} is not an import: only an import has curves of its own")));
        };
        if f.suppressed || self.marker.is_some_and(|m| index >= m) {
            return Ok(Vec::new());
        }
        let imp = match (records, body_index) {
            (Some(r), None) => kernel::records_import_shared(r)?,
            (None, _) if step.is_empty() => return Ok(Vec::new()),
            (None, index) => kernel::step_import_selection_shared(step, *index)?,
            (Some(_), Some(_)) => return Err(DocError::Invalid("a body_index selects from STEP text, which this import does not hold".into())),
        };
        let frame = self.component_transform(f.component);
        if !frame.iter().flatten().all(|v| v.is_finite()) {
            return Err(DocError::Invalid("the import's component placement is not finite".into()));
        }
        let names = curve_names(&imp.curves);
        Ok(imp
            .curves
            .iter()
            .zip(names)
            .map(|(c, name)| {
                let mut curve = c.clone();
                curve.transform = mat_mul(&frame, &c.transform);
                curve.ends = c.ends.map(|p| {
                    let q = apply_point(&frame, Vec3::new(p[0], p[1], p[2]));
                    [q.x, q.y, q.z]
                });
                DesignCurve { feature, name, curve }
            })
            .collect())
    }

    /// The curve a reference names ([`parse_curve_ref`]). A bare name is looked for in
    /// `owners`, in order, and must be in exactly one of them. `Ok(None)`: no such curve now
    /// (the caller reports it missing; a reference is never moved to another curve).
    pub fn curve_by_ref(&self, reference: &str, owners: &[u64]) -> Result<Option<DesignCurve>> {
        let (owner, name) = parse_curve_ref(reference);
        let find = |feature: u64| -> Result<Option<DesignCurve>> { Ok(self.import_curves(feature)?.into_iter().find(|c| c.name == name)) };
        if let Some(owner) = owner {
            return if self.feature(owner).is_some_and(|f| matches!(f.kind, FeatureKind::Import { .. })) { find(owner) } else { Ok(None) };
        }
        let mut found = None;
        for owner in owners.iter().take(1024) {
            if !self.feature(*owner).is_some_and(|f| matches!(f.kind, FeatureKind::Import { .. })) {
                continue;
            }
            if let Some(curve) = find(*owner)? {
                if found.is_some() {
                    return Err(DocError::Invalid(format!(
                        "more than one import has a curve named `{name}`: name its import too, as `<import>::{name}`"
                    )));
                }
                found = Some(curve);
            }
        }
        Ok(found)
    }
}

#[cfg(test)]
#[path = "import_curves_tests.rs"]
mod tests;
