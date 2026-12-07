# Plan: filing posted programs and setup sheets on K: under the shop's names (2026-12-06)

Stream F (Link Lou), branch `cam-program-filing`. Plan check by Verify Vera at b655abca (2026-12-06): OK to build with three notes, written in below (Vera 1-3). The integrator assigned this (2026-12-06). It is the naming and filing half of the Simulate/Post thread's NC Program plan (`/mnt/project-files/cam-workspace/nc-program-plan.md`, "Names and numbers"): that thread owns the NC Program model, the form and the engine command. This piece is the pure, tested rules they call.

## What George gets

- A program posted from SolidCraft is filed the way the shop already files by hand and through ProShop's G-code tools:
  - it lands in the Work Order's `<part>\G-Code\OP<n>\` folder;
  - it is named by the shop standard (*CNC program names*, rev F, 2026-12-02), for example `7501-201.a_OP50-2B.nc`;
  - its program number is George's O-number (OP50-2 is O05002);
  - its setup sheet sits beside it as `7501-201.a_OP50-2B.sheet.json`, with its pictures.
- Posting again over the same name replaces the program. The old one moves to the part's `Archive G-code` folder as `OP50 7501-201.a_OP50-2B (replaced 2026-12-06 1530).nc`. This is George's 2026-12-04 rule, already used by ProShop's Add G-code (5176 `file_posted_program`), so both tools file alike.
- A name that carries a try mark (R/S/F/D/T plus a number, for example `OP50-1AR3`) gets a warning that it must not run production.

## The rules (the shop standard, in words; no Fusion code or files)

- Name: `<part>_OP<op><stage><rev><try>`.
  - stage: `-<n>`; `-0` is only the probe or work-offset program.
  - rev: one or two letters, never containing T.
  - try: one of R S F D T followed by a number.
  - The ending is read whatever its case and written upper case. An ending the standard can't read is kept as typed, with a warning, and is never cut back.
- Fixture programs: `<part>-FX<op served>_OP<its op>...` or `FX-0123_OP10A`. They are recognised and never filed under the part's op.
- O number: O + op × 100 + stage, written as 5 digits. With no stage it is 1. Revisions and tries don't change it. An op of 1000 or more (or an op that is not a whole number) has no number by the rule. It is flagged with a warning and never guessed or truncated; the program is still filed, and its O-number is left for a person (ProShop issue #14, "flag such a program rather than guess"; Vera 1).
- Files: `<name>.nc` for every Haas, `.eia` for the Mazak; `<name>.sheet.json`; pictures `<name> setup.png`, `<name> top.png`, `<name> T5.png`.

## Steps

1. `crates/cam-sheet/src/filing.rs` (pure, no file system):
   - `ProgramName { part, op, stage, rev, try_mark }`, with `ProgramName::parse(&str) -> Parsed { name, ok, warnings }` and `Display`.
   - `o_number(op, stage) -> Result<u32, String>`.
   - `is_fixture_program(name)`.
   - `program_file(name, ext)`, `sheet_file(name)`, and the picture stem.
   - `archive_name(op, file, when) -> String`, plus ` (2)`, ` (3)` when that name is already in the archive.
   - `filing_plan(op_folder_listing, archive_listing, files_to_write, when) -> Plan { writes, archives }`. Each write is made to a temporary name first, then renamed. Each replaced file moves to Archive first, and moves back if the final rename fails. An identical file changes nothing (the caller compares bytes).
   - `archive_folder(listing)` finds `Archive G-code` in any letter case, or says to make it.
2. The engine side. **The first real filing into a K: `G-Code\OP<n>` folder needs George's go** (operators load programs from there; Vera 2). It is a separate, visible step: the post shows where it will file and what it will replace, and the first use on a real K: path waits for George, never a side effect of Post. After that: (the Simulate/Post thread's `cam.post`, or a small PR of mine into `cam` once #24 lands): it carries out the plan with `std::fs`, and refuses on wasm.
3. `SCHEMA.md`: the sheet's name becomes `<standard name>.sheet.json`, and the old `<OPn> <part> <WO>` naming is kept only when no standard name can be made (no job and no OP number). Tell ProShop issue #8.

## How it is proved

Hand-worked tests:
- every example in the standard, and George's "00STD-4800-0004_OP50-1aT1";
- the endings it refuses (`-1AX2`, `-1ABCD`, `-1T`);
- O-numbers (OP50-0 is O05000, OP110-1 is O11001, OP1000 is refused);
- fixture names;
- archive names and the ` (2)` case;
- the filing plan for a new file, a replaced file, a file edited by hand since it was posted (still archived, never overwritten in place; Vera 3), and two replaces in one minute;
- hostile names (path separators, `..`, device names, 300 characters).

The JS rule in ProShop's `setup names pure` is the other reading of the same standard. The tests use the examples it is tested on (`test_setup_names.js`), written out by hand, so the two readings agree.

## Not here

- Send to machine (copying to the NAS folder). That comes later, in the NC Program plan.
- Filing into ProShop itself. The ProShop side's 5176 filer already does that from the OP folder.
