# Engine roadmap

**Current focus: Milestone A — Playable Riverside Valley.**
We start building [*A siege on the river*](design.md) when we can **shape, play and reopen one streamed valley** in the default viewer. The valley must read as a painted miniature and be reshaped in place, with light, water, weather and live controls to match. It must also carry real deliveries through gate closures, breaches, worker reassignment and live Luau rule changes.

**First playable view:** With roofs on, follow the road from a busy mill yard across a stone arch, up the terraces to a defended gate. Zoom in to see the wheel turn and a carrier take the steps. Pull back, move a building and watch the lane reconnect. The edited street is the one the carrier walks.

| Milestone | Status | Goal |
| --- | --- | --- |
| **A1. Visual quality & asset pipeline** | **2 of 7 done** | Painted 3D architecture, market yards, seasonal foliage and moving water, readable from the whole gorge to one doorstep |
| **A2. Streamed river valley, bridge & placement controls** | **5 of 8 done** | Play and edit a terraced river town with walkable crossings, generated lanes, field overlays and vegetation tools |
| **A3. Integrated day/night, weather & audio** | **2 of 4 done** | Tune the clock, light, atmosphere and ambient life live; follow a lamplit route through rain by sight and sound |
| **A4. Living settlement, breaches & reassignment** | **2 of 3 done** | Reassign working carriers (precursor to mustering the levy) and support breachable/collapsible structures |
| **A5. Live valley save/reload & Luau scripting** | **1 of 4 done** | Save/reload a live valley session and run hot-reloaded delivery dispatch in strict Luau |
| **B. Scale, caves & shipping hardening** | **Deferred** | Generated caves, 16k-inhabitant scale gates, crash-safe regrowth/migration saves, hardware VRAM certification |

**Build order:**
1. **Extend streamed play** (first A2 item). Start from #234’s cross-seam delivery, bringing resident editing and production into the streamed viewer rather than building another stand-alone trial.
2. **Build the A1 mill frontage in parallel** in one sequence of renderer and art PRs. Start with a roof, working yard, wheel, bank and water at settlement zoom. Judge them together before expanding the kit.
3. **Connect that frontage to the upper gate** with A2 roads, steps and a bridge. Extend the editor, A3, A4 and A5 on that same streamed delivery route.

---

## Milestone A — Playable Riverside Valley (Gate to start game dev)

*Target: stone bridges and stairs connect a terraced market town around a waterfall and watermill.* Aim for that clarity, detail and control in our own landscape.

### A1. Visual quality & asset pipeline

**To build — pipeline** (engine work; verify by loading assets and inspecting captures):
- [ ] **Painted, modular 3D kit:** Generate painted atlases and material maps at [16 px/m](engine-direction.md#3-asset-construction-and-the-painted-surface). Fit shared, instanced parts to seeded plans: stone bases, timber bays, plaster, arched windows, chimneys and tiled roofs over rectangular, round and joined wings. Use the same parts for picking, shadows, shelter and support.
  - *Partly.* Default valley: nine houses and three workshops use the kit, with a round back wing under a cone on the store and a joined wing on the watermill; houses and stores can roll either plan. Missing: painted atlases (each finish is one repeating 64 × 64 generated tile).
- [ ] **Light and material depth:** Preserve clay, slate and pale masonry through sun, shade and mist. Combine linear HDR lighting, authored exposure, warm glow, indirect light and grounded shadows with reusable finish layers. Keep painted surfaces stable in motion.
  - *Partly.* Default valley: soft sun shadows, bounce light, exposure that follows the light, haze and mist, and sky light dimmed under roofs and crowns, warm light from lamps and hearths; clay, slate and limewash keep their hue through sun, shade and mist; 8x MSAA (where the GPU has it; F4 shows the count) cuts edge crawl in motion by about a third. Missing: an HDR colour target, highlights, and high-contrast edges that hold still in motion: they still step, only less.
- [ ] **Live graphics controls:** Compare individual effects on the same street without reloading. Extend F4 to show their cost. VSync and optional 120 Hz interpolation must leave 60 Hz simulation, orders and cargo unchanged.
  - *Partly.* Default valley: F8 switches seven effects live without changing the simulation, and F4 shows GPU time per scene pass. Missing: cost per effect, a VSync toggle and 120 Hz interpolation.

**To build — look and motion:**
- [x] **Working street and defences:** Distinguish homes, watermill, bakery and store from four sides by silhouette and yard (wheel and grain landing, oven stacks, loading canopy). Frame the approach with palisades, stone walls, a closable gate and crenellated watchtowers. Done (#340): in the default valley the store (slate roof, lantern, loading canopy), watermill (wheel in a stone race, grain landing), bakery (twin oven stacks) and tiled homes read from four sides. Two crenellated stone towers flank the gate, and a timber palisade with its own watchtower runs inland beside the curtain and on down the slope past the graded ground. `tests/traces/live-defences.jsonl` closes and reopens the gate. In `tests/traces/live-slope-walls.jsonl` a player lays a stone wall that steps down a slope and gates the cart ramp and the bridge road. Of the 24 settlements generated from seeds 60–109, 18 get a palisade and all 24 the second tower; the other 6 have no line beside the houses where one can stand.
- [ ] **Inhabited ground:** Fit striped stalls, a fountain or well, signs, barrels, produce crates, woodpiles and flowers around clear doors and worn paths. Blend grassy verges into rock, leaf litter and layered broadleaf and conifer crowns. Show sapling, mature, bare and stump forms.
  - *Partly.* Default valley: barrels, crates, woodpiles, stalls, trade signs and flower tubs around clear doors. Missing: a well or fountain (wells are placed at street junctions, and the default valley has none), verges, rock, leaf litter, layered crowns, and sapling, bare and stump forms.
- [ ] **Water in motion:** Show the bed through refracting shallows, deep blue-green pools and rippled reflections under the arch. Carry current over a curved lip to white impact foam. Feed a turning timber wheel through a raised millrace; its motion must agree with the water supply.
  - *Partly.* Default valley: current streaks follow the channel, shallow water shows the textured bed and a stone-lined race drives the waterwheel. Missing: refraction, reflections, falls, foam and a raised millrace.
- [x] **Readable villagers & carts:** Replace solid-box walkers with readable stylized 3D villager/carrier silhouettes carrying visible loads (grain, flour, bread, timber, weapons). Done (#258, #259, #267, #270, #276): both viewers draw every carrier from the stylized villager kit, and each of the five goods is a load recipe in `assets/villagers.json` drawn on a carrier's back and in a cart bed. `street_loads_follow_pickup_and_handoff` counts each good's load in the render frame on its scene and follows the weapons bundle in `scenes/armoury.jsonl` from the forge door to a cart bed and delivery at the store.

**Art source (decided):** generate the art in code. Build part geometry, atlases and material maps from seeded recipes in the engine, not from an asset pack or authored model files. Every recipe keeps the same painted scale across the kit.

**Exit check:** View the whole valley, then the mill frontage, in motion. With roofs on and labels off, identify the buildings, defences and carrier, trace the road uphill, then zoom to the wheel and back without losing the route.

---

### A2. Streamed river valley, bridge & placement controls

**To build:**
- [x] **Streaming active in the playable valley:** Keep region streaming and actor-driven chunk pinning active from the start in the default viewer so camera pans and off-camera work operate seamlessly across region seams without reloading or losing connections. Done (#256, #269): in `tests/traces/live-away.jsonl`, the default viewer's camera stays on the western ridge while unpinned regions around the pass are evicted. The working bakery alone stays pinned with all six carriers idle, a bread carrier changes region off camera, the clock never pauses for streaming, and the plot1 store reaches four loaves before the camera returns.
- [ ] **Watershed to gorge:** Replace grid-aligned channels and flat impoundments with winding tributaries, wooded slopes, exposed cliffs, falls and pools. Preserve a calm reach (≤ 0.15 m/m grade) for the crossing and mill, separate from the drops. Use the same hydrology for the millrace, visible flow and water queries.
  - *Partly.* Default valley: a winding river, forest stands and a graded street at a calm mill bank; the race and crossing use the same solved water. Missing: cliffs, falls, pools and a gorge.
- [x] **Walkable crossings and terraces:** Fit a timber span and a masonry arch to sloping banks. Connect paved landings, retaining walls, graded cart approaches and pedestrian stairs to the upper gate. Deliver across a deck spanning a region seam while querying flow beneath it. Done (#348, #353): in the default valley a retaining wall holds the step below the upper gate, with a graded cart ramp around a flight of stairs between paved landings. A stone bridge on a low arch, chosen because its arches fit the river and the banks, carries flour over the river and over a region seam. In `tests/traces/live-crossings.jsonl` a player draws a second road with a timber bridge over the same seam; bread comes back over it, and undo waits until its carrier is off. The water under it answers the same flow query as before it stood. Of the 24 settlements generated from seeds 60–109, 5 get a terrace and 6 a stone arch; falls that leave no room for a ramp beside the stairs get no terrace.
- [x] **Placement preview & route feedback:** Preview a future building, wall, gate, or store in the viewer before committing, showing doorway connections, loaded access, and any route obstruction; cancelling leaves the live map unchanged. Done (#347): in the default valley, Place, Move and Refit preview the building, clearance, steps and loaded path, and Draw road, Wall and Gate preview each click. Blocked ghosts are hatched, with the reason at the cursor. `tests/traces/live-wall-tools.jsonl` previews a wall that would cut the street, cancels a line with the map unchanged, builds the wall with a gate on the road and fits a gate to the palisade.
- [x] **Live layout:** Place, move, rotate, resize, change a site's role or leave a vacant plot. Toggle road connection separately, adjust widths, draw or pin major roads and refit only affected connectors. Report route status and close/reopen a bridge or gate during play. Done (#352, #360): in the default valley, place, move, refit, vacate and undo during a delivery; change a role, take up or lay a door path, and draw, repave, pin or bend roads, each previewed except pinning. Buildings turn to any angle and line up with the street; in `tests/traces/live-turned.jsonl` a bakery turned to a slanted lane still receives flour and sends out bread. Gates, roads and bridges close and reopen; a closure that would strand flour is refused.

**To build — valley editor:** Extend the existing viewer’s camera, site inspector and map export. Every control uses the same typed command and observable result in the UI and `--drive`.
- [x] **Scene and location controls:** Switch between kit comparisons, named valley views and free camera. Pan, orbit and zoom around the pointer with a collapsible inspector. Return to the live valley without restarting it. Done (#350, #356, #362): in the default valley, zoom at the pointer from a doorway to the whole valley, go to any place by its pin, its name on the Map panel or an edge arrow, and hide the interface with H. F9 opens the Scenes menu: the Terrace, and every building, wall and crossing kit side by side, read from the kit files, named, with its stated limits on a card. In `tests/traces/live-scenes.jsonl` a player compares building kits at noon and dusk, then walls and crossings, and returns to the valley at the tick they left, where the delivery carries on.
- [ ] **Seeded world editing:** Preview seed, relief, rainfall and landscape age; place vistas, old roads and former settlements. Inspect heatmaps and paint local inputs. Apply edits in order: land and drainage → sites and routes → ecology and wear. Undo, reset and export the plan separately from the play save.
  - *Partly.* Default valley: Next previews a seed with separate bank and inland parcels, falls back to a dry pass or explains why the river failed. Commit, undo and reset land edits; inspect heatmaps and paint rain. Missing: plan export from the streamed valley, vistas, old roads and former settlements.
- [ ] **Seasonal planting and patches:** Preview four seasons, plant or prune individual trees and change their condition. Draw and restyle vegetation areas with visible boundaries, density and soft edges. Preserve road clearance, authored choices and tree identity across edits and streaming.
  - *Not started.*

**Exit check:** Edit the mill bank, inspect flow, draw a hedge and move a store. Reopen the exported plan and walk the regenerated lane. Close the crossing mid-delivery, observe a detour or explicit blockage across the seam, then reopen it to restore flow.

---

### A3. Integrated day/night, weather & audio

**To build:**
- [ ] **Time and weather panel:** Scrub the clock, set day length and tune sun/moon, sky, lamps, mist, clouds, rain, wind and sound independently. Toggle birds/bats and insects/particles without stopping weather.
  - *Partly.* Default valley: the clock runs with the delivery at a day length the player sets, and F6 scrubs it and holds sun and moon, sky light, lamps, exposure, mist, haze, cloud, rain, wet ground, the wind or the river's sound while the rest follow. Missing: rain sound, and the bird and insect switches.
- [x] **Integrated night lighting:** Replace `--emission-fixture` with window, hearth, street, bridge and gate lights that illuminate nearby walls, scatter through mist and reflect on wet stone. Keep the queue and approach readable outside the brightest pools. Done (#378, #383): in the default valley windows, hearths, door lanterns, gate and bridge lamps and yard lamp posts light the walls, ground, carriers and mist around them from dusk to dawn, and houses, walls and carriers shadow them. After the afternoon shower the wet street, its puddles and the paving by the stairs mirror them. The gate, the queue before it and the bridge read by lamplight, and the ground between the pools stays readable. `tests/traces/live-lamps.jsonl` compares the town and the bridge at night with the lamps on and off.
- [x] **Rain, shelter and wind:** Drive grass, trees, garments, awnings, smoke and swells from one wind field. Slant rain with the gusts. Darken exposed stone, form puddles and rain rings, and keep sheltered ground dry even when the camera hides the roof. Retire `--rain-fixture` and `--wear-fixture`. Done (#383, #386): in the default valley an afternoon shower clouds over, rains and dries off with the clock. Rain falls only where nothing stands over the ground, darkens it, and fills and rings puddles; under roofs, canopies, decks and crowns, and in the lee of walls, it stays dry, also with the roof lifted. One wind, part of the day's weather and three F6 rows, sends the same gusts over the grass, crowns, river swells, awnings, hanging signs, clothes and chimney smoke, and slants the rain. A chimney smokes only while its hearth stands and burns.
- [ ] **Environmental audio:** Add river proximity sound and shelter-aware rain sound (muffled/dry under a roof, open outdoors) driven by the same environment state.
  - *Partly.* Default valley: the river is heard from its own solved water, louder where it falls and runs fast, and follows the camera; F6 switches it, sets the volume and holds its level. Missing: rain sound, muffled under cover.

**Exit check:** Replay the valley from afternoon through dusk into rainy night in the default viewer with no special CLI flags. Hear rain change under cover and river sound follow the camera, see wind and rain move coherently while the river flows downstream, and locate the gate, queue, and bridge at night by lamplight alone.

---

### A4. Living settlement, breaches & reassignment

**To build:**
- [ ] **Interrupt & reassign a working carrier:** Support reassigning an active carrier before pickup, in transit, and after hand-off (releasing reservations, tracking dropped/held cargo, and keeping the resident's identity across jobs).
  - *Partly.* Default valley: any carrier can be taken off the job before pickup, in transit or after hand-off, and put back to work. What was set aside is free again, a load in hand goes back to its source for the next free carrier, or is delivered first where there is no room to turn. Off the job they go where they are sent and are still themselves. Missing: giving them another job.
- [x] **Structural damage & breaches:** Use real hinges and support links for props, buildings, walls and gates. Distinguish a cutaway from an opening or breach. Removing a support drops only dependent parts, updates collision, light, shelter and sightlines, and changes affected routes. Retire `--support-fixture`.
  - *Done.* Default valley: any part of a wall, gate, building, stall, barrel stack, sign, well or lamp post breaks from its menu and drops only what rested on it, across pieces too (a sign with its wall); collision, light and rain follow, a breach takes a road, deliveries reroute live and undo mends it; lifting a roof only hides it.
- [x] **Player-facing work & muster controls:** Expose pause/speed, clicking a worker/building to inspect stock/orders, and issuing a simple reassign/muster order in the default viewer.
  - *Done (#380).* Default valley: pause, step and play at 1, 2 or 4 times the pace; click a building for stock, or a carrier for what they carry, for which order and what they wait for; take them off the job, send them to a building or a point on a road, where they wait beside it, and call them back to work; the custody list (F7), Restock and Order.

**Exit check:** Follow a grain carrier on the working street; pull them off the job mid-delivery in the viewer, verify stock and cargo ownership remain accurate, breach a wall/gate or roof support and confirm dependent parts drop and routes update live.

---

### A5. Live valley save/reload & Luau scripting

**Already working in local draft sessions (#180, #209); do not rebuild:** a versioned dispatch module checked by a strict type checker before load, a fixed instruction budget and a 1 MiB memory cap, a reference working-street script that matches the compiled Rust dispatcher, and an explicit **Apply** that switches between ticks, keeps the running rule and shows the reason when a script is rejected. The admitted grammar is small (scalar guards, comparisons and returns for the one rule that decides how many units a crew loads), and no save records which script ran.

**To build:**
- [ ] **Save & reload live valley state:** Reopen the same seed and authored plan revision with live changes to buildings, roads, planting, closures and damage. Restore active deliveries, stock, weather/time and script state from the viewer or agent sessions without overwriting the source plan. The save names the plan revision it runs on; land and drainage edits come back from that plan, not from the save.
  - *Partly there.* The Scenario panel, `--drive` and agent sessions save and load the default valley in named slots: buildings, roads, walls, breaches, closures, the delivery under way, stock and the clock, on the plan revision and seed the save names. Planting, weather and script state join the save once the live valley has them.
- [x] **Scripts in live valley play:** Select, edit and **Apply** a dispatch script during live play on the streamed valley in the default viewer, not only in a draft session opened on a `.luau` file. Done (#385): in the default valley the Scenario panel's **Crew script…** picks a script, edits its text and applies it between two ticks of the delivery. The default build makes the strict checker beside the engine, so it needs clang. In `tests/traces/live-script.jsonl` the built-in rule loads the crews until Apply and `one_carrier` after it; a script that fails the strict check is refused with the reason, and the carriers walk on by the rule before it.
- [ ] **Applied script in saves:** Record the exact applied script with the save so a reload restores the same rule. Owner decision: how a published revision records its script.
  - *Not started.*
- [ ] **Grow the typed API only as needed:** Extend the versioned API and grammar as far as the exit check and the first game rules require, keeping fixed budgets and strict checking at load.
  - *Not started.* The API is one scalar rule: how many units a crew loads.

**Exit check:** During a live grain→bread delivery in the viewer, edit the Luau dispatch script (e.g. switch from 2 carriers to 1), click **Apply**, save the live valley mid-delivery, reload it, and verify the same script, carrier, cargo, and final stock — plus verify a broken script edit is rejected safely without interrupting play.

---

### Milestone A — Final gate to start game development

Run **one saved, seeded streamed riverside valley** in the default viewer (no fixture flags). Replay the controls with `--drive` and keep matching captures and command results.
1. **Read the valley.** Start at settlement zoom, roofs on. Trace the mill → market → bridge → gate route without labels. Orbit, zoom to the working wheel and pull back to see the watershed. Judge both scales in human review.
2. **Shape it.** Inspect a heatmap, draw and restyle a riverside patch, preview winter and return to leafy trees. Preview and place a gate or store. The lane reconnects without moving a pinned road or planting through the approach.
3. **Play the edit.** Follow grain → flour → bread over the crossing as dusk turns to rainy night. Check hearths, gate lamps, wind, rain and shelter/river audio. Compare wet paving and water reflections independently at a fixed camera with F4 open. Resume and pan away and back while work continues.
4. **Disrupt the route.** Close and reopen the crossing, breach a support and reassign a carrier mid-delivery. Verify routes, shelter, stock and cargo follow the visible changes.
5. **Resume it.** Apply a live Luau dispatch edit and reload a mid-delivery save. Confirm the edited bank returns from the plan revision the save names, with the same buildings, damage, rule, workers and goods. A human can still follow the delivery and operate the viewer responsively.

Once this passes, **start building the game** (scouting, levy mustering, night sieges, combat, seasons, and economy in Luau).

---

## Milestone B — Scale, Caves & Shipping Hardening (Deferred)

These capabilities are **not** required to start prototyping the game in Milestone A:

**Already built foundations on `main`:**
- 8,192-walker resident stress test with allocation-free traffic ticks (#21, #64, #128)
- Deterministic simulation fingerprints, delivery journals, and compacted checkpoints (#67, #106, #144, #155, #175, #189)
- Offscreen viewer driver (`--drive`) and CPU/GPU profiling counters (#10, #11, #102, #107, #136, #182, #184)

**Deferred until after Milestone A proves the core game:**
- [ ] **Generated caves / full vertical overlap:** Procedurally generated caverns beneath walkable ridges (beyond authored spans).
- [ ] **Massive-scale stress gates:** 16,384-resident multi-km population certification and 8,192-walker Luau GC/allocation certification.
- [ ] **Shipping persistence hardening:** Crash-interrupted atomic transaction recovery, long-term plant regrowth timers across unloaded regions, and versioned save-migration policy.
- [ ] **Hardware performance certification:** Agree on a reference PC and measure real hardware VRAM (≤ 400 MiB target), p50/p99 frame times, and streaming stalls.

---

## Keeping this page current

- Each open item carries **one status line**: what works in the default valley (the streamed Live valley the viewer opens) and what is missing. The PR that changes an item's standing replaces that line.
- Tick an item only when it is merged on `main`, with the PR number and the observable evidence in one sentence.
- **This page is not a progress log.** No per-PR notes, no growing "Today" paragraphs; evidence and detail live in the PRs. Never append review follow-up checklists, mutation-test items, error-wording tweaks, or test-only tasks here.
