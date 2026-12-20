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

Fusion's expression trap: a value can be an expression in Fusion. Read each value through its evaluated number in the document's units, then convert to mm and mm/min, so it never depends on what the operator typed (the same rule as the migration's tool export).

What leaves the shop PC is only the **grouped table** below, not the per-part lines. The per-part file stays on K: under the migration staging folder, so the read can be re-run and checked against it. Part numbers stay off GitHub.

Cost: opening a design is the slow step, about 10-30 s each, so a few thousand designs is an overnight run. The script resumes where it stopped, keeps a done-list, and stops at the first Fusion error that repeats. It runs when George says the PC is free.

## Turning lines into starting numbers

1. **Normalize.** Each line becomes surface speed (SFM, from rpm and diameter) and feed per tooth (IPT for end mills, from feed, rpm and flutes) or feed per rev (IPR for drills, taps and reamers). Stepdown and stepover are taken as a share of diameter. Numbers are kept in mm internally and shown in inches. Tests and reports use inches (team rule, 12-20).
2. **Group** by:
   - **Material group.** The ProShop material maps to a short list: aluminum, mild steel, alloy steel, stainless, tool steel / hardened, cast iron, titanium, copper / brass / bronze, plastics. George checks the map once.
   - **Tool type.** Flat end mill, bull nose, ball, drill, spot / chamfer, tap, thread mill, face mill, boring bar, dovetail, engraving.
   - **Diameter band.** Fixed steps: up to 1/8, 1/8-1/4, 1/4-1/2, 1/2-3/4, 3/4-1, over 1 in.
   - **Kind of cut.** Roughing (adaptive / pocket / face), finishing (contour / parallel / scallop / bore finish), or hole making.
3. **Drop the outliers** in each group, separately for SFM and for chip load: anything outside 1.5 × the middle half's spread (Tukey's fences on the quartiles). A line whose SFM or chip load is 0 or blank, or comes from a suppressed op, is dropped before counting.
4. **Pick the number:** the median of what is left. Jobs from the last two years count double, so the current way of running wins over old habits.
5. **Thin groups:** with fewer than 5 lines left, the group borrows from the next diameter band of the same material and tool type and says so. If it still has fewer than 5, it gets no starting number, and the form uses the tool type's general rule (today's fallback), with a note.

## Where the numbers live in Millmold

- A small, read-only data file in the repo is versioned with the app: `starting-feeds.json`, one row per group, with medians, counts, and the date range. It holds no part numbers. The file is built from the grouped table by a script that anyone can re-run.
- **Contract** (Vera): `cam_model::defaults::starting_feeds(material_group, tool, kind) -> Option<StartingFeeds { sfm, chip_load, stepdown_share, stepover_share, from_lines, borrowed }>`.
- **Form** (Fern, with #573's `auto()` boxes): when the tool has no preset values, rpm and feed fill from it for the job's material. The box shows them in the "worked out" style, so the programmer can see they weren't typed. A hover line says "From N shop programs in <material>, <tool type> <band>."
- **Job material:** Millmold needs the job's material on the setup. It comes from the ProShop link when the job opens from a Work Order, or is picked from the same short list. Until a material is set, no starting number shows, plus one note.

## Steps

1. ProShop list arrives (#42), and George checks the material group map.
2. Read script on ShopPC-04, tried on 5 non-customer designs first (the shop's own fixtures and test parts), then the overnight run on George's go.
3. Grouped table plus a one-page summary for George: counts, medians in inches, and groups that borrowed or are missing.
4. Contract PR (`starting_feeds` + data file), then Fern's form PR.

## Questions for George

1. Is the material group list right, or should some be split (for example 6061 vs 7075, or 304 vs 17-4)?
2. Should all machines count the same, or should the UMCs' numbers be kept apart from the verticals'?
3. Should older jobs count less, as planned (last two years double)?
