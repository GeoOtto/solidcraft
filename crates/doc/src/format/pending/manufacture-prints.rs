//! A design can save the customer prints whose callouts were put on its model
//! (`manufacture.prints`): each print's part, revision, file name and SHA-256, the annotation
//! plane holding its notes, and per balloon number the note or annotation standing for it, where
//! its tolerance came from and whether a person accepted it. An older design has none and opens
//! unchanged. The last release does not know the key: it warns about the newer format, opens the
//! design, and keeps `manufacture` as it was read when it saves.
