//! A thread milling operation can save where its cutting feed is measured
//! (`manufacture.setups[].operations[]` `strategy: "thread_mill"`, key `feed_at`): `tool_center`
//! posts the feed as typed. The default, the cutting edge, is left out of the file, and it is what
//! an older design cuts at, so it opens unchanged. A build that does not know the key cuts at the
//! cutting edge, the slower feed inside a hole.
