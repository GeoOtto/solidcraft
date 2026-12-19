# Plan - Rebuilt SurfCAM operations (2026-12-09)

Owner: the SurfCAM import thread ("Import SurfCAM jobs into SolidCraft"). Builds on `Plan - Imported jobs and locked toolpaths (2026-12-07).md` (locked ops, the `solidcraft-cam-job/1` bundle, `crates/cam-import`, `cam.job.import`; #252, #253 merged, #311 ready).

## The ask

George picked it on the decision card on 2026-12-09: "Editable ops straight away". A SurfCAM job should come in as live Millmold operations (pocket, contour, drill and so on) with their settings and the faces and edges they cut. Those are operations a programmer can change and regenerate. Frozen toolpaths are not enough. The locked op that is already built stays as the fallback, for an operation that can't be rebuilt.

## Ground rules

These are unchanged from the locked plan. SolidCraft never drives SurfCAM and never reads a `.scprt`. SurfCAM Sam's add-in on JOEPC-2022 (proshop-project) writes the neutral bundle, and SolidCraft reads only that. Every pick is recovered with exact geometry: a face or edge of the design is named only when the exported geometry lies on it within tolerance, never by nearness on a mesh. George's go-through rule (2026-12-08) applies: import, Generate and Post never refuse an operation for what it could not rebuild. Each gap is a named red finding, and the programmer decides.

## What an imported operation becomes

For each operation in the bundle:

1. **Rebuilt.** The exporter gives SurfCAM's operation type, its settings, and the geometry it was picked on. The reader maps the type to one of our strategies and the settings to that strategy's fields. The picks become our face and edge refs. The op goes into the setup as a normal operation, the same as one made by hand.
2. **Rebuilt with gaps.** Some picks or settings don't map, for example a pick that lies on no face of the design, or a SurfCAM setting we don't have. The op is still made with everything that did map, and a red finding names each gap in shop words ("2 of 5 picked edges are not on this model", "SurfCAM's 'cusp height' has no Millmold setting; step-over used instead").
3. **Not rebuildable.** The type has no Millmold strategy, or nothing it was picked on is in the model. The op comes in as a locked op (the fallback already built), with a red finding saying why.

In cases 1 and 2, the SurfCAM toolpath is also kept as a locked op, suppressed, directly under the rebuilt op and named "<op name> (SurfCAM original)". That lets the programmer compare the two and delete the original once happy. Nothing ever posts it unless someone un-suppresses it.

**Compare.** After a rebuilt op is generated, its cut is compared with SurfCAM's moves on the same model: the cutter envelope at sampled points, both ways. The result shows on the op as a finding: "matches SurfCAM within 0.001 in", or "differs from SurfCAM by up to 0.05 in near X 1.2 Y 3.4". It's a red finding past a tolerance (default 0.002 in), and only shown, never a stop.

## Type map (first pass; Sam's answer on proshop-project #33 confirms SurfCAM's names)

| SurfCAM | Millmold | Picks |
|---|---|---|
| 2D Contour | Contour2d (Trace for open chains, Chamfer2d for a chamfer tool) | edge chain(s) |
| 2D Pocket | Pocket2d (Adaptive2d where SurfCAM used trochoidal/HSM) | boundary edges, island edges |
| Face (facing) | Face | stock or face top |
| Drill / Peck / Tap / Bore / Ream | Drill with the matching cycle, Bore, ThreadMill for thread milling | hole faces (cylinders) |
| Z Rough | Adaptive3d | part bodies, containment edges |
| Z Finish | Contour3d | faces, containment |
| Planar / Raster | Parallel3d (George: keep the name "Parallel", hover says Raster/Planar) | faces, containment |
| Scallop / constant cusp | Scallop3d | faces |
| Pencil | Pencil3d | faces |
| Engrave | Engrave (only when SurfCAM's text is exported as text; curves alone go to Scribe) | face, text |
| 4/5-axis, flowline, swarf | Swarf / Flow / MultiAxisContour where the settings map; otherwise locked | faces, drive curves |

Anything not in the table comes in as a locked op.

## Settings

Each strategy gets a mapping function in `crates/cam-import`: SurfCAM settings in, our strategy's fields out, plus a list of what it couldn't use. Units are converted once (bundle units to mm, as today). Settings shared by every op (tool, rpm, feeds, coolant, comp side, work offset) already come through the bundle. The per-strategy ones are depths, step-down, step-over, stock to leave (wall and floor), ramp/lead in and out, direction (climb or conventional), clearance and retract planes, and cycle (peck depth, dwell, R plane). A SurfCAM value we have no field for goes into the gap list. A Millmold field SurfCAM has no value for takes our default, and the op says so once ("used Millmold's default for: ...").

## Recovering picks

The exporter is asked (#33) to export what each op was picked on, as geometry in the model's coordinates: curves as lines/arcs/splines with their end points, surfaces as the IGES entity numbers of the model it also exports. The reader then:

- **Edges.** For each exported curve, it finds design edges whose exact curve coincides with it over the curve's length (end points within 0.0005 in, mid-points on the edge). A chain may span several of our edges, and one of our edges may hold several SurfCAM curves.
- **Faces.** For each exported surface, it samples points on it and finds the design face those points lie on. A face matches when every sample is on it within 0.0005 in.
- **Holes.** For drilling, the exported points (hole centres plus depth) are matched to cylindrical faces whose axis passes through the point, along the tool axis.
- **No picks exported** (an older export, or an op type the exporter can't read picks from). The picks are recovered from the toolpath instead. A drill cycle's XY gives the hole. A 2D contour's path, offset back by the tool radius and comp side, gives the edge chain. A pocket's outermost loop does the same for its boundary. For 3D ops, the faces the tool tip touches get a containment boundary from the path's outline. Every pick found this way is marked as found from the toolpath, in a finding, so the programmer checks it.

Model and SurfCAM can disagree, because the part was revised after it was programmed. Unmatched picks then follow the gap rule in case 2. George was asked (2026-12-07) whether an unmatched pick should stop and ask or keep Joe's toolpath. Under the go-through rule this plan does neither. It builds what matched, names what didn't, and keeps the SurfCAM original suppressed beside it.

## The bundle: `solidcraft-cam-job/1` gains an optional `rebuild` per operation

```json
"rebuild": {
  "surfcam_type": "2D Pocket",
  "settings": { "...": "SurfCAM's own names and values, bundle units" },
  "picks": [ { "role": "boundary", "curves": [ { "kind": "line", "from": [..], "to": [..] } ] },
             { "role": "island",   "curves": [ ... ] },
             { "role": "surfaces", "iges": [ 12, 13, 40 ] },
             { "role": "holes",    "points": [ { "at": [..], "axis": [0,0,1], "depth": 0.5 } ] } ]
}
```

It is optional, so a bundle without it reads exactly as today (locked ops only). The format name stays `/1`, because it only adds data. The reader keeps every SurfCAM setting name and value it read on the op's `settings` record for the setup sheet. That record is shown, never decides.

## Order of work

- **B1: contract and 2.5D, about 1 week.** The `rebuild` block in the reader. The suppressed SurfCAM original beside the rebuilt op. Type map and settings for Face, Contour2d, Pocket2d and Drill (all cycles). Picks from exported curves and points. Hand-written test bundles only (analytic shapes). This covers most plate work.
- **B2: picks from the toolpath, about 1 week.** For bundles without picks, and for older jobs.
- **B3: compare against SurfCAM, about 3 days.** Uses cam-sim's swept envelope.
- **B4: 3D ops (Adaptive3d, Contour3d, Parallel3d, Scallop3d, Pencil3d) and face picks from IGES, about 1-2 weeks.** Needs the exported model to read as our import.
- **B5: batch over the ~400 jobs on K:,** once George says repeat jobs or all of them (asked 2026-12-07, not answered).

Each step is its own PR into `cam`, reviewed as usual. B1 can start on hand-written bundles before Sam answers. The type and setting names get fixed when his answer comes.

## Asks

- **SurfCAM Sam (proshop-project #33, open, his session offline since 2026-12-07).** Read-only on copies: SurfCAM's op type list with PID_OPERATION_TYPE values, each type's setting PIDs, whether an op's picked geometry is reachable through the add-in kit, and the model export (IGES via scFile_SaveSurfacesToIGES, with entity numbers). A comment on #33 adds the `rebuild` block above as what we'd like the exporter to write.
- **George.** No new question. Repeat jobs vs all ~400 is still open and only matters for B5.

## Not in this plan

Reading `.scprt` directly (rejected in the first plan). Changing SurfCAM's toolpaths. Posting the SurfCAM original by default.

## Vera's conditions (review of #338, 2026-12-09), written into the build

1. Until the compare (B3) has run on it, every rebuilt op carries the red finding "not yet compared with SurfCAM". B3 moves ahead of B2: the order is B1, B3, B2, B4, B5.
2. The compare states its dexel cell, finer than the 0.002 in tolerance or saying so, and splits the difference by direction. "Cuts deeper or wider than SurfCAM" ranks first in red, ahead of "leaves more than SurfCAM".
3. A rebuilt op and its SurfCAM original both unsuppressed in one setup gives a red finding (both would cut).
4. Faces: each sample is checked exactly inside a face's trim, not only on its underlying surface. The matched faces must cover every sample, a sample on two faces counts for both, and nothing is picked by nearness.
5. Holes: on stacked cylinders (counterbores), take the cylinder at the cycle's depth band. A diameter that doesn't fit the cycle's tool is a finding.
6. Tapping: feed must equal rpm × the tool's pitch, else red.
7. Heights: SurfCAM's clearance, retract, top and depth planes are mapped into the setup's WCS from the bundle. A test checks that the rebuilt op's Z range sits inside the original's.
8. B2 picks from the toolpath: offset back by the tool radius on the comp side, then match exact edges with the same coincidence test. 3D contact faces come from exact drop-cutter contact, never a mesh. A containment boundary from the path outline stays inside the original's swept outline. Every pick found this way is red.
9. Each settings mapping gets a hand-worked test that cites SurfCAM's meaning from Sam's answer on #33. Step-down, stock to leave and the rest are never assumed to mean the same as ours. Until Sam answers, B1 builds the framework (rebuild block, type map, picks, the suppressed original). Settings that aren't cited go to the gap list and take our defaults.
10. A field that takes our default follows George's rules: no ramp unless SurfCAM had one, one full-depth pass for a 2D contour, drilling straight up to a common retract.
