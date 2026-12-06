# Plan: thread milling (2026-12-06)

Owner: the toolpath thread (Toolpath Theo). Reviewer: Verify Vera. Contract changes: the integrator (cam-model) and Tooling Tess (tool record).

## 1. What George asked

> "One thing I did notice we're missing is the thread milling that Fusion has. And I have seen someone complain about when you have a multi-start thread or a thread mill with multiple threads on it, you can't tell it to do multiple steps with the thread mill. It'll just do as many as it can do."

So: thread milling as Fusion has it (internal and external, right and left hand, radial passes, a spring pass, arc lead-in and lead-out), plus two things beyond it: multi-start threads, and a choice of how many axial steps a multi-tooth thread mill takes, instead of always covering as much of the thread as its teeth reach in one orbit.

## 2. Shop terms used here

- **Pitch** `p`: the distance from one thread crest to the next. **Starts** `n`: how many separate thread grooves wind together (1 for almost every thread). **Lead** `L = n p`: how far one groove advances in one turn. The helix the tool follows rises by `L` per orbit.
- **Single-profile mill**: one row of teeth. It cuts one pitch at a time, so it orbits the whole thread length (one orbit per lead).
- **Multi-tooth mill**: `t` rows of teeth spaced at the tool's pitch. One orbit cuts `t` pitches at once. Its tooth pitch must equal the thread's pitch `p`, not the lead.
- **Axial step**: one helical orbit (or a run of orbits) at one height band. A step using `m` of the tool's `t` teeth covers `m p` of thread length.

## 3. The operation

`Strategy::ThreadMill` today holds `holes`, `internal` and `pitch`. Proposed fields (the integrator's call, serde defaults so nothing saved breaks):

| Field | Meaning | Default |
|---|---|---|
| `hand` | Right or left | Right |
| `starts` | Number of starts `n` | 1 |
| `major_diameter` | Thread major diameter (internal: the finished groove root; external: the stock OD) | from the hole feature when it carries one, else required |
| `thread_depth` | Radial depth of the profile | from the class limits `cam-calc` computes for the named thread; with no class, 60° profile: internal 0.5413 p (5/8 H), external 0.6134 p (17/24 H); editable |
| `top`, `bottom` | Thread start and end heights (bottom = usable thread depth) | from the hole |
| `teeth_per_step` | How many of the tool's teeth each axial step uses, 1..t | as many as fit (Fusion's behaviour) |
| `radial_passes` | Number of radial passes to full depth, equal chip area per pass | 1 |
| `spring_pass` | Repeat the last pass at full depth | off |
| `direction` | Climb or conventional | Climb |

**Axial steps (George's ask).** With `m = teeth_per_step` the number of steps is `ceil(thread length / (m p))`, each step overlapping the last by at most one pitch so no tooth starts outside the thread. `m = 1` makes a multi-tooth tool cut like a single-profile one (lowest load, longest time); `m = t` is what Fusion does. The dialog shows the step count beside it, so "3 steps" and "8 teeth per step" are two views of one number.

**Multi-start (George's ask).** Each start is the same helix turned by `360°/n` (equivalently shifted up by `p`), and the tool centre rises by the lead `L = n p` per orbit. With a multi-tooth tool whose teeth are spaced at `p`, tooth `k` (counted from the bottom) rides start `(k + s0) mod n`, where `s0` is the start the bottom tooth is on, and every tooth sweeps `L` per orbit. So:
- `m >= n`: one orbit cuts every start. The band one orbit adds per start is `floor(m / n) L`, and the steps count bands of that height; there is no per-start repeat (it would only re-cut).
- `m < n`: the step is cut once per group of starts: the path is turned by `m · 360°/n` between passes, `ceil(n / m)` passes, the last turned so its teeth fall only on starts not yet cut (it uses `n - m·(passes - 1)` fresh teeth; the rest ride grooves already at that radial depth).
Coverage is proved per start and per radial pass: every point of each start's groove band is swept by some tooth at that pass's radial depth, and no start is cut twice at one depth except where stated.

**Direction.** Seen from above with the spindle turning clockwise (M03), climb on an internal thread orbits counter-clockwise (G03) and on an external one clockwise (G02); conventional reverses the orbit **and** the Z direction, so the groove keeps its hand. A G03 orbit rising (or G02 falling) traces a right-hand helix; G03 falling (or G02 rising) a left-hand one. All eight cases:

| Thread | Hand | Climb | Conventional |
|---|---|---|---|
| Internal | Right | G03, bottom up | G02, top down |
| Internal | Left | G03, top down | G02, bottom up |
| External | Right | G02, top down | G03, bottom up |
| External | Left | G02, bottom up | G03, top down |

Each case is tested by the hand of the groove helix the path traces (the sign of Z rise against the orbit's turn), not by the G-code letter.

**Blind holes and reach.** The lowest tooth plus the tool's tip length (the part below the lowest tooth) stays above the hole floor, and a step's overlap never puts a tooth below `bottom`. The neck and shank must clear the minor diameter (internal) at every height the tool goes, and the thread's bottom must be within the tool's reach; otherwise TooNarrow or Unreached with the depth reached.

**Entry and exit.** Internal: from the hole centre, a straight move to a point half a lead-in radius off the wall, then a quarter-turn helical arc in, tangent, rising an eighth of the lead; the mirror on the way out, back to the centre. External: the same from outside the major diameter. The straight move and the lead arc stay within the hole radius minus the tool radius (internal), else the hole is skipped with a TooNarrow finding. Every orbit is posted as helical arcs (`to.z != center z`), at most a half turn each, which the Haas NGC post already writes (ramps use them).

**Feeds.** The orbit is at the tool centre, so the cutting feed is corrected to the cutting edge: internal `F_centre = F_edge (D_thread - D_tool) / D_thread`, external `(D_thread + D_tool) / D_thread`. Fusion's sheet calls this the feed at the cutting edge; it is shop practice, and the setup sheet says which feed is posted.

**3+2.** The orbit is in the operation's work plane, like drilling; the existing frame resolution does it (the hole's axis must be the work plane's Z, else a finding names the hole and it is skipped).

## 4. What is refused or reported

Following George's rule (a toolpath by default, problems as findings): a hole whose diameter leaves no room for the tool (internal: `D_tool >= minor diameter`) is skipped with a TooNarrow finding; a thread deeper than the tool's reach, Unreached with the depth reached. Only invalid values Err: pitch, starts, depth or passes not positive, `teeth_per_step` above the tool's teeth, a tool that is not a thread mill or whose tooth pitch differs from the thread's pitch (a wrong-pitch multi-tooth tool would cut a wrong thread, so that is an Err, not a finding).

## 5. The tool record (Tooling Tess)

`Tool` needs, for `ToolKind::ThreadMill`: `thread_teeth` (rows, `t`, 1 for single-profile), `thread_pitch` (tooth spacing, mm; none for a single-profile tool, which cuts any pitch its profile allows) and `profile_angle` (60° metric/UN, 55° Whitworth). Shop libraries carry these in Fusion's thread mill records; the neutral export maps them.

## 6. Proof (Vera)

- Geometry: for internal and external, RH and LH, 1 and 3 starts, `m` = 1, 2, t: the swept tool tip covers the thread's helical groove band exactly once per start and per radial pass (sampled along the helix, every orbit and step), and no tooth ever starts above the thread top or below the bottom.
- A near-floor case: a blind M8x1.25 with 1.5 pitches of tool tip below the lowest tooth, the thread bottom 0.2 mm above where the tip would touch: no tooth below `bottom`, the tip above the floor.
- Direction: all eight cases of the table, by the groove helix's hand.
- Numbers: the step count is `ceil(length / (m p))`; Z rises by exactly `L` per orbit; the edge-feed correction.
- Posted: one M6 x 1 internal (single-profile and 3-tooth) and one 1/2-13 UNC external posted through the Haas NGC post and read back (G02/G03 with Z, I/J), checked against Haas's thread milling guidance in its manual. Shop acceptance (outside the repo): compare with Fusion's posted code for the same holes.

## 7. Thread calculators (George, 2026-12-06)

> "Maybe having thread calculators for thread wires and different measuring stuff for threads built in would be nice, because I usually have to go to a separate website to do that, and it's just math."

**One thread table: the app's.** SolidCraft already has a thread service in the kernel (`solidcraft_kernel::threads`, reached through `kernel-api`'s `Threads` trait, read in `crates/doc/src/thread_forms.rs` by `read_thread` / `tapped_thread`): series, sizes, every class's limits of size, tap drills, hand, starts, from the standards' rules. Thread milling and the calculators read threads through it and keep no table of their own; a thread reaches CAM as its designation string (`1/2-13 UNC-2B`, `M8x1.25-6H`, `M16xPh3P1.5-LH`) plus depth and side, as the app's tapped holes and imported PMI holes (the PMI thread) carry it. What the service doesn't do lives in a small pure-math crate, `crates/cam-calc` (math only, the thread service through `kernel-api`):

- **Sizes and limits** for a named thread: read from the service (major, pitch and minor diameter min and max for the class written, or each class it lists).
- **Three-wire measurement**: best wire size `0.57735 p` (60°), the range of usable wires, and the measurement over wires for a given wire `M = E - 0.86603 p + 3 w` (E = pitch diameter), with the lead-angle correction where it matters (shown as a separate line). Min and max M follow from the pitch diameter limits, so the machinist reads "M over wires 0.2902 to 0.2933" directly.
- **Tap drill**: the service's table drill, and for a percentage of thread (default 75%) and the minor diameter it gives, and the thread mill's radial depth to the class limits.
- **Thread mic** (pitch micrometer) reading: the pitch diameter limits themselves.

The thread mill operation takes the thread by name (`1/2-13 UNC-2B`, `M6x1-6H`) and fills major diameter, pitch, depth and limits from it; every field stays editable. The panel is one command, `cam.thread_calc`, so it works from the dialog and from the MCP and CLI.

### Limits and fits (George, 2026-12-06)

> "Different tolerance charts like the ISO limits and fits chart."

Nothing in the app computes ISO 286 yet (a drawing dimension's `Tolerance::Fit` holds the code alone, "no ISO 286 deviation table is supplied"). So the fits module is not CAM's: it goes where drawings can use it too (a crate of its own or the doc crate's tolerance module, the integrator's and upstream's call), and the calculator panel calls it. One "Shop calculators" panel with threads and fits, one "Shop calculators" panel with threads and fits, command `cam.fits_calc`:

- **Tolerance for a size and class**, hole or shaft (`25 H7`, `25 g6`, any letter a to zc / A to ZC and grade IT01 to IT18, sizes up to 3150 mm): upper and lower deviation and limits, in mm and in inches (an inch size is converted, worked in mm as the standard is, and shown in both).
- **A fit** (`25 H7/g6`): clearance, transition or interference, with the largest and smallest clearance (or interference).
- **How it is computed**: ISO 286-1's standard tolerance unit `i = 0.45 ∛D + 0.001 D` (D the geometric mean of the size range's limits) and the grade multipliers, with the standard's rounding rules; the fundamental deviations from its formulas per letter, with the Δ rule for holes K to ZC at grades up to IT8 (and the special cases the standard lists: js symmetric, J and j from their own table, the IT ≤ 8 exceptions). Where the standard gives a value that no formula reproduces (the J/j column, some small sizes), the value is entered once with its source cited, per the ground-rules skill.
- **Tests**: H7, g6, h6, k6, p6, s6, F8 at sizes across the ranges (3, 10, 25, 80, 250, 500 mm) against ISO 286-2 values, each derived in the test comment and cross-checked with a cited published value; and the fit H7/g6 at 25 mm as a whole.

Vera's conditions (2026-12-06): the values entered by hand live in one table, a source line per row, and the tests say which values are derived and which entered; a size or grade outside what the formulas and that table cover is refused by name, never extrapolated.

Speeds and feeds are the tool library's (Tooling Tess), not here.

## 8. Order

clear_level for 3D adaptive first (the 3D thread waits on it), then this, then the stay-down linking and in-process stock.
