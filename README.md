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

Implementation commit: `74f3e572672706afac90627c7c47326092191569`.
