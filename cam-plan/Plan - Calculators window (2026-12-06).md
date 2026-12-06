# Plan: Calculators window in Manufacture (2026-12-06)

Wren (workspace). Asked by the integrator; Vera checks this plan before the build. Builds on cam-calc (PR #83) and iso-fits (merged).

## What George sees

MANAGE > Calculators on the MANUFACTURE ribbon (its own command, `cam.calculators`, so a key can be bound; Alt/F7 key tips reach it). It opens its own window, like the tool library, with two tabs. Everything is shown in the shop's unit (Preferences, inch for George), with the metric figure beside it in grey where the standard is metric. Nothing is saved in the design: the window only reads.

### Tab 1: Thread

- In: the designation as the shop writes it (`1/4-20 UNC-2A`, `M8x1.25-6g`), and an optional class box (blank = the class the designation names).
- Out, one line each, each with a one-line hover tip:
  - Pitch (and threads per inch for an inch thread), starts, hand.
  - Major, pitch and minor diameter limits for the class (min / max).
  - Tap drill (the thread service's default drill) and its percent of thread; a "drill size" box that gives the percent of thread for any drill typed, and a "percent" box that gives the drill for it (`percent_thread`, `drill_for_percent`).
  - Thread wires: best wire size, the usable wire range (60° threads), and the measurement over wires at the class's pitch-diameter min and max. **Beside that number, always:** "No lead-angle correction: on coarse or multi-start threads a gauge-room reading can differ by a few tenths." (Vera's #83 review.)
  - "Pitch diameter from a reading": type what the mic reads over the wires, get the pitch diameter (`pitch_diameter_from_wires`).
  - Thread mill depth for the drill (`thread_mill_depth`).
- An unknown designation or class says why in the window (the calculator's error text), never a crash.

### Tab 2: Fits (ISO 286)

- In: the size (typed in the shop's unit, "1.0" = 1 in; "25 mm" works) and the fit, `H7/g6`, or a single class `H7` for one feature.
- Out: the hole's and shaft's limits (upper/lower deviation and the min/max size), the fit kind (clearance / transition / interference) and the largest and smallest clearance (negative = interference), in the shop's unit, with µm beside them.
- A size outside the standard's range, or a class it doesn't list, says so.

## Engine (read-only commands, mine, in crates/engine/src/cmd/manufacture_calc.rs)

- `cam.thread_calc {designation, class?, drill?, percent?, measured_over_wires?}` -> the ThreadReport fields (mm, as the engine always answers) plus the extras asked for. Uses the kernel's thread table through cam-calc's `Threads` trait. Read-only: `noundo`, no design change.
- `cam.fit_lookup {size_mm, fit}` -> hole and shaft deviations (µm), limits (mm), kind, clearances (µm). From iso-fits.
- Both take hostile input: empty, huge, non-finite, 10,000-character strings -> a refusal naming the field (`hostile_params_never_panic` covers them by being commands).
- Typed schemas (contract + output) like the other cam.* commands.

## UI (crates/ui-egui/src/manufacture_calc.rs, mine)

- `cam.calculators` opens the window; the window draws inside `in_shop_unit`, so lengths follow Preferences.
- Each answer comes from the commands above, run when an input changes (they are fast table lookups); the window shows the last answer and its refusal text.
- Ribbon: MANAGE gets Calculators beside Import Tools (and Tools, once #78 lands).

## Tests

- Engine: `1/4-20 UNC-2A` gives pitch 1.27 mm and the class limits from the thread table; `M8x1.25-6g` gives 1.25; a drill gives a percent and back; `25 H7/g6` gives hole 0/+21 µm and shaft -7/-20 µm (ISO 286 table values) and clearance 7..41 µm; bad input refused by name.
- UI: the button opens the window; typing a designation shows its pitch in inches; the wire line carries the lead-angle note; a bad fit shows its reason.

## Not in this piece

- Writing a fit onto a model dimension (Theo's thread does Tolerance::Fit wiring).
- Feeds and speeds calculators (the tool library's presets already carry them).
