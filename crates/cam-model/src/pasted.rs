//! What of a toolpath pasted into another setup or design has to be looked at before it is right there.

use serde::{Deserialize, Serialize};

/// What a paste could not settle by itself. Kept with the operation, and shown red, until a person
/// has opened the toolpath and saved it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Pasted {
    /// How many of its picks are not there, of `picks`; 0 of 0 when all are.
    #[serde(skip_serializing_if = "none")]
    pub missing: u32,
    #[serde(skip_serializing_if = "none")]
    pub picks: u32,
    /// A list of picks has none left. Nothing picked can mean the whole part, so no toolpath is made
    /// until a person has picked again.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub no_picks: bool,
    /// Heights that were typed where the zero or the stock's top is another: their names and values, mm.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub heights: Vec<(String, f64)>,
    /// How high the stock and the vise stand here, mm, where a typed Clearance or Retract is lower.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stands: Option<f64>,
    /// It holds a place in X and Y from the other setup's zero.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub places: bool,
    /// Typed lines, written for the other setup.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub typed_lines: bool,
}

fn none(n: &u32) -> bool {
    *n == 0
}

/// One thing of [`Pasted`] to look at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "check", rename_all = "snake_case")]
pub enum PasteCheck {
    Picks { missing: u32, of: u32 },
    Heights {
        typed: Vec<(String, f64)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stands: Option<f64>,
    },
    Places,
    TypedLines,
}

impl Pasted {
    /// The most heights an operation has to name.
    const MAX_HEIGHTS: usize = 8;

    /// Each thing to look at, the picks first: without them the rest means little.
    #[must_use]
    pub fn checks(&self) -> Vec<PasteCheck> {
        let picks = (self.missing > 0).then_some(PasteCheck::Picks { missing: self.missing, of: self.picks });
        let heights = (!self.heights.is_empty()).then(|| PasteCheck::Heights { typed: self.heights.clone(), stands: self.stands });
        let places = self.places.then_some(PasteCheck::Places);
        let lines = self.typed_lines.then_some(PasteCheck::TypedLines);
        [picks, heights, places, lines].into_iter().flatten().collect()
    }

    /// Whether a design file may hold it.
    #[must_use]
    pub fn is_sound(&self) -> bool {
        self.missing <= self.picks
            && self.heights.len() <= Self::MAX_HEIGHTS
            && self.stands.is_none_or(f64::is_finite)
            && self.heights.iter().all(|(name, z)| z.is_finite() && name.chars().count() <= 40 && !name.chars().any(char::is_control))
    }
}

impl PasteCheck {
    /// What a person has to do, a length written by `length`.
    #[must_use]
    pub fn words(&self, length: &dyn Fn(f64) -> String) -> String {
        match self {
            Self::Picks { missing, of } if missing == of => "Its picks are not on the part this setup cuts. Pick again and save it".into(),
            Self::Picks { missing, of } => format!("{missing} of its {of} picks are not on the part this setup cuts. Pick again and save it"),
            Self::Heights { typed, stands: None } => format!("{} typed in another setup. Check them and save it", Self::heights(typed, length)),
            Self::Heights { typed, stands: Some(z) } => format!(
                "{} typed in another setup, and the stock or vise stands up to {} here. Raise Clearance and Retract over it and save it",
                Self::heights(typed, length),
                length(*z)
            ),
            Self::Places => "Its place was set from another setup's zero. Check where it cuts and save it".into(),
            Self::TypedLines => "Typed lines copied from another setup. Read them and save it".into(),
        }
    }

    /// `Top 0, Bottom -1.250`.
    #[must_use]
    pub fn heights(typed: &[(String, f64)], length: &dyn Fn(f64) -> String) -> String {
        typed.iter().map(|(name, z)| format!("{name} {}", length(*z))).collect::<Vec<_>>().join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_thing_to_look_at_is_said_once_and_a_settled_paste_says_nothing() {
        assert!(Pasted::default().checks().is_empty());
        let p = Pasted { missing: 2, picks: 5, heights: vec![("Top".into(), 0.0), ("Bottom".into(), -31.75)], places: true, typed_lines: true, ..Pasted::default() };
        let words: Vec<String> = p.checks().iter().map(|c| c.words(&|mm| format!("{:.3}", mm / 25.4))).collect();
        assert_eq!(words.len(), 4);
        assert!(words[0].starts_with("2 of its 5 picks"), "{words:?}");
        assert!(words[1].starts_with("Top 0.000, Bottom -1.250 typed in another setup"), "{words:?}");
        let low = Pasted { stands: Some(50.8), ..p }.checks()[1].words(&|mm| format!("{:.3}", mm / 25.4));
        assert!(low.contains("stands up to 2.000 here"), "{low}");
    }

    #[test]
    fn a_settled_paste_saves_as_nothing_and_a_broken_one_is_not_taken() {
        assert_eq!(serde_json::to_string(&Pasted::default()).unwrap(), "{}");
        assert!(!Pasted { missing: 3, picks: 1, ..Pasted::default() }.is_sound());
        assert!(!Pasted { heights: vec![("Top".into(), f64::NAN)], ..Pasted::default() }.is_sound());
    }
}
