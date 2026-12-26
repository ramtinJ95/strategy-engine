# Train regression: displaced pin intercepting a wall click

PR #502. The new code head is recorded in `after/source.txt`; exact locked release binaries and hashes are in `after/`. Only `src/viewer/survey/pins.rs` changes. Existing viewer tests and repository traces are unmodified.

## Diagnosis, reproduced before editing

At 10 Hz, the unchanged `tests/traces/live-wall-tools.jsonl` succeeds on the first UI head (`14bc55dc`) but fails on `965afd4c`:

| Original input | First UI head | `965afd4c` |
|---|---|---|
| 67: Reopen gate | `watch2-gate1` selected | same |
| 69: world_pointer `wall1` | `wall1` selected | **`plot7` / House 4 selected** |
| 71: Remove wall | wall removed | `label not visible: Remove wall` |

The diagnostic trace is a scratch copy that only inserts captures after Reopen gate and world_pointer wall1. It does not replace or alter the test trace. `qlast/diagnostic-11.png` and `-12.png` show the House 4 pin over the wall tower, then the wrong House 4 card. The isolated qlast failure proves this is our regression, not a train-only or pre-existing failure.

## General production correction

- Pin hit rectangles now avoid every drawn defence, not just buildings/gates with labels, and buildings' primary body-pick cores. Protection includes unpainted margins, so scene picks are not stolen by remote invisible hit regions.
- Roof overlap cost uses the actual compact ink bounds, not the larger hit rectangle. Horizontal displacement is penalized more than lift.
- Available local slots remain local. The safe-world search now runs only when every nearby slot is genuinely blocked, not merely because the least-cost local slot intersects a conservative roof box. Crowded urgent alerts still have that broader search when required.
- No pointer-dependent click-through, label-centre exception, driver-only path, named-building rule, new mode, reduced hit area or test/trace workaround.

## Verification

The original wall-tools test and trace must select `wall1`, expose Remove wall, remove it, and Undo restores it. Diagnostic captures after Reopen gate and the wall click are retained under `after/diagnostic-11.png` and `-12.png`.

The five named GPU checks cover wall tools, all hungry-site pins under notifications, combined House/Store name/status targets, minimum-window Store/Overlays/four-five goods/keyboard order, and distant/whole-valley pins. Fmt, clippy, headless and the exact locked release also pass. See `after/targeted-final.log`, `after/headless.log` and `after/release-exact.log`.

The final exact release passes all 77 unchanged wall-trace replies without an error, removes the wall and restores it with Undo. All 43 pixel-click checks were rerun with that final release, not only an intermediate build. See `after/verification.json`.

Locality receipts: default House 7's name moves from `[527.25, 105]` back to `[859.20, 93]`, above its own side of town. Minimum House 9 moves from `[272.28, 177]` back to `[736.28, 153]`, near its roof rather than across the settlement. See `after/locality.json`.

`check-pins.py` exercises **43 actual pixel clicks on visible name text** across default opening, minimum opening, distance, default/minimum shortage and a six-person crowd. It verifies the selected site after every click; `after/pin-clicks.json` records actual positions and IDs. This is input verification, not the production fix.

Native stills: `after/pins-opening.png`, `pins-minimum.png`, `pins-distance.png`, `pins-shortage.png`, `pins-min-shortage.png`, `pins-crowded.png`. Comparison sheets use the exact same seed, camera, clock and viewport against `965afd4c` and the original base. The compact ink/count treatment and quiet strips are retained; all four shortages remain readable and interactive.

## Replay

From the engine checkout, with a lane-owned cache:

`STRATEGY_DRIVE_HZ=10 STRATEGY_DRIVE_CACHE=$HOME/hands-on-quiet26/wallfix/cache-review $HOME/hands-on-quiet26/wallfix/after/strategy-engine --drive < tests/traces/live-wall-tools.jsonl`

For extra diagnostic captures, substitute `wallfix/diagnostic.jsonl`. No fixture flag is used. See `after/hashes.txt` for the tested binary hashes.

## Timeline (local HH:MM)

- 09:36–09:38: isolated first/qlast reproduction, inspected both requested captures, proved House 4 intercept.
- 09:39–09:40: production-only placement/pick-protection correction; fmt/clippy/headless and locked builds started.
- 09:41–09:43: unchanged wall trace succeeds; 43 physical pin clicks pass. A conservative building-body exclusion was tightened to body cores to reduce unnecessary displacement, with whole defence surfaces still protected.
- 09:45: all five named GPU checks pass on the final production logic; no tests or traces edited.
- 09:47: final formatted-source locked release verified, original/diagnostic traces and all 43 clicks rerun, one code push (`bc14e922303cc21e8149ae8a4adfd929e5e895a1`).

No simulation, scene, renderer, asset, gameplay, roadmap, test or repository-trace changes. No merge.
