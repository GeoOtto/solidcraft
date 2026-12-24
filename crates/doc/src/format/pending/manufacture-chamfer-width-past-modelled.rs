//! A 2D chamfer operation (`manufacture.setups[].operations[]` `strategy: "chamfer2d"`) gains
//! `past_model` (bool, serde default false). With it, `width` is what is cut PAST a chamfer
//! already modelled on a picked edge, 0 cutting it as modelled (George, 2026-12-22, like Fusion);
//! the form writes `true` on every operation it makes. A file saved before this has no
//! `past_model`, so it reads `false` and `width` keeps its old meaning, the whole chamfer from the
//! sharp edge: an older job whose width the form filled in from a modelled chamfer (#237) cuts
//! exactly as it did, never twice as wide, and a modelled pick on it is shown red
//! (`ChamferWidthUnconfirmed`) until the operation is saved with a changed Width. No step
//! rewrites the file, because which picks stand under a modelled chamfer is known only from the
//! part. Toolpaths already saved are kept as they were made until generated again. The last
//! release ignores `past_model` and reads `width` as the whole chamfer, as it always has.
