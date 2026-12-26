# Working rooflines: default Live valley

Original procedural art; no imported assets. Base is the exact unmodified locked
release of `5a142fc6285aba5ed7f7b252ad1deed04546047a`. Both builds use the same
default seed, fixed cameras, 1160 × 740 viewport and clock. No fixture flags.

## Native-scale comparisons

Left = base, right = change; no scaling of scene pixels.

- [Opening, roofs on, no UI](opening-ab.png)
- [Store, opposing directions](store-ab.png) / [greyscale](store-ab-gray.png)
- [Bakery downstream, opposing directions](bakery-ab.png) / [greyscale](bakery-ab-gray.png)
- [Mill, opposing directions](mill-ab.png) / [greyscale](mill-ab-gray.png)

`manifest.json` records camera, clock and PNG hashes for all matching stills.
`cost.json` records actual frame draw/triangle/mesh-byte counters, not a hardware
VRAM measurement. All four opening orbits, four Store directions, four Bakery
directions and four mill directions are included; detail shots 08–10 are wet dusk.

The Bakery is downstream and is **not** in the opening view. `detail.jsonl`
reaches it by Focus and uses the ordinary settlement zoom (~56 m).

## Replay

Run from the repository root, using the release binary under test:

    STRATEGY_DRIVE_HZ=10 /path/to/strategy-engine --drive < views.jsonl > views-output.jsonl
    STRATEGY_DRIVE_HZ=10 /path/to/strategy-engine --drive < detail.jsonl > detail-output.jsonl
    STRATEGY_DRIVE_HZ=10 /path/to/strategy-engine --drive < interact.jsonl > interact-output.jsonl

`--drive` uses an owned temporary cache by default, never the desktop cache.
The comparison asserts equal camera, time, traffic, roads and selection in every
base/change frame. `interact.jsonl` lifts/lowers the mill roof, damages the mill,
Store and Bakery roofs, and undoes each edit using real typed controls.

## Scope and judgment

Long vented warehouse crown and framed slate roof; striped loading cloth;
high timber-framed hoist gable; broad banded oven shafts; quiet domestic roof
courses chosen from already-resolved seeded dimensions. Details retain real
part ownership, picking, damage, shelter and lighting. No new goods are staged.

No viewer, label, camera, placement, world-generation, gameplay, role, save-format,
finish-atlas or rotor/race changes. Workshop and mill gameplay roles still share
their existing archetype: separating that is a later game-side data decision.
The owner should judge unaided recognition, particularly the Store from behind;
this evidence demonstrates the visual change, not a completed blind-reader gate.

## Combined fix round: shared members, same look

`approved-vs-fix.png` compares the approved first version (left) with the fixed
build (right), at native scale. All roof-member faces remain closed physical
geometry; drawing now uses the existing shared `block` part with dimensioned
poses instead of repeating its mesh. The mill's second ridge/rake pass is
removed; the canonical craft members, vents and trusses remain.

Exact resident-town initial geometry (`town-profile.jsonl`, 60 Hz,
`--drive scenes/town.jsonl`): base **4,018,768 B**, first version **4,403,904 B**,
fixed **4,092,192 B**. The unchanged town budget remains **4,200,000 B**; no viewer
or budget edits were needed. All three builds resolve the same town plan.

Annotated saving, matching the measured counter exactly (`town-cost.json`):

- 80 homes and 16 Stores: 876 roof members, including 102 pairs of courses.
- Copied member meshes: 388,800 B; shared poses: 77,088 B (876 × 88 B).
- Saving: **311,712 B**. Final versus base: **+73,424 B** (+1.83%).
- The remaining delta is 77,088 B of shared-member poses minus 3,664 B net Store
  lantern mesh/corner-sharing change. The town contains no watermill, so its
  saving is not attributed to the five duplicate mill members removed in Live.

The sail test still checks 20 spars and their original clearances, now selecting
the actual sail assembly. The roof-skin test reuses `shell_end` and keeps its
wall, structural-trim, closure and chimney checks. The ownership test keeps the
bakery's native hip. All three previously failing tests and the affected
ownership, attachment and assembly tests pass. No tolerance was loosened.

The new release repeats the 112-reply siege-day gameplay comparison unchanged
(sight-query timing counters excluded), plus normal roof lift/lower, three real
roof breaks and Undo. Revised captures were visually inspected.

Implementation commit: `de8cc80e5f37d375b14b16eca4c5dcf8d86f9161`.
