# Plan: toolpaths saved with the job

Gus (Generate thread), 2026-12-23, asked for by the Simulate and Post side. For Iggy and Vera
before anything is built. No earlier plan covers this.

## The problem

Toolpaths live in memory only (`STORE` in the engine's `manufacture_toolpath.rs`). Open a saved
job and every operation is out of date, so the first Generate, Simulate or Post makes them all
again. On the SurfCAM row 39 die block that took about 7.5 minutes before the part check started.

## What George sees

Open a job that was generated and saved: its toolpaths are there. Post goes straight to the part
check. An operation whose toolpath no longer fits the job shows as out of date, as today, and is
made again before it is simulated or posted. There is no setting and no new button.

## The rule

A saved toolpath is only a shortcut past making it. It is taken when it can be shown to be what
this Millmold would make now, and dropped without a question in every other case. Nothing out of
date is ever shown as current, simulated or posted. When in doubt it is made again: the cost of a
wrong "no" is time, the cost of a wrong "yes" is a crash.

## 1. Where they are kept

In the design file, under the reserved id `cam-toolpaths` in the design's plugin data, at
`cam-toolpaths/cache/<operation id hash>`. That `cache/` folder is already defined as files that
can be made again and may be dropped (`crates/doc/src/plugin_data.rs`). Imported (locked) moves
already travel this way under `cam-locked`, so the reading, size limits and hash checks have a
pattern to copy.

- In the file, not on the PC: a job generated on the home PC opens ready at the shop.
- A build that has never heard of it keeps the bytes and ignores them.
- Written only when the design is saved. Generating does not mark a design as changed, does not
  enter undo, and does not change what "is this design the same" answers. This needs care:
  `Document`'s equality compares plugin data today, so the entries are added to the bytes being
  written, not to the open document.
- A plain JSON design can't hold them. It saves without, as now.

One entry per operation, compressed: the strategy's own toolpath before hand edits (`Entry.raw`),
its findings and stats, the names of the bodies it read, and the identity in part 2. Hand edits
are run again on opening. That is quick, and it keeps one copy of the truth.

Never saved: an open form's draft, a stopped or failed generate, an operation out of date when
the design is saved, a suppressed operation, a locked one (its moves are already in the file).

## 2. How we know one is still current

An entry is taken only when every one of these matches exactly, each stored as a SHA-256:

| What | Read from |
|---|---|
| Millmold build | A build id set when the program is built: the exact commit, plus a "changed" mark that never matches for a build with uncommitted edits. A build with no id neither saves nor takes any. |
| Operation, tool, setup, zero, and the earlier operations it reads | The text today's key is made from (`key_with`), hashed with SHA-256. The in-memory key is a 64-bit number meant for one session and is not used. |
| Every body in the design, by name | The body's exact geometry (`encode_native_body`), not its mesh and not its history |
| Library fixtures | `fixture_keepout_key`: the library file and the model files as they are on this PC |
| The entry itself | Its own hash, move count and limits, checked before it is parsed (as `manufacture_locked::read` does) |

Notes:

- **Every body, not just those read.** In memory it is enough to compare the bodies a toolpath
  read. For a file that may have been edited elsewhere the wider check costs one hash per body and
  removes a question.
- **Build: exact, to start with.** Any new Preview then makes toolpaths again the first time a job
  is opened. That is a real cost while Previews come daily. The other way, a version number per
  strategy that someone raises when its output changes, fails the day somebody forgets. I
  recommend the exact build now and looking at it again when builds settle.
- **Fixture folder on another PC.** `fixture_keepout_key` holds the folder's path and, for a model
  over 8 MB, its time, so a job moved between PCs may be made again. Safe. If it turns out to
  happen on every move, the key can use contents only, as a separate change.
- **After opening**, the entries go into the same in-memory store as if made here, and today's
  rules decide from then on.
- **Same geometry after opening** has to be shown, not assumed: if the model comes back with
  different bytes every time, nothing would ever be taken. Safe, but useless. Step 1 measures it.

Post's own check does not change. It asks for current toolpaths, and one that is not current is
made again first.

## 3. What it does to file size

Measured on the made-up inch sample plate (10 x 6 x 1, 7 operations, 3,070 moves):

- As text: 608 KB, about 200 bytes a move.
- Compressed: 24 KB, about 8 bytes a move.

That plate is regular helixes, which compress very well. A 3D finishing toolpath has less pattern
in it. If it needs 20 to 40 bytes a move, 100,000 moves add 2 to 4 MB. That is my estimate, not a
measurement; step 1 measures a real 3D one.

Limits: 64 MB an operation and 256 MB a design before compression. Past a limit the largest are
left out and made again on opening. A save never fails because of them.

## 4. Steps

1. **Measure first, build nothing.** Save and open three jobs (the sample plate, a 3D part, the
   die block on the home PC) and compare each body's bytes before and after. Time the hashes. Size
   a 3D toolpath. If the bytes don't come back the same, stop and come back with that.
2. Write and read the entries, with the tests below.
3. Later, only if the numbers ask for it: the part check's kept answers (`CHECKS`) the same way,
   since the check is the next wait at Post.

## 5. Tests

- Save, open, Post: nothing is made again, and the program is the same byte for byte as one posted
  after making every toolpath fresh. This is the one that matters.
- Changed after saving, one test each, edited in the file: a body moved by .001 in, a tool's
  diameter, a depth, the stock, the zero, an earlier operation's depth, a fixture model file, the
  build id. The operation is made again every time.
- A damaged, cut-off, oversized or swapped entry (one operation's under another's name) is dropped,
  with no error and no toolpath from it.
- Opening and saving with nothing generated leaves the file as it was. Generating does not mark the
  design as changed.
- An entry from a build with uncommitted edits is never taken.

## Questions for Vera

1. Is exact build plus every body the right bar, or do you want anything else in the identity?
2. The first real program posted from a toolpath read back from a file: compare it with a fresh
   one before it runs? I recommend yes, by us, on the first three real jobs.
3. Should Post always make toolpaths fresh for the program that goes to the machine, and use saved
   ones only for viewing and Simulate? It is the most careful answer, and it gives back the
   7.5 minutes this is meant to save. I recommend no, given the test above.
