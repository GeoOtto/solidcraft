//! A design can save the customer prints whose callouts were put on its model
//! (`manufacture.prints`): each print's part, revision, file name and SHA-256, the annotation
//! plane holding its notes, and per balloon number the note or annotation standing for it, where
//! its tolerance came from, whether a person accepted it, and what the match found on the
//! model for it (kind, status, limits, the faces it was measured on), the callout as
//! printed, whether a person left it off, and why a row is not on the model; whether it was read
//! from a scan, its page and box on the print, and a scan row's crop (picture number and pixels,
//! never the picture); the op a person picked to check it (`check_op`: `{"kind": "setup", "id": ...}`
//! or `{"kind": "final_inspection"}`), and the row as the feature list wrote it when the print was
//! read (`listed`, a `solidcraft-feature-list` v1 feature, in the print's `units`, saved on the
//! print as `"in"` or `"mm"`, with how they were told in `units_from`; a row kept from a reading in the other unit saves its own, `listed_units`); an accepted row's annotation may be its own note reworded as OK'd
//! (`{"kind": "note", "id": ...}`; a kind this build does not know is read as nothing on the
//! model, so the row asks to be accepted again: never a failed open), and a note on the print sits on the print's top view plane; a face a person pointed a row's
//! note at (`pointed`: body, index, name); whether the print shows a diameter sign (`diameter_sign`)
//! and whether its size was measured between faces a person picked (`size.by_hand`),
//! and whether a person picked it of the sizes it could be (`size.picked`); how many places have an accepted size
//! when nothing said which is meant, or one Accept all left for that (`one_of`); the rows of ordinate dimensions counted from a printed 0
//! (`ordinates`: balloon numbers `before` and `after` the 0; none saved means no zero is known); plus any planes made for
//! accepted sizes seen from the top or right, and at the steps their holes start on (`views` with
//! ` step` in the view's name, at most 16; an earlier build keeps the first 4 and leaves the rest's
//! planes on the model). An older design has none and opens
//! unchanged. The last release does not know the key: it warns about the newer format, opens the
//! design, and keeps `manufacture` as it was read when it saves. A Preview build from before
//! `{"kind": "note"}` knows `prints` but not that kind: the kinds are an internally tagged enum,
//! so reading that row fails the design's `manufacture` data as a whole (worked out from how the
//! enum is read, not opened in such a build). From this build on an unknown kind reads as
//! `unknown` instead.
