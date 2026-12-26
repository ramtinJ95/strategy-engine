# Engine roadmap

**Milestone A passed on 26 December 2026.** Current work is on the [game roadmap](game-roadmap.md). This page keeps what the engine built, the deferred Finish items and Milestone B.

Milestone A set this bar. We start building [*A siege on the river*](design.md) when **one siege day runs in the default valley with every rule in Luau**. People with homes and day jobs feed a household. Some are called from work to the gate. A second kind of actor crosses open ground and breaks a wall. The survivors stand down and repair it. The engine supplies the mechanisms as general parts and data. The rules of the day are a reference script, not game content.

The valley can already be read, shaped, lit, rained on, breached, saved and given one scripted delivery rule (see [Built](#built-the-valley-so-far)). Its 24 people live in nine houses, some of them work, and everybody is somewhere to be seen and sent. One script already runs a siege day there: the houses eat bread, a scout's news calls people to the gate, raiders break in and fight them, and the wall is repaired. Milestone A finishes those mechanisms. Work that only improves the picture waits until the day runs (see [Finish](#finish-after-the-first-siege-day)).

| Part | Goal |
| --- | --- |
| **Built. The valley so far** | A streamed, editable river town that reads with roofs on, by day, by lamplight and in rain, and breaks by its supports |
| **A1. People with day jobs** | Persons with a home and a workplace, whose absence stops work and whose needs use up goods |
| **A2. Work that changes the valley** | Roles and goods as data; building and repair that take goods and labour |
| **A3. Bodies off the road** | Any kind of actor on open ground, able to harm actors and parts, ordered as a group |
| **A4. Knowing** | Sight through the real world, and sightings that carry the tick they were seen and the tick they were reported |
| **A5. Rules in Luau, and saves that survive them** | Events, queries and commands for scripts; saves that load after a rule changes |
| **Finish. After the first siege day (deferred)** | Painted atlases, HDR, falls and foam, a gorge, planting tools, rain sound |
| **B. Scale, caves & shipping hardening (deferred)** | Generated caves, 16k-inhabitant scale gates, crash-safe regrowth/migration saves, hardware VRAM certification |

**Build order:**
1. **Persons first** (first A1 item), with the typed API for rules (A5) beside them. Every later item reads or commands a person, and every later mechanism arrives with its events, queries and commands for scripts.
2. **Staffed work, needs, and roles as data**, on the bread chain the valley already runs.
3. **Open ground and actor kinds**, then harm and sight.
4. **Build and repair, dated sightings, group orders and snapshots**, on that same day.

A new part may use stand-in looks until the day runs. A second kind of actor can be a recoloured villager. It must still read at settlement zoom with roofs on.

---

## Milestone A — Playable Riverside Valley (Gate to start game dev)

*Target: one day on the river, from a scout's report in the morning to repairs at dawn, played in the default valley with its rules in a script.*

### A1. People with day jobs

**To build:**
- [x] **Persons, homes and a census:** Give every person an id that lasts through jobs, crews, saves and loads, with a home and a workplace. Houses hold households. Answer who lives, works and stands where. Done (#460): in the default valley all 24 people have a name, and the census says where each one is. A roof shows how many are inside. Remove a house and its three people come out, stay by the Store and can be sent or given work; once there is room they walk home. They are the same people after a save and a load (`tests/traces/live-everybody.jsonl`).
- [x] **Interrupt & reassign a working carrier:** Support reassigning an active carrier before pickup, in transit, and after hand-off (releasing reservations, tracking dropped/held cargo, and keeping the resident's identity across jobs).
  - *Done (#462).* Default valley: any carrier can be taken off the job before pickup, in transit or after hand-off, and put back to work. What was set aside is free again, a load in hand goes back to its source for the next free carrier, or is delivered first where there is no room to turn. Off the job they go where they are sent and are still themselves. Anyone who can work or carry can be given another job, from their card or from the building that is short of a hand; the place they leave says so until somebody has it. A script gives work by the same order. In `tests/traces/live-stand-in.jsonl` a stranger fells the baker, a script gives the bakery to somebody without work, and the same batch goes on; without the script it stays empty.
- [x] **Staffed work:** A process runs only while the workers its role names are at the site. Taking a worker away stops the output and shows why.
  - *Done (#401, #419, shown in #451).* Default valley: the miller and the baker walk to work from home, and their batch runs only while they are there; how many it takes is in the role. In `tests/traces/live-day.jsonl` the miller is taken off work, the batch stands still, the building's card and pin say for whom it waits, and the custody list traces the missing loaf to the empty mill. Put back, the same person makes the flour.
- [x] **Needs and consumption:** Any site can use up goods on a schedule set by data or by script. Record an unmet need with its tick, site and good, so that a missing meal traces back to the delivery that failed.
  - *Done (#480).* Default valley: everybody eats by a clock of their own, as their kind says in data; the house they live in keeps bread for them and asks for what they need. Its card, `--drive` or a script can set how much and how often each eats there, and what is short is ordered up the chain while the delivery runs. Take the house away and its people go short by name, with a gold edge on their marks (`tests/traces/live-own-needs.jsonl`); whoever falls needs nothing more. Pips over the roof show what a house has, and a gold ring that somebody in it went short; the custody list leads from a missed meal to its cause.

**Exit check:** Take the miller off work in the default valley. Flour stops, a household's bread runs out, and the custody list traces the missing loaf to that order. Put the miller back. The same person resumes the same job.

---

### A2. Work that changes the valley

**To build:**
- [x] **Roles and goods as data:** A building's role (what it stores, what it makes and who works there) is an entry in `assets/`. The valley's supply plan follows from the layout. A new workshop is data.
  - *Done (#476).* Default valley: `assets/roles.json` holds the goods and roles, **Start work** makes the plan from the layout and splits each order evenly in lots among the suppliers a road reaches, and a building that comes to stand later joins the delivery that runs by the same rule. The [join trace](../tests/traces/live-joins.jsonl) places a house and builds a workshop from data as work: both are supplied, the workshop is staffed and its planks reach a store. A shape is an entry in `assets/buildings.json`.
- [x] **Build and repair as work:** A placed or broken part can become a request for goods and labour, and stands when both have arrived. Instant placement stays as the editor's mode.
  - *Done (#476).* With **As work** on, a placed wall, gate or building is an outline that bars nobody until the goods its parts are made of (kit data: stone for masonry, timber for the rest) have come from the Store and the nearest free person has done the work; broken parts are repaired the same way ([materials trace](../tests/traces/live-materials.jsonl)), and a building joins the delivery that runs the moment it stands ([join trace](../tests/traces/live-joins.jsonl)). **At once** stays the default.

**Exit check:** Add a workshop role in data only and see it work in the default valley. Break a palisade part, order the repair, and watch timber and a worker arrive before the part stands.

---

### A3. Bodies off the road

**To build:**
- [x] **Open-ground movement:** Any actor can cross walkable ground, not only road centre lines. Water, cliffs, walls, closed gates and rubble bar the way, and a breach opens it. One navigation answer serves routes, previews and scripts.
  - *Done (#471).* In the default valley `Send`, scripts, crews and laden carriers ask for the same ways: the player sees theirs before the click, crews keep to the roads at the kit's price, and an edit sends whoever is out round or stops them until a way opens. Goods for work go all the way to it and lie beside it, and work that nothing can be brought to is refused, by the shut gate if that is the cause. In `tests/traces/live-goods-to-work.jsonl` a palisade in the meadow and a breach behind the shut gate are supplied over the grass and stand; then three strangers cross open ground, break a panel, pass the breach and meet the three who hold the gate.
- [x] **Actor kinds as data:** An actor is a body with capabilities (carry, work, strike, see) from a kit entry. Run a second kind in the default valley beside the carriers.
  - *Done (#413, #423, shown in #451).* A kind is a kit entry in `assets/villagers.json`: a body, a gait, a mark, and whether it can carry, work, see, strike or have a house. In `tests/traces/live-day.jsonl` three of a second kind stand in the default valley while the carriers deliver, and at night cross open ground, strike the palisade and pass the breach. By day and at night the shape of its mark tells it apart, under orders or not, and shows who strikes, comes or has no way. They are refused what their kind cannot do, last through saves, and scripts read each person's kind.
- [x] **Harm:** Actors and parts have a condition. A strike is a typed event from an actor to an actor or to a part. A part that fails breaks by the same support rules as `break`. An actor that falls leaves the job, and the load stays where it fell, on record.
  - *Done (#453).* In the default valley the player or a script orders someone of the second kind to strike a person or a part they can reach, gate leaves included, from both sides, shut or open. A hit part shows it and breaks as by `break`; whoever falls leaves the job and lies there beside their load. One order has anybody whose kind can carry take the load up, to its order or back to where it came from, and whoever is hurt shows it and heals by their kit entry. In `tests/traces/live-harm-rest.jsonl` the shut watch gate is struck open and walked through, a fallen carrier's grain still reaches the mill, and somebody struck at dusk is whole before dawn.
- [x] **Group orders:** Select several people and give one order (go, hold, stand down). Reject an invalid order before anyone's work changes. Show who left which job. Done (#420, #530): in the default valley a dragged box, Shift-click on a person, Shift-click on a building for everyone inside it, or a typed command chooses people, and one order sends, holds or stands down all of them or nobody, naming who cannot follow it. The list shows the work each left and what waits for it. Six called from the mill, the bakery and the Store hold by the gate, and go back to the same jobs.

**Exit check:** Send a group of the second kind from the trees to the palisade. The group crosses open ground, breaks a part, passes the breach and meets a group that was ordered to hold the gate. Routes, shelter and light follow the breach as they do for `break`.

---

### A4. Knowing

**To build:**
- [x] **Sight:** Answer what an actor or a tower sees through terrain, parts, crowns, night and weather, and show the answer as an overlay. A breach changes the answer. A roof that the camera lifts does not.
  - *Done (#408).* Default valley: an overlay and a typed question say what a carrier or a tower sees through terrain, standing parts, rubble, decks and leaves, by day, by lamplight, in mist and rain. In `tests/traces/live-sight.jsonl` the view opens past the gate, through a broken palisade panel until undo, and stays the same with a roof lifted and after a load. A script asks the same (#424).
- [x] **Dated sightings:** A sighting is a record with the tick it was seen and the tick it was reported. The actor who made it carries it and delivers it on arrival. The map shows the last known place and the age, and tells unseen ground from safe ground.
  - *Done (#416, #424).* Default valley: a scout off the job sees people of another kind, carries that home, and only on arrival do the scene and the map show the last known place and its age. The map adds the hours it was seen and told, and `--drive` both ticks. A closed gate on the way back makes the report later and older; a save keeps what is still untold. Ground nobody has told of stays dark. A script hears of a sighting when it is told, not when it is made (`tests/traces/live-reports.jsonl`).

**Exit check:** Send a person across open ground to the trees. The person sees the group there and walks home, and only then does the map show the place, with both ticks. Close the crossing on the way back. The report arrives later, and its age says so.

---

### A5. Rules in Luau, and saves that survive them

**Already working (#180, #209); do not rebuild:** a versioned dispatch module checked by a strict type checker before load, a fixed instruction budget and a 1 MiB memory cap, a reference working-street script that matches the compiled Rust dispatcher, and an explicit **Apply** that switches between ticks, keeps the running rule and shows the reason when a script is rejected.

**To build:**
- [x] **Scripts in live valley play:** Select, edit and **Apply** a dispatch script during live play on the streamed valley in the default viewer, not only in a draft session opened on a `.luau` file. Done (#385): in the default valley the Scenario panel's **Crew script…** picks a script, edits its text and applies it between two ticks of the delivery. The default build makes the strict checker beside the engine, so it needs clang. In `tests/traces/live-script.jsonl` the built-in rule loads the crews until Apply and `one_carrier` after it; a script that fails the strict check is refused with the reason, and the carriers walk on by the rule before it.
- [x] **Typed API for rules:** Scripts receive events (tick, arrival, unmet need, sighting, strike), ask queries (persons, stock, routes, sight) and issue the same typed commands as the player. Keep fixed budgets and strict checks at load.
  - *Done (#395, #414, #424, #434, #449, #462, #470).* Default valley: a strict Luau module hears a load come in and what it was for, a need go unmet, a blow land, a scout tell whom they saw, and time pass. It asks for stock, who lives and works here, which places of work are free, where someone is, whether there is a way, what the valley was told, how a point looks to a person or from a tower, what is left of a part, what is broken, how far ordered work is and which gates and roads are shut, and gives the player's commands, but for edits at once. Of strangers it knows only what somebody came home and told, with its age; a voice of its own, declared for their kind, knows and moves them, has them strike whom they see, and knows nothing of the valley's people. In `tests/traces/live-day.jsonl` the valley's handlers and the raiders' voice play the siege day, and neither names anybody of the other's. Open: news that a stranger's own people bring back to that voice, reports from a manned tower, orders that are not refused because of somebody nobody told of, and a strike on somebody only told of.
- [x] **Save & reload live valley state:** Reopen the same seed and authored plan revision with live changes to buildings, roads, closures and damage. Restore persons, jobs, deliveries, stock, needs, sightings, weather and time without overwriting the source plan. Take snapshots, so that a save still loads after a rule or an engine change.
  - *Done (#433, #448).* Default valley: a save holds the valley as it stands, not the orders or edits that led to it: people, jobs, loads, stock, needs, sightings, weather and the clock, and the town with its buildings, walls, roads, closures, broken parts and what Undo takes back. A load asks no placement rule again, so a save outlives a change of the rules or the engine; it is refused with the reason if the land has changed or the data lost a kit or a part it uses. In `tests/traces/live-town-save.jsonl` a town saved with a breach, a shut gate and a house half built plays on in another process to the stock of one that was never saved.
- [x] **Applied script in saves:** Record the exact applied script with the save so a reload restores the same rule. A published revision keeps its script as `rules.luau` beside its plan.
  - *Done (#428, #440).* Default valley: **Scenario → New game** starts on a published revision with its script in force. A save holds the text of the rule in force and of the one it falls back to, and a load puts them back whatever was applied or published since; the later text stays in the editor. If this engine refuses the saved text, the valley loads paused on the built-in rule and the panel says why. In `tests/traces/live-rule-save.jsonl` a delivery saved under a script ends, here and in another process, with the stock of one that was never saved.

**Exit check:** During a live delivery, change a rule in the script and click **Apply**. Save mid-delivery, change the rule again, reload, and verify the saved rule, persons, cargo and final stock. A broken script edit is rejected without interrupting play.

---

### Milestone A — Final gate to start game development

Run **one saved day** in the default valley (no fixture flags), with its rules in a reference Luau script under `assets/scripts/`. Replay the controls with `--drive` and keep matching captures and command results.
1. **Morning.** A scout crosses open ground, sees a group of the second kind and reports it on arrival. The map shows where the group was and how old the sighting is.
2. **Day.** Grain becomes flour and bread, and a household eats it. Pull the miller off work and trace the missing loaf to that order.
3. **Dusk.** One group order musters people at the gate. The work view shows who left which job and which stock stopped.
4. **Night.** The second kind crosses open ground, breaks a palisade part and passes the breach. The gate group holds. Follow it with roofs on, by lamplight, in rain.
5. **Dawn.** Stand the group down. The survivors are the same people at the same jobs. Order the repair and see it built from delivered timber. Save and reload during the day, then change a rule and load the save again.

No rule of the day lives in Rust. Changing who eats, who musters or when a strike lands needs no rebuild. A human can follow the day and operate the viewer responsively.

Once this passes, **start building the game** (scouting, levy mustering, night sieges, combat, seasons, and economy in Luau).

- [x] **Passed (26 December 2026).** The owner played the day in the default valley and accepted it. `tests/traces/live-day.jsonl` replays the day with `assets/scripts/siege-day.luau`. The trace still places the raiders, adds fuel and sets the rain by hand, and the defenders cannot strike. The [game roadmap](game-roadmap.md) starts there.

---

## Built: the valley so far

Done before Milestone A was reframed around the siege day. Each line keeps its evidence.

- [x] **Working street and defences:** Distinguish homes, watermill, bakery and store from four sides by silhouette and yard (wheel and grain landing, oven stacks, loading canopy). Frame the approach with palisades, stone walls, a closable gate and crenellated watchtowers. Done (#340): in the default valley the store (slate roof, lantern, loading canopy), watermill (wheel in a stone race, grain landing), bakery (twin oven stacks) and tiled homes read from four sides. Two crenellated stone towers flank the gate, and a timber palisade with its own watchtower runs inland beside the curtain and on down the slope past the graded ground. `tests/traces/live-defences.jsonl` closes and reopens the gate. In `tests/traces/live-slope-walls.jsonl` a player lays a stone wall that steps down a slope and gates the cart ramp and the bridge road. Of the 24 settlements generated from seeds 60–109, 18 get a palisade and all 24 the second tower; the other 6 have no line beside the houses where one can stand.
- [x] **Readable villagers & carts:** Replace solid-box walkers with readable stylized 3D villager/carrier silhouettes carrying visible loads (grain, flour, bread, timber, weapons). Done (#258, #259, #267, #270, #276): both viewers draw every carrier from the stylized villager kit, and each of the five goods is a load recipe in `assets/villagers.json` drawn on a carrier's back and in a cart bed. `street_loads_follow_pickup_and_handoff` counts each good's load in the render frame on its scene and follows the weapons bundle in `scenes/armoury.jsonl` from the forge door to a cart bed and delivery at the store.
- [x] **Streaming active in the playable valley:** Keep region streaming and actor-driven chunk pinning active from the start in the default viewer so camera pans and off-camera work operate seamlessly across region seams without reloading or losing connections. Done (#256, #269): in `tests/traces/live-away.jsonl`, the default viewer's camera stays on the western ridge while unpinned regions around the pass are evicted. The working bakery alone stays pinned with all six carriers idle, a bread carrier changes region off camera, the clock never pauses for streaming, and the plot1 store reaches four loaves before the camera returns.
- [x] **Walkable crossings and terraces:** Fit a timber span and a masonry arch to sloping banks. Connect paved landings, retaining walls, graded cart approaches and pedestrian stairs to the upper gate. Deliver across a deck spanning a region seam while querying flow beneath it. Done (#348, #353): in the default valley a retaining wall holds the step below the upper gate, with a graded cart ramp around a flight of stairs between paved landings. A stone bridge on a low arch, chosen because its arches fit the river and the banks, carries flour over the river and over a region seam. In `tests/traces/live-crossings.jsonl` a player draws a second road with a timber bridge over the same seam; bread comes back over it, and undo waits until its carrier is off. The water under it answers the same flow query as before it stood. Of the 24 settlements generated from seeds 60–109, 5 get a terrace and 6 a stone arch; falls that leave no room for a ramp beside the stairs get no terrace.
- [x] **Placement preview & route feedback:** Preview a future building, wall, gate, or store in the viewer before committing, showing doorway connections, loaded access, and any route obstruction; cancelling leaves the live map unchanged. Done (#347): in the default valley, Place, Move and Refit preview the building, clearance, steps and loaded path, and Draw road, Wall and Gate preview each click. Blocked ghosts are hatched, with the reason at the cursor. `tests/traces/live-wall-tools.jsonl` previews a wall that would cut the street, cancels a line with the map unchanged, builds the wall with a gate on the road and fits a gate to the palisade.
- [x] **Live layout:** Place, move, rotate, resize, change a site's role or leave a vacant plot. Toggle road connection separately, adjust widths, draw or pin major roads and refit only affected connectors. Report route status and close/reopen a bridge or gate during play. Done (#352, #360): in the default valley, place, move, refit, vacate and undo during a delivery; change a role, take up or lay a door path, and draw, repave, pin or bend roads, each previewed except pinning. Buildings turn to any angle and line up with the street; in `tests/traces/live-turned.jsonl` a bakery turned to a slanted lane still receives flour and sends out bread. Gates, roads and bridges close and reopen; a closure that would strand flour is refused.
- [x] **Scene and location controls:** Switch between kit comparisons, named valley views and free camera. Pan, orbit and zoom around the pointer with a collapsible inspector. Return to the live valley without restarting it. Done (#350, #356, #362): in the default valley, zoom at the pointer from a doorway to the whole valley, go to any place by its pin, its name on the Map panel or an edge arrow, and hide the interface with H. F9 opens the Scenes menu: the Terrace, and every building, wall and crossing kit side by side, read from the kit files, named, with its stated limits on a card. In `tests/traces/live-scenes.jsonl` a player compares building kits at noon and dusk, then walls and crossings, and returns to the valley at the tick they left, where the delivery carries on.
- [x] **Integrated night lighting:** Replace `--emission-fixture` with window, hearth, street, bridge and gate lights that illuminate nearby walls, scatter through mist and reflect on wet stone. Keep the queue and approach readable outside the brightest pools. Done (#378, #383): in the default valley windows, hearths, door lanterns, gate and bridge lamps and yard lamp posts light the walls, ground, carriers and mist around them from dusk to dawn, and houses, walls and carriers shadow them. After the afternoon shower the wet street, its puddles and the paving by the stairs mirror them. The gate, the queue before it and the bridge read by lamplight, and the ground between the pools stays readable. `tests/traces/live-lamps.jsonl` compares the town and the bridge at night with the lamps on and off.
- [x] **Rain, shelter and wind:** Drive grass, trees, garments, awnings, smoke and swells from one wind field. Slant rain with the gusts. Darken exposed stone, form puddles and rain rings, and keep sheltered ground dry even when the camera hides the roof. Retire `--rain-fixture` and `--wear-fixture`. Done (#383, #386): in the default valley an afternoon shower clouds over, rains and dries off with the clock. Rain falls only where nothing stands over the ground, darkens it, and fills and rings puddles; under roofs, canopies, decks and crowns, and in the lee of walls, it stays dry, also with the roof lifted. One wind, part of the day's weather and three F6 rows, sends the same gusts over the grass, crowns, river swells, awnings, hanging signs, clothes and chimney smoke, and slants the rain. A chimney smokes only while its hearth stands and burns.
- [x] **Structural damage & breaches:** Use real hinges and support links for props, buildings, walls and gates. Distinguish a cutaway from an opening or breach. Removing a support drops only dependent parts, updates collision, light, shelter and sightlines, and changes affected routes. Retire `--support-fixture`.
  - *Done.* Default valley: any part of a wall, gate, building, stall, barrel stack, sign, well or lamp post breaks from its menu and drops only what rested on it, across pieces too (a sign with its wall); collision, light and rain follow, a breach takes a road, deliveries reroute live and undo mends it; lifting a roof only hides it.
- [x] **Player-facing work & muster controls:** Expose pause/speed, clicking a worker/building to inspect stock/orders, and issuing a simple reassign/muster order in the default viewer.
  - *Done (#380).* Default valley: pause, step and play at 1, 2 or 4 times the pace; click a building for stock, or a carrier for what they carry, for which order and what they wait for; take them off the job, send them to a building or a point on a road, where they wait beside it, and call them back to work; the custody list (F7), Restock and Order.

**Art source (decided):** generate the art in code. Build part geometry, atlases and material maps from seeded recipes in the engine, not from an asset pack or authored model files. Every recipe keeps the same painted scale across the kit.

---

## Finish: after the first siege day

These items change the picture or the editor, and no decision of the siege day waits on them. Pick one up after the final gate passes, or earlier when a stand-in hides something that the player must read.

- [ ] **Painted, modular 3D kit:** Generate painted atlases and material maps at [16 px/m](engine-direction.md#3-asset-construction-and-the-painted-surface). Fit shared, instanced parts to seeded plans: stone bases, timber bays, plaster, arched windows, chimneys and tiled roofs over rectangular, round and joined wings. Use the same parts for picking, shadows, shelter and support.
  - *Partly.* Default valley: nine houses and three workshops use joined rectangular and round wings, dimensioned vented crowns, hoist gables and banded stacks, with kit-driven roof joinery and seeded domestic roof courses. Missing: painted atlases (each finish is one repeating 64 × 64 generated tile).
- [ ] **Light and material depth:** Preserve clay, slate and pale masonry through sun, shade and mist. Combine linear HDR lighting, authored exposure, warm glow, indirect light and grounded shadows with reusable finish layers. Keep painted surfaces stable in motion.
  - *Partly.* Default valley: soft sun shadows, bounce light, exposure that follows the light, haze and mist, and sky light dimmed under roofs and crowns, warm light from lamps and hearths; clay, slate and limewash keep their hue through sun, shade and mist; 8x MSAA (where the GPU has it; F4 shows the count) cuts edge crawl in motion by about a third. Missing: an HDR colour target, highlights, and high-contrast edges that hold still in motion: they still step, only less.
- [ ] **Live graphics controls:** Compare individual effects on the same street without reloading. Extend F4 to show their cost. VSync and optional 120 Hz interpolation must leave 60 Hz simulation, orders and cargo unchanged.
  - *Partly.* Default valley: F8 switches seven effects live without changing the simulation, and F4 shows GPU time per scene pass. Missing: cost per effect, a VSync toggle and 120 Hz interpolation.
- [ ] **Inhabited ground:** Fit striped stalls, a fountain or well, signs, barrels, produce crates, woodpiles and flowers around clear doors and worn paths. Blend grassy verges into rock, leaf litter and layered broadleaf and conifer crowns. Show sapling, mature, bare and stump forms.
  - *Partly.* Default valley: barrels, crates, woodpiles, stalls, trade signs and flower tubs around clear doors. Missing: a well or fountain (wells are placed at street junctions, and the default valley has none), verges, rock, leaf litter, layered crowns, and sapling, bare and stump forms.
- [ ] **Water in motion:** Show the bed through refracting shallows, deep blue-green pools and rippled reflections under the arch. Carry current over a curved lip to white impact foam. Feed a turning timber wheel through a raised millrace; its motion must agree with the water supply.
  - *Partly.* Default valley: current streaks follow the channel, shallow water shows the textured bed and a stone-lined race drives the waterwheel. Missing: refraction, reflections, falls, foam and a raised millrace.
- [ ] **Watershed to gorge:** Replace grid-aligned channels and flat impoundments with winding tributaries, wooded slopes, exposed cliffs, falls and pools. Preserve a calm reach (≤ 0.15 m/m grade) for the crossing and mill, separate from the drops. Use the same hydrology for the millrace, visible flow and water queries.
  - *Partly.* Default valley: a winding river, forest stands and a graded street at a calm mill bank; the race and crossing use the same solved water. Missing: cliffs, falls, pools and a gorge.
- [ ] **Seeded world editing:** Preview seed, relief, rainfall and landscape age; place vistas, old roads and former settlements. Inspect heatmaps and paint local inputs. Apply edits in order: land and drainage → sites and routes → ecology and wear. Undo, reset and export the plan separately from the play save.
  - *Partly.* Default valley: Next previews a seed with separate bank and inland parcels, falls back to a dry pass or explains why the river failed. Commit, undo and reset land edits; inspect heatmaps and paint rain. Missing: plan export from the streamed valley, vistas, old roads and former settlements.
- [ ] **Seasonal planting and patches:** Preview four seasons, plant or prune individual trees and change their condition. Draw and restyle vegetation areas with visible boundaries, density and soft edges. Preserve road clearance, authored choices and tree identity across edits and streaming.
  - *Not started.*
- [ ] **Time and weather panel:** Scrub the clock, set day length and tune sun/moon, sky, lamps, mist, clouds, rain, wind and sound independently. Toggle birds/bats and insects/particles without stopping weather.
  - *Partly.* Default valley: once played, the clock runs until the player pauses, with or without a delivery, at a day length the player sets, and F6 scrubs it and holds sun and moon, sky light, lamps, exposure, mist, haze, cloud, rain, wet ground, the wind or the river's sound while the rest follow; rain and wind are heard from the same weather. Missing: the bird and insect switches.
- [ ] **Environmental audio:** Add river proximity sound and shelter-aware rain sound (muffled/dry under a roof, open outdoors) driven by the same environment state.
  - *Working.* Default valley: original sampled river follows solved fall, current and camera distance; rain follows actual intensity and physical shelter, also with roofs lifted, wind follows the weather and sparse countryside changes at dusk. F6 river, global sound and volume still work; pausing or hiding the interface leaves ambience playing ([listening trace](../tests/traces/live-listening.jsonl)).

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
