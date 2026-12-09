//! A setup can name the setup that makes its stock (`manufacture.setups[].made_by`: a setup id,
//! the dovetail pre-op OP 40 that cuts the tenon it is held by). The setup keeps its own `stock`
//! as before; the key is left out when there is no link. An older design has no key and opens
//! unchanged. The last release does not know the key: it warns about the newer format, opens the
//! design, and keeps `manufacture` as it was read when it saves.
