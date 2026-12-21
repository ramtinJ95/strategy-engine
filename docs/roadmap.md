# Engine roadmap

**Current: Phase 2 — procedural asset construction.** Every ward now
uses the building kit. Trees share full and coarse templates; buildings
now skip [hidden rooms](testing.md#building-visibility) but still use
[separate copies](testing.md#separate-building-copies). Next, follow a
[delivery on one working street](testing.md#read-a-working-street) with
the roofs on. Can you recognise the mill even when its sails are edge-on?
Use that street to compare part reuse, then check the forest transition.

**Game development: not ready.** Crowd trials and a two-level crossing
work on resident maps, not the streamed landscape. We can compare two
resident deliveries at the same tick and [save and resume a short
delivery](testing.md#save-and-reopen-a-short-delivery) in a private slot.
We start building the game when the systems pass
[one riverside settlement test](#when-the-engine-is-ready).
That includes [replacing a gameplay controller](#7-gameplay-scripting)
while a delivery is under way.

This page owns priorities, dependencies and completion decisions. The
[engine brief](engine-direction.md) owns technical and artistic targets;
the [verification guide](testing.md) owns commands and measurements.
The [game design](design.md) explains why these capabilities matter.

| Order | Milestone | Status | What it unlocks |
| --- | --- | --- | --- |
| 1 | [World architecture and streaming](#1-world-architecture-and-streaming) | Passed (camera travel) | A large map with a bounded working set |
| 2 | [Procedural asset construction](#2-procedural-asset-construction) | In progress | Reusable parts, footprints and entrances for world generation |
| 3 | [Terrain, water and navigation](#3-terrain-water-and-navigation) | Foundations only (resident crossing) | A connected riverside settlement |
| 4 | [Rendering and environment](#4-rendering-and-environment) | Foundations only (resident time) | Readable streets in motion, weather and darkness |
| 5 | [Physics, animation and population](#5-physics-animation-and-population) | Foundations only | A living settlement independent of the camera |
| 6 | [Persistence, tooling and performance](#6-persistence-tooling-and-performance) | Foundations only (private slots for short resident delivery journals) | A reproducible test of the whole engine |
| 7 | [Gameplay scripting](#7-gameplay-scripting) | Foundations only (binding tests) | Change game mechanics during play without recompiling the engine |

**Planned** means no implementation exists yet.
**Foundations only** means individual capabilities work in isolation.
**In progress** marks the current integration work. **Passed** requires
evidence for the stated exit checks. Add stable identities, save coverage,
agent controls and performance measurements with each system.

## 1. World architecture and streaming

**Exit checks (passed):** travel more than 3 km on the
[long crossing](testing.md#cross-three-kilometres) with at most 25 resident
regions and less than 4 MiB of resident static geometry. Return Home and
match the original scene pixel for pixel.

**Progress**

- [x] Travel over 3 km with at most 25 regions and under 4 MiB, then match Home exactly (#43, #51)
- [x] Share terrain edges and reopen distant saves across large bakes (#41, #43)
- [x] Jump between survey views and compare geometry and shadows with the full map (#42)

**Evidence:** the release replay travelled 3,168 m across a 3,072 m square
and peaked at 25 of 4,096 regions and 2,392,620 bytes of region data
with [shared trees](testing.md#compare-tree-detail). The same pan across
[the river](../scenes/long-river.jsonl) peaked at 25 regions and 2,940,248
bytes. Both returned to identical Home scene textures (not the changing
survey counters or F4 overlay). Run this release-only test
explicitly when changing streaming. The local verification pass
checks the smaller survey, not the long crossing.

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

**Progress**

- [x] Build the street from a JSON kit with shared 16 px/m finishes (#46, #47)
- [x] Replay a seed, match slider and command edits on reload and reject invalid edits (#47)
- [x] Check paired doors under load, roof joints, shelter and planted entrance sight lines (#47)
- [x] Keep routes clear under overlapping crowns (#45)
- [x] Share tree geometry across resident and streamed pages (#51)
- [x] Reduce distant tree triangles in both passes and check the page switch (#53)
- [ ] Confirm tree rendering times on a quiet machine (timing provisional)
- [x] Fit every ward and forecast both loads to all 112 forest entrances (#52, #54)
- [x] Plant once against finished buildings and preserve saved planting (#54)
- [ ] Confirm generation times on a quiet machine (timing provisional)
- [ ] Check the replanted forest approaches with roofs on (human check)
- [ ] Decide which saved plans must keep single-door geometry (owner decision)
- [ ] Retire the temporary Street opt-in and single-door branches
- [ ] Compare village roof colours and the loaded mill approach (human check)
- [ ] Choose height steps with instancing and measure moving quads separately
- [x] Measure separate building copies and cull hidden buildings and rooms per pass (#52, #56)
- [ ] Revisit buried faces after choosing a reuse design
- [ ] Decide whether to use painted facades (owner decision)
- [x] Replay grain to bread on the planted street and capture four directions (#60)
- [x] Automate the working-street delivery and stock checks (#61)
- [x] Check both carriers, balance every handover and replay rejected commands on the working street (#69)
- [x] Reject a convoy order on a moving working-street lane (for example a release on an unheld lane at tick 360) and compare the remaining delivery (#91)
- [x] Replay `avoid` on a moving, unheld working-street lane in the rejected-commands test (refused with `hold the convoy before diverting it`) and credit `Grid::occupied` beside `Leg::turn_space` in the corner-wait comment (#125)
- [ ] Test the mill cap, oven yard and loading canopy one cue at a time
- [ ] Find the mill, bakery and store and trace the delivery from four sides without labels (human check)
- [ ] Compare the canopy and cupola and approve the store colour (human check)
- [ ] Compare part reuse at three town stops and recheck joints and loaded clearance
- [ ] Judge crowns, shadows and roads through the live forest zoom (human check)
- [x] Distinguish a camera cutaway from a physical roof edit (#47)
- [ ] Show lower building geometry bytes and fewer distant triangles; record draws and uploads
- [ ] Find the mill and trace its approach in the unlabelled forest town with roofs on (human check)

**Steps, in order:**

1. **Street verified.** [Drag the wall slider](testing.md#reroll-one-street)
   and issue the same command. Both plans reload with the same paths.
   The [kit tests](../src/kit/tests.rs) check rejected edits during travel,
   independent landmarks and roll lists, roof coverage and a loaded
   0.8 m passage through the paired doors, including turns at the setback.
   The [assembled geometry tests](../src/geometry/assembly.rs) sample
   17 layouts at eight door angles by default. The local pass runs all 4,968 layouts,
   4,096 translated assemblies, 49,152 translated opening-limit cases and
   21,614,112 rain probes in release mode, including first contact at
   the glass joints. The [roof checks](../src/geometry/assembly/envelope.rs)
   clip the wall and trim against the tile slopes and verify the corners
   and gable seams on 1,280 flat and raised assemblies.
   On the [planted street](../scenes/street-verge.jsonl), the
   [forest tests](../src/generate/forest.rs) check crown clearance and
   7 m sight lines at all seven entrances after rerolls.
2. **Tree reuse and distant detail measured; visual check open.** At the
   [forest edge](testing.md#walk-under-a-roadside-tree), crowns overlap
   above clear paths. Resident and streamed oak and fir pages use
   [full and coarse templates](testing.md#compare-tree-detail) with the
   same bounds. The 240 trees take **62,740 bytes instead of 958,176**,
   including fixed costs. Vary and reset one tree: each uploads 1,664 bytes.
   At 320 m and 960 × 600, the trees alone fall from 35,724 to **24,426
   triangles per pass**. The last pages switch at 255 m, saving 10,302 of
   those 11,298 triangles. With the same crown positions, dropping
   redundant faces changes neither colour nor shadow depth in the
   [page switch test](../src/render/tests/vegetation/distant.rs).
3. **Town fitted; reuse next.** The [forest walk](testing.md#walk-the-kit-town)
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
   - Retire the temporary `Street` opt-in and the `fitted` branches in
     `house.rs` and `landmark.rs` once other recipes and saved plans no
     longer need the single-door geometry. This awaits an owner decision
     on saved-plan compatibility. Compare village roof colours and the
     [loaded mill approach](testing.md#haul-crates-through-a-tight-entrance).
   - Choose height steps alongside instancing. At 1 cm intervals the
     house rolls alone allow 26,136 wall/rise pairs per footprint.
     Measure the moving quads separately: they need ordered face corners
     for local texture coordinates, even when closed.

**Building detail: fewer submitted triangles, no reuse yet.** The
`9b4bf2b` seed-17 regional forest census found 232,752 building triangles
out of 264,820 in the camera pass (**87.9%**). Walls and windows alone
account for 169,152 (**72.7%** of buildings). With the same roofs,
[per-pass building and room visibility](testing.md#building-visibility)
now saves **22,752 camera and 12,000 shadow triangles** at regional zoom
at noon with
no extra draws or changed colour or shadow samples in the checked views.
Street and settlement still cost extra draws, now bounded at two extra
per building page per pass with roofs on. Resident bytes are unchanged;
timings show no consistent gain. Keep the contiguous room ranges
when comparing the two reuse designs.

Defer buried faces until the reuse design is chosen: an index stream can
skip individual faces, whereas instanced boxes need different face masks.
A painted facade is a separate **owner decision**, not a visibility fix.
The trial saved 209,376 triangles per pass but changed 14,102 / 30,724
colour pixels at 960 / 1440 width, 1,675 / 3,426 coverage pixels and
56,075 shadow texels on that forest view. It replaced open entrances with
dark marks. Neither trial is enabled.

**Next checks, before adding more building types:**

1. [Read one working street](testing.md#read-a-working-street). Try a
   distinctive mill cap, a bakery oven yard and a store loading canopy.
   Change one cue at a time. Can someone identify all three from four
   directions and trace the delivery without labels? Compare the canopy
   with the existing slate cupola before deciding on a store colour.
   The [replay](../tests/agents/working_street.rs) pins delivery times and
   stock; recognition still needs a person to judge the unlabelled views.
2. Keep the working street as the fixed visual reference. Measure uploads
   for one door opening or one reroll. Compare [shared parts](engine-direction.md#3-asset-construction-and-the-painted-surface)
   with separate copies at the [three town stops](testing.md#separate-building-copies) (112 buildings).
   Keep the design, roads and trees fixed. Measure bytes, uploads, draws,
   triangles and frame times. Repeat the joint and loaded clearance checks.
3. Check that the cues still work in the unlabelled forest town. Judge
   crown shape, shadows and road readability in motion at the
   [forest transition](testing.md#compare-tree-detail).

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
[Authored and generated roads](testing.md#put-two-roads-through-the-same-vertex)
carry a surface through paths, junctions and returned itineraries. Even with
an explicit shared vertex, [ore travels below and above it via the stairs](../tests/terrain/roads.rs)
rather than switching floors there. These are authored ridge crossings,
not generated caves or streamed navigation. In the [stairless trial](testing.md#deliver-across-a-level-rim)
a crate goes from one flat bank to the other over a lower road. Both
walkers arrive at tick 720. [Closing either link](../tests/terrain/grade.rs)
leaves the bank in place but disconnects the delivery.

A grade link can also reach the [plan terrace](testing.md#walk-from-a-terrace-onto-a-deck)
at a declared flush north face. The deck owns the shared edge. Moving the
stairs into the landing fails without stopping the delivery. Other bases
still need more than 0.5 m of separation. A rim cannot yet meet relief.
A single [141 m diagonal road](testing.md#walk-a-hill-road) can cross
both dry ridges. The walker and a reloaded traffic lane arrive on tick 4,462.
A [retained dry approach](testing.md#walk-onto-a-dry-landing) can now
raise a level landing by up to 2 m without cutting the hill or moving
plots. Picking the exposed lip at its exact height now agrees with
walking on it. The next check is a dry crossing on two fitted end seats.

A [resident river](testing.md#follow-a-spillway-downstream) cuts
below the hills. [Lake bays](../scenes/river-lake.jsonl) share the level
of their connected saddle, not the nearest bend. The river reaches a
[receiving basin](hydrology.md) below the dry ground, or the edit fails.
Change one spillway to alter current and bank wetness without moving
the lake shore over native ground. The [measured current](hydrology.md#release-and-speed)
follows the channel, not the bays. [Streamed samples](testing.md#follow-water-across-region-edges)
match the resident field at every station and across a four-region corner
at both releases. A reopened lake also matches on both sides of a seam.
The survey is read-only. Walkers cannot cross the channel.
An opt-in Highlands package can return an itinerary before the camera
loads either endpoint. The itinerary alone does not check clearance.
Solo walks and traffic lanes check the route once. A held shuttle and
opposing walkers can finish with the camera elsewhere. Delivery crews
keep their cargo and right of way when both endpoints leave the view.

At a region edge, walk on the deck and query flow beneath it at the same
point. The pass still assumes dry, level ground at zero.

**Progress**

- [x] Generate resident slopes, cross terrace stairs and connect roads automatically (#29, #13, #4)
- [x] Cross above a tunnel without switching levels and deliver via stairs (#50)
- [x] Keep authored and generated routes on their surfaces through shared vertices (#55)
- [x] [Walk a saved road across gentle dry relief](testing.md#walk-a-hill-road) and reject an unsafe width (#76)
- [x] Start the single-native-road test with an ordinary road already present and check the first native road is unchanged immediately after refusing a second ID (#104)
- [x] Pin all three relief profile limits: accept exactly 4,096 points and refuse 4,097 (#104)
- [x] Follow relief per native leg so an unrelated road cannot break a flat 4,095-waypoint trip (#104)
- [x] Guard the 21-vertex `clip_face` capacity under floating-point rounding; fuzz nearly collinear and tangent roads with fixed seeds (#104)
- [x] [Explain and test the 2,048-cell paint window](testing.md#walk-a-hill-road) at 45° and along an axis (#104)
- [x] Space the three close cuts in `native_road_compares_close_cuts_to_the_last_retained_waypoint` on binary-exact offsets of 2⁻²⁷ m (#137)
- [x] Pin the inclusive `<= EPS` merge boundary in `Routing::between_with` with two route cuts exactly 10 nm apart (#137)
- [x] Make `native_road_compares_close_cuts_to_the_last_retained_waypoint` fail on its own when a cut is kept for being far from either neighbour (#169)
- [ ] Remove or test the `p.level == q.level` guard in the `between_with` merge loop: stair and grade landings are at least 2 m apart, so no committed route reaches it
- [x] Test the hill-road paint budget at exactly 4,096 and 4,097 triangles (#169)
- [ ] Wire `Navigation::native_road()` when a navigation version carries native roads or supports streamed motion
- [x] [Count swept cells instead of the bounding box](testing.md#walk-a-hill-road) for diagonal hill roads; test the 2,048/2,049 boundary and a 3 × 683 strip (#176)
- [ ] Make the row oracle in `native_road_rows_match_a_separating_axis_over_the_entire_box` use the same open boundary as `road_rows`, or comment why closed is safe (202 of 200,000 fuzzed strokes at width 1 - 2e-8 on integer 45 degree strokes disagree harmlessly)
- [ ] Comment why the `expect` in `road_rows` is unreachable (1e-8 padding against about 2e-12 rounding at 10 km) and add a work counter so painting the old full box instead of the rows fails a test (mutation G9 is caught only by cost)
- [ ] Check the 2,048-cell and 4,096-triangle limits on longer routes before moving hill roads to larger maps
- [ ] Carry a road over water between sloping banks
- [x] [Find a dry crest](testing.md#find-a-dry-crest) and its uninterrupted cover on generated relief (#95)
- [x] Resolve [overlap owners and complete landing pairs](testing.md#deliver-across-a-level-rim) for walking from the same crossing data as the graph (#117)
- [x] Extend `stairs_require_their_own_pair_of_levels` with a deck-to-deck leg `["a", "b"]`, a descent on the owner’s own stairs and a successful climb on `b` (#163)
- [x] Report `unknown level` rather than `no connection` in `World::transition` when `from` is known and `to` names an unknown non-ground level (#163)
- [x] Assert the offending ID in the `unknown level` error and align the wording with `World::surface_at` (#163)
- [ ] Build the streamed forecast's `point outside span … or unknown level` text from the same helper as `World` (src/regions/physical/forecast.rs:147 is a third copy)
- [ ] Reconcile the stair edge and opening at `center: [-1,0]`, `opening_width: 3.6`, `stair_x: 2.05`: `[0.7999999999999998,7]` admits both ground and a tread
- [ ] Cross a generated cave and ridge at the same point without changing levels
- [x] [Synchronize the dry crest and flat walks](testing.md#compare-the-ridge-and-flat-walks) in separate worlds (#94)
- [x] Explain or relax the last-bit pins in `tests/terrain/crest.rs`: the unsplit walk's `z = 2.22e-16` at tick 120 (a lerp rounding at the grid cut, not geometry), `x = 22.000000000000004` at tick 121 and the two-ULP nudge in the start `z` (#122)
- [x] Pin the resident route results that streamed crossings must match (#59)
- [x] Build the exact route graph from [owned, ordered roads and links](testing.md#compare-resident-and-streamed-routes) (#70)
- [x] Bake and reopen [keyed Highlands navigation](testing.md#compare-resident-and-streamed-routes) (#81)
- [x] Bound [keyed graph construction](testing.md#compare-resident-and-streamed-routes) before allocation (#188); next, round-trip authored roads and door paths without changing route order
- [ ] Test the spatial index charge independently of the 64-bit byte pins in `network::preflight` (G2)
- [ ] Check arithmetic in `Counts::bytes` before a future format can exceed the 32-bit range
- [ ] Pin the explicit reserve in `push_id` even when standard vector growth gives the same result
- [x] Pin the `sites.plan` type guard even though a missing site and a wrong-type plan both return `missing navigation site` (#154)
- [ ] `navigation_site_plan_filters_blob_before_lookup` relies on the owner-cover check running after the `nav_lines` loop: if cover were checked first the duplicate would give the same message without reaching the `sites.plan` type guard
- [ ] Compare `navigation.recipe` with `source.recipe` under `COLLATE BINARY`
- [ ] Bound type and byte length of every package column before reading it when a package is opened, beyond the navigation section
- [ ] Reject a second `navigation` header row with a plain package error instead of `QueryReturnedMoreThanOneRow`
- [ ] Make the reopened graph comparison use the actual roads, stairs, crossings and site opt-outs so it distinguishes “disconnected from roads” from “no connected path”
- [x] Compare a disconnected or unreachable endpoint pair through the reopened graph; all tested four-home Highlands layouts are connected (#139)
- [x] Pin span ID order with three spans whose IDs do not follow their positions, and pin the duplicate-point route as literal waypoints (#90)
- [x] Evict and reload the regions along a [cross-region route](testing.md#compare-resident-and-streamed-routes) without losing or adding connections (#101)
- [ ] Describe `RoutePoint.level` as the level the waypoint is on, not the level to follow there, especially at ascending stair or grade landings and the final door
- [x] Test that streamed `route` accepts 64-byte IDs and leaves the session unchanged after `Stream::execute` rejects identical endpoints or unknown IDs (#139)
- [ ] Observe worker requests and probing state after a refused streamed route: `Inspect` does not show them
- [ ] Remove `op: "route"` from `--scenario --schema` or document why it is advertised when scenario surveys open with routes disabled
- [ ] Align refusal order for malformed route IDs: JSON Lines checks IDs before `route requires --regions --navigation` or `package has no navigation section`, unlike `Stream::execute`
- [ ] Remove the unused `actual.paths` copy in `compare_with` or query it
- [x] Make `--lib network` catch a start path tagged with the wrong level in both directions across the ridge stairs (#137)
- [x] Check the last waypoints’ level in `start_path_keeps_its_own_level_before_the_stairs` too (#163)
- [x] Match [resident surface, water and sweep results off camera](testing.md#probe-physical-terrain-and-obstacles-without-a-camera) with a bounded simulation cache (#120)
- [ ] Include `Reading` and `Impact` reply definitions in `--regions --schema`
- [ ] Preserve the cached page when a replacement exceeds its budget, or document why a failed load evicts it
- [ ] Check the cell index bounds with `debug_assert!` in `mark`
- [x] Count the incoming page in `stats.peak_pages` even when site decoding or assembly fails (#218)
- [x] Pin that a streamed sweep with exactly 4,096 contacts succeeds (#154)
- [x] Explain in `sweep_region` and the testing guide that streamed sweeps omit `level` while baked packages have no spans (#154)
- [ ] Count aborted decodes in `peak_bytes` and refused visits in `peak_work`, or document why not
- [x] [Forecast one body across streamed regions](testing.md#forecast-a-crossing-without-loading-the-view) without starting a trial or loading the view (#146)
- [ ] Test that duplicate `route` keys are refused before reading the second value, so removing `self.route.is_some()` in `src/regions/decode.rs` fails
- [ ] List `route` in the unknown-field hint for `forecast`
- [ ] Report `unexpected route outside forecast` before checking the shape of `route` on other operations
- [ ] Give `route: {}` the error `expected a route object with a single key`
- [x] [Skip resident query payloads](../src/main.rs) without buffering them and [limit command lines to 2 MiB](testing.md#run-a-session) (#161)
- [x] [Test that malformed `travel` and `step` lines keep their decode error](../tests/cross_region_routes.rs) on the streamed forecast path (#161)
- [ ] Pin that only the exact key `op` selects the resident-query fallback: `{"Op":"fingerprint"}` on `--drive` must keep the original decode error (mutation N4 survives)
- [ ] Add a field-before-`op` case to `ambiguous_or_incomplete_queries_keep_the_decode_error` (draining after the first unknown field is caught only by the peak test)
- [ ] Make adding an `Action` variant without updating the streamed `Operation` decoder a compile-time error
- [ ] State the 64-byte ID and 2..4,096 point limits for `forecast.route` in `--regions --schema`
- [x] Reject a stale forecast in `Request::compile` before checking speed or visiting the first page (#218)
- [ ] Exercise contact-budget refusal through `Forecast::run`, not only `Query::visit`
- [ ] Name a test in `tests/cross_region_routes.rs` so the `forecast` filter runs the streamed comparison
- [ ] Include the `Motion` reply definition in `--regions --schema`
- [x] [Step one walker across unloaded regions](testing.md#step-a-walker-across-unloaded-regions) on the same ticks as the resident walk and refuse conflicting saves (#167)
- [x] Test that a failed save after arrival keeps the finished walk and a later successful save clears it (#177)
- [x] Test that `step` refuses a `route` field in either field order (#177)
- [ ] Decide whether `unexpected route outside forecast` should also name `travel`
- [x] Unit-test the page-budget, work-budget and stale-revision refusals of `travel` without replacing a live walk (#199). Stdin reaches the profile limit before the budgets and cannot supply a stale revision
- [ ] Show that every generated building’s outward-swinging doors stay inside its baked navigation cover throughout opening
- [x] Match [opposing traffic and a held shuttle](testing.md#run-opposing-traffic-off-camera) to resident waits and arrival ticks across unloaded region boundaries (#177)
- [x] Add a cargo shuttle to `profiles_are_shared_and_rejection_is_atomic` so the return-leg width shows in the profile count (#192)
- [x] Send `avoid` to a streamed lane that is not held and pin which refusal comes first (#192)
- [x] Reject stale streamed `traffic` before checking trip counts or visiting the first page (#218)
- [ ] Test the page-budget and contact-budget refusals of streamed `traffic`
- [x] Extend the streamed zero-allocation test with hold, release and `step_census` (#192)
- [ ] Add `Traffic`, `Census` and `Resident` reply definitions to `--regions --schema`
- [ ] Say `--navigation` in the no-navigation replies of `convoy`, `census`, `resident` and `lane_distance`; name `step_census` rather than `step` in its refusal
- [x] Match [supply grants, stock and custody across an unloaded pass](testing.md#deliver-stock-across-an-unloaded-pass) to the resident trial (#191)
- [x] Test `restock` and `reorder` with no trial and during a solo walk (#201)
- [ ] Check goods IDs, matching crews and station input counts before earlier requests trigger page reads; only the plan-size checks run up front
- [x] Extend the streamed allocation test past the 4,096-event custody ring and count dispatch after `restock` and `reorder` (#214)
- [x] Pin the streamed unknown-field refusal for `{"op":"supply_plan","x":1}` (#201)
- [x] [Import a dry crossing](testing.md#import-a-dry-crossing) and match both levels, stair delivery and custody across a four-region corner (#212)
- [ ] Carry a running clock through a crossing and match the resident plan fingerprint after each step; import currently requires fixed time
- [ ] Avoid buffering non-route payloads twice in the crossing decoder (review: a 46 MB line with an unknown tag peaked at 1,283 MiB versus 58 MiB resident)
- [ ] Align crossing and resident error wording for invalid command lines, or document deliberate differences
- [ ] Derive the 0.22 m centre offset and the two ore deliveries at ticks 2,551 and 3,151 by hand, not just from replay pins
- [ ] Verify the crossing plan fingerprint against the assembled pages if accepting packages without a trusted import receipt; the revision checks integrity, not authenticity
- [ ] Close the check-then-open window in the four regular-file readers (fixtures, slots, region identity and crossing): open with `O_NONBLOCK | O_NOFOLLOW` and check the opened file
- [ ] State the minimum Rust version: `--no-default-features` now needs 1.91 for `Path::with_added_extension`, up from 1.89; default builds already need 1.95 for `egui`. The repository declares no minimum.
- [x] Join a road to a deck at grade without stairs (#57)
- [x] [Turn a stairless ridge](testing.md#turn-a-ridge-a-quarter-turn) over an east–west passage (#68)
- [x] [Deliver between north and south banks](testing.md#turn-a-bank-delivery) over a lower road (#72)
- [x] [Walk from a terrace onto a deck](testing.md#walk-from-a-terrace-onto-a-deck) through a declared north rim (#80)
- [x] Remove `f32` inverse-matrix drift from pick rays so exact picks match `surface`, `shelter` and `sweep` at grade rims, turned rims, terrace edges and terrace rims (#100)
- [x] Keep `pick` aim and ground in `f64`: an aim exactly at a shared rim (`t = 1`) names the `surface` owner; [aims just above or below the top](testing.md#walk-from-a-terrace-onto-a-deck) can still name the other owner at the rounded point (#150)
- [x] Check `pick`, `sweep`, `surface` and `shelter` at the standalone terrace edge in `scenes/crossing.jsonl` and the [adjacent floats](../src/render/camera.rs) on either side of `z = -3` (#193)
- [ ] Move `Camera::plane` (pan, zoom, minimap) onto the analytic `f64` ray or document why it keeps the `f32` inverse
- [x] Try another portal when `auto_roads` drops a connector at the terrace rim; test a shelf site at `[-8,-13.25]` with `stair_x: -12` and `north_terrace_x: -5` (#112)
- [x] [Shorten straight rim retries](testing.md#retry-a-terrace-landing) without losing a junction. Existing plans can generate different roads; extra walking for any door pair or door to landing must not exceed the pavement saved (#186)
- [x] Pin 416 projections on the eight-house shelf: repeating the door check after each shortening (N14) gives the same roads but takes 864 projections (#186)
- [x] Pin the original portal-only retry: a shelf house beside a shorter authored spur got the 10 m stair connection (#125)
- [x] Assert that `generated_roads` is empty after the authored `short` road fills the gap to the spur (#139)
- [x] [Reuse the router across rim rejections](testing.md#retry-a-terrace-landing) while the roads are unchanged; bound solves on an eight-house shelf (#171)
- [x] Pin the gated-yard retry: both side entrances join the new gate road after their first solve fails (three roads, not one) (#186)
- [x] Explain that the route heap prices equal bounds first to preserve eager solves, not to choose the right winner (#186)
- [x] Pin ten solves on the eight-house shelf: invalidating on the full landing price alone (M6) takes fifteen solves for the same roads (#186)
- [ ] Bound the shared-router footprint clips on terrace shelves: 5 of 499 generated shelves did up to 1.74 times the clips of c6d6b06 although the total fell
- [ ] Check whether shortening rim retries during the auction instead of afterwards (N9) repeats work on the eight-house shelf even when the roads match; pin the extra work if reproduced
- [x] [Normalise decimal flush faces](testing.md#decimal-terrace-faces) like heights: `center: [0,0.2]`, `size: [16.2,12]` and `edge_z: -7.9` (#108)
- [ ] Draw the SVG preview’s south edge from the span bounds; the rectangle starts at the resolved north face but takes its height from `world_size`
- [x] Test an unattached east–west span beside a terrace when its north face matches `edge_z` in whole-centimetre arithmetic (#163)
- [ ] Check the 4 m shoulders at a resolved rim: `opening_width <= size[0] - 8` uses the authored length, not the resolved length
- [x] Pin the limits of decimal face resolution: only the north face attached to a terrace uses the declared edge; free faces still use the binary size (#163)
- [x] Resolve the plan through `Spans::new` in `terrace_rim_grades_run_north_then_south` so the test also holds on a decimal terrace (#163)
- [x] Pin north before south in `Crossing::grades` and the position of `north_terrace_x` in the `Span` fingerprint encoding (#100, #125)
- [x] Assert the pick's ground point and elevation beside the terrace rim (about `[1, z]` and 3.6) so a side-face hit cannot pass (#100)
- [x] Document and pin the original north terrace rule: it accepted `[[-7, -9 - 1e-12], [1, -9]]` but refused the exactly parallel road (#125)
- [x] [Refuse a road that runs along the north terrace rim](testing.md#walk-from-a-terrace-onto-a-deck) within `network::EPS` across the face width and ends at the landing: measure distance to the rim line across the face, not endpoint `|dz|` (a long shallow segment such as `[[-100, -9 - 2e-8], [1, -9]]` stays within 1.4e-9 m of the rim) (#132)
- [x] Test a skew segment ending at the landing whose far endpoint lies inside the face width, and an east-to-landing approach (`[[11,-dz],[1,0]]`) (#139)
- [x] Assert the full error string in `terrace_rim_counts_the_tolerance_at_the_face_edge_from_the_landing` instead of a substring (#139)
- [ ] Decide whether `side`'s face clamp in `World::rim_conflict` is needed for in-face far endpoints: `cap` already refuses them, so extrapolating to the face edge is an equivalent mutant; simplify or unit-test the clamp directly
- [x] Use a fresh `Session` per case in `terrace_rim_counts_the_tolerance_at_the_face_edge_from_the_landing` so a future road-overlap check cannot couple the cases (#163)
- [x] Refuse `south_bank` on an east-west span in its own test and pin the "on the west or east ends" wording for turned spans (#90)
- [x] Pick a turned ridge’s shoulder with the cap lifted and sample slanted rain there (#90)
- [x] Mirror the slanted-rain probe against the west face of a turned shoulder (#98)
- [x] Compare culled and unculled frames for north–south spans in the graphics suite (#90)
- [x] Repeat the reservation wait at the west mouth and with a wide carrier (#72)
- [ ] Resolve site support and clearance per surface and draw graded approaches
- [x] [Place boulders under and on a dry span](../scenes/stacked-props.jsonl) (#88)
- [x] Pick a levelled site in front of terrain on another level: an under-deck boulder against the opening wall and a deck boulder against a bank across the rim (#127)
- [x] Pick the bare deck above the under-deck boulder in `scenes/stacked-props.jsonl` with the cap in place (#163)
- [ ] Derive the deck-rock pick camera from the boulder placement instead of seed 11475 (the test passes only for target_y 5.97 to 6.044; seeds 1, 2, 3, 11474, 11476 miss)
- [x] [Deliver from a ground-level house under a dry span and return while a walker crosses above](testing.md#deliver-from-a-house-under-the-deck) (#115)
- [x] Project the viewer’s selection brackets at `site.support.elevation` instead of the topmost surface for a site under a deck (#118)
- [x] Document that blocked-leg dispatch is refused only when an endpoint has an explicit level; unlevelled trips still start and stall (#118)
- [x] Move the deck `spur` in [underpass-house](../scenes/underpass-house.jsonl) outside `low`’s 0.75 m setback, or test separately that the approach ignores a closer road on another level (#118)
- [x] Place a boulder beyond the apron on the approach, check that `forecast` names it and that removing it restores the 27 m delivery (#118)
- [x] Keep an under-deck boulder on its own plane while dragging with the cutaway off: `camera.terrain` can jump between deck and ground, though candidates still validate atomically (#127)
- [ ] A site grabbed by its silhouette can jump by the height difference times `cot(tilt)` on the first move whose ray lands on a surface of another height. Deck-levelled sites are unaffected
- [x] [Refuse a ground-level drag over a visible deck, shoulder or span stair](testing.md#drag-under-a-visible-deck) rather than dropping the site on a hidden floor (#183)
- [ ] `Editor::preview` stores `last` before the session accepts a candidate: after a session refusal (not a hidden-floor refusal), moving less than 1 mm back to a valid point skips the preview and leaves the stale error
- [ ] (owner decision) A grab offset can carry a ground plot under the cap while the pointer stays on visible tunnel floor. Should visibility also cover the site footprint?
- [ ] Reproduce a release and new press in one egui frame: `select` can replace the drag before `finish` runs in `src/viewer/mod.rs`
- [ ] `bank_hit` after relief in `visible_land_hit` survives the non-viewer suites: pin the order or say why banks and raised relief cannot tie
- [ ] Reconcile the road setback with the contact pad on authored roads, span through-links, stairs and grade links so a 2.0 m body clears a site at the minimum setback
- [x] Pin the `surface_at` error before plot errors for an unsupported levelled boulder centre, test unlevelled road and door approach vetoes on every level in `stacked`, and isolate `obstacle_on` in `round_bends` from `span.blocks_road` (#122)
- [x] Explain in `unlevelled_rock_vetoes_roads_and_diverts_doors_on_ground_and_deck` that `Bounds::corners` order breaks the equal-length tie in favour of the north detour (#137)
- [x] Test `auto_roads` with `north_terrace_x` so removing the `rim_conflict` skip from `generate_on` fails (#112)
- [x] Generate a bent deck road beside a deck-level boulder on a shoulder so `round_bends(world, GROUND, ..)` in `generate_on` fails a test (#122)
- [ ] Read the cached `self.spans.links(id)` in `check_support` like `road_level` and `rim_conflict`, and expand the reservation as `Site::parcel(ROAD_RADIUS)` does (one ULP apart for non-dyadic sizes)
- [x] Carve a riverbed and model flow and wetness on resident terrain (#48)
- [x] [Reclaim 15 lake-free channels on the last reference profile](testing.md#refit-a-tight-section-on-the-last-reference-profile) without changing accepted courses (#174)
- [ ] Consider guarding the last reference retry with `Bed::Channel` instead of a run-time assertion and finding the last profile with `enumerate()` instead of counting work attempts
- [x] Fit or refuse a river near the map edge without sampling beyond the terrain (#74)
- [x] Pin the frame-inclusive bound of the 5 m outlet probe in the edge tests and sample the lattice directly in the wet-footprint test (#90)
- [x] Sample the lattice directly in the remaining hydrology unit tests (varied shores, conservation, fitted profile, the ignored sweeps and the survey closures) and assert the frame bound there in release builds, where the lattice only debug-asserts (#98)
- [x] Check each axis separately in `lattice_height` so a single-axis NaN probe fails, and fix the `turn_followups` comment (the shoulder top and the cap are both at 5 m) (#131)
- [x] Assert that river stations stay 4 m inside the frame where the rim check reads its 4 m stencil (#90)
- [x] Make `water` report the same `bed_elevation` on a bank slab inside and outside the relief extent (#105)
- [x] State who owns the shared deck–bank rim for `water` or align it with `surface`: at the south bank rim (z = 44), `surface` names the span but `water` reports the bank bed; one ULP toward the deck `water` reports 0 (#122)
- [x] Assert zero `wetness`, `current` and `discharge_lps` at bank points in `bank_bed_is_the_same_ground_on_both_sides_of_the_relief_frame` and document bank slab wetness 0 in `docs/testing.md` (#122)
- [x] Unit-test `World::water` on a bank over wet grid cells: wetness, current and discharge must be zero. Valid banks sit on dry cells, so copying grid wetness passes the session test (#131)
- [x] Assert `surface_elevation.is_some()` and `bed_elevation != 5.` on the flowing cell before installing the bank in `bank_replaces_even_a_flowing_grid_cell` (#153)
- [ ] When streamed regions gain spans or banks, apply the same bank rule to `Action::Water` and `Action::Surface` in `src/regions/mod.rs` (both read the grid directly)
- [x] Carry riverbeds, flow and wetness across region seams (#49)
- [x] [Report wet surface grades](testing.md#compare-the-crossing-with-the-spring) in a resident crossing window without rejecting the site (#147)
- [x] Assert in a `scan` unit test that the reader is never asked for `left - 1` or `right + 1`: filling the west sentinel from `surface(left - 1, z)` is caught only because the synthetic slice starts at x = 0 (#162)
- [x] Check [calm-reach reader bounds](../src/terrain/calm_reach.rs) with dry and wet (`Some(0.)`) readers: each vertex once, neither sentinel read (#193)
- [ ] (owner decision) Define the minimum terminal-basin area and shape criteria for a crossing. The calm-reach limit for the settlement reach is confirmed at 0.15 m/m
- [x] [Walk a 2 m wide road onto a retained dry landing](testing.md#walk-onto-a-dry-landing); refuse cuts, buried plots and fill over 2 m (#203)
- [x] Keep the [exact pixel aim on the rim of a level lip](testing.md#walk-onto-a-dry-landing) without picking through a nearer hill or landing (#226)
- [ ] Pin unchanged `sweep` and `shelter` results when a cast ends exactly on the rim: catch `land_hit` treating `cast.start + cast.delta` as a camera aim
- [ ] Test a steep taper hiding its own join from the toe side, alongside the nearer hill in `tests/relief/landing.rs`
- [ ] Decide whether to accept a zero-height fill: it still blocks plots and roads across its sides
- [ ] Bound per-tick sweep work: `Field::hit` tests every triangle of each fill whose envelope the cast reaches (about 2,400 for 16 × 64 m); `tile` scans up to all fills per face
- [ ] (owner decision) Confirm the saved `fills` field and its limits, especially the 2 m minimum width, equal to the maximum walker width
- [ ] Fit foundations and bridges to generated terrain and preserve authored sites and roads
- [ ] Follow a walker on the deck, sample flow below and check bank planting across the seam
- [x] [Close and reopen one authored road for new trips](testing.md#close-a-road-to-new-trips); keep the access paths and report a detour or blockage (#197)
- [x] Change a spillway across a seam and move a tree without changing drainage or pinned roads (#131)
- [x] Compare all of `active["sites"]` with the expected sites in `check_edited_river`, not only `tree125`, so a move that disturbs another site fails (#153)
- [ ] Preview a gate and store, test loaded access and cancel without changing the live map

**Next check:** fit the approaches to graded relief before carrying a road
over water between sloping banks. Then generate a
cave beneath a walkable ridge and repeat the two-walker trial on real overlapping
terrain. For streamed routes, import a dry layered crossing and take it
across a region boundary without adding a junction. Phase 4 owns smoother
wet banks (interpolate the pigment, not the finish ID) and streaks that
follow the current instead of the world axes.

**Before bridges:** extend the same navigation system. Keep surface IDs,
level-aware segment intersections in `Network`, the level history shared
by motion and forecasts, and traffic's physical reservations. The current
code still assumes a ridge in these places:

- `Span` needs flat ground at y = 0. Its `links()` derives perpendicular
  ground and upper crossings. Both orientations can link to flat banks
  at the ends. Only an east–west deck can have a south flight.
  `surface_at` recognises overlap only inside that span's `opening()`;
  `supports_leg` assumes each non-ground surface is a flat, axis-aligned
  `Span::bounds` rectangle. Bridges need supports on sloping banks.
- `Motion::start_on` resolves tagged points, then tests `wet_footprint`
  in 2D before `Levels::profile`. It would refuse a walker on a deck over
  water. On a wet map with a span, a route that both crosses water and
  lacks a stair or grade link reports water first. Check only the ground
  portions of the resolved surface profile when decks over water are allowed.
- Extend the resolved landing pair to graded relief. Check the heightfield for
  walkable, non-water support across the entire width. Then turn the
  crossing and repeat the two-walker trial.
- Extend the random rim-ownership generator to the [fixed cases](../tests/terrain/turn.rs)
  for reservation waits, off-centre blocks, edge links on 2 m banks
  and widths below 0.6 m.
- Extend the bank lifecycle test with live relief, `move_stairs` and road edits beside banks.
- Dry openings accept a ground house with a supported apron. Its model,
  entry line, approach and hit reports use the placed support. Deck doors
  inside an opening and sites above water still need their own rules.
- Only the opt-in straight hill road clips its paint to relief and retained fill.
  Other roads and paths still draw at the first point's elevation plus
  an offset. Landing fills are dry and have no deck connection yet.
  `inspect` exposes the fixed pair, stairs and grade links as
  `crossings.<id>`; the viewer labels each span cutaway **Reveal tunnel: {id}**.
- A bridge over water needs hydrology. Do not treat water as walkable
  ground just because the heights match.

**Required before the riverside landform:** river leaves through the map
edge, or ends in a basin of stated minimum area and shape. A low
[terminal stub](hydrology.md#open-terminal-stubs) does not pass.
Give the settlement a graded reach where the [calm-water rule](hydrology.md#where-a-rapid-is-allowed)
holds across the channel and beside it. Measure grade over a reach window
or per contact, not by the steepest single segment touching a whole bay.
Keep the settlement reach at or below 0.15 m/m. Site the bridge and
mill on that reach, away from cascades.

The [last-profile refit](hydrology.md#over-rejected-channels) recovers
15 lake-free channels without changing accepted courses. Before retrying
earlier profiles to restore the seven lost or smaller lakes, decide
whether existing worlds can change on regeneration. Keep dry corners still.

The river must also read as a river, not a canal. Check bends, downhill
reaches and the length of impoundments, not just seam continuity.
On the [long river at dff2942](https://github.com/ramtinJ95/strategy-engine/blob/dff2942/scenes/long-river.jsonl),
79.7% of flowing vertices ran within 7.5° of the 4 m graph’s eight
directions (48.7% on one diagonal). Straight diagonals exceeded 100 m,
with a 90° kink at [1191,−727]. The first 800 m and next 1,150 m were
two flat impoundments. Investigate tie-breaking on flats in
`Drainage::solve` and both lake profiles disabling wander. Even the
[new seed](../scenes/long-river.jsonl) gives 63.9% and 39.6% respectively.
Streaming the field correctly does not meet the landform requirement.

The replacement long-river pan never brings a tile with bed below zero
into view. Only `survey_river` exercises below-datum streamed rendering.
In a follow-up test PR, pan or stop over the deep pockets in regions
(40,26) and (34,31), where water reaches 2.225 m and 2.217 m deep.

Widen `long_course_work` to peaks 4–10 with half-passes 7–15, explicitly including peak 6 with half-pass 11. Re-derive both total caps from the combined maxima and decide whether limits below nine times the per-profile bounds are worth keeping.

**Build:** use Phase 1 boundaries and Phase 2 footprints. Generate drainage,
riverbeds, cliffs and overlapping walkable surfaces first. Fit foundations,
graded roads and bridges to them. Connect routes across regions, then place
vegetation. Preserve authored buildings and major roads when regenerating
secondary paths.

**Before routes cross regions:** keep the exact road graph resident and
bounded. Its heap used 2,704 bytes for the 3 km pass and 660,480 bytes for
a synthetic grid with 4,096 junctions. Let the simulation, not the camera,
load terrain and collision data. A seam must not add a waypoint or junction,
change level or alter the arithmetic used to sample the whole map.
The [resident reference](testing.md#compare-resident-and-streamed-routes)
now checks every endpoint pair against the optional baked graph and pins
road order with two synthetic roads. Next, compare streamed and resident
itineraries, forecasts, walkers and cargo before adding authored
crossings, views and edits.

**Exit checks:** route two walkers through the same horizontal position,
one on a ridge and one in the cave below. Neither may jump between levels.
Put a crossing on a region boundary.
Follow a walker on the visible deck and sample flow beneath it. Check
that trunks and crowns on either bank respect paths across the seam.
Close the bridge: return a usable detour or an explicit obstruction. Reopen
it and restore access. Change an upstream spillway and verify flow and
wetness agree on both sides of the seam. Moving a tree must not carve a
new river or overwrite a pinned road.

**Planning trial:** once routes work, [preview a future gate](engine-direction.md#street-growth-and-wear)
between two wards and suggest a site for a new store. Can a loaded
carrier still reach both wards? Show the obstruction if not. Cancelling
the preview must leave live routes, sight lines and pinned roads unchanged.

## 4. Rendering and environment

**Today:** resident plans save [any minute of the day](testing.md#set-resident-time).
Time stays fixed unless the plan [advances it with simulation ticks](testing.md#advance-time-with-a-trial).
The viewer and captures use one shadow map for either sun or moon.
They skip the shadow pass [when only ambient light remains](testing.md#check-the-queue-at-night).
Noon remains the default. Dusk and night colours are provisional.
The [room guard](testing.md#building-visibility)
uses the current light without moving geometry. Streamed views stay at noon.
Camera cutaways keep the physical roof and [rain cover](testing.md#test-passage-and-rain-cover).
A saved [open hall](testing.md#load-an-open-hall) admits vertical rain.
A separate `shelter` probe with drift still hits the west wall.
The [rain fixture](testing.md#sample-vertical-rain-at-a-cutaway) tests
exposure using the resident plan's [wind preset](testing.md#set-a-resident-weather-preset).
The saved form (`seed`, `wind_cm_s`, `rain_permille` and the `weather.v1`
suffix) was confirmed by the owner on 2026-12-21.
[Reversing wind](testing.md#reverse-wind-across-a-roof) moves the rain shadow;
a [delivery replay](../tests/agents/weather.rs) reproduces the hit at tick 43.
The fixture still controls whether it rains. No rain is drawn.

**Next check:** match visible rain on an exposed street to the dry area
under cover at night. Compare the [dusk colours](testing.md#preview-a-warmer-dusk)
with lamps on and off, then follow a carrier as time advances. Inspect
foliage and roof edges in motion. [Queue contrast](testing.md#check-the-queue-at-night) measures
still images, not whether a person can follow a carrier through town.
Colour approval and the night navigation test remain open.

**Progress**

- [x] Orbit the 3D view and retain direct shadows through camera cutaways (#3, #5)
- [x] Probe rain cover without changing shelter for a cutaway (#6, #47)
- [x] Save and replay fixed resident daylight from 10:00 to 14:00 (#58)
- [x] Fit the shadow map to visible receivers away from noon (#73)
- [x] Save and replay a full day and night on resident maps (#83)
- [x] Pin the saved and command schemas' `minute` bounds to 0–1439 (#110)
- [x] Include a string minute in the refusal table for both `map` and `set_time` (#110)
- [x] Send a string minute through the command path to `Session::execute` during a running trial and check that the plan and trial survive rejection, as for 1440 (#116)
- [x] Skip the shadow pass and caster-only walkers under ambient light without changing pixels (Town queue at 18:00: 68,702 → 0 shadow triangles, 45 → 25 walkers) (#116)
- [x] Check [ambient traffic culling](testing.md#check-the-queue-at-night) at all four image edges (#168)
- [x] Probe just inside and outside the 2 m traffic guard at 1.99 and 2.01 m past each edge (#168)
- [x] Give the ridge traffic walker its own camera height in `daylight_ambient_only_culls_offscreen_traffic_but_keeps_solo` so the “0.25 m past left” case isolates the left edge (#168)
- [x] Pin the 1.4 minimum traffic shadow reach at noon on both sides of the 8.968 m submission bound (#168)
- [x] Pin literal draw counts with and without the ambient shadow pass, not just their ordering (#178)
- [x] Check pixel output with a tiny non-zero direct light term at the ambient boundary (#178)
- [x] In `check_faint_key`, cap [Town queue](testing.md#check-the-queue-at-night) gains at three sRGB levels for the scheduled key and two for the 1/1,024 green control (#217)
- [x] Assert 9 draws and `last_static.shadow == 0` when the lit minutes are redrawn with `direct = ZERO` (#217)
- [x] Use the named dirt finish instead of material code 2 in the night contrast mask (#110)
- [x] Review the 0.00189 ambient step limit (5.5% headroom versus under 2.5% for the other limits) (#178)
- [x] Advance resident time on accepted simulation ticks only when a plan opts in (#109)
- [ ] Commit a clock check to the journal when a refused `step` or `step_census` accepted a nonzero prefix: exporting right after such a refusal leaves the live session ahead of its trace (reachable today only through the test-only `refuse_crew`; same on main before #109)
- [x] Wrap the four-worker step of `progression_counts_the_accepted_prefix_and_due_retry_once` in `space::assert_split` and compare the progression remainder and fingerprint, as its sibling retry test does (#170)
- [x] Pin `$defs.Progression` bounds in the schema test (`rate` 1 to 65,535, `remainder` 0 to 3,599) (#170)
- [x] Guard `Viewer::show`'s `begin_frame` call on egui pass 0 or test that later passes do not zero the first pass's F4 `step_time` (#173)
- [x] Refresh the F6 time label on the same paint when a single `+1 N` step crosses a minute (#173)
- [ ] Refresh the sidebar's `Tick N · M stopped` line on the stepping paint as the TIME heading now is (the heading and the image show tick 1 while the line still says tick 0)
- [ ] Make the relayout test's `incl step` check distinguish zero from a step under 5 µs (both print `0.00`)
- [x] Compare one full-scene stop at the image edge against the unfitted shadow box, since the all-caster check renders both sides into the same fitted map (#78)
- [x] Use one padding factor for the fitted and unfitted shadow boxes so the fitted box is never the wider one (#93)
- [x] Check containment against the actual unfitted square so XY alone catches a full padding revert, compare noon matrices bit for bit when padded bounds exceed the camera extent, and pin partial and midnight fits with literal values (#110)
- [x] Bound the tall-slab noon fit with independent geometry instead of repeating the f32 radius calculation in `shadow_projection` (#116)
- [x] Gate the 30° and 15° eave rows and the azimuth 0° foot rows in the low-sun contact test, not only 8° at -57° (#78)
- [x] Test `Camera::traffic_view` with a floor below zero together with a non-noon sun (#78)
- [x] Derive both wall-light test rays from stated azimuths and elevations and move the 14:00 west-wall sample away from saturation (254/255) (#78)
- [x] Run the stale room-guard control in both Forest and Town in the debug graphics selection (#78)
- [x] Exercise an east-facing door in a sun-pass visibility test (#78)
- [x] Check the lifted-roof draw bound at street and settlement zoom in the debug graphics selection (#78)
- [x] Reword the three remaining CI comments in `src/render/tests/buildings.rs` and `src/render/tests/daylight.rs` to describe local verification (#78)
- [ ] Re-measure the 14:00 perimeter gate on a second graphics backend before relying on it there: 200 required against 204 measured leaves a four-pixel margin
- [ ] Approve the lighting colours (human check)
- [x] Sample [resident daylight](testing.md#set-resident-time) in the session before preparing viewer and capture frames (#84)
- [x] Pin the 11:00 midpoint bits as literals in `daylight_snapshot_matches_authored_keys_and_midpoint`; `(morning + noon) / 2` matches bit for bit only with the current interpolation (#110)
- [x] Restrict crate-wide access to `Environment::light` to tests; `sample` is the only production entry point (#110)
- [ ] Light the settlement through day and night and add rain
- [ ] Decide whether to validate the whole `rain_sample` line before refusing a missing `--rain-fixture`: an ignored field nested 200 levels deep or containing `\ud800` or `1e999` gets the flag refusal instead of the JSON error (`rain_query` in `src/main.rs`)
- [x] Reject [array forms of `rain_sample`](testing.md#sample-vertical-rain-at-a-cutaway) with a public diagnostic, with either flag value or neither (#195)
- [x] Check the `--drive` fingerprint refusal with both `--rain-fixture 0` and `1` without requiring an adapter (#195)
- [ ] Inspect roof edges, shadows and foliage in motion at noon, dusk and night, dry and wet (human check)
- [ ] Reverse wind across smoke, cloth, branches and waves without reversing river flow
- [x] Load a [plain hall without a roof](testing.md#load-an-open-hall) and match its exposed room to the full draw, picks, collision and shelter (#190)
- [ ] Say in the `Construction.tile` schema description that the tile is required but unused for an open hall
- [ ] Stop painting the open hall with the roof colour in the SVG preview (`src/preview.rs:172`)
- [ ] Remove the unreachable `Roof::Open => return 0.` arm in `kit.rs`'s `lip()`
- [x] Match [vertical rain samples](testing.md#sample-vertical-rain-at-a-cutaway) in a session and viewer with the roof shown or lifted (#148)
- [ ] On hosts that refuse `--rain-fixture` (support, wear, emission and `--drive` on a `.sqlite`), should `rain_sample` keep asking for the flag or say the host does not support the probe? (owner decision)
- [ ] Choose how rain starts, what units describe it and what persists in a save (owner decision)
- [ ] Decide whether weather type errors should keep Serde's messages or use one range message per field, as `minute` does (owner decision)
- [x] [Replace a saved wind and rain preset](testing.md#set-a-resident-weather-preset) during a delivery and replay it without moving the clock (#194)
- [x] Feed wind from the environment snapshot into the [slanted shelter ray](testing.md#reverse-wind-across-a-roof) (#222)
- [ ] Show rain on the street but not under cover in matched night captures
- [x] Repeat the [open hall comparison](testing.md#load-an-open-hall) in the offscreen viewer: the CLI keeps rain out under a cutaway but lets it through a physically missing roof (#148, #190, #206)
- [ ] Hear shelter change the rain sound and track the river as the camera moves (human check)
- [x] Compare [opt-in emissive panes and caps](testing.md#compare-night-lamps) with unlit resident captures (#124)
- [x] Preview a warmer 17:00 key with and without night lamps on the same queue (#181)
- [x] Load both lamps without `warm_dusk` and check that `prepare_frame` gives `Environment::light()` at minute 930: using `emission.is_some()` to select the preview survives every adapter-free test (#204)
- [x] In `emission_fixture_rejects_partial_updates`, check that `warm_dusk` as well as `lamps` stays unchanged, reject a duplicate `warm_dusk` key and pin the all-false error text (#204)
- [x] Check draw counts, uploads and fingerprints at Town tick 900 as in the [dusk replay](testing.md#preview-a-warmer-dusk); the GPU test compares a nearby state at tick 600 (#204)
- [ ] Word the mixed-fixture error without CLI flag names: the library path returns `cannot combine --emission-fixture and --wear-fixture` although the CLI never reaches it
- [x] Catch a renderer reset that keeps fixture geometry, and a refusal checked after the reset, in a test that needs no GPU (#170)
- [ ] Check the opposing fixture before reading the file in `load_*_fixture_file`, so a bad path with the other fixture loaded reports the mixed-fixture refusal
- [x] Give an emissive vertex a high `finish_flags` bit and check that only the low byte selects emission (#170)
- [x] Use a non-glass paint with `finish::PLAIN` in `emission_requires_glass_not_just_a_pane_sized_wall`, so a predicate that checks only the finish byte fails (#170)
- [x] Assert in a test that `load_emission_fixture` clears the cached geometry when the lamps change (#170)
- [x] Check emission on east- and west-facing doors and at coordinates from 5,000 to 9,990 m (#170)
- [x] Distinguish lantern caps from equal-sized unfitted sails hub caps in the emission pixel mask (#170)
- [x] Exercise the [jamb rounding allowance](testing.md#compare-night-lamps) in `emission_follows_east_and_west_entrances_near_the_map_limit`: tightening `< 0.01` to `< 1e-6` loses both panes (#208)
- [x] Note that `emission_mask_excludes_the_unfitted_sails_hub` checks the GPU test's helper, not lamp selection; explain the 2 mm pane tolerance and the display luma gain threshold of ≥50 (#208)
- [ ] After #113 and #124 land, verify the wear shader excludes finish 131 from wear kinds and decide whether the two fixtures may be combined
- [ ] Compare lamps with unlit views and find the gate, queue and crossing at night (human check)
- [ ] Read the approach beyond the last lamp (human check)

**Build:** light the painted Phase 2 assets in the Phase 3 landscape.
Add day and night lighting, wind, rain, water motion and environmental
sound. Before simulation or audio consumes the snapshot, evaluate it
outside `render` so rain drift, wetness, river and wind sound share
the same inputs even when no frame is drawn.

**Exit checks:** replay the same moving shot at noon, dusk and night,
dry and in rain. Inspect roof edges, shadow leaks and foliage shimmer.
Reverse a gust: smoke, cloth, branches and waves should respond while
the river still runs downstream. A camera cutaway must keep shelter;
a roofless test plan must let rain in. Listen for the change in rain
sound under cover and check that river sound follows the river as the
camera moves. Compare lamps attached to doorways, loading bays and gates
with the same shot unlit. With audio and selection outlines off, have a
person locate the gate, queue and river crossing at night. Check that
the approach beyond the last lamp is still readable.

## 5. Physics, animation and population

**Today:** [8,192 walkers](testing.md#measure-thousands-of-walkers) can be
on the road at once in a stress test. We can
[test cargo clearance](testing.md#haul-crates-through-a-tight-entrance)
but cannot keep a population working across streamed regions.

**Progress**

- [x] Put 8,192 walkers on resident roads at once and compare serial replay (#21)
- [x] Test loaded clearance at a tight entrance (#20)
- [x] Keep [traffic ticks](testing.md#measure-thousands-of-walkers) allocation-free through crew and route changes (#64)
- [x] Reduce the cost of regrouping 256 disjoint lanes without changing which crews share a district (#128)
- [x] Choose the [regroup sweep axis](testing.md#measure-thousands-of-walkers) by mean coverage to avoid testing every pair on staggered streets (#172)
- [x] Gate the direct-path check count for four lanes or fewer and cover an X-spread layout and shared districts on the sweep path (#172)
- [x] Drop the unused `y` coordinates from the sweep’s `spans` array (14 to 10 KiB of entries on 64-bit builds) (#172)
- [ ] Pin or improve the sweep estimate on an outlier layout: 245 short east–west streets 8 m apart, ten 2.2 km north–south avenues east of them and one 5 km east–west highway. It picks X (61,356 checks) over Z (7,301); candidate pairs are still bounded by all pairs.
- [ ] Pin `last.max(hi)` against `last.max(lo)` in the sweep extent with lanes sharing a lower bound, or document that the extent affects only work
- [ ] Assert the check count at exactly five lanes beside the one-to-four loop so raising the direct cutoff to five fails
- [x] Replay two seconds at [30, 59, 60, 120 and 144 virtual Hz](testing.md#compare-virtual-display-rates) and match tick 120 (#79)
- [ ] Report the virtual display rate in driver replies so a trace records its own cadence
- [x] Compare captures at matching ticks inside the cross-rate replay test (#123)
- [ ] Read the viewport origin from the capture reply instead of the literal 244 in `compact_viewer_frames_follow_display_rate_not_paint_count`
- [ ] Load regions for actors and keep simulation at 60 Hz independent of presentation
- [ ] Inspect terrain-aware movement in weather and changing light at strategy zoom (human check)
- [x] Track [supply tickets by resident](testing.md#follow-a-grain-ticket) with a bounded custody log before reassignment (#77)
- [x] Read [active tickets and ordered custody events](testing.md#follow-a-grain-ticket) without advancing supply (#89)
- [x] Show the same [active tickets and custody events](testing.md#follow-a-grain-ticket) in the delivery panel (#103)
- [x] Keep the delivery panel open on clicks inside it with `PopupCloseBehavior::CloseOnClickOutside` (#135)
- [x] Format `Holder` in the panel with an exhaustive match instead of `{:?}` so a variant rename cannot make labels drift from protocol names (#135)
- [x] Test a wrapped custody ring in the panel: show the banner only when `truncated` and show `#—` when an active ticket’s event was evicted (`null` sequence in the trace) (#135)
- [x] Test that `Editor::load` skips `custody_trace` lines like other read-only queries, including an invalid one (#135)
- [ ] Let `custody_trace` omit or page `active`: each page repeats up to 16,384 rows (3.9 MiB measured, about 6.8 MiB with 64-byte IDs)
- [ ] When paging `active`, avoid rebuilding the trace every frame the panel stays open at the same tick (about 1 ms in debug at 16,384 residents)
- [x] Test `since == last + 1` on a wrapped ring and `custody_trace` refusals for solo travel, a shuttle and `--drive` (#114)
- [x] Compare the fingerprint before and after a refused `custody_trace`: `trial.reply()` omits `Traffic.custody` and other `serde(skip)` state (#135)
- [x] Report “unsupported outside a resident session” rather than “unknown variant” for malformed `custody_trace` and `fingerprint` lines in `--regions` and `--drive` (#121)
- [x] Say “1 to 256” instead of `1..256` in limit errors or adopt one inclusive notation across refusals (#121)
- [x] Pin one literal resident argument error in `malformed_resident_queries_keep_their_argument_errors`; it computes expected messages with the same decoder (#135)
- [x] Try a malformed array such as `["custody_trace","bad"]` in `tests/traces/resident-queries.jsonl`; line 7 is valid on the resident engine and misses the fallback decoder (#135)
- [ ] Adopt one inclusive notation across range refusals; only `custody trace limit must be 1 to 256` does not use `..`
- [x] Rename `survey_explicitly_rejects_resident_fingerprint` to reflect all ten lines in the resident query trace (#135)
- [x] Click a scroll row and the `Delivery requests` label while the custody panel is open in `delivery_panel_matches_session_across_pickup_and_credit` (#157)
- [x] Pin `replies[3]` and `replies[5]` of the resident query trace as literals too (#157)
- [ ] When release or cancellation first returns tickets, bound `reusable` by its preallocated capacity, avoid linear removal and count allocations on the live return path
- [ ] Trace one carrier and load through reassignment before pickup, in transit and after hand-off
- [x] Measure [distance travelled per lane](testing.md#measure-distance-travelled) in single-trip resident traffic (#87)
- [x] Test lane distance through an `avoid` diversion, on a physically blocked lane, with mixed trip counts and after a refusal (#119)
- [x] State the real bound behind the lane distance overflow comment: flat maps do not cap a road at 4,096 points (#119)
- [x] Give the `result` constant of reply definitions in the schema an explicit string type (#119)
- [x] Assert `$defs["LaneDistance"]` in the schema test (#119)
- [x] Measure [distance by surface through diversions and return trips](testing.md#follow-a-diverted-crew) (#97)
- [x] Pin the directed-route limit at 4,096 accepted and 4,097 refused; jumping to 4,608 misses a counter one too high with unchanged refusal text (#119)
- [x] No reachable detour differs only in level, so the ledger prefix check’s `a.level != b.level` has no direct test. Remove it with a proof or explain why to keep it (#119)
- [x] Assert `$defs["SurfaceDistance"]` and `$defs["CellDistance"]` in the schema test (#119)
- [x] Skip `surface_distance` and `lane_distance` in `Editor::load` like the other read-only queries (#119)
- [x] After refusing route 4,097 in `tracking_is_explicit_bounded_and_atomic`, check the convoy stays held, then release and step to confirm it follows the original route (#138)
- [x] Assert the ledger is unchanged after the level-only `divert` refusal in `diversion_cannot_reassign_a_walked_prefix` (#138)
- [x] Catch `elapsed` advancing on a blocked walker: `lane_distance_stops_at_the_closed_door` cannot see it past the `prefix_um` clamp (#138)
- [x] Assert `agents[1].state == State::Walking` at both checks in `blocked_walker_keeps_the_contact_tick_while_the_queue_moves` so the moving follower is explicit (#164)
- [ ] Record or refuse `track_distance` in any journal or save of a running trial (it changes the `lanes` fingerprint, not the plan)
- [x] Compare [fixed wear grades](testing.md#compare-fixed-wear-grades) on two approaches and a deck without staining the road below (#113)
- [ ] Exercise the `wear.wgsl` finish decode for kinds 4 (span tread) and 7 (relief); the mesh test checks the input tags, not the shader
- [ ] Assert `map`, `relief` and `generate` clear `wear` in the default suite. Only the ignored adapter test catches those omissions today; checking renderer cleanup still needs an adapter
- [ ] Before wear enters the viewer, call `clear_wear()` in `Editor::reset` in `src/viewer/editor.rs` or document why the viewer can never hold a wear mask
- [ ] Compare visible wear on busy and quiet approaches and a stationary queue (human check)
- [x] Match [off-camera identities, work and cargo](testing.md#check-deliveries-off-camera) across worker counts and display rates (#99)
- [x] Replace `assert_eq!(large, parallel)` in `tests/agents/off_camera.rs` with a deterministic sign of parallel dispatch independent of OS scheduling (#123)
- [x] Assert `census.cargo.is_some()` and `census.work.is_some()` on the loaded pass of `avenues_session` so a scene edit cannot silently test plain avenues twice (#164)
- [x] Assert the one-worker pool is absent (`assert!(pool.is_none())`) in the hidden-join control of `fingerprint_avenues_hands_all_districts_to_the_pool` (#164)
- [x] Give each off-camera test a unique scene file and let the `Scene` drop guard tolerate a missing file (#123)
- [x] Assert the temporary directory is gone after `drop(a)` in `off_camera_scenes_have_independent_lifetimes` (#164)
- [x] Test that `replay_state` never repaints, even if a paint is inserted in `Action::ReplayState` (#123)
- [x] Require at least one redraw on moving on-camera ticks to catch a weakened dirty check in `Workbench::draw` (#123)
- [x] Assert that `replay_state` appears in `--drive --schema` (#123)
- [x] Inspect [foot contacts](testing.md#inspect-foot-contacts) on stairs and relief without advancing a walker (#82)
- [ ] Drop the separate `height` argument of `Mesh::stairs` now that `Flight` carries it
- [ ] Take riser 0's bottom vertex in `Flight::append` from the next tread's top instead of `edge - rise` (up to 2 ULP apart on the 51 heights where `rise * steps != height`)
- [x] Pin double stance when rounding leaves the step fraction near zero instead of exactly zero (#142)
- [x] Test a 0.8 m wide crate carrier mid-swing and at a step boundary: dropping `.min(0.6)` from `step_boundary` survives the pose tests (#145)
- [x] Assert the swinging foot’s `position.x` at 1.2 m/s on tick 12 in `pose_distinguishes_a_rounded_boundary_from_a_real_swing`: using `swing` instead of `reach` for the horizontal sample survives (#145)
- [ ] Reject non-finite or non-positive speed and width inside `step_boundary`: only callers validate them today, `exact(INFINITY)` yields `u128::MAX` and `NaN.min(0.6)` yields 0.6
- [x] Draw both [walker soles](testing.md#draw-the-ridge-footfalls) from the same contacts in colour and shadow (#111)
- [ ] Measure `Frame::prepare` with 8,192 visible walkers in the performance pass: per-agent `Leg::pose` raised it from about 0.14 ms to about 0.69 ms (provisional, loaded machine)
- [x] Pin heading rounding in `Walker::pose` with a diagonal heading: truncation instead of `round` survives (#164)
- [ ] Share the 0.6 m width-scaling threshold between `src/motion/pose.rs` and `settlement.wgsl` as `BOOT_HALF` is shared with the mesh
- [x] Decode a packed foot word with the WGSL `foot` layout in a default-suite test: only the ignored Metal test catches swapped axes or a wrong 2,560 divisor (#164)
- [ ] Pin a horizontal `pack_foot` sample such as `256.625 / 1024.` (257 counts at scale 1024, 256 at 1023): rounding hides this scale change throughout the mesh tests, including `foot_words_round_then_saturate_each_axis`
- [ ] Pin how `pose()` consumes `foot()` (forward against lateral) without a graphics adapter: swapping `anchor.x`/`anchor.y` in `pose` alone is caught only by the ignored GPU test
- [x] Check the [crate and hand attachments](testing.md#haul-crates-through-a-tight-entrance) through a turn, a blocked door and the empty return (#134)
- [x] Pin `Walker::template()` vertex bits in a default-suite test: rounding each socket term before summing moves two Y values by one ULP (#164)
- [x] Check a queued resident in the walker attachment tests: dropping `agent.position.is_some()` from `Lane::carrying` fails only in `tests/crossing.rs` (#164)
- [x] Project `Hand(-1.)` and the four crate trim and strap blocks in `haul_attachments_follow_the_turn_and_blocked_door` (#164)
- [ ] Read walker width, height and the packed feet from the uploaded instance in the CPU haul test, and assert `ankle` is 0, instead of repeating the template literals
- [ ] Check footfalls and moving attachments on stairs (human check)
- [x] [Predict which parts would lose support](testing.md#check-support-without-removing-a-part) on an opt-in rig (#86)
- [x] Probe `shelter` at a point the replaced block would not cover (for example `[0, 0.2, 0]`) in `block_limits_include_the_boundary_not_the_next_sliver`, so the `[0, 0.499999, 0]` case also proves the rig was kept (#164)
- [x] Reject the next representable `f32` below the 0.5 m floor and below the 0.1 m minimum block size in the block limit test, not 0.499999 and 0.09 (#164)
- [x] S2: [drop one beam](testing.md#drop-one-beam-and-try-the-path-again), fingerprint the damaged rig and check the next walk against the [motion report](https://github.com/ramtinJ95/strategy-engine/pull/185#issuecomment-7897563587) (#185)
- [ ] Fix misleading `remove_support` errors across hosts: `["remove_support","rig","post"]` and a duplicate `op` report an unknown variant in plain sessions, `--scenario`, `--journal` and `--support-fixture`. `["remove_support"]` gives the fixture refusal in the first three and exposes `SupportEdit::RemoveSupport` in the fixture.
- [ ] Catch support fingerprint mutation U8 independently of the golden digest in `only_damage_appends_the_canonical_support_section`
- [ ] Use one rig ID instead of repeating `"rig"` in `damaged_rig`, `support_section` and the removal reply
- [x] S3: [lift or remove the same roof](testing.md#lift-or-remove-the-same-roof) and compare picking, rain cover and ground shadow (#223)
- [ ] Owner decision: should a house whose roof was removed refuse the lift like an open hall?
- [ ] Owner decision: is re-placing a damaged house a repair?
- [ ] Check fixture bounds and attach the roof before wrapping the model in an `Arc`, instead of relying on `Arc::get_mut(..).unwrap()`
- [ ] Remove a support, drop only dependent parts and update or block affected routes

**Build:** couple Phase 3 routes and Phase 2 parts to actor-driven region
loading. Keep the 60 Hz simulation independent of presentation. Add
terrain-aware animation, moving attachments, physical support and damage.
Use the Phase 4 lighting and weather to inspect movement at strategy zoom.
Keep delivery controllers and reassignment policy separate from movement
and collision: they are the first candidates for [scripts](#7-gameplay-scripting).

**First trials:** replay the [working street](testing.md#read-a-working-street)
with one carrier reassigned before pickup, in transit and after hand-off.
Track [the same person and load](engine-direction.md#interrupting-a-delivery)
through each change. Compare busy and quiet approaches for visible
[traffic wear](engine-direction.md#street-growth-and-wear), including a
queue that waits without moving.

**Exit checks:** dispatch thousands of inhabitants. Leave a working group
behind, cross the map and return. Compare their identities, progress and
cargo at matching ticks against a run that kept them in view. Repeat with
one and multiple workers and different display rates on the same build.
Check footfalls and attachments on stairs. Remove a support: only dependent
parts should fall, and affected routes must update or report a blockage.

## 6. Persistence, tooling and performance

**Today:** a [read-only fingerprint](testing.md#compare-two-deliveries)
compares resident traffic and supply by section without advancing the trial.
[Private slots](testing.md#save-and-reopen-a-short-delivery) replay short
resident delivery journals and reopen paused on the same build and plan
revision. [Fixed walking flows](testing.md#resume-a-walking-crowd-without-replaying-the-prefix)
can also resume from a checkpoint without replaying earlier ticks.
[SQLite overrides](testing.md#stream-a-mountain-pass-and-revisit-a-save),
[offscreen controls](testing.md#drive-the-viewer-without-a-window),
[frame counters](testing.md#read-frame-and-renderer-counters) and
[work limits](testing.md#what-we-verify-now) provide partial coverage.

Rebaking after an authored terrain change does not carry play overrides
forward. Site IDs are stable only within one bake. Resolve identity across
plan revisions before moving a save onto a changed river. Give each
package a bake identity and refuse stale saves before applying any
site overrides.

Include a per-region wet flag or checksum in the bake identity. Today
an empty water blob passes as dry if the bed stays at or above zero,
even when the region should hold standing water. On the
[long river](../scenes/long-river.jsonl) that affects 76 of the 123
standing-water regions. Test that dropping such a blob rejects the
package without invalidating genuinely dry regions.

**Progress**

- [x] Save SQLite door and prop overrides separately from the baked map (#41)
- [x] Drive the viewer offscreen and report frame and renderer counters (#11, #10)
- [x] Enforce work limits and exercise offscreen graphics in the local verification pass (#40; hosted CI removed in #65)
- [x] [Compare resident traffic and supply by simulation section](testing.md#compare-two-deliveries) (#67)
- [x] Make `fingerprint_matches_across_worker_counts_on_parallel_avenues` independent of machine load while still requiring more than one worker in the parallel run (#96)
- [x] Reset `RENDEZVOUS` with a drop guard so a panic inside `assert_split` cannot leave it armed for a later test in the same process (#128)
- [x] Count join attempts process-wide or assert that the one-worker path builds no pool: thread-local `JOIN_ATTEMPTS` misses joins from a pool installed inside `step()` (#128)
- [ ] Remove or strengthen the second `assert_split` in `panicking_step_disarms_the_pool_for_reuse`: it re-arms the pool, so it proves nothing about cleanup
- [x] Match fingerprints for a wet `map` and an independent dry `map` followed by the same `hydrology` edit, regardless of terrain allocation (#96)
- [x] Change only the sign of a spillway coordinate in the fingerprint field tests (#96)
- [x] Revisit direct `Flow` and `Demand` field reads in `initializer`; only the lane and supply walks destructure them exhaustively (#96)
- [x] [Open a named resident scenario revision and verify its authored plan](testing.md#open-a-named-scenario-revision) (#75)
- [x] Give the scenario test a unique temporary directory and a cleanup guard instead of relying on the process ID and successful completion (#91)
- [x] Guard the `cli-river-{pid}.sqlite` temporary file in tests/hydrology.rs like the scenario directory (#105)
- [x] Assert in `baker_rejects_invalid_spillways_before_creating_a_file_and_writes_valid_water_in_v2` that the bake file lies inside the guarded directory; today only an unused-variable warning would catch a regression (#126)
- [ ] Report JSON syntax errors in malformed scenario commands instead of falling through to the resident decoder and reporting an unknown operation
- [x] Test that fingerprinting rejects files longer than their length prefix on non-Unix targets without relying on `/dev/zero` (#96)
- [x] [Verify a clean Highlands bake and its per-region water checksums before opening a scenario](testing.md#verify-a-highlands-bake-before-opening) (#85)
- [x] Include the directory modification time in the refusal snapshot in `tests/scenario_bake.rs` to catch sidecars created and removed during a refused open (#126)
- [x] Assert `manifest.format == 2` directly in the bake-only survey test (#126)
- [ ] Avoid walking the whole bake and starting a survey worker when resident-only `Scenario::open` or `describe` cannot accept a bake-only revision
- [x] Reuse the working-street scenario test’s atomic temporary directory guard in `tests/scenario_bake.rs` instead of naming directories by process ID alone (#126)
- [x] Independently recompute all six bake section digests from raw SQLite rows in the scenario tests (#126)
- [x] Exercise halo 4 and `high_crown` in the bake digest test with a Highlands fixture using `"forest": true` (#141)
- [x] Test a synthetic `sites` row for north and south doors, `disconnected`, `landmark`, `construction` and a null `asset_seed` (#141)
- [x] Check the `overview` digest by side (768, 1536 or 3072), not by whether the table exists (#141)
- [x] Name `hydrology.spillway.{id,at,release_lps}` in the testing guide’s bake digest format (#141)
- [x] Recompute `bake.navigation` independently so omitting `nav_lines.points` from its digest fails a test (#141)
- [x] Repack `nav_lines` and `nav_cover` in a different physical order and require the same digest, including lines in rank order (#141)
- [ ] Print the reply's `error` when `OPEN` fails in the scenario bake tests instead of comparing `manifest` with `Null`
- [ ] Add a synthetic site with default or null `construction` sub-fields (`archetype`, `crown_clearance`, `eave_lip`) to the bake digest test
- [ ] Write `entrance?` in the testing guide's navigation digest format like the other optional fields
- [ ] Exercise a keyed 768 m bake-only scenario and read navigation once rather than twice when opening it
- [ ] Define the format/version change and prefix `nav_cover` rows with their count in the digest, as for `sites`
- [ ] Separate authored plans, rebuildable regions and play saves in one versioned scenario
- [x] [Read a strict authored extent and encode its digest](testing.md#read-an-authored-settlement-extent) without baking or replacing a session (#179)
- [x] Reject zero region counts, compute `origin + 48 * regions` with checked or wider arithmetic, require the extent to contain the plan’s relief, sites and river, and document that `origin_m()` and `regions()` return unvalidated values (#196)
- [x] Check that [authored revision reads](testing.md#read-an-authored-settlement-extent) preserve nested files, empty directories and symlink targets, and reject a deeply nested coordinate in an object descriptor (#215)
- [x] [Check the offset extent](testing.md#read-an-authored-settlement-extent) against resolved parcels, spans, relief, roads and doorway paths before binding a layout (#196)
- [ ] Before baking, define page ownership for route nodes outside the vertex check: span crossing links with landing pads 1 m beyond the deck, door landings with no path and terrace stair links if terraces become supported
- [ ] Before baking, define how to cut road and native-ribbon surfaces within half a width of the extent edge: a centre line on the edge leaves half the surface outside
- [x] [Bind the exact plan, resolved layout and extent](testing.md#read-an-authored-settlement-extent) without baking or publishing a manifest (#205)
- [x] [Describe and verify an authored revision](testing.md#read-an-authored-settlement-extent) in a separate read-only stream without changing resident or baked revisions (#207)
- [x] Test that `authored_records(input)`, the helper `authored::run` uses, retains only 4,096 + 2 bytes of an oversized line and drains the tail before reading the next command (#220)
- [ ] Use a process-level or `serve`-level allocation test to pin the reader used by `authored::run`. Only the unused-function lint under `cargo clippy -- -D warnings` currently catches `run` bypassing the helper
- [ ] Assert that the delivery progresses in `authored_checks_do_not_replace_the_active_delivery`. Its fingerprint comparison cannot catch replacement because the authored calls never receive the live session
- [ ] Include `--authored DIR` and `--authored --schema` in the general usage text
- [ ] Make invalid revision diagnostics consistent: `"revision":"{"` reaches the ID check, but `"revision":"{{"` gives `invalid authored command`
- [ ] Define portable file refusal messages for authored revisions instead of passing through OS error text
- [x] [Replay a bounded resident delivery journal and compare it without switching sessions](testing.md#replay-a-recorded-delivery-without-switching) (#106)
- [ ] Accept a 2 MiB journal line terminated by CRLF just as with LF
- [x] Test journal mismatch diagnostics directly for the seven sections beyond supply and custody (#151)
- [x] Send `support` during a recording and verify that it consumes no journal order (#151)
- [ ] Share one section-name list between `src/journal.rs` and the fingerprint code
- [x] Test that a layout edit or `clear_motion` after a budget stop keeps the original journal stop reason (replacing `get_or_insert` with an assignment survives) (#151)
- [x] Call `load_support_fixture` on a recording session in a test (reverting its `end_trial` to `trial = None` survives) (#151)
- [x] Match the expected error text for the refused `travel` and `generate` in `journal_keeps_running_after_refused_starts_and_observations` (#151)
- [ ] Bound section value length in `sections()` and keep oversized values out of `Check::compare` errors
- [x] Record and replay a night `set_time` mid-trial, not only at tick zero (#202)
- [x] [Switch to a verified delivery paused at its journal cursor or keep playing the old world](testing.md#switch-to-a-verified-delivery) (#133)
- [ ] Clarify the restore example: a `map` plan with unresolved road forms must be passed in its resolved shape
- [ ] Provide a bare `Plan` read after layout edits; agents now have to extract the eight plan keys from `inspect`
- [ ] Bound `JournalQuery.plan` while decoding, before allocating more than 1,024 objects or 4,096 road points within the 2 MiB line
- [x] Compare `journal_restore_checks_explicit_site_levels_before_assembly` with an independent control session, not the pre-reset live trace (#202)
- [x] [Save a short delivery to a private slot and reopen it paused in a new process](testing.md#save-and-reopen-a-short-delivery) (#140)
- [ ] Report writer contention instead of `unexpected slot sidecar` when saving revision 0 over an open slot
- [ ] Handle `casea` and `caseA` on case-insensitive filesystems without self-contention or raw `File exists` errors
- [ ] Use `symlink_metadata()` instead of `metadata()` in `Slot::check`
- [ ] Pin intentional hot-journal rollback on disk even when a slot open is refused
- [ ] Decide whether to bind raw replay bytes: the slot seal binds the journal head, allowing cosmetic JSON changes (slice 6 binds raw bytes with a checkpoint)
- [ ] Replace `TryFromIntError` wording for slot revisions -1 and `i64::MAX`
- [ ] Decide how the protocol should delete or overwrite a closed slot; neither is supported today
- [ ] Retry or report `slot busy: another writer` when two first saves contend on a lock upgrade; both can fail with `database is locked` and leave a reclaimable empty file (about one race in four)
- [ ] Test `-wal`, `-shm`, an orphan `-journal` and a non-regular `-journal` on first save; accepting any sidecar there survives the tests
- [ ] Report the underlying first-save error (for example permission denied on a read-only empty file) instead of always `cannot create new slot: File exists`
- [ ] Document that first save reclaims an empty foreign SQLite file placed by hand in `saves/`, or require a marker
- [x] [Resume fixed walking flows from a verified checkpoint without simulating the prefix](testing.md#resume-a-walking-crowd-without-replaying-the-prefix) (#144)
- [ ] Check a blocked walker's wait against motion time minus elapsed movement, not just the target tick
- [ ] Interrupt a first save with `checkpoint:true` at every point in `interrupted_first_save_reclaims_only_an_uncommitted_name` (review probe: never torn at six points)
- [ ] Terminate a child at the `empty` interrupt hook itself: the test reuses that name only as the blocked creator's tag
- [ ] Cover empty SQLite databases with non-default page sizes and unlocked `-journal` sidecars for a first checkpoint save
- [ ] Pin the size test of the empty-database check (`page_size * page_count == file length`) with a trailing-bytes empty SQLite file: skipping it survives both first-save tests
- [ ] The `non-database` case of the first-save tests is refused in `Slot::connect` and never reaches the emptiness check: say so in the test or add a case that does
- [ ] Match the first-save refusal without the Unix-only `(os error 17)` text
- [ ] Test mixed checkpoint/replay transitions in `interrupted_update` and include `direct` in the generation tuple
- [ ] Pin when corrupted intermediate checks surface: direct resume compares only the first and last checks; full replay checks every stop
- [ ] Clarify why `workers_last_tick` telemetry can differ before the first step after resume
- [ ] Bound checkpoint error replies instead of echoing a hostile 10 MiB string
- [ ] Validate `Walker.level` before allocating the decoded string
- [ ] Use consistent units in the journal and checkpoint limit errors (MiB versus bytes)
- [ ] Reseal a walking checkpoint as `Complete` with residents still en route and assert the status refusal
- [x] [Resume a half-credited supply delivery without replaying the prefix](testing.md#resume-a-half-credited-supply-delivery) (#155)
- [ ] Restore and step past 4,096 custody events without allocations and verify the wrapped ring's oldest index (resetting it to zero survives)
- [x] Count allocations after the second mid-trial supply restore, not just the first (#198)
- [ ] Reject a wrong supply checkpoint status by name before the final clock fingerprint comparison
- [ ] Report `unsupported checkpoint order` (not `walking`) for a tampered supply trace with a non-order event in `Trace::require_checkpoint`
- [ ] Name the list in bounded decode errors for freight and custody lists instead of `journal entries`
- [ ] Derive the slot limit test's `10_485_761` and `10485760` literals from `MAX_CHECKPOINT`, or say why they are a tripwire
- [x] Test the `set_time` and `track_distance` checkpoint refusals on a supply trial, not only on a walking one (#198)
- [x] [Resume a held detour, shift or shuttle at its checkpoint](testing.md#resume-a-held-detour-and-personal-work) (#175)
- [ ] In `Checkpoint::apply`, reject a blocked detour or one that avoids an unused existing road (`same_path`) before the final `lanes` fingerprint
- [ ] Limit the original-position exception to pre-fork ticks instead of relying on the `residents` fingerprint
- [x] Measure allocations across a resumed traffic shuttle turn (`trips > 1`) (#198)
- [x] Compare checkpoint forks with 1 and 4 workers on a scene with at least 2,048 agents (#198)
- [x] Compare a held supply detour with uninterrupted play and resume a diverted shuttle on its return leg (#198)
- [x] Reject hostile `legs` lengths 0 and 257 and out-of-bounds shuttle trip numbers and start ticks in slot tests (#198)
- [ ] Bound escaped detour IDs before the decoder copies the whole string into its scratch buffer; today only the 10 MiB checkpoint cap limits that copy before ID validation
- [x] [Save and resume a delivery after its full journal has been retired](testing.md#save-after-the-full-journal-fills) (#189)
- [ ] Carry the environment phase in compact checkpoints so plans with `progression` can resume
- [ ] Owner: after a journal has filled, `set_time`, `set_weather` and `track_distance` are refused so the delivery stays saveable. Should checkpoints carry the clock and the edited weather preset to allow these orders?
- [ ] Diagnose a nested list in a compact journal instead of reporting `slot journal reordered exceeds 0 entries`
- [ ] Owner: keep or remove the legacy slot readers that the exact-build CLI cannot reach?
- [ ] [Compare a paused resident delivery in the viewer and agent at two camera stops](testing.md#compare-a-resumed-delivery-in-the-viewer-and-agent)
- [ ] [Resume a delivery without moving its manual save](testing.md#resume-a-delivery-without-moving-its-manual-save)
- [ ] Make `journal::replay_only` exhaustive so a new order that checkpoints cannot store is refused in recovery before play changes, not at flush
- [ ] Verify that refusing a recovery open on a plan with `progression` leaves an existing manual slot and `@recovery.sqlite` byte-identical, not just that no `saves/` directory is created
- [ ] Distinguish a failed EOF recovery flush (exit 1, Debug-formatted stderr) from an earlier command error with the same exit code
- [ ] After a recovery commit succeeds but the flush reports an error, should the writer adopt the committed revision instead of requiring a reopen with `resume`?
- [ ] Bound `--scenario` input and legacy tagged decoding. Like the default protocol, it reads lines without the 2 MiB cap of `--journal`, and the legacy decoder buffers every unknown key (100,000 keys: 16.8 MB allocated). Both predate recovery.
- [ ] Diagnose `["recovery_status",1]` as a malformed recovery request instead of `unknown variant recovery_status` listing Command operations
- [ ] Hand off bounded snapshots to one background recovery writer; test cadence, coalescing and slow-write warnings
- [ ] Interrupt recovery writes and measure backpressure, loss bounds and allocations
- [ ] Decide how `--slot` should open existing revision and slot IDs starting with `-` without treating options as IDs.
- [ ] Strengthen the detached-view recording check: only `recorder.is_none()` detects recording after checkpoint history retires; ticks 541–1,420 have no orders
- [ ] Check whether returning early on Reload resets sidebar scroll (inferred from egui, not observed)
- [ ] Decide when to clear a reload error that stays in the banner through play, steps and camera moves
- [ ] Measure and address Reload blocking the UI thread (0.8 s in debug for a 9,000-tick journal)
- [ ] Compare checkpoint and journal restores with uninterrupted delivery; reject divergence safely
- [ ] Restore cargo, door, damage and regrowth after eviction and restart
- [ ] Interrupt a save and verify atomic recovery, source integrity and isolated sessions
- [ ] Match viewer and agent reports for the same save and camera stops
- [x] Record bounded per-paint CPU samples from the viewer driver without changing replies (#102)
- [x] [Choose the offscreen viewer size](testing.md#drive-the-viewer-without-a-window) and check a 2560 × 1440 capture (#184)
- [ ] Repeat the 2560 × 1440 timing run on an idle reference Mac
- [x] Record [caller time in accepted step batches](testing.md#record-cpu-work-per-paint) as a subset of each paint’s update time (#160)
- [ ] In `profile_preserves_frames_captures_and_fingerprints`, check every real `Viewer::show` paint: `0 < step_ns <= update_ns` with ticks, `step_ns == 0` without. Resetting `step_ns` inside `show` or passing a throwaway recorder to `begin_frame` survives today.
- [ ] Pin that `Recorder::step` reads no clock when recording is off, including no fallback to the wall clock
- [ ] Check without a GPU that only `profile_read.samples[]` carries the recorded `step_ns`, not `View`; only the ignored adapter test guards that omission today
- [ ] Pin the exact set of `View` keys in a driver test
- [x] [Distinguish a held survey image from prefetch](testing.md#distinguish-a-held-survey-image-from-prefetch) and count reloads per paint (#224)
- [ ] Reset `Recorder.current` and undo the `Recorder.serial` increment from a failed throttle poll when restarting a profile
- [x] [Count upload bytes per paint](testing.md#count-upload-bytes-per-paint), including streamed pages while the previous image is held (#182)
- [ ] Stage a survey page before the opening paint and assert `initial_geometry_bytes` counts only the fixed base
- [ ] Check upload classes independently: `check_totals` compares three classes to one `SUBMITTED_BYTES` counter, so only pinned values catch bytes moved between classes
- [x] Report [GPU timestamp support, pressure and errors](testing.md#check-gpu-probe-health) with bounded offscreen probes (#107)
- [x] Say in the testing guide that `ui_ns` includes GPU probe polling and preparation when `STRATEGY_GPU_PROBES=1` (#136)
- [x] Test `STRATEGY_GPU_PROBES=1` with `profile_start`, `profile_read` and `gpu_status` in one driver session (#136)
- [x] Match [delayed offscreen UI composite times](testing.md#match-a-gpu-result-to-a-recorded-paint) to the submitting paint without waiting (#136)
- [ ] Assert the whole `profile_read` reply for `Probes::Unsupported` and `Probes::Enabled` in `profile_read_omits_gpu_only_when_disabled`, and build the enabled case through `Probes::open`
- [ ] Assert 240 retained samples and the slot serials after the poll in `one_poll_joins_both_the_oldest_and_a_newer_sample`
- [ ] Remove the redundant `end <= start` check if `ns > 0.` already rejects non-increasing GPU timestamps
- [ ] Describe `gpu` as optional but not nullable in the profile schema; the driver omits the key when probes are off
- [ ] Require `Streaming.pending` in the profile schema: the driver always writes the key, even when its value is null
- [ ] Measure scene-pass GPU time separately; the UI probe does not cover scene passes
- [ ] Cover the opt-in from `Probes::requested()` to `Probes::open` in the default suite: forcing `true` in `Driver::at_rate` fails only the ignored GPU test
- [ ] Test an exhausted ring: eight retired slots keep `pending` at zero and increment `dropped` every eighth paint
- [ ] Pass `false` instead of `Probes::requested().unwrap()` at the three `Driver::from_source` test calls in `drive.rs` so the caller’s environment cannot enable or break them
- [ ] Unit-test the adapter feature mask so unsupported timestamp requests never reach device creation
- [ ] Exercise GPU probe slots 1–7 on a device: the lowest free slot can be slot 0 on every healthy sample
- [ ] Check probes on a second backend and on an adapter without `TIMESTAMP_QUERY`
- [ ] Measure profiler overhead and report GPU timing without blocking the frame thread
- [ ] Check warm seam retention and cold jumps against upload and frame-time limits
- [ ] Agree on hardware, settings, workload, limits and VRAM accounting (owner decision)
- [ ] Measure cold and warm frame times, CPU, GPU, peak memory and streaming stalls on target hardware

The [authored extent reader](testing.md#read-an-authored-settlement-extent)
keeps the readiness coordinates and river. The 64 × 64 region square starts
at `[−1536,−2304]` with a flat, dry exterior. Preflight places the lodge
on page `[39,3]` and rejects a centred square without changing the plan.
Binding distinguishes a change to the plan file alone from a change
to the resolved layout or extent.
`--authored` describes and verifies these pins without publishing a
manifest or replacing a session. Next check: keep the verified identity
separate from any future region bake and play slot.

**Build:** integrate the preceding phases into one versioned scenario.
Keep authored plans, rebuildable regions and play saves separate. Expose
save, reload, diagnostics and comparisons to agents and the desktop viewer.
Compare [checkpoint and replay](engine-direction.md#7-region-packages-streaming-and-saves)
against uninterrupted delivery. Reject a damaged or divergent restore
without replacing the active world.
Reserve save and journal hooks for
[script identities, state and reload versions](#7-gameplay-scripting).

**Owner decisions (2026-12-20):** a save loads only under the exact rules,
build and plan revision it was written with, without silent migration.
Use named manual slots and bounded crash recovery, with full replay history
only as an optional archive. No time passes while closed: resume paused
and advance production and regrowth only on simulation ticks.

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
Process memory, static geometry counts and software rendering cannot
establish a VRAM pass. Missing target measurements leave this gate open.

## 7. Gameplay scripting

**Today:** only a [local draft](testing.md#apply-a-local-dispatch-draft)
can run the load decision in a VM. [JSONL session commands](../src/lib.rs)
supply plans, orders and recipes. By default Rust decides
[which load to dispatch](../src/traffic/supply.rs),
[when to start a batch](../src/traffic/supply/production.rs),
[who gets each order](../src/traffic.rs) and
[when work finishes](../src/traffic/work.rs). It also governs
[convoy orders](../src/traffic/control.rs) and
[right of way](../src/traffic/priority.rs). Phase 5 has yet to test
reassignment policy.

**Owner decisions (2026-12-21):** move the delivery dispatcher first.
Its working-street replies must match the compiled rule byte for byte.
Engine mechanisms stay in Rust. The script chooses the dispatch and
nothing else. A refused dispatch rolls back and reports the error.
Never retry it with the compiled rule.

Authors edit trusted local scripts beside the scenario. Published
revisions keep immutable copies. Controllers are stateless. Load edits
only on explicit **Apply**, not through a file watcher. Show rejected
scripts and the reason for refusal; keep the running controller.

**Binding choice (#180):** use optional `mlua-sys` with the C++
VM bundled by Cargo. Run strict analysis in a separate
`luck_type_checker` executable at load. The [dependency checks](testing.md#check-the-luau-dependencies)
cover VM calls and the strict helper. Apply switches the rule between
ticks. The viewer pauses on refusal. Drafts are outside recording and
publishing. Next, agree on immutable script identity and reload events
before changing saved forms.

**Progress**

- [x] Isolate the native crew load decision and [pin dispatch replies](testing.md#dispatch-from-finite-stock) before scripting (#71)
- [x] Stage the whole dispatch and roll it back when a rule refuses a later crew, before any fallible rule runs live (#92)
- [x] Refuse a load for a second crew with production running and tell the refusal reasons apart in the test (#92)
- [x] [Retry a refused production tick](testing.md#dispatch-from-finite-stock) on the next step before advancing; publish each due batch exactly once (#129)
- [ ] Pause on a refused playback step and show the error ([local draft check](testing.md#apply-a-local-dispatch-draft), pending review)
- [ ] Name the tick reached when a multi-tick `step` accepts only a prefix, and document that exception beside the testing guide’s rule that rejected commands preserve state
- [ ] Test a session retry after a refused wake tick with all production finished, and pin the tick-2 reservation timestamp directly in `retry.rs`
- [ ] Test a refused clock-bound probe in `Recorder::prepare`: replacing `?` with `.ok()` survives the journal tests
- [ ] Document or align the recorded step across the 11,889-tick bound, which commits nothing on a refusal, with the unrecorded step, which commits the accepted prefix
- [ ] Guard `space::assert_split(None, ..)` so only the avenues child process can call it: a future shared-process test would reintroduce the `JOIN_ATTEMPTS` race
- [ ] Assert `workers_last_tick == 1` after the one-worker step in `refused_due_tick_retries_once_on_one_and_four_workers`
- [x] Return the refusal without retrying the compiled rule (owner decision, 2026-12-21)
- [x] Move dispatch first and keep engine mechanisms in Rust (owner decision, 2026-12-21)
- [x] Choose the optional Rust binding, bundled C++ VM and separate strict checker after [comparing dependencies](testing.md#check-the-luau-dependencies) (#180)
- [ ] Add fault probes for removing the GC stop (U9) and the `dispatch_load` exception boundary (U10); neither mutation failed the smoke tests
- [ ] Preserve checker stderr in the probe, exercise actual delays and signal crashes (currently zero deadline and nonzero exit), and bound the reader’s lifetime when a descendant holds stdout open
- [ ] Resolve non-portable arithmetic before exposing it: `%` can contract to FMA on arm64 and `^` uses platform `pow`
- [ ] Verify the Linux link and x86_64 NaN sign
- [ ] Define the typed, versioned API, sandbox and per-tick budgets ([DispatchV1 draft](testing.md#apply-a-local-dispatch-draft), pending review)
- [ ] Match the compiled dispatcher's working-street replies byte for byte in strict Luau ([one and four workers](../tests/luau_binding.rs), pending review)
- [ ] Run the dispatcher under a sanitizer and complete the [full local verification pass](testing.md#what-we-verify-now) before merging
- [ ] Pin the shim's compiled bytes to optimization 1 and debug 1; the step test alone cannot distinguish O2
- [ ] Name the missing companion `.jsonl` file in the `--apply-dispatch` error
- [ ] Decide how a published revision records the exact script it ran (owner decision). The fingerprint includes the applied module under `dispatch.v1`, but no saved form stores it
- [ ] Keep the viewer responsive during Apply: the synchronous checker can block the UI thread for up to 10 seconds
- [ ] Hot reload during play without recompiling; keep the old controller on type, load or budget failure
- [ ] Replay and restore a delivery across a reload and match uninterrupted play
- [ ] Meet tick-time, memory and allocation budgets with scripted controllers and 8,192 walkers

**Build:** put all game mechanics in [strict Luau scripts](engine-direction.md#9-gameplay-scripting).
Hot reload gameplay controllers during play without recompiling the engine.
Rust keeps the simulation clock and kernel, movement, geometry, routing,
rendering, streaming and saves. Run the same script in the agent session
and desktop viewer. Give it access to the engine only through a typed,
versioned API.

Expose only simulation state and the tick. Give scripts no wall clock,
OS randomness, file or network access. Fix iteration and event order
across replays and worker counts. Run controllers on decisions and events,
never inside the per-walker movement loop. Keep the [movement schedule](../src/traffic/space.rs)
allocation-free. Luau has a garbage-collected heap. Set a fixed per-tick
instruction budget, a heap memory cap and an allocation limit. Measure
tick time and allocations against the Rust baseline, including collection
pauses.

At load, run Luau's analyzer in strict mode on every script against the
API type definitions. Stage a fresh controller using only engine state.
Reject a type error, failed load or budget overrun without changing the running
controller or world. Switch only at a tick boundary. Journal the tick and
script identity and retain the exact version for replay.

**Exit checks:**

- Match the Rust replies on the [working street](../tests/agents/working_street.rs)
  byte for byte. At tick 360, while two carriers have grain, edit the
  dispatch script to send one carrier at a time. Switch at the next tick
  boundary without restarting. Both loads must arrive, then just one
  carrier must leave on the next grain trip.
- Try a type error, a load error and a forbidden
  sandbox call, then exceed each budget separately. Report each refusal
  and match a run with no edit.
- Replay the journal and restore from checkpoints before and after the
  reload. Match uninterrupted simulation replies byte for byte.
- Run scripted controllers in the [8,192-walker trial](testing.md#measure-thousands-of-walkers).
  Check tick time, peak memory and allocations against the agreed limits,
  including garbage collection. Match serial and multi-worker replay.

## When the engine is ready

Run **one saved, seeded riverside settlement** through the following sequence.
Separate passing benchmarks are not a substitute.

**Progress**

- [x] [Replay the resident readiness reference](testing.md#run-the-readiness-reference-replay): deliver four bread by tick 12,610 while the timber convoy is still on the road (#130)
- [x] [Profile the readiness delivery from two cameras](testing.md#profile-the-readiness-delivery-from-two-cameras) and compare town and road redraws through tick 12,610 (#225)
- [x] Match all 16,380 active tickets after a fresh journal replay at tick 360 of the [readiness reference](testing.md#run-the-readiness-reference-replay), even after the custody ring wraps (#143)
- [x] Assert `trace.events` (sequences 16,376..=16,391) and `trace.requests` in the fresh readiness replay check at tick 360; `check()` requests `limit: 16` and reads neither (#157)
- [x] Unit-test `custody_trace` `active` order where a lower-numbered resident holds a higher-numbered request (#157)
- [ ] Check active-ticket order for a retried unit (`attempt > 1`) once a live cancellation or retry path exists
- [x] Assert the `Comparison` returned by `publish()` (`target`, `checked`) in the fresh readiness replay test (#157)
- [x] List the release-only readiness replay (`cargo test --locked --release --test agents readiness::`) under 'What we verify now' (#149)
- [x] Say in the testing guide that the east town lies 209 m beyond the 384 m relief and that 2.19 km is the straight leg of the approach (2,201 m with the spur) (#149)
- [x] Fix the readiness test comment: the parsed 4.1 MB `custody_trace` is held beside one traffic reply at tick 360 (#149)
- [x] Give tick-less replies a name in the readiness wire-bytes mismatch message instead of `tick null` (#149)
- [x] Stop `replay(1)` repeating `generated(1)` and `check_plan` (#149)
- [x] Guard the four-worker `check_plan` in `food_arrives_while_the_timber_convoy_is_still_on_the_road`: removing it lets a four-worker-only generation change pass the readiness selection (#157)
- [ ] Approach the riverside settlement through kilometres of forest
- [ ] Follow thousands of inhabitants and check rerouting after a move and a closure
  - [x] [Pin what an edit and a held diversion do to a live delivery](testing.md#what-an-edit-does-to-a-live-delivery) (#152)
  - [x] Compare lane 1's `position[0]` or a fingerprint against an undiverted control after the walk in `only_the_diverted_lane_takes_the_ridge`: bumping its hidden `elapsed` by one tick during `avoid` survives (#156)
  - [x] End `refused` in `tests/agents/closure.rs` with a check that both transcripts are exhausted, as `tests/agents.rs` does (#156)
  - [ ] Compare whole `agents[id]` objects in the spaced loop of `only_the_diverted_lane_takes_the_ridge` and name the resident in the 8 m assertion
  - [x] [Preview a new trip after a site move or road removal without changing the live delivery](testing.md#preview-a-trip-without-changing-a-live-delivery) (#159)
  - [x] Check the existing-site and road-only conditions before cloning the world in `candidate_route` (#187)
  - [x] Refuse `candidate_route` on a streamed session with a resident-only message like `fingerprint` does, and say in the testing guide that it is resident-only (#187)
  - [x] Pin that `candidate_route` builds one snapshot for both the route and the forecast (#187)
  - [x] Automate the read-only checks on plain traffic, solo travel, a held diversion, a scenario slot session and a route with a level change (#187)
  - [x] Say in the testing guide that an unknown `from`/`to` or `from == to` is a `route_error` and an absent road id an `invalid_edit` (#187)
  - [ ] Reach the 4,096-point and ±10,000 m route limits through `candidate_route`: removing `check_route` in `candidate::trip` still passes (K5)
  - [ ] Pin the driver’s `streamed: false` decoder path without a GPU; only the ignored `drive_rejects_malformed_resident_queries` checks it today
  - [ ] Compare the layout as well as the walker in the solo candidate read-only test; a layout change currently goes undetected
  - [x] [Show which lanes and cargo a candidate edit would strand and who has passed the fork](testing.md#check-which-carriers-have-passed-the-fork) (#165)
  - [x] [Check `candidate_impact` queued units](../tests/agents/candidate_impact.rs) on a returning lane and a lane without cargo: queued residents count as zero units (#211)
  - [x] [Move the origin door](../tests/agents/candidate_impact.rs) and check that `candidate_impact` lists walkers in `on_road`, not past a fork at 0 m (#211)
  - [x] [Group active lanes by avoid filter](testing.md#check-which-carriers-have-passed-the-fork) in `candidate_impact`: [build at most one graph per filter](../src/candidate/tests.rs) and [preserve split-lane order](../tests/agents/candidate_impact.rs) (#219)
  - [ ] Sort `candidate_impact` work by `(avoid, index)` so lanes with the same filter are always visited in index order
  - [ ] Test a reordered `candidate_impact` reply with more than 20 rows and a split lane: the current small case still passes with an unstable final sort
  - [ ] Test a split lane where the current group is affected and the retained leg is unchanged: sorting by `(lane, affected)` must not put the retained leg first
  - [ ] Check candidate routes and their impact in the saved settlement and on crowded avenues
  - [x] [Keep a temporary road closure across new trips and returns](testing.md#close-a-road-to-new-trips) without changing the saved plan (#197)
  - [ ] Give library clients a closure-aware route and forecast: `World::snapshot()` and `Motion::forecast(&World)` ignore the private session policy; protocol queries already use it
  - [x] [Close a road during a delivery](testing.md#close-a-road-during-a-delivery): reroute carriers up to the fork, finish the old leg past it and refuse orders that would strand cargo (#210)
  - [ ] Decide what happens to stranded cargo before allowing a closure with no safe route
  - [ ] Support closing more than one road at a time
  - [ ] Identify the cohort in each split `candidate_impact` row: the rows share a lane index and no field names the group
  - [ ] (owner decision) Moving an occupied destination is refused, but turning its door, `remove`, `vary`, a valid resize or moving the source still ends the trial and discards in-flight cargo. Extend the refusal or keep it limited to destination moves?
  - [ ] Agree how to persist closures before admitting them in recorded sessions, slots or checkpoints
- [ ] Follow grain to bread at night in rain; match carrier, cargo and stock after a mid-delivery restart
  - [x] Match the [first bread credit](testing.md#match-the-first-bread-credit-at-night) at tick 5,475 at 19:19 between the headless replay and the viewer at 30 and 144 Hz, on one and four workers (#158)
  - [x] Follow [grain through dusk](testing.md#follow-grain-through-dusk) at 30 and 144 Hz and check that lifting the mill roof preserves shelter (#166)
  - [ ] In `readiness()`, assert the whole `plan.environment` is `{"minute":1020}` before overwriting it so new fields cannot disappear silently; add `"{hz} Hz, tick {tick}"` to the shadow-direction and headless position assertions
  - [x] Run `daylight_first_bread_at_night` with `STRATEGY_WORKERS=1` in the 'What we verify now' graphics selection, or say there that the one-worker whole-viewer comparison only runs from its own section (#178)
- [ ] Hot reload the Luau delivery controller and reproduce the change on replay and restore
- [ ] Replay in isolated sessions and compare named ticks and camera stops
- [ ] Run the performance pass alone on agreed hardware
- [ ] Review the moving settlement and controls for readability and responsiveness (human check)
- [ ] Confirm all seven phases meet their exit checks and link the replay and hardware results
- [ ] Record the decision to start game development (owner decision)

1. Approach through dense forest from several kilometres away. Reveal
   mountains, cliffs, a river, bridges and hundreds of varied buildings.
2. Follow thousands of animated inhabitants using roads, stairs and bridges.
   Move a building and close a crossing. Inspect the new routes or failures.
3. As night falls and rain starts, follow grain from the store to the mill,
   flour to the bakery and bread back to the store. Hot reload the Luau
   dispatcher during the trip. Leave while work continues, return and save
   mid-delivery. Restart and verify the same controller, carrier, cargo and
   final stock at each site.
4. Replay the sequence unattended in isolated sessions. Compare state at
   named ticks and capture the same camera stops. Run the performance pass
   alone on the agreed hardware. Review the moving scene and controls with
   a person, not just the counters.

**Pass only when** all seven phases meet their exit checks, the integrated
replay and passing hardware results are linked here, and human review
confirms the settlement is readable and responsive. Record the decision
before starting the game.

Combat, horde behaviour, campaign progression, economy balancing and
[scout reports](design.md#a-siege-on-the-river-proposed-mechanics)
are outside this gate. Logistics and reassignment are engine tests.
The trials above compare designs; a particular lamp,
canopy or placement algorithm is not a condition for starting the game.

## Keeping this page current

Add a line under the right phase when work is planned, not when it lands.
Every PR that advances or completes an item must annotate or tick its line
in that PR and include its number. Use `(in review: #PR)` for pending work.
Tick only work merged on main and verified by a cited test or other evidence.
Human checks and owner decisions need a recorded result before ticking.
A tick does not mark a phase or exit check as passed.

In every PR that changes a milestone, keep the opening summary, status
table and affected phase in sync. State what now works, what remains and
the next test. Link the replay, measurement or review behind a pass. If a
check regresses, reopen it. Keep detailed commands in
[testing.md](testing.md) and changes to design targets in
[engine-direction.md](engine-direction.md).
