//! A print's view laid over the model (`manufacture.prints[].laid[]`) can say which strips of its
//! picture each text covers (`texts`), and a print can say its views show all of their lines
//! (`print_lines`). With `texts` and without `print_lines`, matched callouts are drawn on the faces
//! they are for and the picture shows only the other texts. An older design has neither: its views
//! were laid whole, and stay so until the print is laid again. The last release does not know
//! `prints` at all (see `manufacture-prints.rs`); an earlier Preview shows the pictures whole.
