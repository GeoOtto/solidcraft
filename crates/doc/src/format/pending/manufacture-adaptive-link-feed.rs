//! A 2D adaptive operation saves `link_feed` (`{times, most}`: how many times its cutting feed its
//! links over floor already cut feed at, and the fastest, mm/min; George 2026-12-22, beside
//! Fusion). An older design has none and reads the built-in, three times the cutting feed up to
//! 200 in/min, so its links speed up when it is generated again. The last release ignores the
//! field (it warns about the newer format number) and cuts its links at the cutting feed.
