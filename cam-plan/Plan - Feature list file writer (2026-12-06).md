# Plan: the feature list file writer (2026-12-06)

Stream F (Link Lou), branch `cam-feature-list`. The integrator asked for it (2026-12-06), with the scribe/PMI thread. The format was agreed between F and the PMI thread and written into `cam-plan/INTERFACES.md` (2026-12-06).

## What it is for

George wants SolidCraft to read the customer's print into a numbered feature list that feeds ProShop's inspection dimension tagging. The PMI thread reads the print and matches callouts to faces (its plan, piece E). This piece is only the file: types, the checks that keep it safe to read, the name, and the reader for the ProShop side to mirror.

## Steps

1. `crates/cam-sheet/src/features.rs`, with these parts:
   - Serde types matching INTERFACES field for field.
   - `checked()`:
     - drops non-finite numbers and pictures whose names aren't plain, each with a warning;
     - warns on a repeated balloon number but keeps both rows;
     - never leaves a row read from a scan and not accepted by a person marked `confirmed` (Vera's rule; it becomes `needs_review` with a warning).
   - `to_json` and `from_json`. The reader refuses another format or a higher version. An unknown kind, status or source reads as other, and no row is dropped.
   - `file_name` and `picture_name`.
   - `FeatureOp::of(setup)`, which takes the op number exactly as the setup sheet does: the setup's own `op_number`, else `op_number_in(name)`.
2. `crates/cam-sheet/FEATURE-LIST.md`: the format for readers outside Rust.
3. Tests in `crates/cam-sheet/tests/features.rs`:
   - a round trip;
   - an unknown kind and status;
   - a newer version;
   - hostile numbers and pictures;
   - the scan rule;
   - the op number;
   - names;
   - an old file read with defaults.

Not here:
- Writing the file from the app. That is a command (`pmi.list.save`, or a step in `cam.post`) when the PMI thread's list exists. I'll agree which with that thread and the Simulate/Post thread.
- The ProShop side (5176 reader, In Process Check rows). It is built after SolidCraft writes real files, per issue 20 and #8.
- Why cam-sheet: it already holds the JobContext, the op-number rule and the plain-name rule this file must share. It needs no new crate or layer row.
