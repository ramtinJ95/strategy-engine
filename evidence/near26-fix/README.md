# Nearby nameplates — combined correction proof

Source `d8814aa2ad7aadab0b16b40ceb8bc30c339f1372`; reviewed head `742a3431`; exact main base `c4a60aea`. All pictures are owned offscreen captures from the default Live valley, roofs on, at native pixel size. A/B/C sheets are **main / reviewed / corrected**, left to right, without resizing. Individual stills are beside them.

![1160×740 A/B/C](opening-1160x740-ABC.png)
![790×590 A/B/C](opening-790x590-ABC.png)

## Opening association and stable targets

All 13 opening titles remain. At 790×590 House 2 is now beneath its own leftmost near-row roof, rather than stacked under House 4. Leaders join actual roof-piece interiors to the painted title/status rectangles, not upper model-box corners or invisible hit margins. Existing hit padding, font sizes and controls remain. Occupant and five-pip larder slots reserve their space even at zero. Static roof points are cached by scene/geometry revisions; moving people do not contribute candidate edges.

The stationary House 2 pointer now selects `plot5` at both sizes. All 13 title centres remain exactly unchanged through ticks 31 **and 67**, including Store. The reviewed binary reproduces the wrong `plot7` selection and 54.29 px / 43.95 px House 2 / House 4 jumps. See `stable-*.json`, `stable-*-*.png`, `reviewed-wrong-selection.png` and exact input traces.

![Minimum opening](fixed-790x590.png)
![Correct stationary click](stable-790x590-selected.png)

## Original bakery drag

No input or test was changed. The original first 23 lines of `tests/traces/streamed-move.jsonl`, at 10 Hz on an owned baked-navigation database, leave the reviewed head on plot2 with no move. The corrected head selects plot3 and records `last_move={"id":"plot3","center":[134,-77]}`. Every site pin and defensive-piece centre receives a scene-drag exclusion; there is no bakery-specific case.

![Bakery moved by original drag](fixed-bakery-move.png)

## Inspector, moving traffic and remaining limits

The uninterrupted physical 7 → 8 → 5 → 6 sequence retains all four named bread alerts and correct selections. Hover + eight paused frames stays stable. A walking Aylmer also leaves all four alerts fixed (maximum displacement 0 px), the stationary House 7 click selects plot10, and subsequent ordinary road and actual-position carrier clicks work. See `stable-alert-traffic.json` and `traces/alert-traffic.jsonl`.

![Four alerts with House 7 selected](crowd-house7.png)

Crowded leaders remain a limitation: with the House 7 inspector open, conservative ink-to-roof-envelope gaps are House 7 **239.9 → 199.9 px** and House 5 **62.0 → 90.4 px**. These bounding-envelope distances are lower bounds, not proof of correct association; the actual roof-interior links and images are the relevant visual evidence. The inherited inspector/summary overlap is unchanged.

The approved urgent-only empty-road experiment was reverted: a genuinely walking carrier caused a 125.5 px alert jump and a stationary House 7 click selected plot9. The final source keeps people, walking ribbons, drag centres and work outlines as hard exclusions. Rejected trial code is not included.

## Checks and reproducibility

The unchanged named moved-door test, three pin tests, carrier, wall, placing and sightings tests all pass: **8/8**. Fmt, clippy all-targets with warnings denied, headless check and exact locked release also pass. No roadmap, scene, simulation, renderer, driver, existing trace or regression budget was changed; the only test edit removes temporary geometry printing. Logs are under `checks/`.

Build in the source worktree with `LANE=near26 bash ~/strategy-orch/lock.sh heavy cargo build --locked --release --bins`. Replays use `STRATEGY_DRIVE_HZ=10`, matching `STRATEGY_DRIVE_SIZE`, fresh owned `TMPDIR` and cache, and the published `traces/*.jsonl` with `--drive`. The streamed-move trace opens a baked navigation package created with the existing `--bake-regions --navigation scenes/river.jsonl <owned.sqlite>` command; other traces open the default valley with no file.

Binary SHA256: `d554b3dc6f8e47323a61a3641642df2997a75f0c39fa886da58d3e1329a168b3`. Sibling dispatch-check: `f2291af6c0c543bab144a160a48e83ff6dc454505b006456d6214b12cd4a7f69`. `manifest.json` records every file hash and native image size. The H-hidden main and corrected images are byte-identical; only UI was changed.

Timing (local): correction started 11:43; eight retained regressions green by 12:01; approved road experiment 12:03–12:08, then reverted exactly; retained moving-traffic and late-departure probes green 12:09; exact release rebuilt after the source commit. Profile samples use 25 warm-up and 100 painted paused frames; raw paired summaries are under `checks/`. Shared-host cost remains a review concern, not a claimed performance certification.
