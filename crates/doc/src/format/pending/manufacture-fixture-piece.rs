//! A use in a CAM setup's `workholding` can carry `piece`: `{component, made}`, the component of the
//! design that the fixture is (a new plate made while setting up), and a digest of its bodies as
//! they came from the fixture library. Left out when unset; an older design has none, its fixtures
//! are drawn from the library as before, and opening it makes no component.
//! The last release does not know the key: it warns about the newer format, opens the design with
//! the component as any other, takes the fixture from the library, and keeps `manufacture` as it was
//! read when it saves.
