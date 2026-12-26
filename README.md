# Two-sided trade cues — #506

Implementation: `6c86fe289ace45df2d03fac55af4dbca2ea44fd7`.
Exact unmodified base: `c4a60aeae33e99c18ed45ad882632b4dd5a0ac55`.

![Native-size A/B crops](trade-cues-native-ab.png)

The sheet uses unscaled 230 × 210 crops from matching 1160 × 740 Live-valley
captures. Roofs remain on. Bakery and Store are viewed at 64 m from opposite
sides, plus Store at dusk; whole-settlement stills use the default 72 m.
`stills.json` records camera, clock and SHA256 for each original full still.
`bakery-ui` and `store-ui` stills show the interface restored with H.

## Replay

From the engine checkout, with the appropriate engine and adjacent
`dispatch-check` binary in a dedicated directory:

    python evidence.py /absolute/path/to/strategy-engine replay views.jsonl
    python evidence.py /absolute/path/to/strategy-engine controls controls.jsonl

The helper uses its own cache and data directories beside the script.
The views trace uses the real Go to/focus controls, scroll, E orbit and H.
The controls trace lifts/lowers roofs with L, turns the Bakery, breaks and
undoes the owning walls, and runs flour delivery until the Bakery works.
It ends that delivery before the Store damage check so no carrier is in
the edited doorway. `controls-results.jsonl` records the successful run.

The default resolved plan is byte-identical to base; all 32 comparison
replies match for camera, traffic, roads, clock, weather and script state.
See `provenance.json` for binaries, costs and exact revisions.

No desktop, user saves or playtest captures were touched. The seed74 dry
Mill/Workshop concern remains in #506; this is only the Bakery/Store slice.
