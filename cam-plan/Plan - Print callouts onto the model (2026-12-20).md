# Plan: the print's callouts onto the 3D model (2026-12-20)

George (2026-12-20, 00:45 UTC): "Did we loose reading the prints and automatically adding it to the 3d model as pmi call outs?"
Today the print is read (`print-callouts`), each callout is matched to the model (`print.match`) and a numbered feature
list is written (`print.features`, `solidcraft-feature-list` v1). Nothing puts a callout on the model. SolidCraft 0.67
(RFC 0025, model-based definition) gives the place: annotation planes holding driven, toleranced sketch dimensions,
GD&T frames (`annotation.frame.*`) and datum features (`annotation.datum.*`) on model faces and edges, shown in the
Browser and written as AP242 semantic PMI by `file.export_step` with `pmi: true`; plus 3D notes (`note.add`) on a plane.

Iggy's rules (2026-12-20): each item carries its balloon number and is marked "read from the print, not yet OK'd";
nothing reaches an exported STEP's PMI before George accepts that row; engine command + contract first (Vera), the
accept screen is a second PR.

## The rule that keeps unaccepted rows out of the STEP

An unaccepted row is a **3D note**, never a dimension, frame or datum. Notes are not semantic PMI (`PmiWritten` counts
datums, tolerances and dimensions only), so an export can never carry an unaccepted value, and no upstream export code
changes. Accepting a row replaces its note with the real annotation. No "pending" flag goes on upstream records.

## Piece 1 (this PR): `print.to_model`

Takes what `print.features` takes (callouts + model, units, optional print key `{part, rev, sha256}`), runs the same
match, then for each feature-list row:

| Row | On the model |
|---|---|
| matched / several / outside, with faces | a note on the print plane, anchored on the first matched face (point from the candidate's `at`, else the face's own point) |
| unmatched, not_a_size, or GD&T with no face | nothing on the model; the row stays in the list (the accept screen shows it beside the print) |

- **One annotation plane per print**, named `Print <part> Rev <rev>` (else `Print <file stem>`), `{view: "front"}`, so
  one click hides every unaccepted callout and `annotation.plane.delete` takes them all away. Running it again on the
  same print replaces that plane's notes; another print gets its own plane.
- **Note text**, one line, shop words: `F7  Ø.394 THRU 2X  +/-.005  (from print, not OK'd)`; `outside` rows add
  `model .3946`; `several` rows add `which face? n candidates`. Balloon `F<n>` = the feature list's `number`.
- **Our own record, not upstream's**: a design-saved list `print_rows` beside the Manufacture data:
  `{print: {part, rev, sha256}, plane, rows: [{number, note?, annotation?: {kind: dimension|frame|datum, id}, accepted: false}]}`.
  New file under `crates/doc/src/format/pending/`. This is what ties a balloon to what stands on the model, before
  and after acceptance, and what the ProShop list reads back.
- Reply: `{plane, notes: n, left_off: [{number, why}], rows}`. Dry run supported. One undo step.
- Scan rows (`source: scan`) go on the same way (still waiting for a person, as now).

## Piece 2 (next PR): accept, and the screen

`print.accept {rows: [n...]}` per row, one undo step:
- **Size** (linear, diameter, radius, chamfer leg, angle): `sketch.project` the matched faces' edges onto an annotation
  plane that sees them (a plane on the face itself when it is flat, else the print plane), then a driven
  `sketch.dimension` with `sketch.dimension_tolerance` from the row (± or limits as printed; title-block default when
  the print gave none, marked as such). Count (`2X`) on the constraint's `count`.
- **GD&T frame**: `annotation.frame.add` on the matched face, characteristic/tolerance/material/datums from the row.
  Today's matcher does not tie a frame to a face; piece 2 attaches a frame to the size callout it sits directly above
  or below (the common ASME stack), else it waits for the person to pick the face.
- **Datum feature**: `annotation.datum.add` with the print's letter on its face.
- The row's note is deleted; `print_rows` gets `annotation` and `accepted: true`.
- Screen: the list beside the print crop (scan crops exist), each row Accept / Pick face / Skip; Accept all for
  `confirmed` rows only.

## Checks

- Engine tests on a model + synthetic callouts: notes land on the plane with the right text and anchor face; rerun
  replaces, not duplicates; `file.export_step` with `pmi: true` reports 0 dimensions/tolerances/datums before accept.
- Piece 2: after accept, the export's PMI counts match the accepted rows; undo restores the note.
- Customer prints stay out of the repo; trial on George's samples read-only through his PC, as before.

## Open for Vera

1. Notes as the pending form (vs a flag on upstream records): OK?
2. `print_rows` saved beside the Manufacture data, or in the annotations folder's component?
3. Title-block default tolerances becoming real tolerances on accept: OK if the dimension's text marks them (e.g. the
   accept screen shows "from title block" and the person accepts it knowingly)?
