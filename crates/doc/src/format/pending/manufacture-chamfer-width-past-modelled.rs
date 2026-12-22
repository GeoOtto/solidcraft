//! A 2D chamfer operation's `width` (`manufacture.setups[].operations[]` `strategy: "chamfer2d"`)
//! now means what is cut PAST a chamfer already modelled on a picked edge, 0 cutting it as
//! modelled (George, 2026-12-22, like Fusion); on an edge with no modelled chamfer it is the whole
//! chamfer, as before. Nothing in the file changes shape and no step rewrites it, because which
//! picks stand under a modelled chamfer is known only from the part. So an older job whose width
//! was filled in from a modelled chamfer (the form did that since #237) opens with the same
//! number, and when it is generated again it cuts that much past the modelled chamfer: the
//! toolpath says so with the note "Cut ... past the modeled chamfer, as set", and the person
//! sets Width to 0 to cut it as modelled. Toolpaths already saved are kept as they were made
//! until generated again. The last release reads `width` as the whole chamfer, as it always has.
