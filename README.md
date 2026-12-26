# PR #498 — stock reflow and title-only packages

Current feature head: `b922bd7ddec42bf19948cf1c8139ba4d547d5822`. The train-break correction changes only `src/viewer/survey/hud.rs`; no tests were edited or weakened.

## Train-break correction

Both integration failures reproduced locally on `659350c88b711233f53a0d4afcbe8e38ad5758b9` before editing:

- `dusk_shadows_do_not_depend_on_where_the_camera_has_been`: near-span assertion at line 3431 failed for the 984×740 package view.
- `survey_holds_last_image_until_the_new_camera_is_covered`: `Dropped TexturesDelta with 1 unapplied deltas` at the relayout check.

The title-only fallback had been measured as though it were a goods block, then compared with a font-height-clamped stock measurement, causing repeated layout discards. A package title now returns no stock measurement, and absent supply boards ignore cached goods height. Only an actual measured goods block may request stock reflow. The title still renders in the fixed header; texture handling and input code are unchanged.

## Verification

fmt, strict all-target clippy and headless check passed. All three named ignored GPU tests passed serially, with their original assertions intact:

- `dusk_shadows_do_not_depend_on_where_the_camera_has_been`
- `survey_holds_last_image_until_the_new_camera_is_covered` (including the existing two-pass relayout check)
- `narrow_live_dock_keeps_store_clear_of_overlays` (four/five goods, both Store hit paths, cancel and Tab)

Exact-head release build and confirmation passed. Genuine four- and five-good release replays passed at **790×590 and 1160×740**. All four captures are byte-identical to the inspected `659350c8` captures: full stock state, tick, camera and viewports match as well. The five-good case still reaches tick **34861**, with **0 grain, 0 bread, 20 timber, 7 planks and 24 stone** shown with every name and count inside the unchanged 66px header. Both new five-good captures were visually inspected.

Exact-head artifacts: `~/hands-on-dock26/release/b922bd7ddec42bf19948cf1c8139ba4d547d5822/`:

- `strategy-engine`: SHA256 `2ccdfb0bbcfff63b8c1547f1247b611c3145bd71adb8f0784d6b6aa5f2dae3da`
- `dispatch-check`: SHA256 `f2291af6c0c543bab144a160a48e83ff6dc454505b006456d6214b12cd4a7f69`

Local files: `train-{four,five}-{small,normal}.jsonl`, matching PNGs, `train-verified-facts.txt`, and the before/after named-test logs, all under `~/hands-on-dock26/`.

No full test suite or whole ignored batch was rerun for this correction. The first-head full-suite count remains **870 regular tests**, not the earlier erroneous 970; the owner reported 205 ignored in the dock26a gate.

## Existing visual fix

The dock keeps its 270px right-tools column, existing sizes and reading order. Goods/counts wrap atomically, and the complete block is centered within the 66px-minimum status strip; extra height is reserved only if actual goods need it. There are no role/count special cases or data changes.

`five.jsonl` remains the unmodified `tests/traces/live-roles.jsonl`, replayed at HZ10 with 790×590 or 1160×740. Its five-good before state comes from the tester's first-head captures. `comparison.png` covers the default four-good valley and `five-comparison.png` covers the real Workshop production case.

No roadmap, simulation, scenario, F7, control, shortcut, label, order, font-size or role/group data changes. No merge from main.

## Timeline (local)

- 03:24: reproduce both integration failures locally before editing.
- 03:25: freeze the source-only fallback correction; start checks.
- 03:28: all three unchanged named tests pass; commit the correction locally.
- 03:29–03:30: exact-head release and all four real replays pass; both genuine five-good images inspected; one focused correction pushed.
