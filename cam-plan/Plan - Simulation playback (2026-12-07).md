# Plan - Simulation playback (2026-12-07)

Owner: Sim Simone (stream E). Gate: Verify Vera checks this plan, the cam-sim part and the engine job; Bench Ben checks the view.

## The ask

George (2026-12-07, twice in one day on the Preview): he has no "simulation". Today Simulate checks the program (gouges, holder, stock, travel) and reports in words, and since #260 the view shows the stock after an operation. Nothing moves. He expects what every CAM has: the tool moving along the toolpath while the stock is cut away under it, with play, pause and a slider.

The integrator put it on the roadmap as "Simulation playback" and asked for a first watchable version quickly: the tool moving along the path over the cut stock, with play/pause and a slider. Marks on the timeline, stepping by move and the rest follow.

## What already exists

- cam-sim `motion::spans(toolpath, start, chord_tol)` turns a toolpath into straight `Span`s (from, to, axes, rapid, feed), with arcs and canned cycles expanded.
- `DexelStock::cut_span(cutter, span)` cuts one span; `process::run` does that for whole operations and setups, carries the stock from setup to setup, and maps each toolpath into the stock's frame (`toolpath_frame`, work planes included).
- `time::cycle_time` gives machine time from feeds and the rapid rate.
- `Cutter::pieces()` is the tool as revolved pieces (flutes, shank, holder).
- The engine's `manufacture_stock_view` (#260) builds the runs for a setup chain off the window thread, and the view paints a see-through stock mesh with crease lines.

So playback is: the same cutting, stopped at a time on demand, plus the tool drawn at that time.

## The cam-sim part: `cam_sim::playback`

```
Playback::build(runs: &[SetupRun], bodies, options: &PlaybackOptions, cancel) -> Result<Playback, SimError>
playback.duration() -> f64                       // seconds of machine time for the played setup
playback.operations() -> &[PlayedOp]             // id, start and end time, first and last move
playback.pose_at(t) -> Option<PlayedPose>        // tip, axis, operation, move index, rapid, feed
playback.stock_at(t, cancel) -> Result<InProcessStock, SimError>
playback.tool_at(t) -> Option<&Cutter>           // the tool in the spindle at t
```

- **What is played:** one setup, the last of `runs`. Setups before it in a FromSetup chain are cut whole first, exactly as `process::run` does, and give the starting stock.
- **Time base:** machine time. Each span's time is its length over its feed, or over the rapid rate for a rapid (`PlaybackOptions.rapid_rate`, from the machine). Times are summed once at build. Dwells and tool changes take no time in the first version; `PlayedOp` boundaries make the tool jump to the next operation's start, shown as a rapid. This is said in the doc and it is a display clock only: the cycle time on the sheet stays `time::cycle_time`.
- **Keyframes:** while building, the stock is cut once from start to end and a copy is kept every so often (by a memory budget, default 256 MB, and at every operation start). `stock_at(t)` copies the nearest keyframe at or before `t` and cuts forward to `t`; the last span is cut only up to `t` (a `Span` shortened with `Span::at`). So dragging the slider back never re-cuts from the start.
- **Same answer rule:** `stock_at(t)` must equal cutting from the start to `t` in one go, whatever keyframes exist. `stock_at(duration)` must equal `process::run`'s stock after the setup's last operation, column for column. Both are tests.
- **Model:** `StockModel::Centre`, the display model. Nothing reads playback stock to decide anything. Conservative stock stays where it is (rest machining, checks).
- **Limits and hostile input:** a NaN, negative or too-large `t` clamps into `0..=duration`. A zero or NaN feed on a feed span counts as the rapid rate and is listed in `Playback::notes()`, so playback never divides by zero or stalls. Span count is capped by the existing `MAX_POSES` rule; over it, `TooMuchWork` in words. `cancel` is asked every 64 spans in build and in `stock_at`.
- **wasm:** no threads, no clocks inside cam-sim. The caller owns time.

Tests, each built to trip its check: end stock equals `process::run`; keyframed equals from-scratch at random times (seeded); volume never grows as `t` grows; `pose_at` at span ends and at an operation boundary; partial last span cuts less than the whole span; clamp of hostile `t`; zero-feed note; cancel stops build and `stock_at`; a two-setup chain starts from the carried stock.

## The engine job: `cmd::manufacture_playback`

Same shape as `manufacture_stock_view`: `begin_playback(session, setup) -> PlaybackJob`, refused at once for an unknown setup or one with no live operation. `job.build(stop) -> Result<Player, String>` runs on a worker from a scratch copy of the session (toolpaths via `toolpath_of`, body stocks via `PartSolid`), and returns an owned `Player`:

```
player.duration(), player.operations()           // names resolved for the UI
player.pose(t) -> PlayedPose                     // cheap: every frame, on the window thread
player.tool(t) -> ToolOutline                    // revolved profile (h, r) pairs per piece, for drawing
player.stock(t, stop) -> Result<ShownStock, String>   // heavy: on a worker; mesh + crease edges as #260
```

- Operations with no tool or no toolpath are skipped with a note in shop words, as in #260. They never fail the whole playback.
- The stock mesh uses #260's `shown()` path (closed mesh, crease edges, coarser cell when over the triangle cap). The cell is chosen once at build so the picture doesn't change grain while playing.
- Listed in mesh-decisions as a display mesh. No command, no schema: nothing is saved and nothing is returned to a caller other than the view. (If a programmatic "stock at time t" is wanted later, it becomes a command with a schema then.)

## The view

A transport strip docked along the bottom of the viewport, shown while playback is on. Started from a **Play simulation** button beside Simulate and Post (picture + words), for the picked setup or the setup of the picked operation.

First version:
- **Play / Pause** (one button, picture changes), **Back to start**.
- **Slider** over the setup's machine time, with a tick at each operation start. Dragging it moves the tool at once and the stock follows.
- **Readout:** operation name, tool, and time as m:ss of total.
- **Speed:** a small list (1x, 5x, 20x, 100x of machine time), default set so the whole setup plays in about 30 seconds, rounded to the list.
- **Close** returns to the normal view. Esc closes it too (shared controls rule).
- Every control has a picture and a hover in shop words.

Drawing:
- The tool is drawn every frame from `pose` and `tool`: flutes, shank and holder as shaded silhouettes of the revolved profile (theme tokens; flutes accent, holder neutral). This is cheap and keeps motion smooth.
- The stock is asked from the worker at most about 10 times a second, only for the newest wanted time (stale requests are stopped). So while playing fast the stock trails the tool by a tenth of a second; when paused or after a drag it catches up exactly. The strip shows "catching up" only if a stock takes over half a second.
- While playing, toolpath lines for the played setup stay drawn; the part behind is the design's own display.
- The window thread never cuts stock. On wasm the stock is worked inline at a lower rate.
- One camera path, one outer container: the strip goes through the existing overlay/panel helpers, no new window.

## Order of work

1. **PR 1 (cam-sim, Vera):** `playback` with build, keyframes, `pose_at`, `stock_at`, tests above.
2. **PR 2 (engine, Vera):** `manufacture_playback` job and `Player`, engine tests on a plate with two operations (stock at the end equals the stock view's; a mid time has more volume than the end; skipped op noted; stop).
3. **PR 3 (view, Ben):** Play simulation button, strip with play/pause, slider, readout, speed; tool and stock drawn. This is the first watchable version and goes to the Preview as soon as 1-3 are stacked.
4. **Then, each its own PR:** step by move and by operation (arrow buttons and keys); collision and gouge marks on the slider from Simulate's findings (each finding already carries its move index, mapped to time); tool tip trail; fixtures drawn; stock coloured by operation; dwell and tool-change time; the machine moving (after the machine replay lands).

## What it does not do

- It is a picture. A clean playback is not a passed check: Simulate's report stays the check, and the strip says so in its hover.
- It plays toolpaths, not the posted program. Playing the posted NC waits for the machine-sim replay (plan #63).
- Simultaneous 5-axis spans play (the pose has an axis), but stock cut by a tilting tool is cut per pose, as cam-sim does today, so it is slower.

## Questions for George (after he sees the first version, not before)

- Should rapids play at machine speed, or be skipped quickly so the cutting fills the time?
- Is the default "whole setup in about 30 seconds" the right feel, or does he want a fixed speed?
