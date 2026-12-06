# Plan: CAM on every core (2026-12-06)

George, 2026-12-06: "Are we prioritizing our engines to be multi thread? That is one problem
with Fusion." Until now every speed-up was a better method on one core (the 3D plane bound, about
11x; the in-process stock check, about 9x). This plan spreads the same work over all the cores.

## Rules

1. **The answer never depends on the cores.** One core and sixty-four give the same toolpath,
   stock, events and findings, move for move, and the same error where there is one. Each piece of
   work is a function of its own inputs; the pieces are put together in a fixed order afterwards.
   Nothing is "first to finish wins". Every spread strategy has a test that runs it on 1, 2 and 5
   threads and compares the whole result with `==`.
2. **One helper, `crates/cam-par`**, no dependencies, plain scoped threads: `map`, `try_map` (the
   lowest failing item's error, everything before it has run), `try_map_watched` (progress heard
   on the calling thread, so progress closures need not be shareable), `map_chunks_mut` (strips of
   one array). A piece that calls in again stays on its thread. `with_threads(n, ..)` for tests;
   `SOLIDCRAFT_CAM_THREADS` to limit a machine.
3. **Browser (wasm): one thread**, the same code path as `with_threads(1)`. No feature flag: the
   helper is `cfg(target_arch = "wasm32")` inside, callers never see it.
4. **Stop still stops.** Each piece checks the caller's stop flag as before; once one piece
   answers Cancelled nothing later is started.
5. **No kernel calls from worker threads** for now: the kernel keeps per-thread settings
   (validation, rigor, its own stop token), which `crates/kernel/src/par.rs` carries across and
   this helper does not. Work that calls the kernel (2D region offsets, `clear_level`, the real
   part's gouge check) is step 4 below, through the kernel's own helper.
6. Coarse pieces only (a pass, a stretch, a block of cells, a strip of stock). Nothing under about
   a millisecond a call is spread.

## Steps

| # | Where | What is spread | Measured or expected (4 cores) | State |
|---|---|---|---|---|
| 0 | `cam-par` | the helper | | built, branch `cam-par` |
| 1 | `cam-surface`, `cam-smooth` | parallel passes (each line's follow), steep-and-shallow (slope grid rows, each outline point's push, each stretch between neighbours, shallow lines), waterline level (blocks of the quadtree), the last check (each move), smoothing (each run) | parallel 7.1 s -> 2.1 s, beside walls 20.6 -> 6.8, smoothed 13.1 -> 5.8, steep-and-shallow sphere 63.1 -> 19.6, boss 62.7 -> 18.9, tilted 19.9 -> 6.4: about 3x on 4 cores | built, branch `cam-surface-multicore` on `cam-steep-shallow` |
| 2 | `cam-sim` stock cutting (`simulate`, so Simulate and in-process stock) | the stock grid cut in strips of rows, each strip walking the whole toolpath on its own core over its own columns; collision depths joined per pose by max. Needs two definitions made strip-independent (removed volume summed per row; "within the erosion" decided per column) | expect 2.5x to 3.5x | next |
| 3 | `cam-sim` `check_part`, `DexelStock::from_solid` | each pose's search (each column for from_solid), for obstacles that say they may be shared between threads (the analytic ones; the kernel-backed `PartSolid` in step 4) | expect about 3x | after #103 lands (same lines) |
| 4 | kernel-backed work: `rough3d` levels (`clear_level`), 2D pocket and adaptive levels, `PartSolid` | whole levels, through the kernel's own thread helper | expect 2x to 3x; needs a look at which kernel calls are safe side by side | plan with Theo and Simone first |
| 5 | engine `cam.operation.generate` for a setup | operations that don't read each other's stock, at once; rest operations wait for what they rest on | up to the number of independent operations | with the Generate thread |

"Expected" is on this 4-core machine; a shop PC with more cores gains more on steps 1 to 3, where
the pieces are many and even.

## What does not change

Tolerances, findings, the order of moves, error texts, the progress fractions' meaning (0 to 1,
never falling). What may differ: which of two errors is reported when two different pieces would
both fail (a line's follow and an earlier link, say); both were errors before.
