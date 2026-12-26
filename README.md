# Live toolbars: narrow-window fix

Feature commit: `152593830655c2bd14158a8a41ffc475d00ce4d4` on `fix/fit-live-toolbars`, based on `43b37c140018e09a91cc67f295c4ce8614253f02`.

Only `src/viewer/survey/hud.rs` and one ignored GPU regression in `src/viewer/drive/tests.rs` changed. No role/group data, commands, labels, shortcuts, simulation, roadmap or F7 changes.

## Result

The build controls keep their current sizes and reading order, wrap inside the space left by the existing 270px right-tools column, and reserve their measured height before the world is laid out. Stock goods and counts wrap together inside their own region, clear of the clock. The normal 1160×740 camera viewport remains exactly `[[0,66],[1160,668]]`; the 790×590 viewport becomes `[[0,66],[790,472]]` to accommodate the 118px dock. At 960×650, the dock remains 72px and the viewport is `[[0,66],[960,578]]`.

Before and after stills use the default streamed Riverside Valley, roofs on, noon, target `[138,-13]`, target height `0.76`, span `72`, yaw `247.5`, tilt `60`. The narrow viewport height intentionally changes; the camera target, span and orientation do not. `comparison.png` places before/after in columns and narrow/normal sizes in rows. Original-resolution stills are linked separately.

## Hands-on evidence

The three JSONL traces were generated while interacting with the real release `--drive` process, at 4Hz. Each action's result was asserted before continuing. Replay:

```sh
STRATEGY_DRIVE_SIZE=790x590 STRATEGY_DRIVE_HZ=4 /path/to/strategy-engine --drive < small.jsonl
STRATEGY_DRIVE_SIZE=960x650 STRATEGY_DRIVE_HZ=4 /path/to/strategy-engine --drive < medium.jsonl
STRATEGY_DRIVE_SIZE=1160x740 STRATEGY_DRIVE_HZ=4 /path/to/strategy-engine --drive < normal.jsonl
```

All three sizes passed physical pointer and label-based Store placement, a real ground preview, Escape cancel, Production→Workshop by both input paths, Overlays, Scenario, clock, play/pause and speed by both paths, and projected world-pointer selection of the Store and its card. The sampled placement preview is blocked by a nearby house, visibly and correctly; it is cancelled, not committed. All captures were inspected at the required narrow and normal widths; the intermediate HUD was inspected too. Full local replies and screenshots are under `~/hands-on-dock26/after-{small,medium,normal}-results.jsonl` and matching PNGs.

## Checks

- `cargo fmt --check`: passed.
- `cargo clippy --locked --all-targets -- -D warnings`: passed.
- `cargo check --locked --no-default-features`: passed, existing unused-code/dependency warnings.
- `cargo test --locked`: passed, including the exact-final-source repeat; 970 passed / 220 ignored.
- `cargo test --locked --lib narrow_live_dock_keeps_store_clear_of_overlays -- --ignored --nocapture`: passed. This uses actual pointer, label and Tab/Enter input in the default Live valley, with stock-region and placement assertions.
- `cargo build --locked --release --bins`: passed on the pushed source; final no-op confirmation also passed.

Exact-head artifacts are in `~/hands-on-dock26/release/152593830655c2bd14158a8a41ffc475d00ce4d4/`:

- `strategy-engine`: SHA256 `8cbead49f6721e104683517949cd23b5eae3dd2319072656c237d1b3d0fb8fb0`
- `dispatch-check`: SHA256 `f2291af6c0c543bab144a160a48e83ff6dc454505b006456d6214b12cd4a7f69`

Every cargo invocation used `LANE=dock26 bash ~/strategy-orch/lock.sh light|heavy <one cargo command>` and this worktree's own `target/`. No whole ignored-GPU batches were run.

## Timeline (local wall clock)

- 02:41: read project direction and reproduce baseline pointer/label Store→Overlays failure.
- 02:43–02:45: first dock reflow; fmt, clippy, headless and initial release build; actual Store hit paths fixed.
- 02:45–02:46: pixel inspection caught stock still overflowing; replaced unbounded nested rows with measured atomic stock cells.
- 02:49: first full suite passed. Heavy build/test compilation and cargo build-directory contention account for the waits, not simulation sleeps.
- 02:51–02:52: final production layout passed pointer/label controls and picking at all three sizes. Corrected the test's mistaken assumption that pointer activation grants keyboard focus; actual Tab traversal is checked instead.
- 02:54: committed the clean feature tree; final release/test queue awaited.
- 02:55: pushed the first runnable commit and reported its artifacts; targeted final GPU regression passed.
- 02:56: rechecked the copied exact-head release through the same pointer/label controls before publication.
- 02:57: exact-final-source full suite and final release confirmation passed; fixed-camera parameters and the unchanged normal viewport were checked against the baseline captures.

## Independent checks to try

1. At 790×590, use the physical Store button and label click separately: each must enter Store placement, show a preview on the ground, and cancel with Escape without placing anything. Production→Workshop must remain distinct.
2. Read all four stock names and their counts, then operate Overlays, Scenario, clock and speeds. Select the Store in the world and inspect its card; no dock or panel should intercept the projected click.
3. Use Tab through the build controls to Store and onward to Overlays, then Enter. Compare normal 1160×740 against the fixed-camera before still; its world framing must be unchanged.

Open scope limits: no separate certification of rapid interactive window resizing or arbitrary large custom role/good catalogs; no F7 fix. The game-side decision enabled, not implemented, is where to put storage or a workshop to shorten a haul without compromising the defended street.
