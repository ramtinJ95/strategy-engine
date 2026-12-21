# Engine direction and decisions to revisit

This is the owner's design brief for the engine, world and tools. **It describes
the intended destination, not a list of working features.** The
[engine roadmap](roadmap.md) tracks build order, progress and the criteria
for starting game development. For current commands
see the [README](../README.md) and [verification guide](testing.md). The
[game design](design.md) explains what the player should experience. The
[concepts reference](concepts.md) suggests comparisons and measurements.

When revisiting a decision, keep the original target here. Record the observed
problem, alternatives, test scene, hardware or playtest evidence, and what
changed. Link the relevant PR. A limitation of a prototype is not a new design
decision.

The current input scope is mouse and keyboard. A handheld graphics
profile is a performance comparison, not a controller support target.

**Priority: the settlement with roofs on.** Spend engine and art time first
on terrain, building silhouettes, roads, visible traffic, supply bottlenecks
and defensive sightlines. At strategy zoom, can a player tell what changed,
which route is affected and where to intervene? A cutaway is useful for
debugging. Room detail is low priority unless it changes a decision at
settlement scale.

**Reference for the street trials:** Hearth & Levy connects
[street use](https://github.com/SamG-Coder/hearth-and-levy/blob/9ab0a4a/game/src/town/streets.cpp#L202-L231)
to [site choice](https://github.com/SamG-Coder/hearth-and-levy/blob/9ab0a4a/game/src/town/districts.cpp#L314-L325).
Its [gate checks](https://github.com/SamG-Coder/hearth-and-levy/blob/9ab0a4a/game/tests/test_landscape.cpp#L281-L292)
and [interrupted deliveries](https://github.com/SamG-Coder/hearth-and-levy/blob/9ab0a4a/game/tests/test_interruption.cpp)
give us cases to try with our own layered routes and site-specific stock.

## 1. Engine and performance envelope

Build a custom Rust 2024 engine using wgpu and WGSL, not a third-party game
engine. Use libraries for individual jobs, including egui and winit for the
tools. Target the full PC settings at **roughly 400 MiB or less of VRAM**,
without requiring ray-tracing hardware. Keep a reduced handheld / Steam Deck
profile for comparison. The target is not a measured result.

The art and memory goals belong together: share an atlas and finish definitions,
reuse part geometry, stream regions and measure peak residency. Avoid making a
unique mesh, material set or texture pack for every variation.

**Evidence needed:** agree on PC output resolution, render scale, scene size,
view distance, quality settings and worst-case camera path. Track persistent and
transient render targets, depth and shadow maps, multisampling, geometry,
textures including mip levels, simulation buffers, UI, staging and overlapping
chunk uploads. Report an estimate separately from observed hardware residency.
On a unified-memory Mac, process memory is not a dedicated VRAM counter.
Which allocations count toward the cap, and which reference devices must pass?

## 2. One plan, several views of the same building

A house, mill, tower, bridge, arcade or ruin starts as one data-driven
architectural plan. Describe wings, storeys, foundations, roofs, window shapes,
materials and style overrides in JSON. Do not rely on pre-baked building meshes
or swap an exterior shell for an unrelated interior.

Where interior geometry is needed, the same construction pass should emit
both faces of walls, floors, stairs, eaves,
chimneys, hearths, climbing ivy, hinged doors and shutters, attachment and
support links, collision bounds and per-storey cutaway ranges. Interior rooms
occupy their physical place in the world. The same parts supply picking,
collision, shadows, global illumination (GI) blockers and rain shelter.

Distinguish three actions that can look similar:

| Action | What changes | What must remain true |
| --- | --- | --- |
| Lift the roof in the editor or cut away a room | Visibility for this camera | The hidden roof still shelters the room, casts shadows, blocks indirect light and supports attached parts. Other cameras are unaffected. |
| Open a door or shutter | A hinge transforms the actual part | Collision and light openings follow the moving part. Sunlight and bounce light can now reach floorboards. Shelter follows the physical opening. |
| Destroy a roof or load-bearing pier | Physical occupancy and support change | Only dependent parts lose support. Collision, direct and indirect light, rain and saved damage reflect the loss. |

**Revisit with:** a two-storey mill in rain, two cameras and a shutter facing the
sun. Compare intact, cut away, open, broken and reloaded states. Which derived
data must update in the same tick, and which lighting updates can converge over
several frames without misleading the player?

## 3. Asset construction and the painted surface

Keep the angled, fully 3D strategy camera and the painterly miniature look.
Pixel detail is a **surface convention**, not a return to a sprite world.
Props, furniture, machinery, buildings and flora use real 3D geometry with the
same **16 pixels per metre** density, hand-painted atlas, lighting and shadow
pipeline. Avoid flat billboard props and unrelated imported sculpted meshes.
A static cupboard and an interactive one should look painted by the same hand.

**Design for recognition before variety.** Pair a silhouette with a second
cue visible from above or from the other side. Sails can turn edge-on;
a mill cap and grain yard should still distinguish the mill from a house.
Fit ovens, canopies and yard fences to the same plan and clearance rules
as the building. A crate showing real stock must follow the delivery,
not reappear whenever the scenery regenerates.

**Reuse trial:** keep the [working street](testing.md#read-a-working-street)
visually fixed. Compare instanced boxes, indexed geometry records and
[shared parts](https://github.com/SamG-Coder/hearth-and-levy/blob/9ab0a4a/engine/src/render/crowd.cpp#L83-L165)
such as window frames, door leaves and chimneys. One
mesh can serve many placements, each with its own transform and finish.
Separate moving parts from static uploads. Open one door, then reroll one
building: measure what gets uploaded and check picking, texture scale,
room visibility, shadows and shelter. Keep continuous dimensions unless
stepping them demonstrates a worthwhile saving.

- Describe custom props and reusable finish layers in JSON: wood grain, iron
  hoops, glazed tile, wet stone and cloth. Combine finishes rather than baking a
  separate texture variant for every object.
- At load time derive relief per atlas cell: normals, cavity and roughness
  variation. Generate palette-preserving mipmaps without colour leakage between
  neighbouring cells. Inspect at street and settlement zoom and during motion.
- Use real trunks, branches and pixel-art foliage clusters driven by the common
  wind field. Pruning keeps unaffected branches; felling leaves a stump.
  Separate the growth recipe, shared geometry and individual planting.
  Coarse detail, a new season or a region reload must not give a harvested
  tree a new identity or restart its regrowth clock.
- Build moving and breakable things from attached parts with support links.
  A wheel can detach without exploding the cart. A crate carries its fruit
  until spilled. A turning waterwheel reveals masonry through its spokes.
  Detached pieces collide, come to rest, sleep and wake if their support goes.
  Destroying a support propagates through actual dependencies, not proximity.

**Revisit with:** two cupboards, one animated; a cart with one wheel removed;
and a waterwheel beside a tree. What counts as a load-bearing connection?
How should the 16 px/m rule handle curved surfaces, thin trim, seams and tiny
moving parts? Which debris remains gameplay-relevant after a region unloads?

## 4. Shared physical causes

A single spatial wind field drives tree sway, individual grass blades, cloth
awnings, garments and capes, drifting smoke and displaced 3D waves on open
water. Materials may respond with different inertia; they must agree on the
gust. A slider changes the field, not a collection of unrelated animations.

One hydrology field supplies drainage, river currents, shoreline wetness,
curved parabolic waterfall rollovers and spillway erosion. Water movement,
wet materials and terrain changes must agree. Distinguish wind-driven wave
displacement from river transport.

**Revisit with:** reverse a gust at a riverside mill. Smoke, cloth, branches
and waves should respond coherently while the river continues downstream.
Change a spillway upstream and inspect flow and wetness across a chunk edge.
Which erosion happens at bake time and which changes persist during play?

## 5. World generation, maps and edit ownership

Bake in causal order. The order also determines which work an edit invalidates.

1. **Landform and hydrology.** Carve drainage channels, riverbeds, cliff caves
   and parabolic spillways. Support true vertical overlap: walk a ridge and
   explore the cavern beneath it at the same horizontal coordinates. A single
   height per horizontal location cannot describe all navigable surfaces.
2. **Authored places and routes.** Place landmarks, settlements, points of
   interest (POIs) and route anchors. A road hierarchy and wayfinding solver
   grade hillside lanes, cut retaining walls, bridge water and fit foundations
   to slopes without severing rivers or introducing seams between chunks.
3. **Ecology and wear.** Apply succession, tree growth, grass colonies, rock
   scatter, surface wear and litter using shared moisture, shade and clearance
   rules. Both trunks and crowns must respect structures across chunk borders.

Replay editor changes at the stage that owns the field. Pruning a tree must
not reroute a road. Moving a road can affect downstream clearance and plants.
Do not silently regenerate player-authored work as incidental decoration.

### Map authoring reference

The reference shows a JSON layout with simple houses on opposite banks, a
bridge, obstacles and paths. **Author the places and the intended connections,
not every road vertex.** Mark individual POIs as disconnected. Generate the
remaining road network, route around obstacles with smooth curves and remove
unneeded branches when connectivity changes. Moving an obstacle off the road
should allow the route to straighten. Use one route for drawing and travel.

Preserve the [hybrid placement decision](design.md#a-place-you-shape): players
can still place buildings and draw important roads freely. Keep pinned road
geometry distinct from generated connectors. If a placement would overwrite a
pinned road, explain the conflict. A disconnected POI is not a demand to delete
another settlement's road. An intentional opt-out and an unreachable site
should be distinguishable to the editor and agents.

**Revisit with:** a three-house river crossing. Toggle one POI, move a rock
onto a generated segment, close the bridge, then restore it. Compare the route,
walking time and failure explanation. Can an opt-out be passed nearby? Who
pays for grading and bridges? When should a detour preserve the existing road
rather than optimise the entire network?

### Street growth and wear

Compare the regular wards with a layout that groups homes along lanes,
puts workshops near their inputs and suggests a store where it shortens
trips for poorly served homes. Rank legal sites by actual routes, not
straight-line distance across water. Show the player the tradeoff and
leave manual placement available. Test a future wall on a copy of the
route graph: keep cart approaches clear through open gates, then close
them and look for gaps. An unbuilt wall blocks neither movement nor sight.

Give junctions a worn centre, quieter lanes grassy verges and cart tracks
paired ruts. Start with fixed examples; later compare them with wear from
actual distance travelled on each surface. Waiting, teleporting and camera
movement contribute nothing. Try a few visible grades and repaint only
affected ground. Check both sides of a region seam and the road below a
bridge. Wear must not create a shortcut, speed bonus or new junction.
Test whether it helps identify busy approaches before using it to suggest
new sites. A busy road can still be a bottleneck.

## 6. Time, determinism and presentation

Run gameplay at a deterministic **60 Hz fixed timestep**, independent of the
monitor. Make **120 Hz full-rig interpolation opt-in**. Interpolate characters,
NPCs, fauna, capes, weapons, lanterns and the camera coherently between ticks.
Attachments should not lag behind the hand or saddle that carries them.
Expose a live VSync toggle and an uncapped presentation option where supported.
Rendering more frames must not advance work, combat or physics faster.

**Revisit with:** replay the same orders at several display rates, with
interpolation on and off, and compare simulation state at matching ticks.
Look for jitter at attachments, teleport smearing and pause/resume jumps.
Define determinism across builds and hardware before making a portability
promise. How should the simulation handle prolonged frame stalls?

### Interrupting a delivery

Keep the resident ID when a carrier changes jobs. Keep stock by site and
good, even if the interface shows a town total. Record the tick, order,
resident, source and destination. Distinguish the owner from the person
carrying the goods. A player and an agent should be able to trace a
missing delivery to the same event.

| Reassignment | What the replay must show |
| --- | --- |
| Before pickup | Release the reservation once. Stock stays at the source. |
| In transit | Identify the holder or drop site. Credit a store only on hand-off. Record any loss explicitly. |
| After delivery | Leave the destination credit intact. Do not refund or repeat the transfer. |

Cancel related work once: release equipment and input reservations and
account for partial work. Reject an invalid group order before changing
anyone's work. Compare finishing the leg with handing the load to another
carrier. Which policy is worth the delay? Test with ordinary work orders
before introducing military service.

## 7. Region packages, streaming and saves

Compile large multi-biome worlds into halo-padded chunks in SQLite region
packages. A halo supplies neighbouring inputs for seamless borders.
Background workers generate, stage and evict chunks. Prioritise and pin chunks
needed by active actors, not just the camera. Use hysteresis so crossing the
same boundary repeatedly does not cause load/evict churn. Bound upload work;
no synchronous generation or database stalls on the frame thread.

Keep three kinds of data separate:

| Data | Owner and lifetime |
| --- | --- |
| Authored plan | Source JSON and deliberate authoring edits. Never mutated by play saves. |
| Baked region | Rebuildable terrain, connectivity, structures and ecology derived from the plan. |
| Play save | Transactional state keyed to persistent identities: door positions, broken parts, harvested pickups and timed plant regrowth. |

Commit related changes atomically. Leaving a zone, quitting and returning
must preserve the same world, including regrowth timers. A stale background
job must not resurrect a destroyed part or a harvested pickup.

**Restore trial:** compare periodic SQLite checkpoints plus a bounded
[command journal](https://github.com/SamG-Coder/hearth-and-levy/blob/9ab0a4a/game/src/rts/town_save.cpp)
with a fresh replay on the same build.
Record the plan revision, seed and tick. Restore into a separate world,
replay only commands after the checkpoint and compare state fingerprints
at named ticks before switching worlds. Include resident IDs, jobs, cargo,
site balances, damage and regrowth deadlines; exclude camera and render
caches. On mismatch, report the first divergent check and retain the
live session. Measure recovery time and journal size on a long run.

**Revisit with:** move the camera away from a working actor, oscillate across
a seam, interrupt a save and reload after a regrowth deadline. Compare the
authored plan before and after. What is the stable identity of a part after a
plan revision? How wide must a halo be for water, roads and mature crowns?

## 8. Live tools and F4 telemetry

The reference combines an elevated map view, a compact live tuning panel
and an optional performance graph. Keep world controls distinct from camera
settings, diagnostic overrides and persistent edits. Give agents typed inputs,
observable values and a way to replay the same comparison without stealing
desktop focus. See [agent verification](testing.md).

- **Asset inspector:** sliders with numeric values and units for footprint,
  wall height, storeys, roof shape and pitch, window spacing, part transforms
  and finish parameters where applicable. Preview connections before commit;
  show rejected values, support reset and make tuned plans exportable.
- **Scene and environment:** scene/location selection, free camera, clock,
  pause, dawn/noon/dusk/night presets, minutes per day, sun and moon, sky
  light, lantern intensity, mist, clouds, rain, wind, sound and ambient life
  (birds, insects and particles).
- **Graphics comparisons:** PC and Steam Deck profiles; HDR tone mapping,
  grading, warm halation and its resolution, material relief and GGX,
  anisotropic mip sampling, half-resolution GTAO, contact and soft shadows
  (PCSS), GI quality/grid, refraction, planar water and wet reflections
  (SSR), VSync and interpolation. These are comparison candidates, not a
  requirement to enable every effect. Only show working controls.
- **F4 profiler:** live frame-time history and 1% lows, CPU simulation,
  dynamic uploads, submission and UI, draw calls, streaming queue depth,
  approximate VRAM and individual GPU pass timings. Use timestamp queries
  when available and read completed frames asynchronously. Show unavailable
  counters explicitly. Never stall the frame for telemetry or present CPU
  submission time as GPU time.

**Revisit with:** toggle the profiler and compare the same camera trace with
and without it. Measure the observer cost. Which settings improve the player's
ability to read a street or a breach enough to justify their memory and time?

## 9. Gameplay scripting

Once game development starts, change and test mechanics during play
without recompiling the engine. Keep mechanisms in Rust and all gameplay
rules in strict Luau controllers, with the same typed, versioned API for
agents and the viewer.

[Prove hot reload on a delivery](roadmap.md#a5-live-valley-savereload--luau-scripting) first.
Run decisions, not movement steps, in a deterministic sandbox with
per-tick instruction limits and a heap memory cap. Check replacements
against the API types at load and keep the running controller on failure.
Switch at a tick boundary, journal the exact script version and save the
state needed to replay and restore the change.

**Revisit with:** after the first scripted delivery, compare tick time,
heap use and allocations with the compiled controller. Which rules gained
enough iteration speed to justify the scripting cost?
