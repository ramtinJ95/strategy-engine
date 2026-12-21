# Engine roadmap

**Current focus: Milestone A — Playable Riverside Valley.**
We start building the game in [docs/design.md](design.md) (*A siege on the river*) as soon as **a streamed riverside valley** looks painterly and readable in the default viewer, supports a working river crossing with walls/gates, placement previews, structural breaches, integrated day/night/weather/audio, worker reassignment, live valley save/reload, and hot-reloaded Luau gameplay scripts.

**Why this reset:** Earlier work built strong headless foundations (3 km region streaming, off-camera cross-region routing/traffic, save slots/checkpoints, 8,192-walker stress tests), but left the game visually bare (61 lines of JSON assets, procedural 64×64 noise tiles, flat orthographic lighting, block walkers, no bridge over water, no walls/gates, no visible rain or integrated night lamps, and no live Luau scripts). Milestone A brings every game-blocking capability together in the default viewer; non-blocking scale/caves/shipping certification move to Milestone B.

| Milestone | Status | Goal |
| --- | --- | --- |
| **A1. Visual quality & asset pipeline** | **Not started** | Replace block placeholders and flat lighting with a real painterly 3D look and authoring pipeline |
| **A2. Streamed river valley, bridge & placement controls** | **In progress** | Active multi-km streaming, natural river reach, walkable bridge over water, placement previews, and clickable controls |
| **A3. Integrated day/night, weather & audio** | **Foundations only** | Real night lamps, visible rain/wind, and shelter/river audio in the default viewer (retire `--*-fixture` flags) |
| **A4. Living settlement, breaches & reassignment** | **Foundations only** | Reassign working carriers (precursor to mustering the levy) and support breachable/collapsible structures |
| **A5. Live valley save/reload & Luau scripting** | **Foundations only** | Save/reload a live valley session and run hot-reloaded delivery dispatch in strict Luau |
| **B. Scale, caves & shipping hardening** | **Deferred** | Generated caves, 16k-inhabitant scale gates, crash-safe regrowth/migration saves, hardware VRAM certification |

**Build order:**
1. **Live play on the streamed valley** (first A2 item). Resident play and streamed regions are still separate modes, and every other Milestone A item is meant to run on the streamed valley, so this lands first.
2. **A1 pipeline items** run in parallel: they touch the renderer, not the simulation. Keep renderer changes in one sequence of PRs.
3. A3, A4, A5 and the rest of A2 build on step 1.

---

## Milestone A — Playable Riverside Valley (Gate to start game dev)

### A1. Visual quality & asset pipeline

**Today:** `assets/` holds only two small JSON files (`buildings.json`, `finishes.json`, 61 lines total). Surfaces come from procedural 64×64 noise tiles in `src/render/atlas.rs`, buildings are three axis-aligned box recipes (`house`, `store`, `mill`), walkers are stacked solid boxes, and `settlement.wgsl` uses flat orthographic Lambert shading with a single hard shadow sample.

**To build — pipeline** (engine work; verify by loading assets and inspecting captures):
- [ ] **Art & asset pipeline:** Support authored painted texture atlases / material maps and reusable 3D modular parts (architectural pieces, roofs, timber/stone trim, props, foliage) instead of hardcoded box primitives and procedural 64×64 noise alone.
- [ ] **Part reuse / instancing:** Share building and prop part geometry cleanly so adding visual detail stays fast and memory-light.
- [ ] **Painterly settlement renderer:** Upgrade the default renderer for readability and depth — warm/cool sky hemisphere lighting, soft/contact shadows, ambient occlusion, tone mapping/color grading, animated water with reflections/shoreline blending, and ground cover (grass/verges/path wear) in the default pass.

**To build — look** (needs an art source and a human check against a reference):
- [ ] **Distinctive settlement & defence kit:** Make **house, store, mill, and bakery** unmistakable from all four directions with roofs on (mill cap/yard, oven yard, loading canopy), and add core defensive pieces from [docs/design.md](design.md): **palisade/stone wall segments, closable gate, and watchtower**.
- [ ] **Readable villagers & carts:** Replace solid-box walkers with readable stylized 3D villager/carrier silhouettes carrying visible loads (grain, flour, bread, timber, weapons).

**Open owner decision:** where models and textures come from (hand-authored, an existing asset pack, or generated in code), which file formats the pipeline loads, and a reference image or scene for the painterly target. The pipeline items need only the formats; the look items wait on all three.

**Exit check:** Open the valley at settlement zoom with roofs on in the default viewer. Without labels, a person can immediately identify the mill, bakery, store, houses, walls, gate, and carriers, and the scene matches the painterly miniature tone in [docs/design.md](design.md).

---

### A2. Streamed river valley, bridge & placement controls

**Today:** 3 km camera streaming (#41–#43, #51, #53), cross-seam water fields (#48, #49), headless cross-region routing/traffic/supply (#81, #101, #120, #146, #167, #177, #191, #212), diagonal hill roads (#176), a retained dry landing (#203), and CLI-only live road closure (#210) exist. Walkers still cannot cross water and rivers remain overly grid-aligned (~64% along 8 lattice directions). The viewer now plays a fixed two-carrier grain delivery on a navigation-baked package: carriers cross a region seam while the camera is away and their regions stay pinned (#234, `tests/traces/streamed-delivery.jsonl`). In the viewer, editing, production chains, time of day and larger crews still run only on resident worlds.

**To build:**
- [ ] **Streaming active in the playable valley:** Keep region streaming and actor-driven chunk pinning active from the start in the default viewer so camera pans and off-camera work operate seamlessly across region seams without reloading or losing connections.
- [ ] **Natural river landform:** Eliminate long grid-aligned canal segments and flat impoundments so the river reads as a natural winding valley river with a calm settlement reach (≤ 0.15 m/m grade) for the bridge and mill.
- [ ] **Walkable bridge over water:** Carry a road over flowing water between sloping banks with graded approaches (including across a region seam); route walkers and deliveries across the deck while querying flow beneath it.
- [ ] **Placement preview & route feedback:** Preview a future building, wall, gate, or store in the viewer before committing, showing doorway connections, loaded access, and any route obstruction; cancelling leaves the live map unchanged.
- [ ] **Interactive viewer controls:** Clickable UI in the default viewer to place/move/rotate buildings, draw or pin major roads, and close/reopen a bridge or gate during live play.

**Exit check:** In the default viewer on the streamed valley, preview and place a gate/store, watch carriers cross the bridge over the river, click to close the bridge/gate mid-delivery, verify carriers reroute or report blockage cleanly across seams, and reopen it to restore flow.

---

### A3. Integrated day/night, weather & audio

**Today:** Resident time-of-day progression (#109), open-roof halls (#190), manual weather presets (#194), and wind-driven rain probes (#222) exist, but rain has no visual particles, wind does not move trees/cloth/water, there is no environmental audio, and night lamps only exist behind an isolated `--emission-fixture` flag (#124) that cannot combine with `--wear-fixture` (#113).

**To build:**
- [ ] **Integrated night lighting:** Replace `--emission-fixture` with real doorway, window, hearth, and gate lamps in the default renderer (plus local point lights / warm glow) so the gate, queue, and river crossing are legible at night without selection outlines.
- [ ] **Visible rain & unified wind:** Drive rain particles, slanted shelter cover, tree/foliage sway, smoke/cloth drift, and water ripples from one simulation environment state in the default renderer. Retire `--rain-fixture` and `--wear-fixture` into normal engine features (or remove unused fixtures).
- [ ] **Environmental audio:** Add river proximity sound and shelter-aware rain sound (muffled/dry under a roof, open outdoors) driven by the same environment state.

**Exit check:** Replay the valley from afternoon through dusk into rainy night in the default viewer with no special CLI flags. Hear rain change under cover and river sound follow the camera, see wind and rain move coherently while the river flows downstream, and locate the gate, queue, and bridge at night by lamplight alone.

---

### A4. Living settlement, breaches & reassignment

**Today:** Grain→flour→bread production, supply custody tracking (#77, #89, #103), loaded door clearance (#20), live road closures (#210), and an isolated `--support-fixture` rig with beam settlement and roof removal (#86, #185, #223) exist. Carriers cannot yet be reassigned mid-task, and real buildings/walls/gates do not yet take structural damage in the default viewer.

**To build:**
- [ ] **Interrupt & reassign a working carrier:** Support reassigning an active carrier before pickup, in transit, and after hand-off (releasing reservations, tracking dropped/held cargo, and keeping the resident's identity across jobs).
- [ ] **Structural damage & breaches (in the default world):** Integrate support-dependent damage into walls, palisades, gates, and buildings — removing or breaching a support drops only dependent parts, updates shelter/collision/sightlines, and updates or blocks affected routes (retiring `--support-fixture`).
- [ ] **Player-facing work & muster controls:** Expose pause/speed, clicking a worker/building to inspect stock/orders, and issuing a simple reassign/muster order in the default viewer.

**Exit check:** Follow a grain carrier on the working street; pull them off the job mid-delivery in the viewer, verify stock and cargo ownership remain accurate, breach a wall/gate or roof support and confirm dependent parts drop and routes update live.

---

### A5. Live valley save/reload & Luau scripting

**Today:** Private save slots, delivery journals, checkpoints, and opt-in recovery slots work on short resident trials (#106, #140, #144, #155, #175, #189, #213, #221). Strict Luau delivery dispatch now runs in local draft sessions (#180, #209) behind an explicit Apply flow, ready to wire into live streamed valley saves and viewer play.

**Already working in local draft sessions (#180, #209); do not rebuild:** a versioned dispatch module checked by a strict type checker before load, a fixed instruction budget and a 1 MiB memory cap, a reference working-street script that matches the compiled Rust dispatcher, and an explicit **Apply** that switches between ticks, keeps the running rule and shows the reason when a script is rejected. The admitted grammar is small (scalar guards, comparisons and returns for the one rule that decides how many units a crew loads), and no save records which script ran.

**To build:**
- [ ] **Save & reload live valley state:** Save and reopen a running valley session (buildings, closures, damage, active deliveries, stock, weather/time, and active script state) from both the viewer and agent sessions so agents and players can iterate fast and safely.
- [ ] **Scripts in live valley play:** Select, edit and **Apply** a dispatch script during live play on the streamed valley in the default viewer, not only in a draft session opened on a `.luau` file.
- [ ] **Applied script in saves:** Record the exact applied script with the save so a reload restores the same rule. Owner decision: how a published revision records its script.
- [ ] **Grow the typed API only as needed:** Extend the versioned API and grammar as far as the exit check and the first game rules require, keeping fixed budgets and strict checking at load.

**Exit check:** During a live grain→bread delivery in the viewer, edit the Luau dispatch script (e.g. switch from 2 carriers to 1), click **Apply**, save the live valley mid-delivery, reload it, and verify the same script, carrier, cargo, and final stock — plus verify a broken script edit is rejected safely without interrupting play.

---

### Milestone A — Final gate to start game development

Run **one saved, seeded streamed riverside valley** in the default viewer (no fixture flags):
1. Pan across the streamed landscape into the valley at settlement zoom with roofs on: river, bridge, mill, bakery, store, homes, walls, and gate look painterly and distinct.
2. Preview a new gate/store, watch carriers deliver grain → flour → bread across the bridge as dusk falls into rainy night with hearths, gate lamps, wind, rain, and shelter/river audio.
3. Click to close the gate/bridge, breach a support, and reassign a carrier mid-delivery; verify routes, stock, and cargo update cleanly.
4. Edit and hot-reload the Luau dispatch script live, then save and reload the running valley mid-delivery and confirm state matches.
5. Human review confirms the settlement looks good, reads clearly, and feels responsive to control.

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
- [ ] **Hardware performance certification:** Agree on reference PC & Steam Deck targets, measure real hardware VRAM (≤ 400 MiB target), p50/p99 frame times, and streaming stalls.

---

## Keeping this page current

- Tick items only when merged on `main` with PR number and observable evidence.
- **Keep this document high-level.** Never append review follow-up checklists, mutation-test items, error-wording tweaks, or test-only tasks here.
