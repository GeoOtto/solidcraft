//! A setup's findings can say that its work offset's place on the machine was cleared
//! (`manufacture.setups[].findings[]`: `{"kind": "offset_place_dropped", "why"}`), when it came
//! from a fixture and could not be worked out, or was typed for another machine. An older design has none and opens unchanged. The
//! last release reads a kind it does not know as one it can't name, and keeps it.
