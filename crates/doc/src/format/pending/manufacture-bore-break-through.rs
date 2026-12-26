//! A bore can save how far it goes past the end of a through hole
//! (`manufacture.setups[].operations[]` `strategy: "bore"`, key `break_through`, mm). Left out of the
//! file when not typed: the bore then goes the tool's corner radius and a little more past it, also
//! in an older design when its toolpath is made again. The last release does not know the
//! `manufacture` key: it warns about the newer format, opens the design, and keeps `manufacture` as
//! it was read when it saves.
