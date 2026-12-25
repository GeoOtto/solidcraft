//! A print's row (`manufacture.prints[].rows[].listed`) can keep another tolerance the print gives
//! it that its limits don't hold (`tolerance_left`): a person then checks it, and Accept all leaves
//! the row. An older design has none, so its rows are as they were until the print is read again.
//! The last release does not know `prints` at all (see `manufacture-prints.rs`); an earlier Preview
//! leaves the field out and accepts the row as before.
