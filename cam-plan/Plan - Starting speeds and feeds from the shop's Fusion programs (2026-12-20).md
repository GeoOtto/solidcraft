# Plan: starting speeds and feeds from the shop's own Fusion programs (2026-12-20)

Owner: Toolpath Theo. Review: Verify Vera (contract and the read), Bench Ben (the form). Asked by George, 2026-12-20:

- "We will have to scrape all of the customer parts for feeds and speeds and use proshop to tell what the materials are."
- "Remove the outliers."

## What it is for

A tool with no preset, or a preset with blank speeds and feeds, gets **starting numbers** in its form instead of a blank. These are George's rule that nothing defaults to blank. The numbers come from what the shop actually runs, not from a handbook: every customer part programmed in Fusion, grouped by material, tool, and kind of cut, with the outliers dropped. A typed value or a tool's own preset always wins, so these are only the starting point.

## Inputs

1. **ProShop list** (proshop-project issue #42, being written): one row per Part with these columns:
   - part number, revision, customer
   - material, grade, stock spec
   - whether it has a Fusion design (has-design / model-only / not-in-fusion)
   - Fusion Team folder or document, where known
   - date of the last Work Order
2. **Fusion designs** with CAM, read **read-only** on a shop PC (ShopPC-04, where Fusion is open):
   - Open in the background. Never save, version, or upload. Close without saving. This is the same rule as the Fusion migration (#399).

## The read (on the shop PC; nothing customer leaves it)

A read-only Fusion script walks each `has-design` part from the list. For each design it does three things:

1. **Opens the design and lists its CAM operations.** Every setup and every operation is read, including suppressed ones; suppressed ops are marked.
2. **Records one line per operation**, numbers and words only:
   - **Operation:** strategy type (adaptive, 2D contour, pocket, face, slot, drill, bore, thread, chamfer, parallel, scallop and so on), whether it was suppressed, and whether its toolpath was out of date.
   - **Tool:** type, diameter, flutes, corner radius, flute length, stick-out, tool material/coating if Fusion has it, and the library and tool number.
   - **Speeds and feeds:** spindle rpm, cutting / entry / ramp / plunge / lead-in feeds, and whether the op uses the tool's preset or its own values (the preset name if any).
   - **Engagement:** stepdown, stepover or optimal load, and coolant.
   - **Context:** the Fusion machine/post if set, and the setup's stock material if Fusion has one.
3. **Joins the line to the ProShop row** by part number, which gives the material, grade, and job date.

Ops whose toolpath was out of date or never generated are skipped, as well as suppressed ones (Vera 8): their numbers may never have run. The script never calls Save. Every document is closed unsaved, including after an error (`finally`).

Fusion's expression trap: a value can be an expression in Fusion. Read each value through its evaluated number in the document's units, then convert to mm and mm/min, so it never depends on what the operator typed (the same rule as the migration's tool export).

What leaves the shop PC is only the **grouped table** below, not the per-part lines. The per-part file stays on K: under the migration staging folder, so the read can be re-run and checked against it. Part numbers stay off GitHub.

Cost: opening a design is the slow step, about 10-30 s each, so a few thousand designs is an overnight run. The script resumes where it stopped, keeps a done-list, and stops at the first Fusion error that repeats. It runs when George says the PC is free.

## Turning lines into starting numbers

1. **Normalize.** Each line becomes surface speed (SFM, from rpm and diameter) and feed per tooth (IPT for end mills, from feed, rpm and flutes) or feed per rev (IPR for drills, taps and reamers). Stepdown and stepover are taken as a share of diameter. Numbers are kept in mm internally and shown in inches. Tests and reports use inches (team rule, 12-20).
2. **Group** by:
   - **Material group and hardness.** George, 12-20: "keep the material groups together and only split based on material hardness". The ProShop material maps to a short list (aluminum, steel, stainless, cast iron, titanium, copper/brass/bronze, plastics), with no split by alloy. Each group splits only by hardness band: as supplied / annealed, pre-hard (about 28-40 HRC), and hardened (over 40 HRC). Hardness comes from the ProShop grade or heat-treat spec (asked on #42). With no hardness stated, the part counts as "as supplied". George checks the map once.
   - **Tool type.** Flat end mill, bull nose, ball, drill, spot / chamfer, tap, thread mill, face mill, boring bar, dovetail, engraving.
   - **Diameter band.** Fixed steps: up to 1/8, 1/8-1/4, 1/4-1/2, 1/2-3/4, 3/4-1, over 1 in.
   - **Kind of cut.** There are four kinds (Vera 4):
     - light-radial roughing (adaptive)
     - full-width roughing (pocket, slot, face)
     - finishing (contour, parallel, scallop, bore finish)
     - hole making
3. **Drop the outliers** in each group, separately for SFM and for chip load: anything outside 1.5 × the middle half's spread (Tukey's fences on the quartiles). A line whose SFM or chip load is 0 or blank, or comes from a suppressed op, is dropped before counting.
4. **Count parts, not lines** (Vera 2). Each part's lines in a group first collapse to that part's own median, so one part with 40 ops counts once. Then take the median over parts. Parts from jobs in the last two years count double (George, 12-20: "Let's do the double"). It is a plain median, with ties broken by sorting, so it gives the same answer on any machine (Vera 7).
5. **Thin groups:** a group needs at least 5 lines from at least 3 different parts. Otherwise it borrows from the next diameter band of the same material and tool type, and says so. If it still falls short, it gets no starting number: the form uses the tool type's general rule (today's fallback) plus a note. A box never stays blank (Vera 3).
6. **Taps** keep only rpm. The feed is always pitch × rpm (Vera 6).

## Where the numbers live in Millmold

- **The shop's numbers are not committed** (Vera 1: the repo is public). `starting-feeds.json` (one row per group: medians, parts and lines counted, date range, no part numbers) lives on K: beside the tool libraries. Millmold reads it at runtime from a preference path. The repo gets only the contract, the loader, and a small made-up test file. A missing or unreadable file falls back to the general rule plus a note.
- **Contract** (Vera; metric inside, shown in inches, no unit words in field names): `cam_model::defaults::starting_feeds(table, material_group, tool, kind) -> Option<StartingFeeds { surface_speed (m/min), chip_load (mm/tooth, or mm/rev for drills), stepdown_share, stepover_share, parts, lines, borrowed }>`.
- **Spindle limit** (Vera 5): rpm is clamped to the setup machine's maximum spindle speed. When it clamps, the feed is worked out again from the chip load at the clamped rpm, with a note.
- **Form** (Fern, with #573's `auto()` boxes): when the tool has no preset values, rpm and feed fill from it for the job's material. The box shows them in the "worked out" style, so the programmer can see they weren't typed. A hover line says "From N shop programs in <material>, <tool type> <band>."
- **Job material:** Millmold needs the job's material on the setup. It comes from the ProShop link when the job opens from a Work Order, or is picked from the same short list. Until a material is set, the tool type's general rule fills the boxes, plus one note (Vera 3).

## Trial (2026-12-20, 5 of the shop's own Library designs, read-only)

Run through Fusion's API on the open Fusion, on these designs: 2 x 2 x 1/2 Blocks, angle clamp block, vac wall mount, Steel Plate Stock Cleanup, and FX41 OP50 riser.

- Each design was opened hidden and closed unsaved. The open documents and the active one were the same afterwards.
- 63 operations were read in total. 27 were probes and 4 were suppressed or out of date, all skipped, which leaves 32.
- Values read cleanly from the evaluated numbers: lengths in cm, feeds in mm/min, speed in rpm.

What the trial changed:
- **Drills** take their feed from the plunge feed, not the cutting feed (the cutting feed was a 40 ipm placeholder on every drill), and are counted per rev.
- **Probe ops** are left out by type.
- **Preset names often name the material** ("4140", "SS", "Aluminum Rough"), and one fixture mixed presets for three materials. So the ProShop material stays the key, and a preset naming a different material from the part's is dropped from the count, with a note in the summary.
- Repeated ops with identical numbers in one part collapse to one, already covered by counting parts.

## Steps

1. ProShop list arrives (#42), and George checks the material group map.
2. Read script on ShopPC-04, tried on 5 non-customer designs first (the shop's own fixtures and test parts), then the overnight run on George's go.
3. Grouped table plus a one-page summary for George: counts, medians in inches, and groups that borrowed or are missing.
4. Contract PR (`starting_feeds` + data file), then Fern's form PR.

## Questions for George

1. Is the material group list right, or should some be split (for example 6061 vs 7075, or 304 vs 17-4)?
2. ~~UMCs apart from the verticals?~~ Answered 12-20: "mix the machines", so all machines count together.
3. ~~Should older jobs count less?~~ Answered 12-20: last two years count double.
4. May the shop's speeds and feeds ever be public, for example committed in the repo? Until George says yes, they stay on K: (Vera 1).

## Keeping it current (George, 2026-12-21)

George: "leave provisions in this to adjust the speeds and feeds over time as we do more parts."

- Every part file on K: records each design's Fusion version and date. A later run reads a part again only when it is new or a design has a newer version. It needs a fresh ProShop part list (#42's query) and the same read-only script, and it runs on ShopPC-04 overnight.
- Repeat it on a schedule (weekly to start, George can change that), plus after any big batch of new jobs. The run takes minutes for the changed parts only.
- The table is rebuilt every time from all the part files on K:, with the same rules (outliers out, last 2 years count double, part counts). A part that is dropped, or a design that was re-programmed, simply replaces its old lines. The 2-year window keeps moving, so old habits fade out by themselves.
- Each rebuild keeps the previous table beside it (`starting-feeds.<date>.json`) and writes a short "what moved" list (group, tool size, old vs new, parts behind it). That list goes to George before the new numbers are used, until he says they can update by themselves.
- Later: when Millmold programs real jobs, their posted programs can feed in the same way (source = Millmold), counted only after George trusts them.
