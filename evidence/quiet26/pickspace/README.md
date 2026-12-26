# Pick space, moving people, construction outlines and inspector alerts

PR #502. Only `survey/pins.rs` changes; tests, traces, simulation, assets and renderer are untouched. Final source and exact release hashes are in `after/source.txt` and `after/hashes.txt`.

## Reproduced before editing

The isolated `bc14e922` release reproduces the combined findings, with real captures and typed selection results:

- The first `live-carrier.jsonl` click `[860,288]` at tick 391 selects House 6 (`plot9`), not active carrier `plot12.1`; its count row occupies the street pick.
- The later `[125.2,6.9]` `live-placing.jsonl` work-outline click at tick 34999 selects House 8 (`plot11`), not `build#2`; Call off is unavailable. The draft is pickable but has no standing `visible_model`.
- At 790×590, the exact paused shortage sequence followed by House 7 → 8 → 5 → 6 **without dismissing the inspector** loses House 8's target after 7 and House 6's after 5. Bread titles also disappear. See `before/min-switches-02.png` and `-04.png`.

## One general layout hierarchy

Pin layout now accounts for the complete primary pick space, not just finished labelled buildings: stable projected walking corridors, actual construction drafts, and every person's body. This applies to every road/work site/actor, not named objects or coordinates from a trace.

- Panels, actual people, work outlines and previously placed full pin targets are always hard exclusions.
- Ordinary pins avoid stable road corridors and scenery pick surfaces. A passing carrier does not create a new moving obstacle on every frame for these already-clear labels.
- Urgent alerts treat route/scenery coverage as a penalty instead of an absolute veto. They can remain identifiable when an inspector consumes much of the viewport, while actual people and work outlines still cannot be covered.
- Edge-aligned candidates supplement the coarse global scan so narrow gaps beside panels can be used. No click-through label-centre exception, driver-only path, reduced label target, fixture, per-thing rule or global warning suppression is involved.

## Exact-release verification

The authorized `cargo test --locked --lib -- --ignored live_` group and the four prior named pin/dock/wayfinding checks are recorded in `after/live-exact.log` and `after/prior-exact.log`. Fmt, all-target clippy, headless and exact locked release also pass. No tests/traces were edited.

Manual replay checks typed results, not exit status alone: carrier person is `plot12.1`, the construction selection is `build#2`, Call off succeeds, and the original wall trace removes the wall and restores it with Undo. All 43 physical pin clicks, including minimum crowded/shortage views, are rerun on the same release.

`min-switches.jsonl` is the described shortage-and-inspector sequence, with no Escape between the four house clicks. Every capture must retain all four named bread titles, and each next pin must select its real site. `moving.py` advances the simulation, verifies steady nameplate coordinates, then physically presses/releases on the moving carrier using the public camera projection; it does not select by an engine-only command.

## Captured proof

Before/after PNGs have adjacent camera/viewport/time/state JSON:

| File in before/ and after/ | Meaning |
|---|---|
| carrier-01.png | Original first real carrier click |
| placing-04.png | Original work-outline click |
| placing-05.png | Call off outcome |
| min-switches-01.png | Initial four-house shortage |
| min-switches-02.png | House 7 inspector open |
| min-switches-03.png | Switched to House 8, no dismissal |
| min-switches-04.png | Switched to House 5, no dismissal |
| min-switches-05.png | Switched to House 6, no dismissal |

`after/moving-picked.png`, `after/stability.json`, `after/pin-clicks.json`, the six `after/pins-*.png` captures and `after/verification.json` complete the interaction proof. Native A/B sheets are linked from the PR.

## Timeline (local HH:MM)

- 09:59–10:01: all three isolated reproductions captured and confirmed by selection IDs.
- 10:03–10:07: route/draft/people hierarchy implemented; first broad live group passed 45 tests and 43 clicks. Inspector replay showed a remaining absent bread title despite next-pin clicks succeeding.
- 10:08–10:11: edge-aligned packing and urgency handling tightened; final source frozen, final checks/build queued under the shared heavy lock.
- 10:14–10:16: final exact release passes both typed picks, all four bread titles in every no-dismiss inspector capture, all 43 pixel clicks and wall removal/Undo. The moving person is picked during playback, with all 12 nameplate positions steady across eight advancing frames. All 45 live GPU checks plus the four explicitly repeated regressions pass.

No merge or other lane changes. This only preserves existing player information and picks; it adds no game rule or control.
