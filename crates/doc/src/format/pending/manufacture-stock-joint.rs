//! A use in a CAM setup's `workholding` can carry `joined`: `{point: {end?, floor?}, to, at,
//! near?, offset?, keep_grip?, across?}`, where the point of its jaws `point` is held to the point `to` of the part
//! or the stock (written like a zero pick), last read at `at` in the setup's WCS (`near`: the click, in the design; `across`: where it stands across its jaws too, mm). Left out when
//! unset; an older design has none and its vises are placed as before.
//! The last release does not know the key: it warns about the newer format, opens the design,
//! places the vise by itself in the middle of the stock, and keeps `manufacture` as it was read
//! when it saves.
