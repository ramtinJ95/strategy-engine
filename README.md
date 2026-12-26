# PR #498 — complete stock block

Combined fix round for the ordinary Workshop hiding Stone in the 790×590 header. Current feature head: `659350c88b711233f53a0d4afcbe8e38ad5758b9`. The earlier head `152593830655c2bd14158a8a41ffc475d00ce4d4` is the before state for the five-good captures.

## Change

Measure the complete wrapped stock block and center that block vertically, rather than centering its first row. The status strip remains at least 66px and reserves additional height only if the measured block requires it. This is based on rendered content, not any role, good or pair count. Fonts, ordering, counts, commands and the build dock are unchanged.

The existing ignored regression now checks names and adjacent numeric counts for both four initial goods and five goods after a real Workshop placement, while retaining Store pointer/label, cancel and Tab/Enter checks.

## Repro and evidence

`five.jsonl` is the unmodified repository `tests/traces/live-roles.jsonl`. Replay at `STRATEGY_DRIVE_HZ=10` with `STRATEGY_DRIVE_SIZE=790x590` or `1160x740`. The before/after five-good stills use its final capture, the same tick, complete stock state and fixed camera; `five-comparison.png` is the paired sheet. The four-good captures replay the original control traces at HZ4.

Retained result summaries include names and numeric positions, the Store's actual stock, the camera and viewport. The checks compare every displayed count with the Store's inventory and require both name and count to fit in the stock region.

## Checks and timeline

- 03:03: read combined review/hands-on findings and start the single fix round.
- 03:04: freeze the implementation and extended existing regression; begin checks.
- fmt, strict all-target clippy and headless check passed.
- Named GPU test `narrow_live_dock_keeps_store_clear_of_overlays` passed, including the four- and five-pair bounds/count checks and existing pointer, label, cancel and Tab behavior.
- 03:10: named GPU regression passed after a 286-second shared-heavy-lock wait; its build/run took 79 seconds.
- 03:13: release build and exact-head confirmation passed. Both four- and five-good release replays passed at 790×590 and 1160×740; all four retained stills were visually inspected.

At tick **34861**, actual Store stock is **0 grain, 0 bread, 20 timber, 7 planks, 24 stone** at both sizes, and every name/count is now visible. The complete stock lists, tick and camera match the tester's before replies exactly. The narrow three-row name/count centers are at y=10.875, 33 and 55.125, all within the unchanged 66px header. Four pairs use two centered rows. Normal keeps one row and the unchanged world viewport `[[0,66],[1160,668]]`; narrow keeps `[[0,66],[790,472]]`. No dock changes were needed.

Exact-head release artifacts: `~/hands-on-dock26/release/659350c88b711233f53a0d4afcbe8e38ad5758b9/`:

- `strategy-engine`: SHA256 `0310ce4e3e6f3f6861d2e4acf0c6b31dd147493c8c8886df4f60d343e69aefa3`
- `dispatch-check`: SHA256 `f2291af6c0c543bab144a160a48e83ff6dc454505b006456d6214b12cd4a7f69`

Local trace replies, pixel captures and asserted facts are `~/hands-on-dock26/fix-{four,five}-{small,normal}.jsonl`, matching PNGs and `fix-verified-facts.txt`. `five.jsonl` can be replayed unchanged at HZ10 with either supported size against these binaries from the matching source checkout.

No full suite was rerun in this fix round, as requested. Correction to the earlier report: the previous regular suite passed **870**, not 970; it had 220 ignored locally. The owner's dock26a gate passed with 870 regular tests and 205 ignored. No source, scenario, roadmap, role/group data, F7 or unrelated changes were made.
