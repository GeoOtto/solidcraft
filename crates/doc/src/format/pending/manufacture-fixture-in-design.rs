//! `piece` of a use in a CAM setup's `workholding` can carry `names` and `moving`, for a fixture of
//! the library brought into the design as its file has it. `names`: the bodies of the library's
//! model that stand in the component. `moving`: a list of `{component, made, names, moves, set}`, the
//! vise's jaws and jaw plates, each a component inside that one. `made` is then the hash of the
//! model's file, in `piece` as in each of `moving`. All are left out when unset; an older design has
//! none, its library fixtures are drawn from the library as before, and opening it or saving a setup of
//! it makes no component for them.
//! The last release does not know `piece` at all: it warns about the newer format, opens the design
//! with the components as any others, takes the fixture from the library, and keeps `manufacture` as
//! it was read when it saves.
