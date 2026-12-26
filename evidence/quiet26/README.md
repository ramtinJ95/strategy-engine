# Settlement hierarchy — quiet26

**Latest:** the moving-person/work/inspector pick-space correction is in [pickspace/README.md](pickspace/README.md). Earlier train wall-click and combined review fixes remain in [wallfix/README.md](wallfix/README.md) and [fix/README.md](fix/README.md); the material below preserves the first-head verification history.

Base: exact clean `5a142fc6285aba5ed7f7b252ad1deed04546047a`, built locked in this worktree before source edits. Base binaries and SHA-256: `base/strategy-engine`, `base/dispatch-check`, `base/hashes.txt`.

Candidate binaries and SHA-256: `after/strategy-engine`, `after/dispatch-check`, `after/hashes.txt`. Both builds use this worktree's `target/` only, through `LANE=quiet26 bash ~/strategy-orch/lock.sh heavy cargo build --locked --release --bins`.

## Replay

Run from the assigned wayfinding worktree. Substitute `base` for `after` for exact A/B. The driver owns isolated save storage; explicit caches below are lane-owned.

`STRATEGY_DRIVE_CACHE=$HOME/hands-on-quiet26/cache-review STRATEGY_DRIVE_HZ=10 $HOME/hands-on-quiet26/after/strategy-engine --drive < $HOME/hands-on-quiet26/opening.jsonl`

Use `interact.jsonl` for House/Store pin clicks, deselection, real House/Store hover, miller off work, hunger, a breach, night and a closed gate. Use `STRATEGY_DRIVE_SIZE=790x590` and `narrow.jsonl` for four/five goods, Store/Overlays and repeated layout.

**The siege day uses 4 Hz, not 10:** `STRATEGY_DRIVE_CACHE=$HOME/hands-on-quiet26/cache-day-review STRATEGY_DRIVE_HZ=4 $HOME/hands-on-quiet26/after/strategy-engine --drive < tests/traces/live-day.jsonl`. Both exact base and candidate exit successfully, with identical world, traffic, clock, scripts, persons, roads and command results in all 112 replies. At night `watch2-b3` is breached; at dawn `build#1` changes from `runs` to `stands`, and the breach disappears. The earlier 10 Hz attempt was an invalid cadence for this trace, not an engine failure.

## Compact still manifest

Every full-frame PNG has adjacent JSON with camera, viewport, time and state. Before/after names match:

| File in base/ and after/ | View |
|---|---|
| opening-01.png | Default Live opening, 1160×740, roofs on, noon |
| opening-02.png | Same orbit/clock with H; only the return-interface hint is UI |
| opening-03.png | Same fixed view with people working |
| interact-01.png | House 1 selected through its real pin |
| interact-02.png | Store selected through its real pin |
| interact-03.png | Real House hover |
| interact-04.png | Real Store hover |
| interact-05.png | Same default view at night: shortage and breach |
| interact-06.png | Night plus gate closure |
| narrow-01.png | 790×590, four tracked goods |
| narrow-03.png | 790×590, five tracked goods after placing a workshop |
| detail.png | Matching native-scale crop of opening roofs/status |
| day-07.png | Siege day at its intended 4 Hz: night breach, closure and muster |
| day-10.png | Same siege view at dawn: the repaired palisade stands |

`opening-01-AB.png`, `interact-05-AB.png`, `day-07-AB.png`, `narrow-03-AB.png` and `detail-AB.png` are native-scale A/B comparisons (not resized). `verification.json` records matching state/result digests for every reply, including the scripts, persons and roads. All 168 replies are error-free and identical across base/candidate. The H-hidden scene's upper 1160×650 pixels are identical; only its return-interface hint has the new UI type colour. No simulation, content, asset or rendering changes belong to this lane.

## Timeline (local HH:MM)

- 08:32 scope/documents/base verification.
- 08:35 exact locked base release preserved; opening and H comparison captured.
- 08:36–08:40 implementation and first visuals; initial unused-method clippy error removed, then clippy/headless passed.
- 08:41 House/Store integrated pin GPU test passed, including lower status-row pointer clicks and Escape deselection.
- 08:44 final distant-pin target clearance fix, fmt/clippy clean; final locked release rebuild.
- 08:48 first runnable pushed: `14bc55dc9f1fd6d511ea6a4e9a517e268977b256`; exact release binaries retained in `after/`.
- 08:49 minimum-window Store/Overlays/keyboard/five-good GPU check passed; full tests and named GPU controls checks started.
- 08:52–08:53 corrected siege-day cadence to 4 Hz on both builds; successful matching day through completed repair, captures inspected. Other traces remain at 10 Hz.
- 08:54 full `cargo test --locked` passed (873 ordinary unit/integration/doc tests). The six named UI GPU checks waited 5 min 36 s for the shared heavy lock.
- 08:56–08:57 all ten named GPU checks passed: minimum dock, integrated pins, wayfinding, Passage/current-trip disclosure, miller changes, hunger, night breaches and the full siege day through repair/save/reload. See `checks.txt` and the test logs.

Game-side decision deliberately not implemented: when to pull a miller or carrier off work for defence. This pass only makes the existing consequences and controls more legible.
