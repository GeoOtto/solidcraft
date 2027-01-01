# Plan: toolpaths saved with the job

Gus (Generate thread), 2026-12-23, asked for by the Simulate and Post side. For Iggy and Vera
before anything is built. No earlier plan covers this.

**Where it stands:** Vera and Iggy agreed step 1 (measuring only) on 2026-12-23. Vera's six points
are written in below, marked *(Vera)*. Step 2 waits for the numbers and another yes.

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
| Millmold build | A build id set when the program is built: the exact commit, the features it was built with, the target and the compiler *(Vera)*, plus a "changed" mark that never matches for a build with uncommitted edits. A build with no id neither saves nor takes any. What the Preview build script does with uncommitted edits is checked and written here before step 2. |
| The whole Manufacture section | Hashed as it is saved, every setup, operation and tool in it *(Vera)*. Not today's key (`key_with`): that lists what an operation reads, and a read somebody forgets to list is a wrong toolpath taken for good instead of for one session. |
| Every body in the design, by name | The body's exact geometry (`encode_native_body`), not its mesh and not its history |
| Library fixtures | `fixture_keepout_key`: the library file and the model files as they are on this PC |
| The words in its findings | The units and the language they were written in, or the findings are worded again on opening *(Vera)* |
| The entry itself | Its own hash, move count and limits, checked before it is parsed (as `manufacture_locked::read` does) |

Notes:

- **The whole section is a blunt test, on purpose.** Changing one operation after the last save and
  before the next one costs nothing, since all of them are saved again together. A file changed by
  something else makes every toolpath again.
- **A toolpath from a file has no privileges** *(Vera)*. One made in this session is let off part of
  the part check, because it was just made against that part. One read from a file is not: it gets
  the whole check, as an imported toolpath does. Step 1 measures what that costs on the die block.
  If it is too much, the other way is to sign entries with a key the shop's PCs share, as a
  separate decision.
- **Fixtures that did not read whole** *(Vera)*. An operation whose fixture or stock model had
  anything "not imported" is never saved, or the bodies that were imported go in the identity too.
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

There is also a plain way to make every toolpath again, saved or not, for the day somebody doubts
one *(Vera)*. This adds one button or menu row to "What George sees".

## 3. What it does to file size

Measured on the made-up inch sample plate (10 x 6 x 1, 7 operations, 3,070 moves):

- As text: 608 KB, about 200 bytes a move.
- Compressed: 24 KB, about 8 bytes a move.

That plate is regular helixes, which compress very well. A 3D finishing toolpath has less pattern
in it. If it needs 20 to 40 bytes a move, 100,000 moves add 2 to 4 MB. That is my estimate, not a
measurement; step 1 measures a real 3D one.

Limits: 64 MB an operation and 256 MB a design before compression. Past a limit the largest are
left out and made again on opening. A save never fails because of them. The limits hold while an
entry is being decompressed, not after, and a number that is not finite drops the entry *(Vera)*.

Compressing runs off the window's thread, and an entry that has not changed since the last save is
written again as it is. Autosave and recovery files leave them all out *(Vera)*.

## 4. Steps

1. **Measure first, build nothing.** Save and open three jobs (the sample plate, a 3D part, the
   die block on the home PC) and compare each body's bytes before and after. Time the hashes. Size
   a 3D toolpath. If the bytes don't come back the same, stop and come back with that. Also
   *(Vera)*: whether a body's bytes are the same after opening on a different PC, how long the
   hashes take on the die block, and what the whole part check costs there.
   Before step 2, the Stop branch's open points are merged: a stopped read or a too-narrow key in
   memory lasts one session, in a file it lasts for good.
2. Write and read the entries, with the tests below.
3. Later, only if the numbers ask for it: the part check's kept answers (`CHECKS`) the same way,
   since the check is the next wait at Post.

### Step 1, measured so far (2026-12-23, cloud, made-up inch parts)

| Question | Answer |
|---|---|
| Are a body's bytes the same after saving and opening? | Yes, all of them: a 10 x 6 x 1 plate with 24 cylinders, a plate with a round bar joined on and a slanted hole through it, and an imported STEP. With the kept model and made again from the history, saved and opened twice, and opened by a separate run of the program |
| How long do the bytes take? | 1 to 2 ms for the plate (165 KB), in an unoptimized build |
| How big is a real toolpath? | A roughing toolpath of 28,770 moves: 4.5 MB as text, 0.53 MB compressed. One of 9,747 moves: 1.8 MB and 0.18 MB. Both 18 bytes a move |
| How long does compressing take? | 0.08 s for the 28,770 moves |

Still to measure, on the PCs: the same bytes on another machine, the time for the die block's
bodies, the whole part check there, and the size of a real 3D finishing toolpath.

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
- A 3D entry altered so that it gouges, with its hashes made to fit, shows red *(Vera)*.
- A file edited and saved by a build that ignores the entries makes every toolpath again *(Vera)*.
- Made on one PC and posted on another: the same program as made fresh there *(Vera)*.

## Settled with Vera, 2026-12-23

1. The bar is the exact build, every body and the whole Manufacture section.
2. The first three real jobs posted from saved toolpaths, one of them 3D, are compared byte for byte
   with fresh ones before they run. We do that, not George.
3. Post may use saved toolpaths, given the tests above and the whole part check.
