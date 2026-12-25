//! A print saved with a design (`manufacture.prints`) can say which of its views are laid over the
//! model (`laid`): for each, the canvas showing it (an ordinary canvas of the design, by id), the
//! side of the part it shows, and the piece of the print's page it was cut from as page fractions.
//! An older design has none and opens unchanged. The last release does not know `prints` at all
//! (see `manufacture-prints.rs`); a Preview build that knows `prints` but not `laid` opens the
//! design, shows the canvases as canvases, and drops only which print view each one is.
