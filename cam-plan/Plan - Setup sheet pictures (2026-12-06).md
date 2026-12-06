# Plan: pictures on the setup sheet (2026-12-06)

Stream F (Link Lou), branch `cam-sheet-pictures`. Written in Planner Polly's format. Plan check by Verify Vera at fe4ce90d (2026-12-06): OK to build, with her six notes written in below (Vera 1-6). Naming and where step 2 goes were agreed with the Simulate/Post thread.

## 1. What it is for

George, 2026-12-06: "setupsheet pictures are important to me", "and they should have a transparent backround", and "stock should be transparent though". On his card (2026-12-06 02:46 UTC) he picked **a 3D view and a top view** for each setup. Per-operation toolpath pictures are not in this plan.

What the operator sees on the sheet ProShop shows:

- **Setup picture, 3D.** The part, held in its vise or fixture, with the stock around it, seen as it sits on the machine. The camera is in the setup's own frame (WCS), so a 3+2 setup is drawn the way its work plane faces. It looks from the front-right and above, with WCS Z up on the page, the way Fusion's setup sheets frame it. The work offset zero is marked with an X/Y/Z triad at the origin. The sheet prints the offset's code (G54, G154 P7) beside the picture from `work_offset_code`, which is already in the file.
- **Setup picture, top.** The same scene looking straight down WCS Z, with X to the right and Y up the page. This is how the operator lines up the vise and finds the zero.
- **The stock is see-through.** It is drawn as a light, translucent box (or cylinder, or tenon) with its edges outlined, so the part shows inside it. The part and the fixture are solid.
- **A picture for each tool.** The cutter, its shank and its holder are drawn from the side, using the tool record's sizes (stick-out, flute length, diameter, corner radius, tip angle, holder outline). Taper and neck are drawn where the tool has them.
- **Every picture is a PNG with a transparent background.** Only the model is opaque. The see-through stock is partly transparent, so the picture sits cleanly on the sheet's paper or on screen.

## 2. Read first

- `crates/cam-sheet`: `SheetSetup.picture` / `plan_picture`, `SheetTool.picture`, `SetupExtras`, `plain_file_name`, SCHEMA.md's picture rules. These fields already exist, so this plan needs **no new sheet field and no version bump**.
- `crates/engine/src/capture.rs`: `png_transparent` draws a scene over black and then over white, and recovers straight alpha from the difference. A see-through body therefore comes out partly transparent. Headless hosts (the app, the CLI and the MCP server) install a renderer: the GPU, or the CPU rasterizer as the host's last resort.
- `crates/engine/src/thumbnail.rs`: the design picture. It is the same idea (orthographic, fitted to the outline, transparent pixels) and is the pattern to copy for fitting and margins.
- `crates/viewport` `Scene`, `SceneMesh.opacity` (below `SEE_THROUGH` it is drawn see-through), `SceneLine`, `Camera`.
- `cam-model` `Setup` (`wcs`, `stock`, `fixture_bodies`, `workholding` from the fixture library), `Tool` and `Holder`.
- The Simulate/Post thread's `cam.post` (PR #24, `cam-ui-simulate-post`): it writes the program, the `.sheet.json` and, from this plan on, the pictures into `<sheet-folder>\OP<n>\`.
- Upstream skills: `solidcraft-layers`, `solidcraft-crash-safety`, `solidcraft-performance` (drawing is off the window thread), `solidcraft-ground-rules` (no Fusion sheet layouts or pictures copied; the framing is described in words only).

## 3. Steps in order

1. **The pure parts, in `cam-sheet`** (layer 1, no GPU, tested with hand-worked numbers). New `src/pictures.rs`:
   - `setup_view(wcs, bounds, kind: Iso | Top) -> ViewSpec { eye_dir, up, centre, half_width, half_height }`. The view is in model coordinates, built from the WCS axes: Iso looks along `-(x - y + z)/√3` in WCS terms (from +X, −Y, +Z), with up = WCS Z projected onto the screen; Top looks along −Z with up = WCS Y. `bounds` is the union of stock, part and fixture corners, projected onto the screen axes, with a 6% margin and the aspect fitted to the picture. A degenerate WCS returns `None`, and the picture is left out with a sheet warning, never a crash.
   - `wcs_triad(wcs, bounds) -> [(from, to, axis); 3]`: arrows at the origin, 15% of the stock's largest side long, X red, Y green and Z blue (the colours every CAM uses). When the origin is outside the fitted box, the box grows to take it in.
   - `tool_profile(tool, holder) -> Vec<[f64; 2]>`: the half-outline (radius against height) of cutter, shank and holder, from the tip up. Flat, ball, bull nose, chamfer, drill point, taper and neck come from the tool's kind and sizes. A size that is missing or not finite is left out of the outline and named in a warning. The app revolves it into a mesh to draw it.
   - `picture_names(stem) -> {setup, top}` and `tool_picture_name(stem, number)`: `<stem> setup.png`, `<stem> top.png` and `<stem> T5.png`. The stem is the sheet's own (for example `<part>_OP50-1A`), so one OP folder can hold several programs' pictures and the names follow whatever program naming is in force. Every name passes `plain_file_name`.
   - Stock of every kind as the model gives it: box (with its tenon), cylinder, and tube with its bore. Framing takes the outside size (Vera 2).
   - Frames (Vera 4): `setup_view` returns `None` for a skewed frame and for a left-handed one, so a mirrored picture never reaches the floor.
   - Tool outlines (Vera 1): there are no half-right tool pictures. If a size the shape depends on is missing or not finite, the tool gets no picture and a warning names the size. Those sizes are diameter, flute length and stick-out, the corner radius on a bull nose, and the tip angle on a drill or chamfer tool. A kind the outline doesn't model gets no picture and a warning naming the kind; no shape is guessed. Only the holder may be left out on its own, with the cutter still drawn.
   - Tests: framing numbers worked by hand for a 100×50×25 box (iso and top); a WCS turned 90° about Z gives the same picture turned; a 3+2 plane; a skewed plane gives `None`; the triad stays inside the box; tool outlines for a flat 1/2" endmill, a ball, a 118° drill and a tapered tool; hostile sizes (NaN, negative, huge) never panic; names are plain.
2. **Drawing, inside `cam.post`**: its own PR into `cam` once #24 merges. The drawing lives in `crates/engine/src/cmd/manufacture_pictures.rs` (`draw_pictures(s, setup, folder, stem, cancel) -> Result<Pictures>`), and `post()` in `cmd/manufacture_output.rs` gets one call to it. That call comes after the program is written and before the sheet is serialised, so the sheet carries the names. A failed picture becomes a line in `PostResult.warnings`.
   - The scene is built from the session: the part bodies (solid, part colour), the stock as a mesh at opacity 0.25 with its edges as lines, the fixture parts placed by `cam-fixture` (solid, fixture colour), and the triad as `SceneLine`s. Colours come from theme tokens.
   - The triad is drawn on top of everything, with no depth test, so the zero shows even when it is inside the stock or the part (Vera 3).
   - The picture is drawn with `capture::png_transparent` at 1200×900 px for the setup views and 300×600 px for tools. These sizes print sharply at the sheet's size; they can be adjusted once a real sheet has been seen.
   - Drawing runs in `cam.post`'s background work, never on the window thread.
   - If no renderer is installed, or drawing fails, that picture field is null and the sheet carries a warning ("No setup picture: …"). The programs and the sheet are still written. A picture never blocks a post.
3. **ProShop side** (GeoOtto/proshop-project issue #8; built there only after SolidCraft's post makes real programs, as already agreed):
   - Keep the PNG as it is. Never convert it to JPEG, which would turn the transparent background black or white and the see-through stock solid.
   - The sheet shows the setup and top pictures side by side, with the work offset code beside them, and each tool's picture in its row.
   - The Fusion sheets have a 196 KB embed budget. A transparent PNG of this kind should come to about 40-80 KB. The issue asks whether that fits, or whether the pictures should be linked rather than embedded.

## 4. What George is asked

Nothing more for now. His picks are in: 3D and top view, a transparent background, see-through stock. The first real sheet goes to him to look at before the ProShop side is built.

## 5. How it is proved

- `cam-sheet` tests (step 1), plus clippy, fmt, `cargo xtask layers` and the wasm check.
- Step 2: a test draws the sample plate's setup with the CPU renderer and checks, without comparing against a stored picture:
  - a corner pixel has alpha 0;
  - a pixel inside the stock but off the part has alpha between 0.1 and 0.6;
  - a pixel on the part has alpha 1;
  - the triad's origin pixel is at the WCS origin's projected place, within 2 px, and is opaque even with the origin inside the stock (Vera 3);
  - the top view's X arrow points right.
- The measured PNG sizes of the sample plate's pictures go in step 2's PR and on ProShop issue #8 (Vera 6).
- Ground rules (Vera 5): Fusion's framing is described in words only. No Fusion sheet layouts, colours or pictures go into the repository or its tests.
- George's eye on the first real sheet, opened in ProShop on a test Work Order.

## 6. Not in this plan

- Per-operation toolpath pictures (George did not pick them).
- Pictures of the simulated stock part-way through.
- Dimensions or notes drawn on the pictures.
