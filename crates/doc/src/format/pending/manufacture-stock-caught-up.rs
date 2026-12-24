//! A setup's findings (`manufacture.setups[].findings[]`) can hold `{"kind": "stock_caught_up",
//! "from": [mm], "to": [mm]}`: the setup's stock is an amount added to the part and had fallen
//! behind it in an older build, and it was sized again with the first change to the part. A note
//! that saving the setup takes off. An older design has none and opens unchanged; a build from
//! before this change reads it as a finding it does not know and keeps the stock as saved.
