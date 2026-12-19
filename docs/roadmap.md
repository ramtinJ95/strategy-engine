# Engine roadmap

**Current: Phase 2 — procedural asset construction.** The camera can cross a
streamed landscape. The next question is whether you can recognise the mill
and follow its road through a varied town with the roofs on.

**Game development: not ready.** The editable town supports crowd trials,
but the streamed landscape does not. We start building the game when the
systems pass [one riverside settlement test](#when-the-engine-is-ready).

This page owns priorities, dependencies and completion decisions. The
[engine brief](engine-direction.md) owns technical and artistic targets;
the [verification guide](testing.md) owns commands and measurements.
The [game design](design.md) explains why these capabilities matter.

| Order | Milestone | Status | What it unlocks |
| --- | --- | --- | --- |
| 1 | [World architecture and streaming](#1-world-architecture-and-streaming) | Passed for camera travel | A large map with a bounded working set |
| 2 | [Procedural asset construction](#2-procedural-asset-construction) | In progress | Reusable parts, footprints and entrances for world generation |
| 3 | [Terrain, water and navigation](#3-terrain-water-and-navigation) | Foundations only | A connected riverside settlement |
| 4 | [Rendering and environment](#4-rendering-and-environment) | Foundations only | Readable streets in motion, weather and darkness |
| 5 | [Physics, animation and population](#5-physics-animation-and-population) | Isolated trials | A living settlement independent of the camera |
| 6 | [Persistence, tooling and performance](#6-persistence-tooling-and-performance) | Foundations only | A reproducible test of the whole engine |

The order is for integration, not a reason to postpone testing. Add stable
identities, save coverage, agent controls and performance measurements with
each system. A phase passes only when its exit checks have evidence. Existing
experiments in later phases do not mean those phases have passed.

## 1. World architecture and streaming

**Passed:** travel more than 3 km without loading the whole world. In the
[long crossing](testing.md#cross-three-kilometres), the camera travelled
3,168 m across a 3,072 m square. At most 25 of 4,096 regions were resident.
The release test checks that static geometry stays below 4 MiB on this
trace and that returning Home reproduces the initial scene exactly.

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

**Today:** the [editable village](testing.md#generate-an-editable-village)
and [112-building town](testing.md#compare-local-and-shared-mills) use
seeded houses, landmark roof details, trees and rocks. The same building
parts already support picking, collision, shadows and shelter.

**Build next, in order:**

1. Start with one street. Extend the existing house generator to fit a
   house and mill from shared wall bays, doors, roof sections and finishes
   defined in JSON. Vary the silhouette without moving the parcel, entrance
   or player-drawn road.
2. Expose the kit through editor sliders and equivalent agent commands.
   Save and reload a variation, then extend the kit to the town. Reuse
   geometry and materials across instances and simplify distant detail.
3. Populate the outskirts with dense forest and roadside detail. Reserve
   room for trunks, crowns, entrances and travel across region edges.

**Exit checks:** the same seed on the same build must produce the same plan.
Change one building and verify unrelated plots and pinned roads are unchanged.
Walk to every connected entrance, compare
[cutaway and physical edits](testing.md#compare-a-cutaway-with-a-physical-edit)
and check for blocked lanes at forest borders. Record draw calls, geometry
bytes and uploads at street and town zoom. In unlabelled captures, have a
person identify the mill and trace its approach without lifting roofs.

## 3. Terrain, water and navigation

**Today:** [seeded slopes](testing.md#inspect-a-generated-pass),
[a terrace with stairs](testing.md#cross-a-terrace) and
[automatic road connections](testing.md#author-a-map) work in separate
layouts. One height per location cannot represent a bridge above a river.

**Build:** use Phase 1 boundaries and Phase 2 footprints. Generate drainage,
riverbeds, cliffs and overlapping walkable surfaces first. Fit foundations,
graded roads and bridges to them. Place vegetation last. Preserve authored
buildings and major roads when regenerating secondary paths.

**Exit checks:** walk a ridge and a cave beneath it without switching floors
at the same horizontal position. Put a crossing on a region boundary.
Follow a walker on the visible deck and sample flow beneath it.
Close the bridge: return a usable detour or an explicit obstruction. Reopen
it and restore access. Change an upstream spillway and verify flow and
wetness agree on both sides of the seam. Moving a tree must not carve a
new river or overwrite a pinned road.

## 4. Rendering and environment

**Today:** the angled 3D camera, direct shadows, cutaways and
[rain-cover probes](testing.md#test-passage-and-rain-cover) work. A cover
query does not simulate weather.

**Build:** apply the [painted surface convention](engine-direction.md#3-asset-construction-and-the-painted-surface)
to Phase 2 assets in the Phase 3 landscape. Add day and night lighting,
wind, rain, water motion and environmental sound. Drive related effects
from shared fields rather than independent animations.

**Exit checks:** replay the same moving shot at noon, dusk and night,
dry and in rain. Inspect roof edges, shadow leaks and foliage shimmer.
Reverse a gust: smoke, cloth, branches and waves should respond while
the river still runs downstream. Check shelter with a hidden roof and a
physically missing one. Have a person locate the gate, queue and river
crossing at night without selection outlines or audio cues.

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

**Exit checks:** save during a delivery with a changed door, harvested
tree and damaged structure. Evict, quit, reopen and compare the resumed
run with uninterrupted play, including regrowth deadlines. Interrupt a save:
recover the previous or new transaction, never a mixture. Verify the source
plan is unchanged and parallel sessions using separate saves cannot interfere.

**Open performance decisions:** before judging the demo, agree on reference
devices, resolution, quality, view distance, workload, frame-time and hitch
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

**Pass only when** all six phases meet their exit checks, the integrated replay and
hardware results are linked here, and human review confirms the settlement
is readable and responsive. Record the decision before starting the game.
Combat, horde behaviour, campaign progression and economy balancing are
outside this gate. Existing logistics examples are engine test cases.

## Keeping this page current

In every PR that changes a milestone, update the affected section and the
status table together. State what now works, what remains and the next
test. Link the replay, measurement or review that supports a pass. If a
check regresses, reopen it. Keep detailed commands in
[testing.md](testing.md) and changes to design targets in
[engine-direction.md](engine-direction.md).
