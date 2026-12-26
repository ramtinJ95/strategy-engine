# Quiet26 — combined pin-layout fix

PR: https://github.com/ramtinJ95/strategy-engine/pull/502. The fixed code head is in `source.txt`; exact locked release binaries are retained locally under `/home/ramtinj/hands-on-quiet26/fix/`, with SHA-256 in `hashes.txt`. The original exact base release remains under `../base/` and first UI head `14bc55dc` under `../after/`.

## What changed in the single fix round

Idle names return to 12 pt; urgent names remain 14 pt. Name and status ink fit their own content, with tighter count/pip spacing. **The larger first-head click rectangles are retained unchanged**, including the combined status-row hit. No transparency change is used to obtain the reduction. Strips and typed commands are unchanged.

One general allocator first considers lifted positions, then searches the safe world when nearby slots are blocked. Existing panels, people and earlier pin targets are hard exclusions. Projected roof bounds and distance guide it away from silhouettes and doors. Roof-only fallback uses the same exclusions instead of painting over earlier markers or people. Some leaders are consequently longer; this is the deliberate alternative to covering the town.

The exact base shows all four named shortage alerts in the minimal reproduction; the first UI head drops House 7. The fixed head retains all four visible, identifiable, clickable shortages without hover/selection, including with a notification at the top and with six ordered residents in the street. A lean behavioral test derives the hungry sites from actual needs, requires each visible named pin/need, and clicks each one.

## Measured opaque ink

Same exact histogram method as the review, counting `#1B2427FF` and `#222928FF` in the unobstructed central world only:

| View / crop | Original base | First UI head | Fixed | Change vs first / base |
|---|---:|---:|---:|---|
| Default, `1160x602+0+66` | 17,579 | 31,223 | 16,308 | −47.77% / −7.23% |
| Minimum, `790x406+0+66` | 17,741 | 31,049 | 16,309 | −47.47% / −8.07% |

See `ink.json`. These are visible opaque-background pixels, not hit-target sizes.

## Fixed-camera still manifest

All full-frame PNGs have adjacent camera/viewport/time/state JSON. Before frames are in `../base/`; after frames are here. The first-head shortage comparison is `../after/min-shortage-01.png`.

| Matching file | Scope |
|---|---|
| opening-01.png | Default Live, roofs on, opening/noon |
| opening-02.png | H-hidden at the same orbit/clock |
| opening-03.png | Working settlement |
| narrow-01.png | Minimum opening, four goods |
| narrow-03.png | Minimum, five goods |
| min-shortage-01.png | Minimal ordinary shortage with notification, all four local alerts |
| crowded-01.png | Minimum, six ordered people plus the same four shortages |
| interact-05.png | Default night, hunger, work warning and breach |
| interact-06.png | Night plus closed gate |
| day-07.png | Actual siege night at its intended 4 Hz |
| day-10.png | Siege dawn, repair stands and breach gone |
| detail.png | Matching `450x300+450+90` opening crop; before is `../base/fix-detail.png` |

Native-scale comparison sheets are one directory up: `fix-opening-01-AB.png`, `fix-narrow-01-AB.png`, `fix-min-shortage-ABC.png` (base / first UI / fixed), `fix-crowded-01-AB.png`, `fix-interact-05-AB.png`, `fix-day-07-AB.png`, `fix-detail-AB.png`. No scaling is applied to either half.

## Reproduce and verify

Run from the assigned engine checkout with `fix/strategy-engine`, a lane-owned `STRATEGY_DRIVE_CACHE` and `STRATEGY_DRIVE_SIZE=790x590` for `../min-shortage.jsonl`, `../crowded.jsonl` and `../narrow.jsonl`. Those and the opening/interaction traces use `STRATEGY_DRIVE_HZ=10`. **Only `tests/traces/live-day.jsonl` uses `STRATEGY_DRIVE_HZ=4`.**

The exact base and fixed releases have identical world, traffic, clock, scripts, persons, roads and command results in opening (13 replies), interaction (26), narrow (17), minimal shortage (15), crowded (11), and siege day (112). H-hidden scene pixels are identical outside the return-interface hint. No content or rules change is involved.

Fix-round checks: fmt, all-target clippy with warnings denied, headless check, locked release and four named GPU tests pass. Named checks cover the busy-alert regression, original combined-pin/status-row clicks, #498 minimum-window goods/dock/keyboard order, and whole-valley/distant pin behavior. The full 873-test ordinary suite and ten named GPU checks passed on the first head; the fix round deliberately runs only the affected named tests as requested. See `checks.txt` and `targeted-test.log`.

## Wall-clock timeline

- 08:57–08:58: combined findings received; first-head PR #502 and evidence branch completed.
- 08:59: exact-base A/B confirms the missing House 7 signal is a regression.
- 09:00–09:02: single allocator/compact-ink fix and lean behavioral check; checks/build started.
- 09:03–09:05: default, minimum, shortage, crowd and night/siege captures inspected; four named GPU tests pass. Opaque ink and identical-state receipts verified.

No simulation, scene, renderer, asset, roadmap or gameplay changes. The unchanged game-side decision is when to withdraw workers for defence; this pass only keeps its information visible.
