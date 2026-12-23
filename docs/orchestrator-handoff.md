# Orchestrator handoff

Written on 2026-12-22 for the agent that takes over orchestration of this repository on another machine. It records how the work was run, where `main` stands, what comes next and what the owner has still to decide. [AGENTS.md](../AGENTS.md) and [the roadmap](roadmap.md) are the authority; where this page disagrees with them, they win. Delete this page once its "Next work" list has been worked through or replaced.

## Your role

You coordinate implementers and reviewers, read every diff and every still yourself, merge pull requests and report to the owner. You write no engine code. The owner picks the features; you sequence the slices inside them.

## Owner rules that are not in AGENTS.md

- **Models.** Implementers run on Claude Opus 5.5. Reviewers run on Astra 6.3 at low reasoning effort. The owner set this on 2026-12-22 for all later work.
- **One or two features at a time, picked by the owner.** The two picked features are listed under "Next work". Do not open a third without asking.
- **Tick the roadmap.** Prefer the slice that completes a roadmap item over one that only moves an item forward. At handoff, 3 of the 15 items in A1 and A2 are ticked.
- **Half-size slices.** A slice should be runnable in the default valley within about fifteen minutes of work starting and reach a pull request soon after. Ask every worker for a wall-clock timeline in its report.
- **Look choices go to the owner before merging.** For a visual choice, have the worker render an A/B/C sheet from the same camera and give the owner the file paths to open. The owner answers with a letter. Their taste so far: warm, weathered, less saturated; they chose the worker's weathered option each time.
- **The owner tries interface work live.** For a change to the viewer's controls, give the owner the run command for the branch and say what to try. Do not wait indefinitely for an answer.
- **No seed-specific tuning.** Layout of a particular seed is game work, not engine work. Bring general seeded rules and what they produce across a range of seeds, never a hand-fitted seed.
- **Short messages.** Lead with the outcome, in plain sentences. Say what is being waited on. Flag judgment calls as such.
- **Art is generated in code** (decided in #238). The mill belongs at the river's calm reach.

## How a pull request was taken to merge

1. The implementer works in its own worktree on a feature branch and opens the pull request against `main`, with before and after stills of the default valley from one fixed camera, or a `--drive` trace and its result when the picture does not change.
2. Read the diff and open the stills yourself. A still that was not looked at is not evidence.
3. One independent review round, read-only, by commit SHA, with pointed questions. It blocks only on a defect a player can reach in the default valley or a break of an AGENTS.md priority. Everything else becomes a GitHub issue.
4. Run the four checks on the tree that will land (the head merged with current `main`; `git merge-tree --write-tree <main> <head>` gives that tree without touching a worktree):
   `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, `cargo test --locked`, `cargo check --locked --no-default-features`. Run one cargo job at a time on a shared machine. A merge with no textual conflict can still fail to compile, so check the merged tree, not the head alone.
5. Run the ignored GPU tests on a machine with a GPU, using the command under "Commands" (about nine minutes). Two failures are a known baseline (see "Known gaps"). Also have someone drive the default viewer built from that commit for a few minutes as a new player would; this caught defects that every test passed over, twice on the last day.
6. Merge with a merge commit and the expected head SHA. Then bring every open branch up to the new `main`; traces and the roadmap page conflict often.

Agent sandboxes on the previous machine could commit but could not push, fetch, add worktrees or reach a GPU. Each implementer therefore had one helper that only ran commands (git network operations, GPU tests, captures) and wrote no code. Check what your own environment allows before planning around this.

## Where main stands

`main` is at `bc925d9a` (the merge of #340). Roadmap ticks: A1 2 of 7, A2 1 of 8, A3 to A5 none.

What the default valley shows today: a street of kit-built homes, a store with a round back wing and a watermill on two graded parcels; a stone gate flanked by two crenellated towers, with a timber palisade and watchtower along the town's flank; a graded cart road from the gate down to the mill; a stone arch bridge to a bakery on the far bank; six carriers running grain, flour and bread. The controls are a top strip (stock, clock, Map, Home) and a bottom dock (Draw road, five buildings, Overlays, View, Scenario), with a selection card, previews before every click, and undo.

Merged in the last working session, oldest first: #327, #330 (buildings on natural ground), #331 (undo and road preview), #336 (two-strip controls in place of the sidebar), #339 (walls and gates by typed command in the streamed valley), #329 (timber bridge and far-bank bakery), #342 (round back wings), #340 (two-tower gate, palisade, and the graded parcels of #334, which landed through it).

Three parked ideas were checked and closed without a pull request because `main` already covered them or they failed their bar: scenery regrowth after a land commit (already done by #261, one inferred gap filed as #341), refusing mixed capture-fixture flags (already refused), and two anti-aliasing prototypes (see "Decisions waiting on the owner").

## Next work, in order

None of this is started. The first feature is the Live valley's controls; the second is the valley's landform and street. Each entry names the roadmap item it completes.

**Feature 1: Live valley controls** (specification: [ui-spec.md](ui-spec.md); slices 1 to 3 are merged)

1. **Wall and Gate tools with preview.** Ticks A2 "Placement preview & route feedback". The engine half is merged in #339; its description ends with "What PR B still needs", which is the brief: a `PreviewWall` command built like `PreviewRoad`, refusals in player words at the cursor, a three-click wall tool, a gate tool that snaps to a wall line, Wall and Gate in the dock, and Remove and Close/Reopen on the selection card in place of the gate list in the View drawer.
2. **Live layout leftovers.** Ticks A2 "Live layout": free rotation, role change from the selection card, a road-connection toggle, road widths, pinned roads.
3. **Finding your way and scenes** (specification slices 4 and 5). Ticks A2 "Scene and location controls": named views and kit comparison scenes, zoom at the pointer, a camera that pulls back past 72 m to the whole valley, a way to hide the interface. The Map panel gets its content here.

**Feature 2: the valley's landform and street**

4. **A palisade that lines the approach.** Barriers stand on slopes and gates fit native roads now (18 of 24 seeds get a palisade, all 24 the second tower), but the generated palisade still runs along the town's flank. Not needed for a tick.

Roadmap items that the two picked features do not reach: Painted kit (painted atlases), Light and material depth (HDR target, warm glow, stable edges), Live graphics controls (cost per effect, VSync, 120 Hz), Inhabited ground, Water in motion, Watershed to gorge, the rest of Seeded world editing (vistas, old roads, former settlements), Seasonal planting, and all of A3, A4 and A5.

## Decisions waiting on the owner

- **Cut or defer.** Milestone A lists 26 items and 3 are ticked. The owner was asked more than once which of the unreached items above to cut from Milestone A or defer; no answer yet. Recommendation given: keep A2's crossings, placement and layout items and A1's street item, and defer HDR, 120 Hz interpolation, former settlements and seasonal planting until a first playable pass exists.
- **The defences tick.** A1 "Working street and defences" was ticked in #340 on a judgment call: every element in the item's wording stands in the default valley and the gate approach is framed by two towers, but the palisade runs along the town's flank with a gap to the stone curtain and does not line the approach road. 18 of 24 generated seeds get one (7 when it was ticked). The owner was told and may ask for it to be unticked.
- **World-editor mode and Scenes menu** ([interface specification](ui-spec.md), section 6): whether land and river editing leaves play for its own mode, and whether the Terrace moves into a Scenes menu.
- **The resident viewer.** Several controls still exist only in the older resident viewer (map export, larger crews, the Luau draft session). Whether to port them to the Live valley or retire that viewer is undecided.
- **How a published plan revision records its Luau script** (A5).
- **Edge flicker.** Two anti-aliasing prototypes (temporal and render-scale) did not meet the bar and were dropped. 8x MSAA is on `main`. Whether to spend more on this is the owner's call.

## Known gaps and traps

- **26 of 50 seeds (60–109) fail hydrology** before any siting runs, so they have no valley to judge. Count river errors separately from dry passes when sweeping seeds.
- **A bank is not a guarantee of water.** The street generator checks whether the dug race turns the wheel and falls back to an ordinary mill where it does not.
- **A barrier's seat is derived, never saved.** `src/barrier/seat.rs` works out how a piece meets the ground from its plot, its kit's `seating` and the land. A tool that draws or checks a piece must ask for the seat instead of assuming level ground.
- **Two GPU tests fail on `main` and have for a long time**; both are hydrology comparisons. Treat any other GPU failure as new.
- **The bridge is just off-frame in the start view.** A player finds it by following the road past the watermill. Shifting the start camera broke other traces, so it was left; the whole-valley camera in "Next work" item 3 is the real fix.
- **The Map panel is nearly empty**, and delivery ticket history is reachable only through F4 then F7.
- **Streamed edits are not saved.** The Live valley is unsaved play until A5.
- **Traces depend on machine speed if they advance without `settle` after an edit.** Use `settle` after moves and edits, and bounded `wait_for` for deliveries, not fixed frame counts. Concurrent builds have made route waits time out; serialize GPU work.
- **After a layout change, rebuild and rebake navigation**, and recheck named click targets: a new grade or deck invalidates old coordinates. A click that lands on a control strip is dropped without an error; recentre the map first.

## Code map

**Live valley controls** (under `src/viewer/`). `survey/hud.rs::strips` owns both strips and their drawers; `hud.rs::Binding` constants drive both hit-testing and labels; `clear_spot` places the card and notices where they do not cover the selection. `survey/roads.rs` holds `build_bar`, `road_overlay`, `blocker`, `outcome_toast` and `undo_action`. `survey/placement.rs` holds `site_input`, `tool_actions`, `selection`, `building_controls` and `cancel_site`. `survey/preview.rs` draws `ghost`, `shell`, `cross` and `caption`. Keep the dock clear of the rightmost 270 px, also at 790 × 590.

**Adding a live command, following Draw road.** In `src/regions/`, add the `Action` and `Reply` in `mod.rs` and mirror the `Operation` and its conversion in `decode.rs`. Wire `Cache::execute`, `apply_live` and `Action::replay` (commits only). `physical/forecast/live.rs::prepare` turns a preview into the same staged edit as the commit and never publishes or records a preview. In `view.rs::Live`, `aim_road` updates at once, `check_aim` coalesces hovers and `finish` rejects stale replies. In a `--drive` trace, `click` by exact label and `world_pointer` already exercise the same input path as the mouse; do not write a second solver. Interface-only commands extend `controls.rs::Control`.

**Walls and gates.** `src/wall.rs`: `World::wall` and `lay` require end, tower, end on cardinal arms of 4–82 m; `wall_crossings` finds possible gates; `fit_opening` re-lays an intact line and keeps gate ids. `admission.rs::admit` compares access with and without the barrier. Streamed wall edits live in `src/regions/physical/forecast/live/barrier.rs` (lay, fit an opening, remove, break; pieces belong to the line named by their tower id) on top of a general multi-plot edit in `live/plots.rs` that stages, checks and publishes or restores any list of plots under one undo entry. Generated defences are in `src/generate/defences.rs`: a straight wall with one gate is laid as two lines with a tower either side, and a refused wall is shortened until the world accepts it.

**Damage.** The only state is `Site.broken`, the kit part names the `break` command took out. `src/support.rs` works out what still stands from the kit's `parts` links and `src/geometry/rubble.rs` turns the rest into rubble, so mesh, collision, shadows and routes all read one wrecked model. `Site::obstructs` and `shut_ground` ask that model where a damaged piece still bars the way. Buildings name their parts by the side seen from the door (`src/geometry/house.rs`, links in `assets/buildings.json`), so a damaged one is never moved or refitted. Never store what dropped, and never name a kit or part in a rule. Props (`assets/props.json`) are `PlacedSite`s that `src/dressing.rs` derives for each region from the layout: picked, swept, shaded and broken as any site, but never stored. Their damage is `Navigation::props` in the valley and `World::props` in a resident session, by prop id. `KitProp::room` is the ground their rubble may lie on.

**Valley generation.** `src/generate.rs`: `Recipe::pass` builds the street and transforms recipe walls and openings through `Street::at`; `Street::crossing` fits the deck. `src/generate/parcels.rs`: `Layout::survey` and `Street::fit` grade the bank and the inland frontage, `Layout::approach` joins them and `Layout::walled` widens the graded ground under wall lines. Keep `Recipe::baked_bench` in step with it for streaming. `src/generate/cover.rs` replants generated trees and rocks after a land commit. `src/terrain/relief/{race,earthwork}.rs` supply the wheel. Barrier kits are data in `assets/barriers.json`; building kits and their wing plans are data in `assets/buildings.json`.

## Commands

The default valley is `cargo run --release --locked -- --viewer` with no file.

The ignored GPU tests, without the release-only and multi-kilometre sweeps:

```sh
cargo test --locked --no-fail-fast -- --ignored --skip assembly_sweep --skip planted_wards --skip translated_assemblies --skip translated_opening_limits_fit --skip translated_openings_stop_rain_before_it_leaves_the_wall --skip street_sweep --skip village_sweep --skip long_basin_course --skip bank_survey --skip spillway_survey --skip long_course_work --skip release_matrix --skip river_lengths --skip stress_spills --skip benchmark_highroad --skip benchmark_village --skip profile_delivery_from_town_and_the_lodge_road
```

Expect 2 failures, both in the hydrology binary: `dry_plans_bytes_and_captures_match_baseline` and `long_flank_water_replies_match_before_total_limits`.

Sweep seeds 60–109 (columns: seed, result, riverside, bridge, mill kind):

```sh
cargo build --release --locked
jq -c 'range(60;110) as $s|.recipe.seed=$s' scenes/river.jsonl | target/release/strategy-engine | jq -sc 'to_entries[]|[.key+60,.value.result,.value.plan.bench!=null,.value.plan.roads.bridge!=null,.value.plan.sites.plot2.construction.archetype]'
```

Stills of the default valley from fixed cameras:

```sh
mkdir -p target/views
STRATEGY_DRIVE_HZ=10 target/release/strategy-engine --drive <tests/traces/live-views.jsonl >target/views/live.jsonl
i=0; jq -r 'select(.png_base64)|.png_base64' target/views/live.jsonl | while IFS= read -r png; do i=$((i+1)); printf %s "$png" | base64 -d >target/views/$i.png; done
```

Run it on the base and on the head and compare. In a driven run, check `editor_error`, refusals and `delivered`, not the exit code alone.

Stills for a pull request were kept off the feature branch: either on an orphan `evidence/<name>` branch referenced by commit SHA through `raw.githubusercontent.com`, or as GitHub attachments. Check that the image URLs load without being signed in.

## Open issues

Review follow-ups are grouped per pull request. None blocks play in the default valley.

| Issue | About |
|---|---|
| #345 | Valley defences: follow-ups from the #340 review and hands-on |
| #344 | A road click on the bridge approach bend is refused as too steep |
| #343 | Round wings: notes from the #342 review |
| #341 | Replanting after a land commit does not see buildings and roads placed in the session |
| #338 | Bridge deck end: grass pokes through the last plank on a cross-sloping bank |
| #337 | Live valley controls: follow-ups from the #336 review |
| #335 | Valley crossing and parcels: follow-ups from the #329 and #334 review |
| #333 | Buildings on natural ground: follow-ups from the #330 review |
| #332 | Road drawing and undo: follow-ups from the #331 review |
| #303 | Two release-only render checks fail on `main` |
| #288 | Profiler recordings are inaccurate across a streamed land replacement |
| #285 | Region baker can publish a page its reader refuses when a barrier kit is very dense |
| #283 | Admit a cart road only where its towed axle stays on the ribbon |
| #232 | A refused building drag pauses the running delivery |
| #231 | A refusal message stays on screen after its cause is gone |
