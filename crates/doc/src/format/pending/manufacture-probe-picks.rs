//! A probing operation can measure on the setup's stock or its fixtures
//! (`manufacture.setups[].operations[]` `strategy: "probe"`, key `picks`): a list of places spelled
//! as `zero_from` spells them, only faces and round walls. `{"on": "stock", "geometry": {"kind":
//! "face", "name": "+x"}}` is a side of the stock box in the setup's axes (`"axis"` for round
//! stock's side, `"hole"` for a tube's, a stock body's own face names), `{"on": "fixture",
//! "fixture": <use id>, "body", "geometry"}` a face of a library fixture where the setup has it,
//! `{"on": "design_fixture", "body", "geometry"}` one of a body used as a fixture. Left out of the
//! file when empty; an older design has none and opens unchanged. A build that knows `manufacture`
//! but not this key warns about the newer format, keeps the key when it saves, and until then has
//! a probing with nothing picked: it makes no toolpath, never one at another place. The last
//! release does not know the `manufacture` key and keeps all of it as it was read.
