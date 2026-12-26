# Returning-carrier readout (#400)

Default streamed Riverside Valley; 1160×740; unchanged starting camera, roofs on;
`STRATEGY_DRIVE_HZ=10`. Base: `a365486fafb2d4bd475081e4e9ce022d89165111`.
Fix: `563fb58463de86258509a48e228d62d811cfcee9`.

## Diagnosis

This is a legitimate crew wait, not a missed dispatch wake. The assigned trip
must finish before a returning person joins a new load. The fix exposes that
trip and its known passage dependency; no dispatch, movement, priority, crew
membership, goods, or game policy changes.

The original `q-main-off` used the retired numeric carrier id. Adapted only
that selection to `plot12.1`. The other three old traces replay unchanged.
`verified-{main-off,off-only,script-off,plain}.jsonl` are pinned-main results.
The script replay was checked with the actual `keep_stocked` rule in force.

| Tick (off-only) | Carrier and crew | Goods / passage |
|---|---|---|
| 3643 | `plot12.1` taken off while returning from the first handoff | No load in hand; first 2 grain already delivered |
| 4183 | Remaining member `plot12.2` receives the crew's next trip | 1 grain reserved, not yet picked up |
| 4267–4291 | `plot12.1` back on duty, idle at Store | 2 free grain and 2 unclaimed; cannot join the assigned manifest; crew yields to flour crew `plot4.1` |
| 5251 | `plot12.2` queued, `plot4.1` carrying flour to Bakery | Store has 1 grain set aside for `plot12.2`; flour crew has passage |
| 8131 | Store crew's grain delivered, `plot12.2` returning | Crew yields on the shared road |
| 10051 | `plot12.1` still idle, `plot12.2` queued for return | Bread crew `plot4.3` + `plot4.4` carries 2 bread and has passage; flour crew idle with no flour available |
| 14972 | Crew back; same `plot12.1` receives next reservation | 2 bread assigned to Store→House 1 by the existing fair dispatcher |
| 15811 | Both Store members queued with their new reservations | Existing card names the bread crew holding passage |

Without the interruption (`q-plain`), both Store members receive the second
grain reservation. Thus being individually idle is not the same as a crew
being serviceable. No timeout or extra wake is warranted.

## Replay and visual evidence

```
STRATEGY_DRIVE_HZ=10 ./strategy-engine --drive < live-returning-carrier.jsonl > replay.jsonl
```

Keep `dispatch-check` beside the engine. The trace clicks **Take off the job**
and **Back to work** through the existing UI. Six captures cover off-duty,
queued outbound, walking outbound, queued return, walking return and the next
reservation. `results.json` records the readable causes. All traffic and camera
snapshots must be identical between before and after.

Verified: 26 matching traffic/camera frames in the capture trace and another
168 across all four original traces. `original-results.json` records those
comparisons; `diagnosis.json` preserves the waiting stock, reservations,
active members and successive passage holders from the off-only replay.

Before: **At Store · Waits for the next load**.
After: **At Store · Waits for the crew's current trip**, plus the member's
route and **Passage** when the engine records a holder. Nothing attributes a
missing load to goods, a script or a road without evidence.

Game-side decision left alone: whether a returned person may split from a
crew or join an already assigned manifest. This patch does not choose it.

## Wall-clock timeline (ThinkPad, local time)

- 01:48–01:50: read direction; replay the four original traces, adapt retired id.
- 01:50–01:52: build pinned main under heavy lock (about 26 seconds queued,
  88 seconds build); replay source-verified baseline and fixed-camera trace.
- 01:52–01:54: readout-only patch and one lean replay regression;
  formatting, clippy and headless checks passed.
- 01:54–01:55: verify script checker adjacency and actual applied script;
  release build and full/named-GPU tests queued/running under the shared lock.
- 01:55–01:58: release replays preserved 194 traffic/camera frames across
  five traces; inspected all six capture phases. Full `cargo test --locked`
  passed (99 seconds queued, 191 seconds run); the named ignored GPU replay
  passed in 3.34 seconds after 262 seconds queued.
- 01:59: committed the 105-line fix and replay regression. Formatting,
  all-target clippy, headless compilation, full tests and the named GPU test
  pass.
- 02:00: final exact-tree release rebuild passed (122 seconds run); replayed
  the same five traces again with that binary before publication.

## Checks and scope limits

All cargo commands used the lane's light/heavy lock and this worktree's target.
The headless check emits an existing unused-`sha2` warning; it succeeds.
The full ignored GPU suite is intentionally left to the orchestrator's gate.
No known functional regression in this scope; the long crew wait itself is
unchanged. No splitting, priority, pacing, navigation, strike, save or roadmap
changes. No game policy was introduced.
