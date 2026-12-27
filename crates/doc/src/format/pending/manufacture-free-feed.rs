//! An Adaptive operation saves `manufacture.setups[].operations[].free_feed` (mm/min) when its feed
//! when not cutting was typed: the feed of its moves between cuts over floor already cut. The key is
//! left out when it is worked out from the cutting feed, as in every operation saved before it was
//! added, so an older design opens unchanged. The last release does not know the key: it warns about
//! the newer format, opens the design, and keeps `manufacture` as it was read when it saves.
