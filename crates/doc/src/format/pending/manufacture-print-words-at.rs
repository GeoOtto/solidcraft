//! A row of a customer's print (`manufacture.prints[].rows[]`) can keep where a person dragged its
//! words to on the part (`words_at`, model mm). An older design has none: the app places the words
//! by itself, as before. An earlier Preview places them by itself too. The last release does not
//! know `prints` at all (see `manufacture-prints.rs`).
