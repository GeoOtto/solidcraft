//! An operation saves `free_feed` (mm/min) when its feed when not cutting was typed: the feed of a
//! 2D adaptive's moves between cuts while the whole tool is clear of the stock (George 2026-12-22,
//! beside Fusion). Without it the feed is worked out, three times the cutting feed up to 200 in/min,
//! so an older design's moves between cuts speed up when it is generated again. The last release
//! ignores the field (it warns about the newer format number) and makes those moves at the cutting
//! feed.
