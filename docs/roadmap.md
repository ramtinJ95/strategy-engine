# Engine roadmap

**Current: Phase 2 — procedural asset construction.** Every ward now
uses the building kit. Trees share geometry; distant detail remains open
for trees and buildings. Next, measure building reuse and distant detail
against [separate copies](testing.md#separate-building-copies).
Can you recognise a mill and follow its road without labels?

**Game development: not ready.** Crowd trials and a two-level crossing
work on resident maps, not the streamed landscape. We start building the
game when the systems pass [one riverside settlement test](#when-the-engine-is-ready).

This page owns priorities, dependencies and completion decisions. The
[engine brief](engine-direction.md) owns technical and artistic targets;
the [verification guide](testing.md) owns commands and measurements.
The [game design](design.md) explains why these capabilities matter.

| Order | Milestone | Status | What it unlocks |
| --- | --- | --- | --- |
| 1 | [World architecture and streaming](#1-world-architecture-and-streaming) | Passed (camera travel) | A large map with a bounded working set |
| 2 | [Procedural asset construction](#2-procedural-asset-construction) | In progress | Reusable parts, footprints and entrances for world generation |
| 3 | [Terrain, water and navigation](#3-terrain-water-and-navigation) | Foundations only (resident crossing) | A connected riverside settlement |
| 4 | [Rendering and environment](#4-rendering-and-environment) | Foundations only | Readable streets in motion, weather and darkness |
| 5 | [Physics, animation and population](#5-physics-animation-and-population) | Foundations only | A living settlement independent of the camera |
| 6 | [Persistence, tooling and performance](#6-persistence-tooling-and-performance) | Foundations only | A reproducible test of the whole engine |

**Foundations only** means individual capabilities work in isolation.
**In progress** marks the current integration work. **Passed** requires
evidence for the stated exit checks. Add stable identities, save coverage,
agent controls and performance measurements with each system.

## 1. World architecture and streaming

**Exit checks (passed):** travel more than 3 km on the
[long crossing](testing.md#cross-three-kilometres) with at most 25 resident
regions and less than 4 MiB of resident static geometry. Return Home and
match the original scene pixel for pixel.

**Evidence:** the release replay travelled 3,168 m across a 3,072 m square
and peaked at 25 of 4,096 regions and 2,392,620 bytes of region data
with [shared trees](testing.md#compare-tree-detail). Run this release-only
test explicitly when changing streaming. CI checks the smaller survey,
not the long crossing.

[Region storage](https://github.com/ramtinJ95/strategy-engine/pull/41),
[the survey viewer](https://github.com/ramtinJ95/strategy-engine/pull/42)
and [large bakes](https://github.com/ramtinJ95/strategy-engine/pull/43)
also cover shared terrain edges, distant saves and camera jumps. Keep the
[small-map comparison](testing.md#survey-a-streaming-map-in-the-viewer)
as a reference for missing geometry and shadows.

**Boundary:** the survey is read-only. Jumps can hold the last complete
image. Door and prop overrides are not a running-world save. Phase 3 must
connect routes across regions, Phase 5 must keep actors working off camera,
and Phase 6 must restore them after a restart.

## 2. Procedural asset construction

**Today:** on [one street](testing.md#reroll-one-street) and in the
[112-building town](testing.md#walk-the-kit-town), houses, stores and mills
share wall bays, doors, roof sections and finishes from a
[JSON kit](../assets/buildings.json). Reroll a building and reload its
plan without moving the entrance or changing the roads or paths. The
same parts supply picking, collision, shadows and shelter. Both share the
[painted atlas at 16 pixels per metre](testing.md#inspect-painted-surfaces).
The kit pairs pigments
with named surfaces. Generated strokes stand in for hand-painted art.

**Steps, in order:**

1. **Street verified.** [Drag the wall slider](testing.md#reroll-one-street)
   and issue the same command. Both plans reload with the same paths.
   The [kit tests](../src/kit/tests.rs) check rejected edits during travel,
   independent landmarks and roll lists, roof coverage and a loaded
   0.8 m passage through the paired doors, including turns at the setback.
   The [assembled geometry tests](../src/geometry/assembly.rs) sample
   17 layouts at eight door angles by default. CI runs all 4,968 layouts,
   4,096 translated assemblies, 49,152 translated opening-limit cases and
   21,614,112 rain probes in release mode, including first contact at
   the glass joints. The [roof checks](../src/geometry/assembly/envelope.rs)
   clip the wall and trim against the tile slopes and verify the corners
   and gable seams on 1,280 flat and raised assemblies.
   On the [planted street](../scenes/street-verge.jsonl), the
   [forest tests](../src/generate/forest.rs) check crown clearance and
   7 m sight lines at all seven entrances after rerolls.
2. **Town fitted; reuse next.** The [forest walk](testing.md#walk-the-kit-town)
   checks 11,200 buildings and 22,400 arrivals over 100 seeds. The
   [ward tests](../src/geometry/assembly/town.rs) repeat the joint, seal,
   crown, sight line and roof checks on the new planting. The
   [two-pass forest refit is retired](testing.md#one-pass-forest-planting).
   On seed 17, building assemblies fell from 224 to 112 and plot-pair
   checks from 255,648 to 208,148. Median generation fell from 2.052 to
   1.589 ms (218.9 to 176.8 ms for 100 seeds, provisional on a busy Mac).
   Regeneration moves ten trees on seed 17; saved maps keep their planting.
   Reuse geometry and materials across instances and simplify distant
   detail at the [same surface scale](engine-direction.md#3-asset-construction-and-the-painted-surface).
   - For trees, choose a coarser template per species and page by projected
     crown size. Use the same instance record. Show fewer triangles in
     both camera and shadow passes without a visible change at page seams.
   - Retire the temporary `Street` opt-in and the `fitted` branches in
     `house.rs` and `landmark.rs` once other recipes and saved plans no
     longer need the single-door geometry. This awaits an owner decision
     on saved-plan compatibility. Compare village roof colours and the
     [loaded mill approach](testing.md#haul-crates-through-a-tight-entrance).
   - Choose height steps alongside instancing. At 1 cm intervals the
     house rolls alone allow 26,136 wall/rise pairs per footprint.
     Measure the moving quads separately: they need ordered face corners
     for local texture coordinates, even when closed.

At the [forest edge](testing.md#walk-under-a-roadside-tree), crowns overlap
one another and hang over paths. Trunks leave the routes clear. The region
baker uses the same bounds across seams. Resident and streamed trees use
[two shared shapes](testing.md#compare-tree-detail). The 240-tree stand
uses **63,232 bytes instead of 958,176** including fixed costs. Varying
and resetting one tree each upload one bounded page (1,664 bytes here).

**Reuse verified; distant tree detail still owed.** At 960 × 600 the
smallest generated oak (2.25 m, or 3.25 m with a high crown) reaches
the 0.3 pixel limb cutoff at 712.8 m or 1,029.5 m, beyond the 512 m
camera limit. Keep fir undersides so grouping cannot change rim pixels.
Detail saves **zero triangles in either pass** at all nine fixed stops.

**Next check:** repeat those stops with coarser trees. For buildings,
ask a player to find a mill and trace its approach on
the unlabelled forest town. Can they also distinguish stores by the
slate cupola and matching roof at regional zoom, or do stores need
their own colour? At the [three fixed stops](testing.md#separate-building-copies),
compare uploads, draws and submitted triangles after reuse. Keep roads
and trees fixed and repeat the joint and clearance checks.

**Exit checks:**

- Repeat a seed on the same build and compare plans. Apply the same edit by
  slider and command. Both must save and reload the same edited plan, leave
  unrelated plots and pinned roads alone and reject invalid values without
  changing the plan.
- Walk to every connected entrance, including at the forest edge. Compare
  [cutaway and physical edits](testing.md#compare-a-cutaway-with-a-physical-edit).
- At fixed camera stops, show that reuse lowers geometry bytes versus
  separate copies and distant detail reduces submitted triangles versus
  full detail. Record draws and uploads. In unlabelled town captures,
  have a person identify the mill and trace its approach with roofs on.

## 3. Terrain, water and navigation

**Today:** [seeded slopes](testing.md#inspect-a-generated-pass),
[a terrace with stairs](testing.md#cross-a-terrace) and
[automatic road connections](testing.md#author-a-map) work on resident
maps. [Named spans](../scenes/spans.jsonl) can stand on flat ground
beside relief or a terrace. In the [ridge trial](testing.md#cross-above-a-tunnel)
two walkers cross at the same horizontal point on tick 360, 5 m apart
vertically. Neither switches levels or waits. A delivery from the ground
to the upper road arrives via stairs; removing them disconnects the route.
These are [tested authored ridge crossings](../tests/terrain.rs), not generated
caves or streamed navigation.

**Next check:** carry a road over water between sloping banks. Then generate a
cave beneath a walkable ridge and repeat the two-walker trial on real overlapping
terrain. Take a crossing across a region boundary. Evict and reload it without
losing a connection or adding a junction.

**Before bridges:** extend the same navigation system. Keep surface IDs,
level-aware segment intersections in `Network`, the level history shared
by motion and forecasts, and traffic's physical reservations. The current
code still assumes a ridge in these places:

- `Span` needs flat ground at y = 0. Its `links()` derives a north–south
  ground passage and an east–west upper road, with an optional south flight.
  `surface_at` recognises overlap only inside that span's `opening()`;
  `supports_leg` assumes each non-ground surface is a flat, axis-aligned
  `Span::bounds` rectangle. Bridges need other orientations and supports
  on sloping banks.
- Roads store only coordinates. `Network::build` infers road and link
  endpoint levels with `surface_at(p, None)`; `Snapshot::between` does the
  same at path connections. `Network::shortest` returns bare points that
  `Motion::start_on` resolves again. Store surface IDs on roads and carry
  them through the returned route so points in an overlap are unambiguous.
- `Levels::profile` changes surfaces only at a flight's landing pair.
  `Levels::at` keeps the foot of the ascending riser on ground. A bank
  approach at deck grade needs a different link, not an artificial stair.
- `routes::connect`, `routes::generate` and `check_plot` use 2D walls and
  setbacks. `World::assemble` and `entry_line` take the topmost support
  at the site centre and door respectively. `trace` infers a hit site's
  level at its centre. Sites need explicit support and clearance per surface.
- `Mesh::ribbons` draws each road or path at its first point's elevation
  plus a paint offset. Graded approaches need a height profile.
  `inspect` exposes the fixed pair and stairs as `crossings.<id>`; the
  viewer labels every span cutaway **Reveal tunnel: {id}**.

**Build:** use Phase 1 boundaries and Phase 2 footprints. Generate drainage,
riverbeds, cliffs and overlapping walkable surfaces first. Fit foundations,
graded roads and bridges to them. Connect routes across regions, then place
vegetation. Preserve authored buildings and major roads when regenerating
secondary paths.

**Exit checks:** route two walkers through the same horizontal position,
one on a ridge and one in the cave below. Neither may jump between levels.
Put a crossing on a region boundary.
Follow a walker on the visible deck and sample flow beneath it. Check
that trunks and crowns on either bank respect paths across the seam.
Close the bridge: return a usable detour or an explicit obstruction. Reopen
it and restore access. Change an upstream spillway and verify flow and
wetness agree on both sides of the seam. Moving a tree must not carve a
new river or overwrite a pinned road.

## 4. Rendering and environment

**Today:** the angled 3D camera, direct shadows, cutaways and
[rain-cover probes](testing.md#test-passage-and-rain-cover) work. A cover
query does not simulate weather.

**Build:** light the painted Phase 2 assets in the Phase 3 landscape.
Add day and night lighting, wind, rain, water motion and environmental
sound. Drive related effects from shared fields rather than independent
animations.

**Exit checks:** replay the same moving shot at noon, dusk and night,
dry and in rain. Inspect roof edges, shadow leaks and foliage shimmer.
Reverse a gust: smoke, cloth, branches and waves should respond while
the river still runs downstream. A camera cutaway must keep shelter;
a roofless test plan must let rain in. Listen for the change in rain
sound under cover and check that river sound follows the river as the
camera moves. With audio and selection outlines off, have a person
locate the gate, queue and river crossing at night.

## 5. Physics, animation and population

**Today:** [8,192 walkers](testing.md#measure-thousands-of-walkers) can be
on the road at once in a stress test. We can
[test cargo clearance](testing.md#haul-crates-through-a-tight-entrance)
but cannot keep a population working across streamed regions.

**Build:** couple Phase 3 routes and Phase 2 parts to actor-driven region
loading. Keep the 60 Hz simulation independent of presentation. Add
terrain-aware animation, moving attachments, physical support and damage.
Use the Phase 4 lighting and weather to inspect movement at strategy zoom.

**Exit checks:** dispatch thousands of inhabitants. Leave a working group
behind, cross the map and return. Compare their identities, progress and
cargo at matching ticks against a run that kept them in view. Repeat with
one and multiple workers and different display rates on the same build.
Check footfalls and attachments on stairs. Remove a support: only dependent
parts should fall, and affected routes must update or report a blockage.

## 6. Persistence, tooling and performance

**Today:** [SQLite overrides](testing.md#stream-a-mountain-pass-and-revisit-a-save),
[offscreen controls](testing.md#drive-the-viewer-without-a-window),
[frame counters](testing.md#read-frame-and-renderer-counters) and
[CI work limits](testing.md#what-we-verify-now) provide partial coverage.

**Build:** integrate the preceding phases into one versioned scenario.
Keep authored plans, rebuildable regions and play saves separate. Expose
save, reload, diagnostics and comparisons to agents and the desktop viewer.

**Exit checks:**

- Save during a delivery with a changed door, harvested tree and damaged
  structure. Evict, quit, reopen and compare with uninterrupted play,
  including regrowth deadlines. Interrupt a save: recover the previous
  or new transaction, never a mixture. Verify the source plan is unchanged
  and parallel sessions using separate saves cannot interfere.
- Compare the viewer and agent reports for the same save and camera stops.
  Check revision, active work and resident regions. Measure profiler
  overhead on the same trace. Never wait for GPU results on the frame
  thread to update the profiler; label unavailable counters explicitly.
- Pan back and forth across one seam. After warmup, regions inside the
  retention window must not repeatedly unload and reload. During cold
  jumps, verify that database reads and generation stay off the frame
  thread and uploads and frame times stay within the agreed limits.

**Open performance decisions:** before judging the demo, agree on reference
devices, resolution, quality, view distance, workload, upload, frame-time and hitch
limits, and what counts toward the [roughly 400 MiB PC VRAM target](engine-direction.md#1-engine-and-performance-envelope).
Record cold and warm runs, p50/p99 frame times, CPU and GPU timings, peak
memory and streaming stalls. Separate estimates from hardware measurements.
Process memory, static geometry counts and software-renderer CI cannot
establish a VRAM pass. Missing target measurements leave this gate open.

## When the engine is ready

Run **one saved, seeded riverside settlement** through the following sequence.
Separate passing benchmarks are not a substitute.

1. Approach through dense forest from several kilometres away. Reveal
   mountains, cliffs, a river, bridges and hundreds of varied buildings.
2. Follow thousands of animated inhabitants using roads, stairs and bridges.
   Move a building and close a crossing. Inspect the new routes or failures.
3. Follow a delivery into night and rain. Travel away while work continues,
   return, save, restart and verify the same world and ongoing work.
4. Replay the sequence unattended in isolated sessions. Compare state at
   named ticks and capture the same camera stops. Run the performance pass
   alone on the agreed hardware. Review the moving scene and controls with
   a person, not just the counters.

**Pass only when** all six phases meet their exit checks, the integrated
replay and passing hardware results are linked here, and human review
confirms the settlement is readable and responsive. Record the decision
before starting the game.

Combat, horde behaviour, campaign progression and economy balancing are
outside this gate. Existing logistics examples are engine test cases.

## Keeping this page current

In every PR that changes a milestone, keep the opening summary, status
table and affected phase in sync. State what now works, what remains and
the next test. Link the replay, measurement or review behind a pass. If a
check regresses, reopen it. Keep detailed commands in
[testing.md](testing.md) and changes to design targets in
[engine-direction.md](engine-direction.md).
