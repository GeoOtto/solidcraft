# Plan: Machine tool lists that stay true (2026-12-21)

Owner: Fern (forms and tool list). Setup side: Wren. Contract: Iggy, reviewed by Vera.

## George's ask (2026-12-21)

> "when we set a machine in a set up ... automatically set the tool library for that document to show all tools in the machine as active and then there is a way to modify and add tools to the machine from there and then set it as current"
>
> "a big problem with the library's is the machine library drifting from reality as jobs are done in quick succession"

His card answer (2026-12-21 01:36 UTC): **a ticked box at Post, on by default**, makes the job's tools the machine's current tool list. Unticking it covers a test post or a program that won't run next.

## What exists today

- `Machine.tool_library`: the name of the machine's library file in the shop's tool library folder, for example `_VF2ss`. It is `None` on a machine without one.
- `Setup.machine`: a machine id. `cam.setup.create/update` copies the shop machine into `doc.manufacture.machines` (Wren).
- `Tool.source`: a job tool's link to its master library (library, tool id, synced snapshot), with drift marks and Take master's / Send to master (#348, #356, #357).
- One write path for library files (`manufacture_tools_link`). It re-reads the file, keeps a dated copy in `backups/`, writes atomically, and retries 3 times when another PC wrote first.

## What George sees

1. **The machine's tools, by pocket.** When a setup's machine has a tool library, the job's Tools list shows a section, "Loaded in the VF-2SS", listing every tool in that library with its pocket (T) number. The tool pickers on operations list those tools first, before the rest of the job's tools and the other libraries.
   - Showing a machine tool does not add it to the job. A machine tool joins the job's tools, linked to the machine library, when an operation uses it or the programmer edits it. The setup sheet still lists only the tools the job uses.
   - Wren's call: this seed happens in the tool list, never in setup create or update. Changing a setup's machine never quietly adds or swaps job tools. Two setups on two machines show two sections.
2. **Changing the loadout from the job.** Each change is marked on its row:
   - **Edited T3**: a linked machine tool whose settings differ from the machine's copy (today's drift test, `Tool::settings_differing`).
   - **Load T14**: a job tool in a pocket the machine library has empty.
   - **Swap T12**: a job tool in a pocket the machine library holds a different tool in (a different stable id). The tool it replaces is named.
3. **Post makes it current.** The Post screen gets a box, ticked by default: **"Make this the VF-2SS's tool list"**, with the Load, Swap and Edited lines listed under it. The box only appears when the setup's machine has a library and the job changes something. When ticked, Post writes the machine library through the existing write path:
   - edited tools are written over the machine's copy;
   - loaded tools are added at their pocket;
   - swapped pockets get the job's tool (the old one stays in the dated backup).
   Post itself never waits on this: a failed write is a red warning on the Post result (George's go-through rule), and the program still posts.
4. **How fresh it is.** The Tools section heading says "VF-2SS tools last set by job 26-1234, Dec 20, 3:41 PM". When another job changed the machine library after this job read it, the changed pockets show today's drift marks, and Take master's / Send to master work per tool as they do now.

## Contract (cam-model, needs Vera)

- `ToolLibrary.set_by: Option<LoadoutStamp>` (serde default, left out of the file when `None`), where `LoadoutStamp { job: String, at: String (RFC 3339 UTC), changes: Vec<String> }`. The job name is the program or file name. `changes` is the Load/Swap/Edited lines as written. Older files read as `None`, and older builds ignore the field (serde unknown-field policy to be confirmed on the library family).
- An `INTERFACES.md` line and a note in `crates/cam-library/README.md` (the file's description). No design-format pending note: the library is its own file family, not a design. Verify Vera's condition (#587): `cam_library::read` keeps top-level fields it doesn't know (`Imported::unknown`) and `write_keeping` puts them back, so an older build that writes the library never drops the stamp. A stamp that doesn't read is named and kept as it was.
- `Manufacture.machine_lists: Vec<MachineListSeen>`: what this job last saw in each machine's library, pocket by pocket (T number and the library tool's stable id). Set when the job's Tools list first shows a machine it has no record of, and after its Post makes the list current. This is the job's snapshot for Load and Swap (Vera's condition 4: a tool's `source.synced` covers only Edited). Design format change, pending note `manufacture-machine-lists.rs`.
- No change to `Tool` or `Setup`. "In the machine" means a tool whose `source.library` is the setup machine's `tool_library`.

## Engine

- `cam.tools.machine_loadout {setup}` (read-only) returns the machine library's tools, its `set_by` stamp, and per job tool Load / Swap / Edited / Same against it.
- `cam.tools.make_machine_current {setup, job}` writes through the one write path:
  - it re-reads first and changes only the pockets the job changes;
  - a pocket another PC changed since this job's synced snapshot is left out and named (it is never overwritten);
  - it stamps `set_by`, keeps the dated backup, and returns what it wrote and what it left out.
- Post calls `make_machine_current` after a successful post when the box is ticked. Who writes the Post screen's box, Sid or Fern, is Iggy's call.

## Safety (Vera to rule)

- Post never holds on this. A refused or partly done write is a named red warning, and the posted program is unchanged.
- A swap never deletes a tool from any library other than the machine's own, and the backup keeps it.
- Pocket numbers are taken from the job tools as posted, so the list written is the list the program calls.
- Nothing here reaches a machine. The library is a file on K: that the programmer reads.

## Steps

1. This plan, then George's OK (a card answer is already in: box at Post, on by default).
2. Contract PR (`set_by` stamp + format note), Vera.
3. Engine commands + tests (Bill runs the engine tests).
4. UI: the "Loaded in the <machine>" section, marks, pickers listing machine tools first, the stamp line. Fern.
5. The Post box and the call. Sid or Fern.
6. Wren: optional note on the setup form after a machine pick: "The Tools list now shows this machine's loaded tools."

Tool kind icons (George, same evening) are separate: Wren draws `cam_tool_<kind>`, and Fern wires them into the tool list, the library picker and the operation tool dropdown.
