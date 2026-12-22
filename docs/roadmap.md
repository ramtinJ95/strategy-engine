# Engine roadmap

**Current focus: Milestone A — Playable Riverside Valley.**
We start building [*A siege on the river*](design.md) when we can **shape, play and reopen one streamed valley** in the default viewer. The valley must read as a painted miniature and be reshaped in place, with light, water, weather and live controls to match. It must also carry real deliveries through gate closures, breaches, worker reassignment and live Luau rule changes.

**First playable view:** With roofs on, follow the road from a busy mill yard across a stone arch, up the terraces to a defended gate. Zoom in to see the wheel turn and a carrier take the steps. Pull back, move a building and watch the lane reconnect. The edited street is the one the carrier walks.

| Milestone | Status | Goal |
| --- | --- | --- |
| **A1. Visual quality & asset pipeline** | **Foundations only** | Painted 3D architecture, market yards, seasonal foliage and moving water, readable from the whole gorge to one doorstep |
| **A2. Streamed river valley, bridge & placement controls** | **In progress** | Play and edit a terraced river town with walkable crossings, generated lanes, field overlays and vegetation tools |
| **A3. Integrated day/night, weather & audio** | **Foundations only** | Tune the clock, light, atmosphere and ambient life live; follow a lamplit route through rain by sight and sound |
| **A4. Living settlement, breaches & reassignment** | **Foundations only** | Reassign working carriers (precursor to mustering the levy) and support breachable/collapsible structures |
| **A5. Live valley save/reload & Luau scripting** | **Foundations only** | Save/reload a live valley session and run hot-reloaded delivery dispatch in strict Luau |
| **B. Scale, caves & shipping hardening** | **Deferred** | Generated caves, 16k-inhabitant scale gates, crash-safe regrowth/migration saves, hardware VRAM certification |

**Build order:**
1. **Extend streamed play** (first A2 item). Start from #234’s cross-seam delivery, bringing resident editing and production into the streamed viewer rather than building another stand-alone trial.
2. **Build the A1 mill frontage in parallel** in one sequence of renderer and art PRs. Start with a roof, working yard, wheel, bank and water at settlement zoom. Judge them together before expanding the kit.
3. **Connect that frontage to the upper gate** with A2 roads, steps and a bridge. Extend the editor, A3, A4 and A5 on that same streamed delivery route.

---

## Milestone A — Playable Riverside Valley (Gate to start game dev)

*Target: stone bridges and stairs connect a terraced market town around a waterfall and watermill.* Aim for that clarity, detail and control in our own landscape.

### A1. Visual quality & asset pipeline

**Today:** The default viewer and new river settlements have three fitted buildings on stone bases. The store and mill share timber loft bays; the bakery uses standard façade posts. Loaded carriers pass under the store’s timber canopy (#247, plot1). The watermill (#241, plot2) has a wheel and worn grain landing (#243); the bakery (#245, plot3) has two offset oven stacks with paired clay pots. Lifting a roof keeps its shadow. The terrace wall turns at a slate-roofed tower (#250). The market road passes under a stone arch with oak gate leaves (#254). A wall line can carry several gates, and closing one cuts only the road under its leaves, in resident and streamed play; a closure that would strand a carrier is refused (#265). **Draw wall** in the resident viewer refuses layouts that cut buildings off from their roads. Removal works one piece at a time. Walls, towers and gates are laid from barrier kit data (`assets/barriers.json`), an opening can be fitted into an existing intact line with a typed command, and plans saved before kits reopen as stone lines (#274). A second barrier kit, the timber palisade, is laid, gated, closed and fitted through the same wall commands as stone, from data alone (#280). Wall towers take a roofed or crenellated top from kit data, per kit or per wall line, with the shared pick, shadow and roof-lift rules (#289). Streamed maps can bake a gated wall and operate it through **Roads**, but cannot draw walls live. Rivers show the solved surface current: streaks follow each channel's course and speed, calm basins stay glassy, and both viewers share one presentation clock (#264). In `tests/traces/valley-preview.jsonl`, `surface_current_mps` rises at 1900 L/s and falls again after undo. Waterwheels are a rotor building block: a kit declares the rotor, and its turning rate comes from the solved current at the paddles in both viewers (#273, `turning_pieces` in `--drive`). The default river mill stands on the dry pass, where its wheel stays still. With riverside siting, a generated mill cuts a millrace between two stretches of river water, taking water in at the higher end and returning it at the lower: the wheel stands on the race's water and turns with the current its fall drives, in the resident world and in baked streamed packages (#286). The riverside bank is opt-in (see A2), raised races and sluices are not built, and a watermill placed live into a streamed package gets no race. Buildings set out barrels, produce crates and woodpiles beside their walls from part recipes in `assets/props.json`: one seeded rule keeps door aprons, paths, road ribbons and other sites clear, and the streamed valley sets out the same props as the resident world (#284). On the terrace and in the streamed valley, walking carriers wear caps and belted tunics, carry tied grain or flour sacks or baskets of bread, and return empty after handoff (#258). Each carrier keeps its own tunic and cap across region reloads, timber travels as bound beams, and each good's load is a recipe in `assets/villagers.json` (#259). Hauling crews pull kit-built hand carts on cart roads: the bed carries the same load recipes, wheels roll with the cart's own travel, and vehicles are a data list chosen by road kind (#267). A crew forms as many carts as its load needs. Each cart's puller leads, and the other carriers follow in line, clear of each cart's built footprint (#270). Weapons are a load recipe with no code of their own: in `scenes/armoury.jsonl`, a bundle leaves the forge on a carrier's back, rides a hand cart up the cart road and is delivered to the store (#276). Fitted windows, entrance frames and ordinary hearth chimneys use shared kit parts (`assets/parts.json`), drawn as culled instances from one mesh per part in both viewers (#287). The building kit names its parts in `assets/buildings.json`, rejects parts that cannot fit their openings at load, and keeps windows instanced after roof loss (#290). A kit building can carry a joined back wing as plan data: a lower gable behind the body that takes the body's side bays and pitch, stays out of the body and under its eaves, and lifts and shelters with the building (#296, terrace `range`); winged buildings are not in the streamed valley yet. #235 softened shadows away from contact and added highlight roll-off (compare the basin rim and high spout). #295 added warm light bounced from the ground onto every drawn surface that does not face straight up, and an exposure that follows the light keys: daylight from 10:00 to 14:00 keeps the authored colours, while dusk and moonlight are lifted and still read as dusk and night. Other buildings, static roof landmarks and procedural 64×64 tiles remain stand-ins.

**To build — pipeline** (engine work; verify by loading assets and inspecting captures):
- [ ] **Painted, modular 3D kit:** Generate painted atlases and material maps at [16 px/m](engine-direction.md#3-asset-construction-and-the-painted-surface). Fit shared, instanced parts to seeded plans: stone bases, timber bays, plaster, arched windows, chimneys and tiled roofs over rectangular, round and joined wings. Use the same parts for picking, shadows, shelter and support.
- [ ] **Light and material depth:** Preserve clay, slate and pale masonry through sun, shade and mist. Combine linear HDR lighting, authored exposure, warm glow, indirect light and grounded shadows with reusable finish layers. Keep painted surfaces stable in motion.
- [ ] **Live graphics controls:** Compare individual effects on the same street without reloading. Extend F4 to show their cost. VSync and optional 120 Hz interpolation must leave 60 Hz simulation, orders and cargo unchanged.

**To build — look and motion:**
- [ ] **Working street and defences:** Distinguish homes, watermill, bakery and store from four sides by silhouette and yard (wheel and grain landing, oven stacks, loading canopy). Frame the approach with palisades, stone walls, a closable gate and crenellated watchtowers.
- [ ] **Inhabited ground:** Fit striped stalls, a fountain or well, signs, barrels, produce crates, woodpiles and flowers around clear doors and worn paths. Blend grassy verges into rock, leaf litter and layered broadleaf and conifer crowns. Show sapling, mature, bare and stump forms.
- [ ] **Water in motion:** Show the bed through refracting shallows, deep blue-green pools and rippled reflections under the arch. Carry current over a curved lip to white impact foam. Feed a turning timber wheel through a raised millrace; its motion must agree with the water supply.
- [x] **Readable villagers & carts:** Replace solid-box walkers with readable stylized 3D villager/carrier silhouettes carrying visible loads (grain, flour, bread, timber, weapons). Done (#258, #259, #267, #270, #276): both viewers draw every carrier from the stylized villager kit, and each of the five goods is a load recipe in `assets/villagers.json` drawn on a carrier's back and in a cart bed. `street_loads_follow_pickup_and_handoff` counts each good's load in the render frame on its scene and follows the weapons bundle in `scenes/armoury.jsonl` from the forge door to a cart bed and delivery at the store.

**Art source (decided):** generate the art in code. Build part geometry, atlases and material maps from seeded recipes in the engine, not from an asset pack or authored model files. Every recipe keeps the same painted scale across the kit.

**Exit check:** View the whole valley, then the mill frontage, in motion. With roofs on and labels off, identify the buildings, defences and carrier, trace the road uphill, then zoom to the wheel and back without losing the route.

---

### A2. Streamed river valley, bridge & placement controls

**Today:** 3 km camera streaming (#41–#43, #51, #53), cross-seam water fields (#48, #49), headless cross-region routing/traffic/supply (#81, #101, #120, #146, #167, #177, #191, #212), diagonal hill roads (#176), a retained dry landing (#203), and resident live road closure (#210) exist. Walkers still cannot cross water. Long lowland channels can bend where the same course fits at low, reference and high flow (#251). On seeds 72, 73 and 82, the share of channel length within 3° of a grid direction fell from 40.1% to 9.6%, 22.1% to 16.0% and 49.0% to 12.0%, respectively. With `"siting":"riverside"` (#248), the same seeds put the mill and street on a dry, graded bank facing calm water; without a suitable bank the street stays on the pass, and the checked-in river scene still uses the pass. The resident viewer can draw a 1.2 m cart road over relief with a 10% grade limit (#255). In `scenes/cart-road.jsonl`, a loaded carrier follows the bends and delivers grain at the forecast tick 3,539. A native cart road baked with the valley keeps its kind and width, lies on the streamed terrain across a region seam and through eviction and reload, and a loaded carrier on it arrives on the resident tick (#266, `scenes/riverside-cart-road.jsonl`). A native cart road can take earthwork limits and get a cut-and-fill bed dug from the base land on every bake; buildings, graded roads, door approaches, the bench and span footings may not stand on ground a bed moved, in resident and streamed edits alike (#277). In the same scene, `north_cut` is a 40 m bed that rises 2.2 m where the same line on natural ground is refused as too steep. Hauling integrates the cart's axle along the trip's 3-D path in steps of at most 5 cm. In `scenes/cart-road.jsonl` the axle follows the 1.2 m ribbon through its bends and the carrier delivers at tick 3,539 (#279); bend admission is tracked in #283. The streamed viewer runs the two-carrier grain delivery (#234) and a six-carrier grain → flour → bread chain on the same navigation-baked river package (#239). In `tests/traces/streamed-production.jsonl`, the refuelled bakery stays pinned off camera with all carriers idle, then the last two loaves cross the seam and the store finishes with four. The streamed viewer and `--regions --navigation` can add roads on graded, dry ground and close or reopen any one road by ID for the session (#240, #242). In `tests/traces/streamed-closure.jsonl`, committing a drawn detour and closing the pass off camera reroutes two grain carriers. Reopening while they straddle the seam leaves them on the detour until they return empty via the pass. An idle building can move within its region for the session (#246). In `tests/traces/streamed-move.jsonl`, the occupied mill stays put, the bakery moves six metres and a carrier delivers flour to the new door after its region reloads. The streamed viewer and `--regions --navigation` can also vacate an idle plot and place a building by role (#249). In `tests/traces/streamed-plots.jsonl`, the occupied mill stays put, plot4 becomes a store during the delivery and the store receives two grain on the next run. An idle building can change door side, size or shell without changing its production orders (#252). In `tests/traces/streamed-refit.jsonl`, flour reaches the new south door of plot3 after a 4 × 4 m store refit, and the original bread order still delivers four loaves. Place, Move and Refit preview the reserved ground, door path and loaded approach before committing (#253). In `tests/traces/streamed-plots.jsonl`, the preview names the pass blocking a wider store. Cancelling a clear store preview leaves plot4 vacant at the same delivery tick; committing the next preview puts the store into service. The default viewer starts the six-carrier bread delivery on the streamed river with actor pins active (#256). In `tests/traces/live-valley.jsonl`, it switches to the Terrace at dusk and returns to the same tick, carriers, refitted bakery and resident regions. The resident river viewer previews seed, relief, runoff and spillway release without replacing sites or roads (#257). In `tests/traces/valley-preview.jsonl`, the exported plan reopens at seed 111 and 1600 L/s; undo takes 1900 back to 1600 L/s and reset restores 1450 L/s. Resident valley edits apply in layer order (land, water, authored sites and roads, generated cover): a terrain preview replants unedited trees and rocks while edited ones, other authored sites and roads stay, and a refused edit leaves the session as it was (#261). Landscape age (hillslope creep, 0–16 m²) is a land input in the same editor; raising it replants part of the generated cover while authored sites and roads stay (#263). A river plan chooses direct runoff or rainfall (#292, #294): rain soaks into soil derived from slope and landscape age, so the same storm gives young, steep land a fuller river than old land, and the valley panel previews the choice on resident and streamed valleys. The streamed Live valley edits its land and river with the same valley panel (#281): the package is re-baked from its recipe and a terrain line, and the session's own roads, closures and building edits are replayed on the new land or the edit is refused. In `tests/traces/streamed-valley.jsonl`, a too-narrow pass is refused while the bread delivery runs on; seed 74 previews, commits and undoes back to seed 73. The time panel (F6) and roof lift (L) are one set of controls in both scenes (#262). In `tests/traces/live-controls.jsonl`, the valley goes to dusk with plot3's roof lifted, the Terrace keeps its own clock and roof, and the valley returns at the same tick with the same picture. Selecting a loaded site shows the same inspector in both scenes (kind, centre, size, door, and stock and production where applicable), and a typed Focus control centres the active scene's camera on it (#272). Larger crews remain resident-only.

**To build:**
- [x] **Streaming active in the playable valley:** Keep region streaming and actor-driven chunk pinning active from the start in the default viewer so camera pans and off-camera work operate seamlessly across region seams without reloading or losing connections. Done (#256, #269): in `tests/traces/live-away.jsonl`, the default viewer's camera stays 160 m east of the pass while unpinned regions around the pass are evicted. The working bakery alone stays pinned with all six carriers idle, a bread carrier changes region off camera, the clock never pauses for streaming, and the plot1 store reaches four loaves before the camera returns.
- [ ] **Watershed to gorge:** Replace grid-aligned channels and flat impoundments with winding tributaries, wooded slopes, exposed cliffs, falls and pools. Preserve a calm reach (≤ 0.15 m/m grade) for the crossing and mill, separate from the drops. Use the same hydrology for the millrace, visible flow and water queries.
- [ ] **Walkable crossings and terraces:** Fit a timber span and a masonry arch to sloping banks. Connect paved landings, retaining walls, graded cart approaches and pedestrian stairs to the upper gate. Deliver across a deck spanning a region seam while querying flow beneath it.
- [ ] **Placement preview & route feedback:** Preview a future building, wall, gate, or store in the viewer before committing, showing doorway connections, loaded access, and any route obstruction; cancelling leaves the live map unchanged.
- [ ] **Live layout:** Place, move, rotate, resize, change a site's role or leave a vacant plot. Toggle road connection separately, adjust widths, draw or pin major roads and refit only affected connectors. Report route status and close/reopen a bridge or gate during play.

**To build — valley editor:** Extend the existing viewer’s camera, site inspector and map export. Every control uses the same typed command and observable result in the UI and `--drive`.
- [ ] **Scene and location controls:** Switch between kit comparisons, named valley views and free camera. Pan, orbit and zoom around the pointer with a collapsible inspector. Return to the live valley without restarting it.
- [ ] **Seeded world editing:** Preview seed, relief, rainfall and landscape age; place vistas, old roads and former settlements. Inspect heatmaps and paint local inputs. Apply edits in order: land and drainage → sites and routes → ecology and wear. Undo, reset and export the plan separately from the play save.
- [ ] **Seasonal planting and patches:** Preview four seasons, plant or prune individual trees and change their condition. Draw and restyle vegetation areas with visible boundaries, density and soft edges. Preserve road clearance, authored choices and tree identity across edits and streaming.

**Exit check:** Edit the mill bank, inspect flow, draw a hedge and move a store. Reopen the exported plan and walk the regenerated lane. Close the crossing mid-delivery, observe a detour or explicit blockage across the seam, then reopen it to restore flow.

---

### A3. Integrated day/night, weather & audio

**Today:** Resident time-of-day progression (#109), open-roof halls (#190), manual weather presets (#194), and wind-driven rain probes (#222) exist, but rain has no visual particles, wind does not move trees/cloth/water, there is no environmental audio, and night lamps only exist behind an isolated `--emission-fixture` flag (#124) that cannot combine with `--wear-fixture` (#113).

**To build:**
- [ ] **Time and weather panel:** Scrub the clock, set day length and tune sun/moon, sky, lamps, mist, clouds, rain, wind and sound independently. Toggle birds/bats and insects/particles without stopping weather.
- [ ] **Integrated night lighting:** Replace `--emission-fixture` with window, hearth, street, bridge and gate lights that illuminate nearby walls, scatter through mist and reflect on wet stone. Keep the queue and approach readable outside the brightest pools.
- [ ] **Rain, shelter and wind:** Drive grass, trees, garments, awnings, smoke and swells from one wind field. Slant rain with the gusts. Darken exposed stone, form puddles and rain rings, and keep sheltered ground dry even when the camera hides the roof. Retire `--rain-fixture` and `--wear-fixture`.
- [ ] **Environmental audio:** Add river proximity sound and shelter-aware rain sound (muffled/dry under a roof, open outdoors) driven by the same environment state.

**Exit check:** Replay the valley from afternoon through dusk into rainy night in the default viewer with no special CLI flags. Hear rain change under cover and river sound follow the camera, see wind and rain move coherently while the river flows downstream, and locate the gate, queue, and bridge at night by lamplight alone.

---

### A4. Living settlement, breaches & reassignment

**Today:** Grain→flour→bread production, supply custody tracking (#77, #89, #103), loaded door clearance (#20), live road closures (#210), and an isolated `--support-fixture` rig with beam settlement and roof removal (#86, #185, #223) exist. In resident sessions only (#244), a queued carrier can sit out a trip or, if alone on duty in their crew, switch to another request at home. F7 shows the release at source and any new reservation under the same resident ID. Streamed controls, in-transit and post-delivery orders, and structural damage to real buildings/walls/gates remain open.

**To build:**
- [ ] **Interrupt & reassign a working carrier:** Support reassigning an active carrier before pickup, in transit, and after hand-off (releasing reservations, tracking dropped/held cargo, and keeping the resident's identity across jobs).
- [ ] **Structural damage & breaches:** Use real hinges and support links for props, buildings, walls and gates. Distinguish a cutaway from an opening or breach. Removing a support drops only dependent parts, updates collision, light, shelter and sightlines, and changes affected routes. Retire `--support-fixture`.
- [ ] **Player-facing work & muster controls:** Expose pause/speed, clicking a worker/building to inspect stock/orders, and issuing a simple reassign/muster order in the default viewer.

**Exit check:** Follow a grain carrier on the working street; pull them off the job mid-delivery in the viewer, verify stock and cargo ownership remain accurate, breach a wall/gate or roof support and confirm dependent parts drop and routes update live.

---

### A5. Live valley save/reload & Luau scripting

**Today:** Private save slots, delivery journals, checkpoints, and opt-in recovery slots work on short resident trials (#106, #140, #144, #155, #175, #189, #213, #221). Strict Luau delivery dispatch now runs in local draft sessions (#180, #209) behind an explicit Apply flow, ready to wire into live streamed valley saves and viewer play.

**Already working in local draft sessions (#180, #209); do not rebuild:** a versioned dispatch module checked by a strict type checker before load, a fixed instruction budget and a 1 MiB memory cap, a reference working-street script that matches the compiled Rust dispatcher, and an explicit **Apply** that switches between ticks, keeps the running rule and shows the reason when a script is rejected. The admitted grammar is small (scalar guards, comparisons and returns for the one rule that decides how many units a crew loads), and no save records which script ran.

**To build:**
- [ ] **Save & reload live valley state:** Reopen the same seed and authored plan revision with live changes to buildings, roads, planting, closures and damage. Restore active deliveries, stock, weather/time and script state from the viewer or agent sessions without overwriting the source plan. The save names the plan revision it runs on; land and drainage edits come back from that plan, not from the save.
- [ ] **Scripts in live valley play:** Select, edit and **Apply** a dispatch script during live play on the streamed valley in the default viewer, not only in a draft session opened on a `.luau` file.
- [ ] **Applied script in saves:** Record the exact applied script with the save so a reload restores the same rule. Owner decision: how a published revision records its script.
- [ ] **Grow the typed API only as needed:** Extend the versioned API and grammar as far as the exit check and the first game rules require, keeping fixed budgets and strict checking at load.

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

- Tick items only when merged on `main` with PR number and observable evidence.
- **Keep this document high-level.** Never append review follow-up checklists, mutation-test items, error-wording tweaks, or test-only tasks here.
