//! A CAM setup can carry `fixture_links`: `[{use, component}]`, each a library fixture of its
//! workholding (by use id) and the design component that shows it in the design. The bodies placed
//! through such a component are workholding: an export, a mass, a view of a drawing and a setup's
//! part leave them out unless they are named. Left out when a setup shows none; an older design has
//! no such key and opens unchanged.
//! The last release does not know the key: it warns about the newer format, opens the design, and
//! keeps `manufacture` as it was read when it saves. It does show the fixture's component as an
//! ordinary part, and writes it in an export.
