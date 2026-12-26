//! A setup whose stock comes from an earlier setup can keep that setup's dovetail tenon
//! (`{"kind": "from_setup", "setup", "tenon"}`), so the second part of an op (OP50-2) is held by the
//! same tenon as the first. The key is left out when there is none, so other designs save as before.
//! The last release warns about the newer format number and opens the design without the tenon: its
//! dovetail vise then holds the block instead.
