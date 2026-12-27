//! A Parallel, 3D Contour or Steep and Shallow operation can have `boundary_by`: `contact` holds the
//! point where the tool touches the part inside a drawn boundary. Written only then; missing means the
//! tool's center stays inside it, as before. The last release does not know the field: it warns about
//! the newer format, opens the design, and keeps `manufacture` as it was read when it saves.
