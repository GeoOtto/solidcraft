# Plan - Slot bore: ramp down around a picked loop of walls (2026-12-16)

Owner: Toolpath Theo. Asked by George on 2026-12-16 (relayed by the integrator): "pick a loop of slot wall faces and ramp around it like Bore's helix, then finish the walls." The first real test is the OP50 slot of trial part 2-10865. In Fusion that slot took two 2D Contours with T3 (.75 flat): passes at X±.1463, then ±.1563 twice.

## What the programmer does

1. In a **Bore** operation (inside), they pick the wall faces of a slot or any other closed pocket outline: the two flat sides and the two round ends of a slot, or any chain of vertical walls that goes all the way around. A round hole picked alone still bores as it does today.
2. Tool, pitch (depth per lap), stock to leave, finishing passes, spring pass and climb/conventional work as they do on Bore today. No new fields are added.

So nothing new appears on the form. "Bore" now means "ramp down around the walls you picked", for round holes and for any other loop.

## What the toolpath does (per loop of picked walls)

- **Loop.** The engine joins the picked faces' bottom edges into one closed loop in the setup's XY plane (the floor height), and reads the top from the walls' highest point. The loop the tool centre follows is that wall loop offset inward by the tool radius plus stock to leave, made exactly with the toolpath crate's own offsets, which already handle inside corners tighter than the tool.
- **Rings, inside out**, the same as Bore's rings on a round hole:
  - The innermost ring is the wall loop offset in as far as it can go while its own inside still falls under the tool. That is, the region inside the ring shrunk by the tool radius is empty, so each ramp lap clears everything inside it. In a slot no wider than twice the tool diameter there is one ring. On 2-10865 (.75 tool in a slot about 1.05 wide) that is one ring at .1463 off center, which matches Fusion's pass.
  - The rings are spaced at most the stepover apart, and always less than the tool diameter minus Bore's overlap, so no band is left between them.
- **One ring.** The tool comes in on a quarter-turn lead arc at the top, from the slot's middle (the point of the ring nearest the center of the inside). It ramps down around the ring at the pitch per lap, with the laps made whole so the pitch never grows; this is `Path::ramp_on_loop` with angle = atan(pitch / ring length). It makes one flat lap at the bottom, then leaves on a lead arc back toward the middle and goes up. With M03, climb runs counter-clockwise inside.
- **Finish.** The last ring sits at the wall less the radial stock. Then come `finishing_passes` equal radial steps out to the wall as flat laps at the bottom (the depth is already open), then a spring pass at the final offset if one is asked. That matches Fusion's .010 finish step and spring pass on 2-10865.
- **Many loops** in one op are cut nearest first, each one whole.

## Open slots (through the edge of the stock)

If the picked walls don't close into a loop, but both open ends meet the stock outline, the loop is closed along the stock edge:
- The ring runs out past the edge into the air.
- The tool enters from outside the stock at the opening and ramps down there, not in the middle, the same as Adaptive's entry from outside.
- If the ends don't meet the stock edge, the walls are left out with a red "Pick left out: the walls don't go all the way around" finding, and the rest is cut (George's go-through rule).

## Findings (everything goes through)

- **The slot is narrower than the tool** (the ring would be empty): a red NotMade on that loop, saying "the tool is wider than the slot".
- **Inside corners tighter than the tool radius**: a note that those corners are left at the tool radius.
- **Each ring's widest bite** is measured as Bore measures today (`ring_engagement` becomes a measure along the loop). Over the tool's limit gives EngagementOverLimit, which slows the feed there, as on other ops.
- **Fixture keep-out**: a ring that enters a keep-out is left out whole with FixtureBlocked, the same as Bore's holes (`clip::clear_of` on the ring).

## Contract (Vera)

- `Strategy::Bore.holes` already holds face references, so the shape is unchanged.
- Geometry gains `wall_loops: Vec<WallLoop { wall: Loop2, top: f64, bottom: f64, open: Option<…> }>` beside `bores`.
- The engine fills `wall_loops` when picked faces in one op are not one whole cylinder, and a whole cylinder still goes to `bores`.
- INTERFACES gets one line.
- The sim and post need nothing new: the moves are lines and arcs with Z changing (helical arcs are already posted for Bore, and ramped lines are already used by Pocket).

## Picking pain points for Fern's selection work

1. Picking every wall face around a slot is four clicks for a plain slot, and many more on a pocket with fillets. A "pick one wall, get the whole tangent chain around the loop" option would make this one click. This is the biggest one.
2. The flat floor and the walls are easy to mix up. Bore should ignore a picked floor (or read the loop from the floor's outline), not refuse it.
3. Faces from two different slots picked in one op should give two loops. The engine groups them by connected edges, so no extra picking is needed.

## Steps

1. Contract + engine reader (wall faces to loops, open ends on the stock edge) + INTERFACES line → Vera.
2. cam-toolpath `bore::loop_rings` (rings, ramped laps, finish, spring) + tests: a slot, an L-shaped pocket, a slot narrower than the tool, an open slot, and a fixture in the way → Ben.
3. Preview branch on staging, and program the 2-10865 OP50 slot with it next to the Fusion program (passes, cycle time) for George.
