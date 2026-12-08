# Plan: Manual NC entries (comment, stop, optional stop, dwell, pass-through)

Owner: Post Paul (stream B), with the forms thread (G: the form), Sim Simone (E: what the simulation says about it) and Link Lou (F: the setup sheet). Gate: Verify Vera checks this plan, then each PR.

## Why
The shop survey (`fusion-cam-usage-survey.md`, item 13) found Manual NC entries in 28% of the shop's documents, 29 in all: pass-through 19, optional stop 6, tool break control 4. A programmer uses them to put a line the CAM does not write itself between two operations: stop and flip the part, stop and clear chips, a note for the operator, a pause, or a line of G-code typed by hand. Millmold has no way to do this, so such a job cannot be posted complete.

## Sources
- *Haas Mill Programming Workbook* (Haas Automation, the copy Haas publishes at haascnc.com, service reference, programming workbooks). Called "the workbook" below.
  - `M00` Program Stop, p. 19: "It stops the spindle, turns off coolant and stops look-a-head processing." "Pressing CYCLE START again will continue the program on the next block of the program."
  - `M01` Optional Program Stop, p. 19: with OPT STOP on, "It will then perform like an M00."
  - `G04` Dwell, p. 48: `P` "The dwell time in seconds or milliseconds"; "If the P has no fraction part, the delay is in milliseconds (0.001 seconds); otherwise the delay is in seconds." Minimum `P.001`, maximum `P1000.0` seconds. "The slide motion is stopped, but the spindle will continue to rotate at the requested RPM, and the coolant stays on."
  - Comments, p. 23: text in parentheses is ignored by the control.
- The workbook does not say whether Cycle Start after `M00` starts the spindle and coolant again. The post does not rely on it either way (see "Haas post").
- **Verify Vera's rulings on this plan (2026-12-08, at c160c10d) are written in below**; where the first draft said otherwise, the ruling wins.
- Mazak: the dwell and stop forms come from the Mazak EIA manual through GeoOtto/proshop-project #25, as the rest of that post does. Until cited, the Mazak post refuses each Manual NC action by name.
- No Fusion post code or output is used. The survey's counts say which actions the shop uses; nothing else is taken from it.

## What is built
Five actions. Each is one entry in a setup's operation list, placed and reordered like any operation.

| Action | What the operator sees in the program |
|---|---|
| Comment | `(TEXT)` |
| Stop | `M00`, with an optional `(TEXT)` line before it saying what to do |
| Optional stop | `M01` |
| Dwell | `G04 P<seconds>` |
| Pass-through | the typed lines, as typed |

Not in this plan: **tool break control** (4 uses). It calls a tool-setter macro whose number and words need a Renishaw tool-setting citation and the shop's own macro numbers; it gets its own small plan after probing is running on the VF-2SS.

## Contract (cam-model, its own PR)
- `Strategy::ManualNc(ManualNc)`, `ManualNc { action: ManualAction }`.
- `ManualAction`, tagged `action`, snake_case: `comment { text }`, `stop { text }` (`text` may be empty), `optional_stop`, `dwell { seconds }`, `pass_through { lines: Vec<String> }`.
- A Manual NC operation has **no tool**: `Operation.tool` is empty, speeds and feeds are 0, `coolant` Off, `compensation` Computer, no `edits`. It is allowed only as `OperationKind::ThreeAxis`; `Positional` and `MultiAxis` are refused (it makes no moves, so a work plane means nothing).
- `doc::manufacture` checks (each refusal names the field, in words):
  - a tool id, a preset, edits, or a speed or feed that is not 0 on a Manual NC operation: refused;
  - `comment` / `stop` text: at most `MANUAL_TEXT_MAX` (60) characters (the post's comment limit); only letters, digits, space and `. , - + / : = # _ ' "`; no parentheses, `%`, or control characters. The post upper-cases it. Empty `comment` text is refused;
  - `dwell.seconds`: finite, from 0.001 to 1000 (workbook p. 48), and refused if it would be written as less than `P.001` after rounding to the post's three decimals;
  - `pass_through.lines`: 1 to `MANUAL_LINES_MAX` (50) lines, each 1 to `MANUAL_LINE_MAX` (120) printable ASCII characters after trimming, no `%` (it ends the file on the control), no `O<digits>` program-number word at the start of a line, no `M30`, `M02` or `M99` word (each ends or returns from the program; the post writes its own end), and parentheses balanced on each line. Everything else is the programmer's own code and is not judged. **Words are found by parsing, never by substring** (Vera): text inside `( )` is skipped, spaces between a letter and its number are allowed, numbers compare as numbers (`M030` and `M 30` are `M30`; `M300` is not). The `O` check and the `moves` test above use the same reader.
- **Toolpath:** a Manual NC operation's toolpath has no tool, no rpm, and exactly one move, `MoveKind::Manual { action: ManualAction }` (the move's `to`, `axis` and `feed` are not read). It is made in cam-model (`ManualNc::toolpath(op)`), not by a strategy crate; `cam_toolpath::generate` answers `Unsupported` for it, as it does for Engrave and Scribe, and the engine calls the cam-model function for this strategy and needs no tool for it.
- **Findings on that toolpath** (`holds_post` chosen for each, as the rule asks):
  - `FindingKind::ManualPassThrough { lines: u32, moves: bool }`: "n typed lines are posted as typed and are not checked or simulated". `moves` is true when any typed line can move the machine or change the tool: an axis word (`X Y Z A B C U V W`), `G28`, `G30` or `G53`, a `T` word or `M06`, or a call whose moves are unseen (`G65`, `M97`, `M98`). **`holds_post` is always false** (George's card 2026-12-08: "Never hold typed lines"; Vera had proposed holding when `moves`). The setup sheet and the Post summary list the finding every time, and when `moves` is true the warning says the lines can move the machine or change the tool and to run them single block the first time.
  - No finding for comment, stop, optional stop or dwell.
- Every merged crate gets the new arms in the same PR (the exhaustive matches over `MoveKind` and `Strategy`): cam-post (refuses the move until the post PR, as probing did), cam-sim, cam-edit (a Manual move is never trimmed or reordered; an edit on such an operation is refused by the doc check above), cam-sheet, figures (draws nothing), comp spans (a Manual move inside a compensated span is refused; it cannot happen, since the operation has no other moves).

## Haas post (cam-post, its own PR)
The rule that keeps this safe: **a Manual NC entry always sits between two whole operations, with the tool retracted, and the operation after it starts from nothing.**

For every Manual NC toolpath the post:
1. **Comment** is the exception: it writes `(TEXT)` where it stands and nothing else (no retract, nothing forgotten), since it changes nothing on the control (Vera). A note between two operations of one tool costs no trip to Z home.
2. For every other action, finishes the operation before it as it would before a tool change: cancels any cycle, cutter comp and `G254`/`G234`, coolant off, **`M05`**, retracts Z to machine home (`G53 Z0.`, the post's own `retract_z`). One rule for stop, optional stop, dwell and pass-through: the spindle is stopped by the program, and the restart writes `S.. M03`.
3. For **stop** and **optional stop**: the `(TEXT)` line if there is one, then `M00` or `M01`.
4. For **dwell**: `G04 P<seconds>` always with a decimal point (`P2.`, `P0.5`), so the control never reads it as milliseconds (workbook p. 48). A dwell with the spindle running is not offered (nothing in the shop's use asks for it).
5. For **pass-through**: a comment line `(MANUAL NC - n LINES AS TYPED)`, then each line exactly as typed (trimmed, not upper-cased). With sequence numbers on, each gets its `N` word like any block, unless the typed line already starts with an `N` word.
6. Forgets everything modal it was tracking: the active work offset word, plane, feed, spindle speed, coolant, position, smoothing level, the tool-length offset, **the rotary angles and their clamp state, and the `G254`/`G234` state** (Vera: an operator may jog or unclamp during a stop). So on a UMC the next operation re-states B and C, clamps again (`M10`/`M12`) and turns DWO or TCPC on again itself. The operation after it writes its full start again, as after a tool change: work offset, `S.. M03`, `G43 H..`, coolant, a rapid to its first point from machine Z home. With the same tool it writes no `T.. M06`, **except after a pass-through, which also forgets the tool in the spindle** (a typed `M06` or a tool-setter macro may have swapped it), so the next operation always writes `T.. M06`.

So whatever the typed lines or the operator did during the stop, the next operation re-states all it needs. What the post cannot undo is a typed line that changes something it never writes (a setting, a macro variable, a `G52`): that is what the finding says.

- **Hand-loaded tools / one program per tool:** a Manual NC entry goes in the program of the operation before it; one that comes first in a setup goes at the top of the first program, after the header and before the first tool.
- **Optional stop option:** `PostOptions.optional_stop` (an `M01` before each tool change) is unchanged; an explicit optional-stop entry right before a tool change gives two `M01`s only if both are asked for. The post drops the second.
- **Tests** (hand-derived from the workbook pages above), besides those below: a Manual move inside a multi-operation program leaves the post's position unknown (Vera); a comment between two operations of one tool writes no retract; a pass-through between two operations of one tool writes `T.. M06` again; on a UMC the operation after a stop re-states B/C, clamps and `G254`.
- **Earlier test list** (hand-derived from the workbook pages above): each action's lines between two operations with the same tool (no `M06`, full restart after); between two tools; first in the program; dwell always with a decimal; a pass-through with sequence numbers on; the same-tool restart writes `S`, `M03`, `G43 H`, coolant and the work offset again; Mazak refuses each by name.

## Simulation, sheet, form
- **Simulation (E):** a Manual move removes no stock and moves nothing; the tool is at machine Z home after it, as after a tool change (a comment: nothing changes). One cam-sim test: a Manual move inside a multi-operation program leaves the tool at machine Z home (Vera). The cycle time adds the dwell's seconds; a stop adds nothing and the time summary says "plus n stops". The program reader (plan #63) reads `M00`/`M01`/`G04` and stops with "typed lines not simulated" at a pass-through comment marker.
- **Setup sheet (F):** each entry is a line in the operation list in its place: "Stop: FLIP PART", "Optional stop", "Dwell 2 s", "Comment: ...", "Typed NC lines (3)" with the lines printed under it.
- **Form (G):** one "Manual NC" command on the ribbon, a form with the action as five icon buttons and only that action's fields under it (text box; seconds; a plain multi-line box for typed lines). No tool, speeds, heights or geometry rows. Hover text says what the machine will do, in shop words. Default name: "Stop", "Optional stop", "Dwell 2 s", "Comment", "Manual NC".

## Order of work
1. Contract PR (cam-model, doc checks, arms everywhere, posts refuse).
2. Haas post PR (stacked).
3. Engine: toolpath for the strategy without a tool (Generate thread or me, the integrator's call), form (forms thread), sheet lines (Lou), sim arm (Simone) in parallel once 1 is up.

## What the shop answered (GeoOtto/proshop-project #37, 2026-12-08, facts only)
- The one known kind of pass-through in the shop's Fusion documents is the old engraving add-in's `G47` block, which the Engrave operation replaces. The rest are unknown; none of the 30 programs filed on K: holds pass-through output.
- Those engraving entries ran with the spindle on and the tool at the last operation's retract height. Millmold does not copy that: Engrave is its own operation, and every Manual NC action but a comment retracts and stops the spindle.
- Tool break control in the shop's Haas output is a Renishaw tool-setter broken-tool macro after the tool's last operation (spindle and coolant off first). Its own plan comes later, with a Renishaw tool-setting citation.

## Asked of the shop (GeoOtto/proshop-project, one issue)
Facts only, never test data: what the 19 pass-through entries in the shop's Fusion documents are used for (the kinds of lines, e.g. table forward and stop, a macro call, an air blast), and whether any of them is used with the spindle left running. If one use dominates and is really a missing post option (for example "bring table forward and stop" is one of the shop's templates), it becomes a named option instead of typed code.
