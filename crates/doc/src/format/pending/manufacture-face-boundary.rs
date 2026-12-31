//! A 2D Face can save a box, circle, chain of edges or sketch as the area it faces
//! (`manufacture.setups[].operations[]` `strategy: "face"`, key `boundary`, written as a 3D toolpath's).
//! Left out of the file when there is none. An older design has no such key: its Face takes the whole
//! stock, or stays inside its picked `outline`, as it did. The last release does not know the
//! `manufacture` key: it warns about the newer format, opens the design, and keeps `manufacture` as it
//! was read when it saves.
