# Plan: finish Manual NC (tool break check, Mazak, Simulate note, the form)

Gus (Generate thread), 2026-12-21, for Iggy's item from the Fusion survey's "smaller" list
(survey item 13: Manual NC in 28% of George's Fusion documents, 29 ops: pass-through 19,
optional stop 6, tool break control 4). Reviewer: Verify Vera (contract and posts).

## What is already on cam (nothing here changes it)

- Contract #312: `Strategy::ManualNc(ManualNc { action })`, `ManualAction` = `Comment`, `Stop`,
  `OptionalStop`, `Dwell`, `PassThrough`; no tool, speeds, feeds or coolant; one
  `MoveKind::Manual` move; `ManualNc::check`; `moves()` says whether typed lines can move the
  machine; finding `ManualPassThrough` (never holds Post, George's card 2026-12-08).
- Haas post #313: an entry finishes the operation before it (cycle off, coolant off, `M05`,
  `G255`, Z to machine home), writes the action, then forgets everything modal, so the next
  operation states its whole start again. Typed lines are written as typed; the tool in the
  spindle is forgotten after them.
- Engine #401: `cam.operation.create` makes a Manual NC entry with no tool.
- `cam.operation.move` (with `before`) already puts an operation anywhere in a setup.
- Setup sheet: `manual_name` ("Stop: FLIP PART", "Optional stop", "Dwell 2 s", ...).
- cam-sim, part check, playback: a Manual move has no motion and is passed over.

## What is missing (this plan)

1. **Tool break check** (4 of the 29 survey ops). A new action.
2. **Mazak post**: it leaves every Manual NC entry out today (`MANUAL_NOT_YET`).
3. **Simulate**: it passes over the entry silently. It should say so in plain words.
4. **The form**: there is no way to add a Manual NC entry from the Manufacture window.

## 1. Tool break check

Contract (cam-model `manual.rs`), saved tagged like the others:

```
ManualAction::BreakCheck {
    /// The tool to check, by tool id. None: the tool of the nearest operation before this
    /// entry in its setup that has one (the usual case: check the drill that just ran).
    #[serde(default)] tool: Option<String>,
    /// How much shorter than its length offset the tool may read before it counts as broken,
    /// in mm, > 0 and at most BREAK_TOLERANCE_MAX (5 mm).
    tolerance: f64,
}
```

`{"action": "break_check", "tool": null, "tolerance": 0.254}`. `ManualNc::check` refuses a
tolerance that is not finite, not above 0, or above the maximum, in words. Only the length is
checked (no diameter: that needs the tool spinning against the setter's side, and the survey
gives no use of it).

Engine: when the toolpath is made, `tool: None` is resolved to the nearest earlier operation's
tool in the same setup and the resolved id goes into the toolpath's `MoveKind::Manual` action
(the saved operation keeps `None`, so moving the entry follows the new tool before it). No tool
before it (the first entry of a setup), or a tool id that is not in the job: a finding on the
entry, "Break check: no tool before it to check", and the post leaves the entry out with that
warning (George's go-through rule: nothing else is held).

Haas output, after the same finish as any other entry (cycle off, coolant off, `M05`, `G255`,
Z to machine home):

```
(BREAK CHECK T5)
G65 P9853 B1. T5. H0.0100
```

Source: Renishaw "Contact tool setting for machining centres for Haas VF series controls",
H-2000-6223 (Haas's copy), section 6 "Tool breakage detection", p. 6-2: format
`G65 P9853 Bb Tt.ttt Hh [...]`, `B` length / diameter / both (p. 5-10 to 5-12: `B1.` length),
`T` the tool and offset, `H` the breakage tolerance against the stored offset. Without `M` the
cycle raises alarm 1099 "BROKEN TOOL" and the machine stops (p. 6-2, 7-3): that is what we want,
so `M` (the flag method) is never written. `H` is in the program's units (inch programs
`H0.0100`, 4 decimals; metric 3). `T` with a decimal point as in the manual's examples.

The cycle takes the tool from the changer itself (p. 5-9) and ends with a `G28` that cancels the
length offset (p. 3-7), so after it the post forgets the tool in the spindle as after typed
lines: the next operation writes `T M06`, `G43 H` and its whole start again. The program never
moves on with an offset the cycle cancelled.

Bill read the manual on ShopPC-04 (2026-12-21) and confirms all of the above. The cycle does its
own tool change through O9850 (`G91 G28 Z0`, `G28 Y0`, `G90 G49`, `T M06`), so the call needs
no `T M06` before it and goes at the end of the tool's work. It starts from anywhere and turns the
spindle only when `S` is given (we give none). `B1` is length, and also the default. A plain
`T5.` names the tool and its own offset (`T5.020` would name another register). The shop's
programs on every machine share Bill could reach (all but Vm3B) hold NO tool-setter lines (no
P9851-P9854, O985x or G37), so P9853 is new to the shop. Whether the setter macros are loaded on
each control is checked at the machine (open question 2), and the first program with a break
check runs single block.

Not written by us: a tool setter calibration, or any check that the machine has a tool setter.
A Haas with no tool setter macros alarms at that line, which stops the program (safe). Open
question 2 asks George which machines have one.

## 2. Mazak post

Mazak (`mazak-smooth`) writes every action except the break check, after the same finish the
post already writes before a tool change (cycle off, `M09`, `M05`, `G69` when tilted, `G00 G53
Z0.`), then forgets everything modal as the Haas post does:

- Comment: `(TEXT)` (HA12PB0013E 3-1, already used by this post).
- Stop: the note as a comment, then `M00`. Optional stop: `M01`. (HA12PB0013E 3-2 M-code
  list; to be quoted with section number in the PR, or asked on proshop-project #25 if the
  post's copy of the list does not have them.)
- Dwell: `G04 P<whole milliseconds>`, no decimal point (HT14PB0100E 8-1, as this post's `G82`
  already writes).
- Typed lines: written as typed, after a `(MANUAL NC - n LINES AS TYPED)` comment; the tool is
  forgotten after them, as on the Haas.
- Break check: left out with a warning, "The Mazak post does not write a tool break check yet",
  until the shop's ProShop project says how its Mazak checks a tool (asked on #25). It is not
  guessed.

## 3. Simulate

Simulate's answer gets one plain note per Manual NC entry in the setup, in `warnings`:

- "<name>: not simulated, the machine stops / waits / runs it here" for stop, optional stop,
  dwell and comment; the background check mark for the entry stays green (nothing of ours to
  check, as Vera asked for our own plain notes).
- "<name>: typed lines are run on the machine only, not simulated" for pass-through; when
  `moves()` says they can move the machine or change the tool, the entry is named in
  `unchecked_operations` (from #575) with that reason, so its mark is the amber ring, never green.
- "<name>: the tool break check is not simulated; the tool goes to the tool setter" for a break
  check; amber ring as well, because the trip to the setter is not checked against the fixtures.

Stock removal and playback already pass over the entry; the in-process stock after it is the
stock before it.

## 4. The form

- "Manual NC" in the operation menus with the other operations (icon `cam_manual_nc`, already in
  the Preview).
- A new entry goes right after the selected operation (by `cam.operation.move` with `before` the
  one after it), else at the end of the setup; it can be dragged like any operation.
- The form is short: **What it does** (a picker with a small picture each): Optional stop, Stop,
  Dwell, Comment, Typed lines, Tool break check; then only that action's own fields. No tool,
  speeds, heights or coolant rows.
- Nothing is blank (George 2026-12-17). Defaults:
  - What it does: **Optional stop** (the most-used entry with nothing to type).
  - Stop note: "CHECK PART". Comment: "CHECK PART".
  - Dwell: 1 s.
  - Typed lines: one line, `M01`.
  - Break check: tool "The tool before it" (or pick any tool of the job), tolerance **0.010 in**
    (shown in the document's unit; open question 1).
- The name follows the action until typed over: "Optional stop", "Stop: CHECK PART", "Dwell 1 s",
  "Note: CHECK PART", "Typed lines (1)", "Break check T5".
- Hover text on every row (George's rule), in shop words. Typed lines that can move the machine
  show the existing warning under the box: "Run these single block the first time".
- The live toolpath and the generate time are not shown (there is no toolpath to draw).

## Order of PRs

1. This plan.
2. Contract: `BreakCheck`, its check, its serde test (cam-model), INTERFACES line.
3. Engine: resolve the tool, the finding, Simulate notes and `unchecked_operations`.
4. Haas break check + Mazak manual entries (cam-post), each with tests worked by hand.
5. Setup sheet name for the break check.
6. The form (ui-egui), on cam and as a Preview copy.

## Open questions for George (through Iggy)

1. A broken-tool check: how much shorter can a tool read before it counts as broken? Fusion's
   setting reads 0.1 (its unit is not shown in the survey). We start at 0.010 in.
2. Which machines have a tool setter (the probe on the table that measures tools)? On one that
   doesn't, the check line alarms and stops the program.
3. On the Mazak: is a broken-tool check run, and how? (asked on proshop-project #25)

## Tests

- cam-model: `BreakCheck` saves and reads back; check refuses 0, negative, NaN, over max.
- Haas: break check after a drill writes the finish, `(BREAK CHECK T5)`, `G65 P9853 B1. T5.
  H0.0100` (inch) / `H0.254` (metric), then the next op writes `T M06` and `G43 H` again; a
  check with no tool before it is left out with its warning and the rest posts.
- Mazak: stop / optional stop / dwell (`G04 P1500` for 1.5 s) / comment / typed lines each
  between two ops, the next op restating its start; break check left out with its warning.
- Engine: `None` resolves to the op before; moving the entry changes the tool it checks;
  Simulate notes; typed lines that move and break checks are in `unchecked_operations`.
- UI: a new Manual NC entry has no blank field, lands after the selected op, and each action
  saves and reads back.
