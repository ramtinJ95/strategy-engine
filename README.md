# PR #499: current fix-round evidence

[Waiting dependency versus grant — reproduction, checks and stills](fix-round/README.md)

![Same camera and tick](fix-round/chain-before-after.png)

The evidence below records the earlier presentation slice at 3ac773ee. The fix-round link above is current.

---

# Selected right-of-way context in the default streamed valley

Presentation only, related to #422 and the distant-wait observations in #482.
The road rule remains an owner decision; this does not close #422.

## Reproduction on the unchanged base

Base: `9e213fe65e036a04e0afd1c269cbddff0673268b`.
Run from the repository root at `STRATEGY_DRIVE_HZ=10`:

    target/release/strategy-engine --drive < tests/traces/live-returning-carrier.jsonl

At tick 5251, Aylmer is back on duty at Store but not on the already assigned
manifest. His crew's active head is Wenzel, queued from Store to Watermill.
It yields to Hanna's Watermill-to-Bakery trip. The heads are approximately
80 m apart; this is not a person standing immediately in Wenzel's way.
At tick 15811, the same Store crew has a different trip, Store to House 1,
and yields to Fenna returning **Store to Bakery**, not Bakery to Store.
The unchanged base already names both crews (#492); it does not show the
other crew's current trip or where to find it.

## Before and after

![Same fixed settlement camera, roofs on, tick 5251](before-after.png)

`settlement-queue.jsonl` adds only the existing scroll control, reducing
the camera span to 56.1 m. `before.png` and `after.png` use the same camera,
tick, roof state and simulation. The selected Passage row adds the current
holder's endpoints, road/open-ground/door location and straight-line
separation of crew heads. It is a link through the existing GoTo command;
selection stays on the waiting carrier. Context pins identify the waiting
head and the crew before it, not every road queue in normal play.

Other same-camera comparisons:

- `active-before.png`, `active-after.png`: actually select Wenzel, the queued carrier.
- `new-wait-before.png`, `new-wait-after.png`: the later wait names Fenna, with the return trip's current endpoints.
- `no-wait-before.png`, `no-wait-after.png`: the first grant has ended; no old Passage row survives.
- `open-before.png`, `open-after.png`: select Aylmer after the supplied stranded-carriers trace reopens its gate. This is a return from work over a route using open ground; the cue does not call it a shared-road wait or name a gate as its current cause.

`comparison.txt` records frame-for-frame equality of traffic, camera, roads,
clock, selected carrier, selected site and cutaway between both builds.
Only presentation differs. The comparison traces add no new scenario data
to the engine. `open-queue.jsonl` is the existing stranded-carriers trace
followed by selecting its carrier; `selected-queue.jsonl` pauses for actual
selection of Wenzel.

## Game-side decision deliberately left open

Whether a whole trip should reserve a shared road, or whether the game
should allow passing, shorter grants, split crews or another road, is not
decided here. Arbitration, speeds, manifests, supply, commands and saved
state are unchanged. `shares_road` gains only visibility so the read-only
projection reuses the existing geometric check instead of inventing one.