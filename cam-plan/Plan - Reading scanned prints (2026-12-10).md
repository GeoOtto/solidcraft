# Plan: reading scanned prints

Piece E2's second half: reading a print that is only a picture. Many customer RFQ prints are scans, and so is
one of George's four samples (RCO49280-08.001: one 300 dpi page, no text layer). Today the reader gives such
a page no rows and warns "page 1 is a picture of the print with no text".

## What does the reading

There is no OCR inside the app. General OCR misreads drawings: Ø, ±, counterbore and depth symbols, GD&T
frames, stacked tolerances, and text turned 90°. The open engines are C++ (the app is Rust-only), or would
need training data we don't have. Plan E2 already says the picture is read by the assistant through
commands. So:

1. **The picture out.** `print_read` writes a scan page's picture as it is stored. A JPEG (DCT) is passed
   through. A Flate or CCITT image is decoded and written as PNG with the `image` crate, which is already a
   workspace dependency. It also writes the transform from pixels to sheet millimetres, taken from the
   page's image placement (the `cm` before `Do`). It never rasterises vector drawing: if a page has vector
   drawing and no text, it is reported and left alone.
   CLI: `solidcraft-cli print-callouts <pdf> --page-picture <page> <out.png|jpg>`. Picture files go to a
   temp folder or next to the job, never into the repo.
2. **The assistant reads it** as a list of *spans*, the same shape the text layer gives: `{page, text,
   box_px [[x0,y0],[x1,y1]], turned: 0|90, size_px}`. Each span is one run of text as printed. The
   assistant does not interpret it: no kinds, values or tolerances. The rule for the assistant is "write
   what is printed, symbols as Unicode (Ø ± ° ⌴ ⌵ ↧), one span per printed line piece".
   Added after trial 8 (RCO scan, 2026-12-10): `turned` is 0/90/180/270 counter-clockwise *as the
   picture is viewed*, so on a picture stored on its side upright text is 270. Each span also carries
   `callout`, a number the assistant gives each callout it sees: spans with one number are read as one
   callout and never joined with others. Handwritten notes beside printed sizes joined them by nearness
   (Ø.5000 lost, a slot width read as a diameter, a depth buried in another row), so the assistant
   numbers every callout, each handwritten note its own. That is grouping, not interpreting: the
   values still come from the one parser. A span's named `picture` also picks its row's crop.
3. **One parser.** `--scan-spans <file.json>` turns the spans into the text layer's `TextSpan`s in
   millimetres and runs the same `callouts()`, so grouping, stacked tolerances, title-block places,
   default tolerances, sheet lists and junk filters are the code the three CAD prints proved. Nothing is
   parsed twice.
4. **Marked as a scan.** Every callout from a scan page carries `source: "scan"`. `print.features` writes
   `FeatureSource::Scan` and `accepted_by_person: false`. `print.match` still runs, so the person sees the
   model's value beside the read one.

## Vera's acceptance rule (2026-12-06), as built

- A number read from a scan is never a PMI value or a ProShop dimension until a person has seen it beside
  the picture and accepted it.
- Until then, its row is `needs_review` with no `in_tolerance`, whatever the match says. `cam-sheet::checked`
  already forces this on any scan row with `accepted_by_person: false`; the engine sets nothing else.
- Nothing in this piece sets `accepted_by_person` to true: not the CLI, the engine, or the assistant. A
  person accepts in E4's list panel, row by row, with the row's crop of the picture beside it. Before E4,
  nothing accepts at all, so the rows stay `needs_review`.
- The ProShop side must skip unaccepted rows (Lou's side; confirm on the plan PR).
- The title block's default tolerances read from a scan count as scan values too. A row whose limits come
  from them shows `default_applied` with a note "defaults read from a scan".
- A list made from a print whose sha256 has changed is a new list: acceptances never carry across.
- Each scan row gets a crop of its box (the `picture` field, a plain file name beside the list), so the
  person compares the number with the print, not with our reading of it.
  The crop comes from the picture the row was read off (the smallest picture on the page holding its
  box, so a detail pasted over the scan is cropped from the detail). A scan row with no crop says why
  in the list's warnings (`F<n>: no picture crop could be made: <why>`), and E4 must not let a person
  accept a scan row that has no `picture` (Vera, #478).

## Privacy

The picture goes to the assistant (Claude) to be read, the way the ProShop setup-sheet reader already sends
scanned sheets. It is not kept in the repository, the cloud workspace, or any file outside the job's folder
or a temp folder deleted after the run. Customer names in the title block are read like any text, and the
feature list carries no title-block text except tolerances. **George is asked before the first real scan
is read.**

## Proof

- Repo tests: a PDF made in the test with lopdf, holding one small greyscale image (Flate and DCT), checks
  that the picture comes out byte-for-byte with the right pixel-to-mm transform. A hand-written spans file
  runs through `--scan-spans` and checks the kinds and values, the scan source, `needs_review`, no
  `in_tolerance`, and the crop names. No customer picture goes into the repo.
- Trial on RCO49280-08.001 on George's PC: the assistant's spans are compared with a hand count of the
  print's callouts, and misses and misreads are reported, never hidden.

## Pull requests

1. `cam-print-scan-picture`: `--page-picture` and the transform (io + CLI).
2. `cam-print-scan-spans`: `--scan-spans`, the scan source through print.features, crops.
3. Trial on RCO, then E4's accept-in-the-panel comes with the list panel.
