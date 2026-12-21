# Agent control and quality checks

## Run a session

Build once with `cargo build --locked`. Start one `target/debug/strategy-engine`
process per independent trial. Each process owns one in-memory world. There
are no shared files, ports, windows or input focus. Use separate output
directories if saving captures. To reproduce a failure, keep the exact binary
version, input lines and replies. Replay from a fresh process. To branch an
experiment, replay the same prefix in two processes, then send different edits.

Send one JSON object per line on stdin. Each line produces one flushed JSON
reply in order, so an agent can read the reply before choosing its next action.
The line limit is 2 MiB, excluding LF or CRLF. It applies to resident
sessions, `--support-fixture`, `--emission-fixture`, `--wear-fixture` after
its first line, `--scenario`, `--regions` (plain, `--render` or `--navigation`)
and `--drive`.
This is the effective size limit for a resident `map` command. As before,
`--wear-fixture` reads its initial map line without this cap.

The engine discards a line over the limit without executing it and returns
`{"result":"error","error":"input line exceeds 2 MiB"}` once. The next line
is still processed; the session exits with status 1.

Use `--schema` for the command shapes. Coordinates are metres on the ground
plane `[x,z]`, east and south positive. IDs use 1–64 ASCII letters, numbers,
underscores or hyphens. Edits replace an object of the same kind and ID in full.
On maps with `spans`, `level` identifies `ground` or a named surface.
On maps without spans (including terrace-only maps), existing replies omit
`level`. The `route` query always returns explicitly tagged waypoints.

| Operation | Effect |
| --- | --- |
| `generate` | Replace the map from a seeded `recipe`. Returns `generated` with an editable `plan`. |
| `vary` | Reroll one building or prop using `id` and `seed`, preserving its parcel. |
| `map` | Replace the entire layout with a validated `plan`. Any failure rejects the whole edit. |
| `set_time` | Set [resident time](#set-resident-time) by `minute` (0–1439), without advancing or clearing a trial. |
| `set_weather` | Replace a [resident preset](#set-a-resident-weather-preset) without advancing or clearing a trial. |
| `relief` | Rebake the [hills](#inspect-a-generated-pass) from `plan` and reseat props without rescattering them. |
| `move_stairs` | Shift the flight to `x` on an existing terrace. Reconnect the roads on both levels. |
| `road` | Set a 2 m wide road through two or more points. Segments must be ≥1 cm. Name the `level` at a [crossing](#put-two-roads-through-the-same-vertex). |
| `native_road` | Set one straight [hill road](#walk-a-hill-road) on dry ground, with `native_width` in metres. |
| `road_closure` | [Close or reopen one authored road](#close-a-road-to-new-trips) in an unrecorded resident session, including [live traffic and supply](#close-a-road-during-a-delivery). |
| `site` | Set center, size and optional midpoint door (north/east/south/west). Omit the door for an obstacle. |
| `remove` | Remove a known ID. |
| `reset` | Clear this world. |
| `inspect` | Return sites, authored roads, generated roads (if any) and paths by site ID. A door with no path has a null entry. |
| `route` | Read a threshold-to-threshold `via` itinerary from `from` to `to` without starting a trial. |
| `candidate_route` | [Preview a new trip](#preview-a-trip-without-changing-a-live-delivery) after replacing one site or removing one road, without applying the edit. |
| `candidate_impact` | [Check which carriers have passed the fork](#check-which-carriers-have-passed-the-fork) by comparing active legs with one hypothetical edit. |
| `preview` | Return an SVG of the same layout. Grey doors opt out; red doors want a route but have none. |
| `capture` | Render one orthographic 3D view and return a PNG in the reply. |
| `pick` | Return the nearest visible site and part at a camera pixel, plus the terrain intersection (`ground`, `elevation`, `terrain`) under that ray. |
| `surface` | Return terrain height and support at `at: [x,z]`, ignoring sites. Supply `level` at an [overlap](#cross-above-a-tunnel). |
| `water` | Sample the [river or bank](#follow-a-spillway-downstream) at `[x,z]`. |
| `calm_reach` | [Compare wet surface grades](#compare-the-crossing-with-the-spring) inside a resident relief window. |
| `hydrology` | Apply a spillway and runoff `plan` to an existing relief. |
| `sweep` | Move a test box along a straight segment and return the first contact. |
| `shelter` | Trace upstream from a point to the nearest surface blocking rain. |
| `support` | [Read the test rig](#check-support-without-removing-a-part) and optionally omit a slot in a dry run. |
| `doorway` | Check straight entry and two rain directions at a building's entrance. |
| `travel` | Start or replace the session's trial with one walker, at tick zero. |
| `traffic` | Replace the trial with up to 16,384 walkers sharing the route network and clock. |
| `supply` | Start a traffic trial with a `plan` of home crews, site stock and delivery requests. |
| `reorder` | Increase a zero-based `request` by positive `units`. Does not add stock. |
| `restock` | Add `stock` with `site`, `good` and positive `units`. Does not add demand. |
| `supply_plan` | Export stock, crew sizes and remaining requests once everyone is home. |
| `convoy` | Hold, divert or release one zero-based traffic `lane`. Returns the full traffic state. |
| `census` | Read population, road occupancy, queues, arrivals and CPU worker usage without the agent list. |
| `lane_distance` | Read [cumulative distance by lane](#measure-distance-travelled) for single-trip or tracked traffic. |
| `track_distance` | Enable [surface totals](#follow-a-diverted-crew) once at tick zero; return the first reading. |
| `surface_distance` | Read tracked totals by lane, direction and one-metre surface cell. |
| `step_census` | Advance traffic by 0–3,600 ticks and return only the census, including work totals. |
| `resident` | Look up one traffic agent and their order by zero-based integer `id`. |
| `pose` | [Inspect foot contacts](#inspect-foot-contacts) for walker `id` without stepping. |
| `forecast` | Predict arrival or first contact on the current layout without changing the trial. |
| `step` | Advance up to 3,600 ticks at 60 Hz. Zero reads the current trial. |
| `fingerprint` | [Compare resident traffic or supply](#compare-two-deliveries) without advancing the trial. |
| `clear_motion` | Discard the trial, keeping the layout. |

Centers and road points are limited to ±10,000 m, site dimensions to 1–10,000 m.
Sites reserve 0.75 m on each side for 1 m wide footpaths. Roads cannot cross
a site's footprint expanded by 1 m. These are prototype constraints.

Layout edits other than `generate` return `{"result":"applied"}` on success.
Failures return `{"result":"error","error":"..."}`.
A rejected edit leaves the previous layout intact. The stream stays usable
but exits nonzero at EOF if any command failed. Treat a missing reply or an
unexpected exit as a failure. A client should bound waits and retain the failing
input rather than retry silently.

A failed multi-tick `step` or `step_census` can still commit an earlier
prefix. In a [local dispatch draft](#apply-a-local-dispatch-draft),
read `{"op":"step","ticks":0}` to learn the last accepted tick. The
refused tick itself changes neither the trial nor the clock.

### Open a named scenario revision

Use `--scenario DIR` for a **headless** session. Discover the revision
commands and survey wrapper with `--scenario --schema`. Unknown operations
list the resident commands, just as in the default `--schema` protocol.
Here the author saves the [working street](../scenes/street-verge.jsonl)
after both tree edits, not just the generator seed. Only the shell writes
files. Start with `cargo build --locked` and use the same executable throughout.

```sh
set -e -o pipefail
bin=target/debug/strategy-engine
root=$(mktemp -d)
mkdir "$root/street"
head -1 scenes/street-verge.jsonl | "$bin" |
  jq -ce --slurpfile edits scenes/street-verge.jsonl '
    reduce $edits[1:][] as $e ({op:"map",plan:.plan};
      .plan.sites[$e.id] = ($e | del(.op,.id)))' > "$root/street/plan.jsonl"
echo '{"op":"describe_scenario","revision":"street"}' | "$bin" --scenario "$root" |
  jq -e '.manifest' > "$root/pending"
mv "$root/pending" "$root/street/manifest.json"
{
  echo '{"op":"open_scenario","revision":"street"}'
  echo '{"op":"inspect"}'
  tail -1 scenes/production.jsonl
  echo '{"op":"step","ticks":360}'
  echo '{"op":"fingerprint"}'
} | "$bin" --scenario "$root" | jq -se '
  .[0].result == "opened" and .[1].sites.tree1.asset_seed == 7 and
  .[1].sites.tree2.asset_seed == 8 and .[4].tick == 360 and
  .[4].sections.plan == .[0].manifest.layout'
```

Expect `true`: both trees survived and the [traffic fingerprint](#compare-two-deliveries)
at tick 360 names the same plan. A revision is an ordinary ID, not a path.
Use a fresh `DIR/REVISION` for each edit and publish the manifest last.
Use trusted, immutable directories and binaries; the checks detect mistakes
and drift, not malicious replacements.

- `describe_scenario` validates `plan.jsonl` (one UTF-8 `map` command) without
  changing the session. Its `described` reply supplies the manifest. Format 1
  binds the revision and fingerprint version, `build` (executable bytes),
  `source` (including whitespace and final newline) and `layout` (the validated
  fingerprint `plan` section). The first two digests use separate `build` and
  `source` sections, each with a length-prefixed byte string.
- `open_scenario` checks `manifest.json` and the candidate before replacing
  the session, clearing the previous trial. `opened` returns the verified
  manifest. A mismatch, even a different build or a missing final newline,
  returns `error` and leaves the previous trial usable. No migration, region
  bake or script dependency is supported in this format. Optional play
  saves live separately from the manifest and plan.
- Use regular files: 4 KiB maximum manifest, 1 MiB maximum plan. Before JSON
  decoding the plan allows at most 1,024 `{`, 4,096 `[` and 32,768 `,` bytes
  (including those inside strings).

### Read an authored settlement extent

Can the riverside settlement keep its seed-26 river and the lodge at
`[364,-2150]` without generating a larger mountain range? Keep the
[readiness map](../scenes/readiness.jsonl) byte for byte as `plan.jsonl`
in a fresh revision directory. Beside it, put this `extent.json`:

```json
{"version":1,"origin_m":[-1536,-2304],"regions":[64,64],"exterior":"flat-dry-v1"}
```

Use the separate read-only `--authored DIR` stream. It has no resident
session, region worker or save slot. Discover the two commands with
`--authored --schema`; neither command is added to `--scenario`. Build
once with `cargo build --locked --release`, then try this round trip:

```sh
set -e -o pipefail
bin=target/release/strategy-engine
root=$(mktemp -d)
mkdir "$root/v1"
cp scenes/readiness.jsonl "$root/v1/plan.jsonl"
echo '{"version":1,"origin_m":[-1536,-2304],"regions":[64,64],"exterior":"flat-dry-v1"}' > "$root/v1/extent.json"
echo '{"op":"describe_authored","revision":"v1"}' |
  "$bin" --authored "$root" |
  jq -ce '{op:"verify_authored",revision:"v1",expected:.description}' |
  "$bin" --authored "$root" |
  jq -e '.result == "verified" and .description.authored ==
    "3cade7cc7ff43363f29aadee8206fe22a3d00854f416c5a107babe14ae504599"'
rm "$root/v1/extent.json" "$root/v1/plan.jsonl"
rmdir "$root/v1" "$root"
```

Expect `true`. `describe_authored` returns `described` and a `description`
containing the revision, build, fingerprint version, source, layout and
authored digests. Keep that value **outside** the revision. It is not a
manifest. This first read cannot detect a stale edit. `verify_authored`
takes the revision and the full `expected` description, reads both files
again and returns `verified` with the freshly derived description.

Keep the revision stable during each command: the plan and extent reads
are not atomic together. Neither command writes files, bakes regions,
opens a revision into play or replaces a live delivery.

Verification stops at the first mismatch, in this order:

1. Fingerprint version: `unsupported scenario or fingerprint version`.
2. Revision: `scenario revision mismatch`.
3. Executable: `scenario build mismatch`.
4. Exact plan bytes: `plan source mismatch`. A symlink, a plan larger
   than 1 MiB or invalid UTF-8 fails the file check first. The comparison
   precedes JSON decoding. Once the plan decodes as a single `map`, a
   missing or invalid `extent.json` fails before binding the layout or
   comparing either remaining digest.
5. Resolved layout, after map and placement checks: `plan layout mismatch`.
6. Extent binding: `authored source mismatch`.

Each UTF-8 request is one JSON object, at most 4,096 bytes excluding LF
or CRLF. A longer line gives `authored input exceeds 4096 bytes`. Empty or
whitespace-only lines, malformed commands, extra fields and positional
arrays each give one `invalid authored command` reply. The stream continues
after an error and exits with status 1 if any request failed. Replay the
refusal and preservation tests with `cargo test --locked --test authored`
and `cargo test --locked --test scenario_bake authored_reader`.

The readiness test reads 753 sites and the original 384 m relief with
the spillway at `[88,40]`. `origin_m` is the minimum world X,Z in metres,
not a translation. The intended 64 × 64 pages are 48 m each, ending at
`[1536,768]`. Beyond the relief the exterior is flat and dry with no
extra scenery. The reader only decodes the inputs. Call `preflight()` on
the returned `AuthoredSource` to resolve the map in scratch space and
check that it fits. Neither step binds a layout, bakes regions or opens
play. Resident and bake-only revisions do not consult `extent.json`.

The plan uses the [existing file and collection limits](#open-a-named-scenario-revision)
and must be one `map` (`authored source requires one map`). Then read one
regular UTF-8 descriptor of at most 4,096 bytes. Both inputs must be regular
files: symlinks and FIFOs are refused. Require exactly the four descriptor
fields shown: unsigned 32-bit version, two signed 32-bit origin coordinates,
two unsigned 32-bit counts and a generator name. Malformed JSON, missing,
duplicate, extra or mistyped fields give `invalid extent descriptor`.
Check `unsupported extent version` before `unsupported exterior generator`.
JSON escapes are accepted in keys and values: `"vers\u0069on"` and
`"flat\u002ddry-v1"` decode to `"version"` and `"flat-dry-v1"`.

Preflight checks both origin coordinates for 48 m alignment (`unaligned
region origin`), then a square of 1–64 pages per axis (`invalid region
dimensions`) and the upper corner in signed 32-bit metres (`region extent
overflow`). After those checks, reject any plan terrace with
`authored source cannot contain a terrace`. Even if its stairs fit, the
resident shelf extends to X ±30,000 m. There is no rule yet for cutting
that shelf into pages with a flat, dry exterior.

Only then run the ordinary `map` checks in a scratch session. Finally,
return `authored geometry outside extent` if the closed rectangle misses
any part of the relief frame, full site parcels, resolved span footprints
including banks and stairs, or any authored road, generated road or doorway
path vertex. This checks placement, not clearance, render overhang or
assembly budgets.

Preflight starts no region worker. A relief larger than 96 m uses the
process-wide Rayon pool unless configured for one worker. For these larger
reliefs, an invalid `STRATEGY_WORKERS` setting can fail the scratch map.
As with `inspect`, the snapshot allocates generated roads and paths.
Storage grows with their total size, not the number of pages.

The lodge at `[364,-2150]` belongs to page `[39,3]`. Change the origin
to `[-1536,-1536]` and the same plan fails with `authored geometry outside
extent`. `AuthoredBounds::owner` assigns interior seams to the positive
side, the exact upper edge to the last page, and no page to points
outside. Run `cargo test --locked --test authored preflight_` to replay
both placements and check that neither alters the revision.

To derive all three digests in one pass, use
`scenario.read_authored("v1")?.bind()?` instead of `preflight()`. This
runs the same checks and hashes the resolved scratch world, not the
unresolved input or a live session. The plan and descriptor reads are
not one atomic snapshot. `bind` uses the values already read; it does not
reopen either file or compare against an expected identity.
`digest_for_layout` only encodes a supplied 64-character lowercase hex
layout digest.

`layout` identifies the canonical resolved plan, not a bake across builds.
Sites follow site-ID order, not file order. Equivalent number spellings
(`2` and `2.0`), an explicit default of noon, and a plain road versus an
explicit ground road on a map without spans all leave `layout` unchanged.
The engine build and derived geometry are excluded: generated roads,
the relief lattice, water results and site models are not hashed here.

In [fingerprint v2 section](#format-2-bake-digests) `authored/1`, feed
the exact plan’s `source` digest and then `layout` as framed hex strings,
followed by version, origin, counts and exterior in that order. Integers
are little-endian. Prefix each string with its byte length and each pair
with its count (2), both `u64`.
Descriptor spacing and key order do not matter. With the resident
readiness layout from `b01ed11` the digest is
`3cade7cc7ff43363f29aadee8206fe22a3d00854f416c5a107babe14ae504599`.

Replay `cargo test --locked --test authored bind_`. In the small fixture
the explicit ground road resolves to a plain road because there are no
spans. A final plan newline changes `source` and `authored` but not
`layout`. Turning the door west changes all three. Moving the origin
one page west or growing the square changes only `authored`. Reordering
the descriptor changes none.

### Verify a Highlands bake before opening

Can the survey still find standing water at the spillway? Build once with
`cargo build --locked --release`. This example checks the full
[long river](../scenes/long-river.jsonl) before focusing a single region.

```sh
set -e -o pipefail
bin=target/release/strategy-engine
root=$(mktemp -d)
mkdir "$root/river"
cp scenes/long-river.jsonl "$root/river/plan.jsonl"
"$bin" --bake-regions "$root/river/plan.jsonl" "$root/river/regions.sqlite"
echo '{"op":"describe_scenario","revision":"river","bake":true}' |
  "$bin" --scenario "$root" | jq -e '.manifest' > "$root/pending"
mv "$root/pending" "$root/river/manifest.json"
{
  echo '{"op":"open_scenario","revision":"river"}'
  echo '{"op":"region","action":{"op":"focus","at":[88,40]}}'
  echo '{"op":"region","action":{"op":"settle"}}'
  echo '{"op":"region","action":{"op":"water","at":[88,40]}}'
} | "$bin" --scenario "$root" | jq -se '
  .[0].result == "opened" and .[0].manifest.format == 2 and
  .[2].ready and .[3].depth > 0'
rm -r "$root"
```

Expect 4,096 regions baked, then `true`. `describe_scenario` with `bake:true`
compares `regions.sqlite` with a fresh in-memory bake from its recipe. Only
publish the returned format 2 manifest after that comparison succeeds.
`open_scenario` checks the same logical rows against the manifest, not a
page count or a hash of the database file. Repacking or changing JSON spacing
inside SQLite is fine. Changing even one terrain sample is not.

- **Resident sides (96, 192, 384 m):** keep the resolved `map` in `plan.jsonl`.
  Its layout must match the plan generated from the bake recipe. Opening
  activates that resident map, not a streaming substitute.
- **Bake-only sides (768, 1536, 3072 m):** use one `generate` command instead.
  `layout` identifies its canonical recipe, not a resident fingerprint.
  Opening keeps the verified read transaction for a headless survey. Wrap
  [region actions](#stream-a-mountain-pass-and-revisit-a-save) in `region`
  as above. No `save`, renderer or resident simulation is available there.
- **Identity:** the executable pins the baker. The `bake` sections cover
  the recipe with schema, region size, halo and overview stride; routes
  and height bounds; site IDs in binary order with owners and plans;
  keyed terrain; keyed water checksums; and the large-map overview.
  A missing water field, an empty dry blob and a full field are distinct.
  On the long river, 76 of 123 standing-water regions have no negative bed
  sample. Dropping one of their water blobs now fails with
  `bake water mismatch`; the 3,958 empty blobs still pass.
- **Optional navigation:** for a [keyed bake](#compare-resident-and-streamed-routes),
  the reference bake also includes navigation. The manifest binds the
  navigation header, ranked lines and exact owner covers. Adding, dropping
  or changing the section fails verification before activation. Ordinary
  bakes omit the navigation digest.
- **Limits:** preflight blocks the headless caller, never a viewer frame.
  Use one closed, regular STRG v2 file in rollback mode, no sidecars,
  revision zero and no overrides. Maximum 384 MiB, 80 KiB per SQLite row,
  19,460 sites and 4,096 regions. Failures leave the current session and
  files unchanged. Standalone `--regions` still accepts v1 and v2 saves.

#### Format 2 bake digests

The [independent reader](../tests/scenario_bake/digests.rs) checks the six
required `manifest.bake` entries and optional `navigation` directly from
SQLite. Each is the lowercase hex SHA-256 of the literal bytes
`strategy-engine/fingerprint` followed by one NUL byte, `2` as u32,
the framed section name and the payload below.
The name for key `recipe` is `bake/recipe`, and likewise for the other keys.

Use little-endian integers and IEEE float bits. A string or blob is a u64
byte count then its UTF-8 or raw bytes. A list is a u64 element count then
its elements; **even a pair starts with u64 2**. A record is its fields in
order, without names or padding. A boolean is u8 0 or 1. `?` means u8 0
for absent or null, otherwise u8 1 then the value. Read JSON columns as
values, not their spelling. Tags are u8 indices starting at zero.

- **`recipe`:** string `STRG/2/highlands`, i32 48 (region side), u64 12
  (overview stride), i32 halo (4 for forest, otherwise 1), then the
  `source.recipe` fields: seed u32, landscape tag 4 (Highlands), side u16
  (default 96), homes u8, trees u8, forest bool (default false), roadside
  u8 (default 0), rocks u8, hydrology?. When present, encode
  `hydrology.spillway.{id,at,release_lps}` (u32, i32 pair, u32), then
  `hydrology.runoff_mm_day` (u16).
- **`routes`:** `routes.floor` and `ceiling` as one f64 pair, then `roads`
  and `paths`, each a list of lines. A line is a list of f64 coordinate
  pairs. Preserve JSON array order and SQLite REAL precision.
- **`sites`:** u32 row count, then `sites` in binary ID order. Each row
  is ID string, x i32, z i32 and the plan record below.
- **`terrain` and `water`:** walk `terrain` in ascending `(x,z)` order
  without a row count. For each row, both sections start with the key as
  an i32 pair. Append the `samples` blob to `terrain`. Append to `water`
  the **string** of 64 hex digits for a fresh `bake/region/water` digest
  with the same prefix and version. Its payload is absent for SQL NULL,
  a framed zero-length blob for an empty field, or the framed `water`
  blob otherwise.
- **`overview`:** the framed `overview.heights` blob for sides 768, 1536
  and 3072. Resident sides have no payload, even if the table exists.
- **`navigation` (keyed bakes only):** `navigation.version` i32, then the
  fields of `navigation.recipe` from seed through hydrology (no bake prefix),
  then a list of three i32 counts: roads, paths, points. Append `nav_lines`
  in ascending rank order: rank and revision i32, ID and level strings,
  entrance (optional door tag), opted_out and vertices i32, points blob.
  Finish with `nav_cover` in binary ID order: ID string, then revision,
  x0, z0, x1, z1 as i32. Neither table has a row-count prefix.

The site plan is center and size (two f64 pairs), door?, disconnected bool,
wall_height f32?, roof_rise f32?, door_angle f32?, landmark?, construction?,
prop?, high_crown bool and asset_seed u32?. Omitted booleans are false.
`level` is not part of this record. Door tags are north/east/south/west;
landmark tags sails/twin_stacks/lantern; prop tags oak/fir/boulder.
Construction fields are archetype (house/mill/store), roof (gable/hip/open),
eave_lip f32?, crown_clearance (setback/model), front_bay and side_bay
(window/slit/solid), plaster and tile (lime/ochre/sage/chalk/tile/clay/
slate/timber/stone/oak/brass/plank/glass). Omitted archetype and
crown_clearance take tag 0.

### Save and reopen a short delivery

Use the same executable and [resident scenario revision](#open-a-named-scenario-revision)
in two processes. Save between a hold and a release at tick 360. After
reopening, try a stale write and an invalid name before stepping once.

```sh
set -e -o pipefail
bin=target/debug/strategy-engine
root=$(mktemp -d)
mkdir "$root/mill"
head -1 scenes/production.jsonl > "$root/mill/plan.jsonl"
echo '{"op":"describe_scenario","revision":"mill"}' | "$bin" --scenario "$root" |
  jq -e '.manifest' > "$root/mill/manifest.json"
play() { echo '{"op":"open_scenario","revision":"mill","record":true}'; }
{
  play
  tail -1 scenes/production.jsonl
  echo '{"op":"step","ticks":360}'
  echo '{"op":"convoy","lane":0,"action":"hold"}'
  echo '{"op":"save_slot","slot":"grain","expected_revision":0}'
} | "$bin" --scenario "$root" | jq -se '
  .[-1].result=="saved" and .[-1].revision==1 and .[-1].target.tick==360'

rc=0
{
  play
  echo '{"op":"open_slot","slot":"grain"}'
  echo '{"op":"convoy","lane":0,"action":"release"}'
  echo '{"op":"save_slot","slot":"grain","expected_revision":0}'
  echo '{"op":"open_slot","slot":"../grain"}'
  echo '{"op":"step","ticks":1}'
} | "$bin" --scenario "$root" > "$root/out" || rc=$?
test "$rc" = 1
jq -se '.[1].result=="loaded" and .[1].paused and
  .[1].target=={epoch:1,tick:360,last_applied_seq:1} and .[5].tick==361' "$root/out"
jq -se '.[3].error | select(contains("slot revision mismatch: expected 0, actual 1"))' "$root/out"
jq -se '.[4].error | select(startswith("cannot open slot: id must be"))' "$root/out"
rm -r "$root"
```

Expect `true` twice, then `cannot save slot: slot revision mismatch:
expected 0, actual 1` and `cannot open slot: id must be 1..64 ASCII
letters, digits, underscores or hyphens`. Neither refusal rewinds play.
The second process exits 1 because it received errors.

- `record:true` on `open_scenario` starts a [bounded journal](#replay-a-recorded-delivery-without-switching)
  for traffic or supply on the verified layout. When it fills, play can
  continue with [checkpoint saves](#save-after-the-full-journal-fills)
  unless the plan uses `progression` or the trial uses `set_time`,
  `set_weather` or `track_distance`. In those cases the crossing command
  stops recording without taking effect. Save a plain replay **before**
  the limit. Start the trial on the unedited scenario to keep it saveable.
  Bake-only surveys cannot record. In Rust, use `Scenario::play`.
- `save_slot` writes `DIR/REVISION/saves/NAME.sqlite`. Use `expected_revision:0`
  for a new name. To update, first open or create that slot, then supply
  its last returned revision. A session owns one writer until it successfully
  switches slots or scenarios, or exits. A second writer gets `slot busy`.
  After an interrupted first save, retry revision 0 only if no generation
  committed: SQLite rolls back the journal and the writer can reuse an empty,
  unclaimed database under its exclusive lock. Even a refused open may
  roll back a hot journal on disk; this is intentional recovery.
- `open_slot` verifies the container and the exact scenario manifest, including
  build, plan and fingerprint version, then verifies a [walking](#resume-a-walking-crowd-without-replaying-the-prefix)
  or [supply checkpoint](#resume-a-half-credited-supply-delivery)
  or [replays before switching](#switch-to-a-verified-delivery).
  The loaded delivery is paused at `target` until an explicit step. No time
  passes while closed. No automatic saves or upgrades on open.
- New saves use SQLite `STPL` version 2. One rollback-journal transaction
  writes the trace (up to 2 MiB), optional checkpoint (up to 10 MiB)
  and generation, with `synchronous=EXTRA` and `fullfsync=ON`. The two
  blobs share a record capped at 12,587,008 bytes (12 MiB + 4 KiB).
  The database limit is 26 MiB to fit both the old and replacement
  payloads during an update. The rollback journal limit is 52 MiB.
  Wait for `saved` after commit. If the reply is lost,
  reopen and check the revision; do not retry blindly. Keep SQLite sidecars
  with the database for recovery. The interruption test forces dirty pages
  out and exits a child without unwinding during an update. It verifies the
  exact old or new generation after **process exit**, not power loss.

### Save after the full journal fills

Can the mill finish a batch after more than 256 clock stops? Compare a
fresh process with the delivery that never closed. Run from the repository
root after `cargo build --locked`.

```sh
set -e -o pipefail
bin=target/debug/strategy-engine
root=$(mktemp -d)
mkdir "$root/mill"
head -1 scenes/production.jsonl > "$root/mill/plan.jsonl"
echo '{"op":"describe_scenario","revision":"mill"}' | "$bin" --scenario "$root" |
  jq -e '.manifest' > "$root/mill/manifest.json"
play() { echo '{"op":"open_scenario","revision":"mill","record":true}'; }
finish() {
  echo '{"op":"step","ticks":810}'
  echo '{"op":"step","ticks":53}'
  echo '{"op":"fingerprint"}'
}
rc=0
{
  play; tail -1 scenes/production.jsonl
  echo '{"op":"reorder","request":0,"units":1}'
  for i in {1..257}; do echo '{"op":"step_census","ticks":1}'; done
  echo '{"op":"restock","stock":{"site":"store","good":"grain","units":1}}'
  echo '{"op":"save_slot","slot":"grain","expected_revision":0}'
  echo '{"op":"save_slot","slot":"grain","expected_revision":0,"checkpoint":true}'
  finish
} | "$bin" --scenario "$root" > "$root/live" || rc=$?
test "$rc" = 1
jq -se '.[-5].error=="cannot save slot: full journal unavailable; save with checkpoint:true"
  and .[-4].target=={epoch:1,tick:257,last_applied_seq:2}' "$root/live"
{
  play; echo '{"op":"open_slot","slot":"grain"}'
  finish
} | "$bin" --scenario "$root" > "$root/resumed"
jq -se '.[1].paused and .[1].checkpoint==.[1].target and .[1].checked==2
  and .[2].tick==1067 and .[3].tick==1120
  and .[3].supply.production[0].finished==1' "$root/resumed"
tail -3 "$root/live" > "$root/expected"
tail -3 "$root/resumed" | cmp "$root/expected" -
rm -r "$root"
```

Expect two `true` results and a silent `cmp`. The first process exits 1
for the refused plain save. That refusal consumes neither the slot name
nor a revision. The reopened trial matches both steps and the fingerprint.

- For a checkpointable delivery, the first **accepted** command beyond
  256 orders, 256 KiB of orders, 256 clock stops or tick 11,889 retires
  the full journal.
  The initializer and any single order must each fit 256 KiB. No snapshot
  or disk write happens during play. Standalone `--journal` still freezes
  its prefix.
- Checkpoints cannot restore a changing environment phase. A plan with
  `progression` gets `checkpoint does not support progression`, even at
  tick zero. Like trials with a recorded `set_time`, `set_weather` or
  `track_distance`, it needs plain replay. The crossing command returns
  `recording stopped: …; command not applied`. Neither kind of save works
  after that stop; reopen a saved prefix or start a new trial.
- A trial started **after** a `set_time`, `set_weather` or other plan edit
  that changed the verified layout is also replay-only and stops at the
  same limits. The edit predates the journal, so neither save mode can
  bind the trial to the original scenario (`journal plan mismatch`).
  Reopen the scenario before starting a delivery you want to save.
- Every explicit `checkpoint:true` save writes journal v2 and checkpoint
  v3 at the current cursor. The initial check binds the initializer.
  `folds.reordered` counts added demand per request; `folds.restocked`
  counts external stock per bin, both in compiler order. Check demand
  against unclaimed, outstanding and delivered units, and each bin against
  initial stock, restocks, production, claims and deliveries. The snapshot
  holds the timing, active tickets and newest 4,096 custody events with
  their absolute history offset. The base check's cursor equals `target`.
  The reserved `tail` field must be absent, even if empty or null.
- A live trial that still has its prefix can also save a plain replay.
  Opening a compact base cannot recover that prefix: use another checkpoint
  or start a fresh trial. After retirement or opening a compact base,
  these orders are refused before changing the trial so it stays saveable:
  `checkpoint does not support set_time`, `checkpoint does not support set_weather`
  and `checkpoint does not support track_distance`.
  **Changed reply:** After retirement, even on a map without a weather
  preset, `set_weather` now returns `checkpoint does not support set_weather`
  instead of `set_weather requires a map with environment.weather`. The
  checkpoint check runs before the command checks for a preset.
- When opening a slot file, a recorded `wind_cm_s` with a third entry
  reports `slot journal wind_cm_s exceeds 2 entries`. A fractional
  component reports `expected i16`; an integer that fits in `i16` but
  exceeds the wind limit reports `wind_cm_s components must be in -800..=800`.
- The widest compact journal is 379,821 bytes: a 2,223-byte envelope
  including the checks and cursors, 262,144 initializer bytes, 256 u32
  counters at 11 bytes and 2,816 u128 counters at 40 bytes, less two final
  commas. See `compact_journal_budget_covers_the_widest_json_fields`.
  The existing 2 MiB journal and 10 MiB checkpoint caps still apply.
- Exact build and plan identity are required. The reader accepts legacy
  replay containers (STPL v1), journal v1 and its checkpoint versions
  1–3. Only an explicit save writes STPL v2. The generation seal covers
  the slot, revision, manifest, head and, for direct resume, both raw blobs.
  It cannot detect replacement of the entire file by an older valid copy.
  Both [legacy fixtures](../tests/fixtures/slots) from `7096116`
  (`--no-default-features`) are **STPL v2** with journal v1. Only
  `grain.sqlite` has a checkpoint (format 2). Neither tests an STPL v1
  container. Only the test supplies that binary's recorded identity;
  another build is still refused.

### Resume a delivery without moving its manual save

Can we keep a fork at tick 120 and resume the mill at tick 130? After
`cargo build --locked`, run this in Bash or Zsh. The first process flushes
at tick zero, then flushes again on clean EOF without an extra reply.

```sh
set -e -o pipefail
bin=target/debug/strategy-engine
root=$(mktemp -d)
mkdir "$root/mill"
head -1 scenes/production.jsonl > "$root/mill/plan.jsonl"
echo '{"op":"describe_scenario","revision":"mill"}' | "$bin" --scenario "$root" |
  jq -e '.manifest' > "$root/mill/manifest.json"
recover() { printf '{"op":"open_scenario","revision":"mill","record":true,"recovery":"%s"}\n' "$1"; }
{
  recover create
  tail -1 scenes/production.jsonl
  echo '{"op":"flush_recovery"}'
  echo '{"op":"step","ticks":120}'
  echo '{"op":"save_slot","slot":"grain","expected_revision":0,"checkpoint":true}'
  echo '{"op":"step","ticks":10}'
  echo '{"op":"recovery_status"}'
  echo '{"op":"fingerprint"}'
} | "$bin" --scenario "$root" > "$root/live"
jq -se 'length==8 and .[2].recovery.revision==1 and .[4].target.tick==120
  and (.[6].recovery | .dirty and .due and .target.tick==0 and .current.tick==130)' "$root/live"
{
  recover resume
  echo '{"op":"fingerprint"}'
} | "$bin" --scenario "$root" > "$root/recovered"
jq -se '.[0].paused and .[0].restored.checkpoint.tick==130
  and .[0].recovery.revision==2 and (.[0].recovery.dirty|not)' "$root/recovered"
tail -1 "$root/live" | cmp - <(tail -1 "$root/recovered")
{
  echo '{"op":"open_scenario","revision":"mill","record":true}'
  echo '{"op":"open_slot","slot":"grain"}'
} | "$bin" --scenario "$root" | jq -se '.[1].target.tick==120 and .[1].revision==1'
```

- **This is not autosave.** Recovery is opt-in per scenario revision.
  The timing and loss limits below are provisional pending owner review.
  Use `record:true` and `recovery:"create"` for a new delivery or
  `"resume"` for the last committed one. Both hold
  `saves/@recovery.sqlite` exclusively. Create
  refuses an existing generation unless given its exact `expected_revision`.
  A crash before the first commit loses the entire new trial.
  When replacing a recovery, the old trial remains resumable until the
  new one first commits. An empty reservation is not resumable; use
  create again.
- `flush_recovery` and `recovery_status` always have a 1 KiB limit per
  JSON line, including padding but not the newline. `open_scenario` has
  that limit only if `recovery` or `expected_revision` is present. Padded
  legacy opens with neither field are exempt. Explicit `null` counts as
  present: within the limit it gets `invalid type: null, expected recovery
  create or resume` or `invalid type: null, expected u64`, respectively.
- Start one `traffic` or `supply` trial on the original plan. Recovery keeps
  one compact generation without a replay archive. Manual saves require
  `checkpoint:true` and never count as recovery commits. No manual load,
  trial replacement, `track_distance`, `set_time` or `set_weather` in this
  mode, even before the trial starts. On a plan without a weather preset,
  `set_weather` returns `checkpoint does not support set_weather` instead of
  `set_weather requires a map with environment.weather` because recovery
  refuses replay-only orders before checking the preset.
  A plan with `progression` gets
  `cannot open recovery: checkpoint does not support progression` before
  reserving the slot. Use plain replay instead. Flush dirty work before
  switching scenarios.
- `recovery_status` compares `current` with the last acknowledged `target`
  for this trial. `due` means no initial checkpoint yet, or 120 ticks or
  128 accepted orders since commit. Issue `flush_recovery` when due.
  A slow disk blocks the flush call; it does not put the trial into a
  paused state. Only the CLI flushes dirty work at clean EOF. In-process
  hosts must flush explicitly; dropping `Play` does not write.
  A crash loses work since the last commit.
- If a flush fails before commit, the previous generation stays resumable,
  status keeps the old `target` and the host can retry. If revision 2 commits
  but the flush returns an error before acknowledging it, status still shows
  revision 1 and its old `target`. Every retry returns `cannot flush recovery:
  slot revision mismatch: expected 1, actual 2`; close the writer and reopen
  with `recovery:"resume"` to load revision 2.
- At 240 uncommitted ticks **or** 256 uncommitted orders, both advances
  and supported orders are refused before mutation. Queries still work.
  Only a successful recovery flush renews the budget, not a failed flush
  or a manual checkpoint.
- A step cannot exceed the remaining tick budget. Even immediately after
  a flush, no step over 240 ticks is accepted. A request for 4,000 ticks
  gets `recovery limit reached: flush recovery or request a smaller step`
  instead of the usual step-size error. No partial step is applied.

### Resume a walking crowd without replaying the prefix

Save at tick 60, then compare the next traffic reply and fingerprint in a
fresh process with the next two lines from the process that kept playing.

```sh
set -e -o pipefail
bin=target/debug/strategy-engine
root=$(mktemp -d)
mkdir "$root/pass"
head -1 scenes/ridge.jsonl > "$root/pass/plan.jsonl"
echo '{"op":"describe_scenario","revision":"pass"}' | "$bin" --scenario "$root" |
  jq -e '.manifest' > "$root/pass/manifest.json"
play() { echo '{"op":"open_scenario","revision":"pass","record":true}'; }
walk() {
  tail -1 scenes/ridge.jsonl
  echo '{"op":"step","ticks":20}'
  echo '{"op":"step","ticks":40}'
}
next() { echo '{"op":"step","ticks":1}'; echo '{"op":"fingerprint"}'; }
{
  play; walk
  echo '{"op":"save_slot","slot":"walk","expected_revision":0,"checkpoint":true}'
  next
} | "$bin" --scenario "$root" > "$root/live"
{
  play
  echo '{"op":"open_slot","slot":"walk"}'
  next
} | "$bin" --scenario "$root" > "$root/resumed"
jq -se '.[1].paused and .[1].checked==2 and .[1].checkpoint==.[1].target
  and .[1].target.tick==60 and .[3].tick==61' "$root/resumed"
tail -2 "$root/live" > "$root/expected"
tail -2 "$root/resumed" | cmp "$root/expected" -
rc=0
{
  play; walk
  echo '{"op":"set_time","minute":600}'
  echo '{"op":"save_slot","slot":"clock","expected_revision":0,"checkpoint":true}'
} | "$bin" --scenario "$root" > "$root/rejected" || rc=$?
test "$rc" = 1
test ! -e "$root/pass/saves/clock.sqlite"
tail -1 "$root/rejected" | jq -er '.error | select(. ==
  "cannot save slot: checkpoint does not support set_time")'
rm -r "$root"
```

Expect `true`, a silent `cmp`, then the daylight diagnostic above with no new
slot. The two checks on open are the initialized
trial and the checkpoint, not a resimulation of tick 20. The generation
seal covers the whole stored journal and checkpoint.

`save_slot` defaults to journal replay. Set `checkpoint:true` to require a
version 3 checkpoint in the same journal row as the compact base.
Both `traffic` and `supply` support checkpoints
from tick zero, including [holds, diversions and personal work](#resume-a-held-detour-and-personal-work).
Solo travel, `set_time`, `set_weather` and distance tracking are refused, not silently
saved as replay. The ordered flows identify the routes to rebuild.
The engine restores each resident by slot, checks lane, release, position,
waypoint and level against the route and elapsed movement time, rebuilds
districts and spare name buffers, and compares all nine
fingerprint sections before switching. `loaded.checkpoint` names that cursor.
A missing or invalid checkpoint is an error, never a request to try replay.

The 10 MiB checkpoint limit rounds two compact JSON budgets up separately:

- Traffic (6 MiB): 16,384 walkers with 64-byte level names at 360 bytes
  each and 256 legs with detours and work clocks at 306 bytes each. Add
  the 178-byte envelope and omit both trailing commas: 5,976,752 bytes.
- Freight (4 MiB): 2,816 free bins, 256 each of requests, jobs and crews,
  plus 16,384 active tickets and 4,096 history events. Replacing `null`
  adds at most 3,523,462 bytes.

`checkpoint_budget_covers_the_widest_json_fields` serializes all fields
at their widest, even mutually exclusive ones (9,500,214 bytes on 64-bit
targets). It also checks 128 detours, the most a full v1 journal can
set with a hold before each diversion. Oversized blobs are refused before
decoding.

The default debug suite opens the same 8,192-walker Avenues checkpoint
in separate one- and four-worker processes. At ticks 128 and 256 it
compares full traffic replies and fingerprints with uninterrupted play.
It checks each process's worker limit separately, not how many workers
happened to run on the last tick. To repeat just that comparison:

```sh
cargo test --locked --test agents avenues_checkpoint_forks_match_uninterrupted_play_on_one_and_four_workers
```

For the full 8,192-walker private-state comparison, run the slower test
explicitly. It compares both tick 3,200 and tick 6,760 restarts with
uninterrupted movement through ticks 7,000 and 7,728:

```sh
for workers in 1 4; do
  STRATEGY_WORKERS=$workers cargo test --locked --release --lib \
    walking_checkpoint_matches_private_avenues_state_and_suffix -- --ignored --nocapture || exit 1
done
```

### Resume a half-credited supply delivery

Save on the working street when only the first carrier has delivered.
Reopen in a fresh process, then advance both trials through the turn home.

```sh
set -e -o pipefail
bin=target/debug/strategy-engine
root=$(mktemp -d)
mkdir "$root/street"
head -1 scenes/street-verge.jsonl | "$bin" |
  jq -ce --slurpfile edits scenes/street-verge.jsonl '
    reduce $edits[1:][] as $e ({op:"map",plan:.plan};
      .plan.sites[$e.id] = ($e | del(.op,.id)))' > "$root/street/plan.jsonl"
echo '{"op":"describe_scenario","revision":"street"}' | "$bin" --scenario "$root" |
  jq -e '.manifest' > "$root/street/manifest.json"
play() { echo '{"op":"open_scenario","revision":"street","record":true}'; }
finish() {
  echo '{"op":"step","ticks":53}'
  echo '{"op":"fingerprint"}'
}
{
  play; tail -1 scenes/production.jsonl
  echo '{"op":"step","ticks":1067}'
  echo '{"op":"save_slot","slot":"grain","expected_revision":0,"checkpoint":true}'
  finish
} | "$bin" --scenario "$root" > "$root/live"
{
  play; echo '{"op":"open_slot","slot":"grain"}'
  echo '{"op":"step","ticks":0}'
  finish
} | "$bin" --scenario "$root" > "$root/restored"
jq -se '.[1].paused and .[1].checkpoint==.[1].target and .[2].tick==1067 and
  .[2].lanes[0].manifest=={at_source:0,carried:1,delivered:1} and
  .[3].tick==1120 and .[3].lanes[0].returning and
  .[3].supply.production[0].due==1420' "$root/restored"
tail -2 "$root/live" > "$root/expected"
tail -2 "$root/restored" | cmp "$root/expected" -
rm -r "$root"
```

Expect `true` and a silent `cmp`. The second grain reaches the mill at
1,119. At 1,120 the crew is returning and the mill has spent two grain
on a batch due at 1,420. Both the step and fingerprint match byte for byte.

A `supply` checkpoint can include restocks and reorders, even at tick zero.
It restores the crews, admission order, station timers, dispatch wake and
custody log against the original plan. Free stock must balance in each bin
after production, deliveries and claims.

### Compare a resumed delivery in the viewer and agent

Open a resident save with `--viewer --slot DIR REV SLOT` or
`--drive [--compact] --slot DIR REV SLOT`. Use the **same executable**
as the saving process. Both hosts verify the scenario and open the slot
exactly as `--scenario` does, including temporary exclusive access and
normal SQLite crash recovery. Close the writer first. The viewer releases
the lock before presenting a paused, private copy. No save runs on a tick,
edit or exit.

None of the three `--slot` arguments may start with `-`. For a directory
such as `-saves`, use `./-saves`. For revision or slot IDs starting with
`-` (for example, `-grain`), use `--scenario` to reopen the save. Neither
`--viewer` nor `--drive` accepts those IDs with `--slot`.

Try the mill at tick 540 with the default build and a graphics adapter.
One grain has arrived and the second is still being carried. Compare a
second of playback at two display rates, then discard the local progress.

```sh
set -e -o pipefail
bin=target/debug/strategy-engine
root=$(mktemp -d)
mkdir "$root/mill"
head -1 scenes/production.jsonl > "$root/mill/plan.jsonl"
echo '{"op":"describe_scenario","revision":"mill"}' | "$bin" --scenario "$root" |
  jq -e '.manifest' > "$root/mill/manifest.json"
play() { echo '{"op":"open_scenario","revision":"mill","record":true}'; }
{
  play; tail -1 scenes/production.jsonl
  echo '{"op":"step","ticks":540}'
  echo '{"op":"save_slot","slot":"grain","expected_revision":0,"checkpoint":true}'
} | "$bin" --scenario "$root" > "$root/saved"
{
  play; echo '{"op":"open_slot","slot":"grain"}'
  echo '{"op":"step","ticks":60}'
  echo '{"op":"fingerprint"}'
} | "$bin" --scenario "$root" > "$root/agent"
for hz in 30 120; do
  {
    echo '{"op":"replay_state"}'
    echo '{"op":"key","key":"P"}'
    printf '{"op":"advance","frames":%d}\n' "$hz"
    echo '{"op":"key","key":"P"}'
    echo '{"op":"replay_state"}'
    echo '{"op":"click","label":"Reload slot"}'
  } | STRATEGY_DRIVE_HZ=$hz "$bin" --drive --compact --slot "$root" mill grain |
    jq -se --slurpfile a "$root/agent" '
      .[0].playing==false and .[0].census.tick==540 and
      (.[0].saved|del(.scenario_revision))==($a[1]|del(.result,.paused)) and
      .[0].replay_state.fingerprint==$a[1].fingerprint and
      .[4].census.tick==600 and .[4].census.returning==2 and
      .[4].replay_state.fingerprint==($a[3]|del(.result)) and
      .[5].playing==false and .[5].census.tick==540 and .[5].editor_error==null'
done
rm -r "$root"
```

Expect `true` twice. Tick 600 has two returning carriers; **Reload slot**
returns to tick 540. To try it in a window, before cleanup run
`"$bin" --viewer --slot "$root" mill grain`. Press P to play or pause and
N to step once. The sidebar distinguishes the saved tick from the live
tick. While paused, Reload slot synchronously verifies the latest revision,
then resets the camera and playback clock. A busy or invalid slot leaves
the current view and work in place and shows `editor_error` (up to 160
bytes of the diagnostic plus an ellipsis). **Reset layout** instead uses
the in-memory copy from the last successful open.

Only slot-backed frames include `saved`: `scenario_revision`, `slot`,
numeric `revision`, `target`, `checked`, optional `checkpoint` and the
**original** `fingerprint`. Use `replay_state` for the **current**
fingerprint and stock, or `inspect` for the full trial. Neither camera
nor display time enters the fingerprint.

Run `cargo test --locked --test agents scenario::slots::viewer:: -- --include-ignored --test-threads=1`
to compare the street and mill views against headless captures, check
the next step after a busy reload, and switch from replay to a compact
checkpoint after rejecting damaged data.

### Resume a held detour and personal work

The crew is holding four crates on the approach. Save after **Avoid bridge**,
then check that opening the slot does not release the convoy.

```sh
set -e -o pipefail
bin=target/debug/strategy-engine
root=$(mktemp -d)
mkdir "$root/fork"
head -1 scenes/diversion.jsonl > "$root/fork/plan.jsonl"
echo '{"op":"describe_scenario","revision":"fork"}' | "$bin" --scenario "$root" |
  jq -e '.manifest' > "$root/fork/manifest.json"
play() { echo '{"op":"open_scenario","revision":"fork","record":true}'; }
finish() {
  echo '{"op":"convoy","lane":0,"action":"release"}'
  echo '{"op":"step","ticks":360}'
  echo '{"op":"step","ticks":820}'
  echo '{"op":"fingerprint"}'
}
{
  play; tail -2 scenes/diversion.jsonl
  echo '{"op":"convoy","lane":0,"action":"hold"}'
  echo '{"op":"convoy","lane":0,"action":{"avoid":"bridge"}}'
  echo '{"op":"step","ticks":120}'
  echo '{"op":"save_slot","slot":"held","expected_revision":0,"checkpoint":true}'
  finish
} | "$bin" --scenario "$root" > "$root/live"
{
  play; echo '{"op":"open_slot","slot":"held"}'
  echo '{"op":"step","ticks":0}'
  finish
} | "$bin" --scenario "$root" > "$root/restored"
jq -se '.[1].paused and .[1].checkpoint=={epoch:1,tick:280,last_applied_seq:2} and
  .[2].lanes[0].held and .[2].lanes[0].detour.avoid=="bridge" and
  .[4].agents[0].position[2]==-6 and .[5].tick==1386 and
  .[5].work.units_done==8' "$root/restored"
tail -4 "$root/live" > "$root/expected"
tail -4 "$root/restored" | cmp "$root/expected" -
rm -r "$root"
```

Expect `true` and a silent `cmp`. The crew waits from tick 160 to 280.
At 640 the leader is on the far side of the well; the last sorting unit
finishes at 1,386. The engine rebuilds the leg from the saved plan and
avoided road. It does not issue a new turn order, which could be illegal
by the time a later checkpoint is taken past the fork.

A hold alone is also valid. A shuttle drops the detour when it turns
home. Shifts and shuttles resume from their trip, departure and arrival
clocks, including work in progress. To compare fresh-process forks of
all four examples, run `cargo test --locked --test agents checkpoint_forks`.

## Generate an editable village

```sh
cargo build --release --locked
target/release/strategy-engine < scenes/village.jsonl |
  jq -e 'select(.result == "generated") | .plan' > target/village.json
{
  jq -c '{op:"map",plan:.}' target/village.json
  echo '{"op":"vary","id":"home1","seed":42}'
  echo '{"op":"inspect"}'
} | target/release/strategy-engine | jq 'select(.result == "snapshot") | .sites.home1'
```

A recipe is a one-line command, for example:

```json
{"op":"generate","recipe":{"seed":17,"landscape":"hillside","homes":2,"trees":16,"rocks":6}}
```

The fields inside `recipe` are optional. Defaults are as shown except seed
defaults to 1. Seeds are unsigned 32-bit integers. For a village choose
`hillside` or `meadow`, 0–4 extra homes, 0–28 trees and 0–10 rocks.
For a larger settlement choose [`town`](#compare-local-and-shared-mills). Expect a bakery, mill
and store, parcels on two sides of a street and, on hillsides, a stair
crossing between streets. The generator pins the major roads, solves the
approaches and reserves their clearance before scattering props. The
search has a placement limit; failure rejects the whole recipe.

Replay a seed on the same build. Save the **plan**, not the seed, to keep
edits or reload without rerunning the generator. Ordinary edits do not
respawn trees or change neighbouring buildings. The derived road network
can still change. This is a village template, not streamed terrain, weather
or a growth simulation.

The [viewer trace](../tests/traces/village.jsonl) varies the bakery, picks
an oak and turns it into a fir, stages a meadow, replaces the map, then
restores the original hillside. `recipe` in each frame reports staged
settings; `world` is the committed map. All 50 walkers arrive at tick 3,057.

```sh
target/release/strategy-engine --drive scenes/village.jsonl < tests/traces/village.jsonl |
  jq -c '[.recipe.seed,.selected,.traffic.tick,.traffic.arrived,.editor_error]'
cargo test --release --locked --test generation village_destinations
cargo test --release --locked --test generation village_sweep -- --ignored --nocapture
cargo test --release --locked --lib benchmark_village -- --ignored --nocapture
```

The destination sweep forecasts from the bakery to every other building
over 10,000 dense recipes in release (10 in debug). The CPU timing probe
reports generation, a fresh network snapshot and a forecast including
routing separately. The [completed-frame benchmark](#measure-completed-viewer-frames)
samples frames 801–1,040 with 50 dispatched (not all on the road at once),
then frames 651–890 of a fresh [cargo trial](#haul-crates-through-a-tight-entrance)
with 12 visible carriers.

### Reroll one street

Start with the roofs on. The [street](../scenes/street.jsonl) uses the
same seven plots and pinned road as `meadow` with seed 25. Can you find
the mill and follow its approach without selecting it?

```sh
cargo build --locked
target/debug/strategy-engine --viewer scenes/street.jsonl
target/debug/strategy-engine --drive scenes/street.jsonl < tests/traces/street.jsonl |
  jq -c '[.selected,.world.sites.mill.roof_rise,.cutaway,.stats.last_static,.editor_error]'
```

The [trace](../tests/traces/street.jsonl) varies the mill, lifts its roof
with **L**, puts it back and resets the layout. The cutaway removes
triangles from the camera pass, not the shadow pass. Compare a physical
edit by rerolling the mill and saving the resulting plan:

```sh
{
  cat scenes/street.jsonl
  echo '{"op":"vary","id":"mill","seed":98}'
  echo '{"op":"inspect"}'
} | target/debug/strategy-engine |
  jq -e 'select(.result=="snapshot") | {auto_roads,roads,sites}' > target/street.json
{
  jq -c '{op:"map",plan:.}' target/street.json
  echo '{"op":"doorway","id":"mill","width":0.8,"height":1.8}'
  echo '{"op":"inspect"}'
} | target/debug/strategy-engine | jq -c 'select(.result!="applied") |
  if .result=="doorway" then [.hit,.vertical.part] else [.sites.mill,.paths.mill] end'
```

Expect `[null,"roof"]` and a path to the same west door. From the original
street, select **bakery → To mill → Haul 12** and press **P**. All twelve
crates arrive at tick 1,525. Paired leaves pivot at the back of the jamb,
20.5 cm behind the outside wall. Closed, the boards meet in the middle
and overlap the backs of both jambs and the lintel. They swing into the
room, leaving the shared 75 cm setback free even at a tight turn.
At 90° each brace projects 7 cm into the opening, leaving 86 cm clear:
3 cm each side of an 80 cm load. Probe intermediate poses before dispatch.

Try this wind-driven rain probe near the closed right jamb. Expect
`cover.part` to be `door`. In the cutaway, look for grass or light around
the edges. Then set `door_angle` to 90 and compare the same view.

```jsonl
{"op":"site","id":"b","center":[0,0],"size":[4,4],"door":"south","door_angle":0,"wall_height":3,"roof_rise":2,"construction":{"roof":"gable","front_bay":"window","side_bay":"window","plaster":"lime","tile":"tile"}}
{"op":"shelter","at":[0.515,1.2,1.72],"drift":[1,-1]}
{"op":"capture","cutaway":"b","camera":{"target":[0,1.7],"target_y":1.4,"yaw":199,"tilt":47,"span":5.2,"size":[1152,720]}}
```

Now repeat near an f32 spacing change. Both rays should hit the near
leaf (`door`, about 0.37 m), not the other jamb or a distant wall.

```jsonl
{"op":"site","id":"b","center":[0,8191.9994],"size":[4,4],"door":"south","door_angle":0,"wall_height":3,"roof_rise":1.5,"construction":{"archetype":"house","roof":"gable","front_bay":"window","side_bay":"window","plaster":"lime","tile":"tile"}}
{"op":"shelter","at":[0.9,1.2,8193.78482421875],"drift":[10,-0.25]}
{"op":"shelter","at":[0.9,1.2,8193.79443359375],"drift":[10,0]}
{"op":"capture","cutaway":"b","camera":{"target":[0,8193.6994],"target_y":1.4,"yaw":199,"tilt":47,"span":5.2,"size":[1152,720]}}
```

The kit assembles in one local frame, translates the finished model to
the plot centre and then lifts it by the terrain elevation.
Its origin, entrance line and hinge offsets use the largest f32 spacing
on the plot including trim (at most 1/1,024 m). This grid applies to
geometry, not to the saved parcel, entrance or paths. The two boards and
all four stops share one depth plane exactly when closed. In motion, the
builder resolves the rounded centre offset along the two rotated axes
so rounding changes half-extents slightly instead of moving the pivot.

**Map settings → Street → Replace map** uses the village limits. The
[inspector replay](../tests/traces/street-inspector.jsonl) cycles the
mill's landmarks, raises home1's wall to 6 m, adds sails, drags the
sliders to their limits and returns via Meadow. The test compares the
wall edit to a `site` command and reloads both plans. On a 4 × 4 m hip
with 4 m rise the wall stops at 3.1 m to clear the doorway. Width and
depth also stop before a neighbouring plot or road setback.

On a kit site both sides must be at least 4 m. Give explicit `wall_height`
and, unless it is an [open hall](#load-an-open-hall), `roof_rise` in metres.
The saved `construction` names the roof, front
and side bays, plaster and tile. Its `archetype` (`house` by default,
`mill` or `store`) selects future rolls, independently of any landmark. Only generation
and `vary` use the lists and inclusive centimetre ranges in
[the kit](../assets/buildings.json). Loading checks known parts and
physical fit, not the current roll distribution or `asset_seed`. All three
opening heads must fit below the lowest plate (2.28 m). See
`$defs.BuildingKit` and `$defs.Construction` in `--schema`.

Each list entry gets one chance in the draw. Repeating entries weights
the choice without taking another random number. Homes and bakeries
roll 4 windows : 3 slits : 1 solid for the two sides and rear together.
Stores roll windows or slits, sage plaster and slate roofs. Their
lantern cap uses the resolved roof finish, including after a tile edit.
The older teal pigments aren't named finishes. A lantern on a non-store
keeps its original cap so existing plans don't change colour.

Hip ridges follow the long axis and extend to seat the chosen landmark.
On deep hips the wheel mounts at the rear, away from the door. On wide
or square hips the ridge runs parallel to the entrance wall and the wheel
sits on a side wall. Width and depth drags on hips commit on release,
so crossing square repeatedly during one drag won't spin the roof.
The tiles start 9 cm above the wall at the eaves and meet at the original
ridge height. Their edges turn down 5 cm into the beams. At the outer
edge an 8 cm fascia turns back under the tiles as a soffit. On a gable
it returns up both rakes as bargeboards, with the soffits meeting along
the corner diagonals. Two timber cheeks meet the king post at the peak.
Check the last courses with a 4 m square slate roof at wall/rise 3.2/4 m and
2.6/0.5 m, both gable and hip. Aim at `[0.6,1.8]`, 20 cm above wall
height, with yaw 24°, span 5.8 m and tilt 40° (steep) or 32° (shallow).
For the gable corners, target `[2,2]`, yaw 105°, tilt 30°, span 4 m,
800 × 600, `target_y` 3 or 2.55 m respectively. Look for an unbroken
timber edge, not a hanging fin or a notch at the foot of the rake.

Both roof forms allow 15–32 cm of overhang past the 3 cm plate. The sail hub sits
17 cm beyond the roof edge, keeping the cap within the 75 cm setback.
The bearing tower sits 1 m inboard. Even its outer post corners sit 6 cm
inside the wall line, through the hip rather than above the skirt.
To check a deep plot, replay these lines in a fresh session. The last
ray starts just outside the long wall; it should hit `roof`, not `wall`.

```jsonl
{"op":"site","id":"longhip","center":[0,0],"size":[4,16],"door":"south","door_angle":90,"wall_height":2.9,"roof_rise":3.2,"construction":{"roof":"hip","front_bay":"window","side_bay":"window","plaster":"lime","tile":"tile"}}
{"op":"shelter","at":[2.05,2.5,0]}
```

```sh
cargo test --locked --lib kit:: -- --nocapture
cargo test --locked --lib street_verges
cargo test --locked --test agents capture_follows_kit -- --ignored
cargo test --release --locked --no-default-features --lib street_sweep -- --ignored
cargo test --locked --lib geometry::assembly
cargo test --locked --release --no-default-features --lib geometry::assembly -- --ignored --nocapture
for layout in meadow street; do
  {
    jq -c --arg layout "$layout" '.recipe.landscape=$layout' scenes/street.jsonl
    echo '{"op":"capture","camera":{"target_y":3,"yaw":-16,"tilt":48,"span":62,"size":[1152,720]}}'
    echo '{"op":"capture","camera":{"target":[0,-5],"target_y":3,"yaw":-10,"tilt":35,"span":40,"size":[1152,720]}}'
  } | target/debug/strategy-engine | jq -c 'select(.result=="capture") | [.camera.span,.stats]'
done
```

The [tests](../src/kit/tests.rs) reroll all seven plots over 256 seeds
(10,000 in the extended sweep), check the setback and forecast 0.6 m
walks from the road and 0.8 m trips between buildings. Separate tests
haul crates through 160 combinations of footprint, entrance side, roof
and landmark, sample rain cover inside and around both roof forms,
deliver on populated streets with 0–4 homes and reject invalid edits
without losing an active trip. The setback test puts a road beside a
4 × 4 m house and checks both directions of travel on its path and its
neighbour's, turning left or right from all four door sides.

The [assembly tests](../src/geometry/assembly.rs) sample 17 layouts by
default. The local pass runs the ignored release sweeps. The full matrix
checks the emitted boxes and triangles on 4,968 valid layouts at 0°, 1°,
10°, 15°, 45°, 75°, 87° and 90°. It crosses ten footprints (including
just off square and the first furnished 4.5 m square), four entrances,
all three archetypes, both roofs, all landmarks and six wall/rise pairs.
Only combinations rejected for eave clearance are skipped. Repeat all
six checks on 4,096 translated assemblies at 32 placements, including
fractional footprints, mixed-axis offsets and both sides of exponent
changes. Keep the flat cases and add wall/rise pairs 2.6/0.5, 3.2/4
and 6/4 m at 0.36, 2.34 and 4.32 m elevation respectively, both roofs.

- Allow 2 cm of overlap at panel returns, panes and the sill stop.
  At a moving joint, overlap **in projection**, not by pushing one
  solid through another. A strip on one leaf backs the centre seam.
  Shrink the projected edges of all wall solids by 5 mm and sweep
  every interval between heights. Require a connected chain through the
  solid depths from end to end, with 1 cm of fixed lap after rounding.
  Check both the closed centre seam and stop plane exactly on all sides.
- Trace horizontal and rising rays. Separately, fire 21,614,112 public
  `shelter` probes through ±9,999.8 m. Include jambs, glass edges and
  their midpoint, corners, the wall-to-roof join, vertical rain and
  grazing shots beside the door up to and including parallel to the
  wall. Keep the flat case at the map limit where the stair landing
  won't fit. A zero-distance hit or escaping to a distant surface fails.
  Keep the original 14,141,088 shots, including ±1, ±4 and ±10 at
  the jamb backs. Add 1,482,624 door shots at tangential/normal ratios
  ±0.5, ±1, ±2, ±3, ±4 and ±10. For glass, measure each timber edge
  (jamb, head, sill or mullion) in the room-side pane plane. Start up
  to 2 mm behind it inside the reveal. Aim 0.5 mm into the light at
  ratios ±1, ±4, ±10 and ±100, plus rising shots at ±0.001. All
  5,990,400 must hit within 10 µm of that target, not later on wood.
  In a scratch build, removing the 2 cm lap and leaving 3 mm clear
  at each jamb produced 1,198,080 late hits and 299,520 escapes here.
  The earlier steep shots caught none; the shallow ones caught 149,760.
- Require contact from below or at the side, connected back to ground.
  Require every upright corner inside the footprint and seated in the
  shell or on its base. Each moving board must touch its own jamb along
  the full hinge edge, not just at a point or via its hardware.
- Allow 10 µm for contact and penetration at every distance.
  Test each leaf against the other and every fixed piece. Also assemble
  192 opening-limit cases at the origin and 49,152 at the 32 placements,
  including 1.02 and 1.04 m doors at 85° and 89°.
- [Clip each face against the tile triangles](../src/geometry/assembly/envelope.rs)
  on 320 roofs spanning pitch and overhang limits at each of 0, 0.36,
  2.34 and 4.32 m elevation (1,280 assemblies). Check the returned
  edges share vertices around every corner, land inside the beams and
  meet the gable infill. Check both rakes contact each gable and join
  at the ridge. Each outboard edge must belong to two triangles, with
  a matching soffit triangle below each overhanging tile triangle.
- Reject same-facing overlaps of different paint above 1 cm² **or**
  above 10 µm mean width, excluding buried ground faces. Reject wall plaster
  touching sloping tiles, even along an edge.

The 960 original single-door layouts are diagnostic only. They pass
the opening probes but fail the stricter footprint, hinge, swing and
paint checks. In particular, the original gable posts straddle the wall.

Open [the planted street](../scenes/street-verge.jsonl) to repeat the
walk under an oak and fir planted by `site` commands on opposite verges.
The [forest test](../src/generate/forest.rs) rerolls both trees and all
seven buildings 32 times. It checks the 7 m clear sight line along every
approach, loaded arrivals and crown clearance over the full roof assembly,
including the mill sails, store lantern and bakery stacks.

For the two views above, count building pieces
in the test and [static triangles and bytes](#measure-the-static-mesh)
for the whole capture, including ground and roads:

| Layout | Pieces | Uploaded triangles | Camera + shadow | Vertex bytes | Index bytes |
| --- | ---: | ---: | ---: | ---: | ---: |
| Meadow | 1,330 | 15,432 | 30,864 | 183,968 | 185,184 |
| Street | 1,605 | 16,180 | 31,520 | 200,752 | 194,160 |

Both layouts took six draws and two bind group sets on Metal in each view.
Street submits 16,060 camera and 15,460 shadow triangles. Its west-facing
table admits sun; the camera submits some hidden detail to avoid a split.
More openings, the eave returns and two moving leaves add geometry.
There is no reuse or distance simplification here.

### Walk the kit town

Every ward uses the [same kit](#reroll-one-street). Slot 1 rolls a mill,
slot 2 a store and the rest houses, even if you remove a landmark.
Select the bakery and scroll below **Roof landmark**. Compare **Eave lip**
and **Crowns** with `inspect`. A town plan retains two independent
`construction` values on `vary`:

- `eave_lip: 0.25` comes from `town_eave_lip` in the kit. It measures
  from the wall, including the plate, inside the original 26 cm fascia.
  The resolved projection controls doorway clearance. Omit it to use
  the roof part's overhang plus the plate, as on the street.
- `crown_clearance: "model"` checks the actual assembly instead of
  reserving the full 75 cm setback for future attachments (the street
  default, `"setback"`). A later sails or wider-roof edit can therefore
  be rejected by an existing crown. The edit never shifts a tree.

[Town generation](../src/generate.rs) places each kit building once.
Raised crowns must clear that building, including its open doors and
attachments. Previously the scatter tested a temporary single-door
building, then replaced it with the kit. A newly accepted position can
change which positions are free for later trees and rocks.

**Regenerate a recipe to get the new planting. Load a plan to keep the
old one.** In the `9b4bf2b` → `bca2f19` planting comparison, only [forest](../scenes/forest.jsonl)
changes among the checked-in recipes. The other 21 resident scenes,
including [ridge](../scenes/ridge.jsonl) and [spans](../scenes/spans.jsonl),
matched byte for byte in replies, capture statistics and PNGs at five
stops. Fresh Highlands, range and long-range packages also matched.
All 100 previously generated forest maps (seeds 0–99) reloaded with
identical `inspect` replies and [regional captures](#separate-building-copies).
The [regression test](../src/generate/forest.rs) reconstructs those
plantings and compares both generations' plans, paths and reloaded models.

Start with roofs on, no selection. Ask someone to find a mill and trace
the approach **before** showing labels. Then forecast both loads to all
112 entrances, including the return to the bakery. Expect `true`.

```sh
cargo build --locked --release
bin=target/release/strategy-engine
{
  cat scenes/forest.jsonl
  "$bin" < scenes/forest.jsonl | jq -c '
    .plan.sites | to_entries[] | select(.value.door) | .key as $id |
    (0.6,0.8) as $w | {op:"forecast",speed:2,width:$w,height:1.8,
    route:{between:{from:(if $id=="bakery" then "mill" else "bakery" end),to:$id}}}'
} | "$bin" | jq -se '[.[] | select(.result=="forecast")] |
  length==224 and all(.status=="arrived")'
cargo test --locked --release --no-default-features --lib planted_wards -- --ignored --nocapture
```

The [release sweep](../src/geometry/assembly/town.rs) repeats this for
seeds 0–99: 22,400 arrivals, 11,200 buildings at eight door poses each.
Side rolls (window / slit / solid) are 3,226 / 2,392 / 782 for homes,
807 / 580 / 213 for bakeries, 792 / 808 / 0 for stores and 810 / 790 / 0
for mills. That leaves 995 of 8,000 homes and bakeries blank on three walls.
It checks every trunk against a 7 m corridor on each entrance path and
every crown envelope against the whole building, including landmarks.
Check joints and seals with the attachments in place. Clip the shell
against its own tile skin excluding only the flue or landmark,
which may pierce it. These are geometry checks, not a human readability result.

Both town fixtures are level. To put the same ward house 2.34 m above ground
on a 13-step terrace, replay its resolved site. Expect no hit and roof
cover, then inspect the stair landing and the open doors.

```sh
{
  "$bin" < scenes/forest.jsonl | jq -c '{op:"map",plan:{
    terrace:{edge_z:-19.5,stair_x:15.25,steps:13},sites:{"home2-7":.plan.sites["home2-7"]}}}'
  echo '{"op":"doorway","id":"home2-7","width":0.8,"height":1.8}'
  echo '{"op":"capture","camera":{"target":[15.25,-22.75],"target_y":4.35,"span":19,"yaw":-25,"tilt":30,"size":[1440,900]}}'
} | "$bin" > target/raised-house.jsonl
jq -c 'select(.result=="doorway") | [.hit,.vertical.part]' target/raised-house.jsonl
jq -r 'select(.result=="capture").png_base64' target/raised-house.jsonl | base64 -d > target/raised-house.png
```

On either seed-17 town, replay the [shuttle](../scenes/shuttle.jsonl),
[supply](#dispatch-from-finite-stock) and [production](#run-a-production-chain)
orders by replacing their first line with the town's `generate`. Use
`step_census` in batches of 3,600 until `complete` or `shortage`; on
shortage, restock one timber at the mill or one fuel at the bakery and
continue. Both builds finish 12 shuttle crates at tick 6,493, or 12
one-way crates (24-tick departures) at 1,547. Supply stops at 6,219
and finishes at 8,262; production stops at 8,898 and finishes at 10,103.
Paths, release times and clearance for the load are unchanged.

#### Read a working street

Use the [planted street](../scenes/street-verge.jsonl) with the orders
from [production](../scenes/production.jsonl). Keep the seven plots, trees
and road fixed. Start with roofs on, no labels and no selection.

Run the [headless replay](../tests/agents/working_street.rs) or regenerate
the views in `target/working-street/`. In `contact.png` the rows are yaw
0°, 90°, 180° and 270°; the columns are the street at 36, 84 and 204 m,
then the forest town at `mill-7` (84 m).

```sh
cargo test --locked --test agents working_street
cargo test --locked --release --test agents working_street::contact_sheet -- --ignored --nocapture
```

The headless test follows both store carriers. At ticks 29/30 the second
grain goes from reserved to carried. The mill holds one grain at 1,118,
two at 1,119 and none at 1,120 as milling starts. Both carriers are home
at 2,227; the next two grain are reserved at 2,228. The test balances
each bin and request and compares replies through completion after
rejected orders and edits at 0, 360 and 1,119. At tick 360, both grain
carriers are walking. Send `{"op":"convoy","lane":0,"action":{"avoid":"market"}}`
without a hold: expect `hold the convoy before diverting it`. The immediate
fingerprint and subsequent steps match the untouched replay byte for byte.

To inspect the same street replay command by command:

```sh
cargo build --locked --no-default-features
bin=target/debug/strategy-engine
{
  cat scenes/street-verge.jsonl
  jq -c 'select(.op=="supply")' scenes/production.jsonl
  echo '{"op":"step_census","ticks":360}'
  jq -nc '(0,90,180,270) as $yaw | (36,84,204) as $span |
    {op:"capture",camera:{target:(if $span==36 then [13.25,-7.375] else [0,0] end),
    target_y:3,span:$span,yaw:$yaw,tilt:49,size:[1440,900]}}'
  for n in 1 2 3; do echo '{"op":"step_census","ticks":3600}'; done
  echo '{"op":"supply_plan"}'
  echo '{"op":"restock","stock":{"site":"bakery","good":"fuel","units":1}}'
  echo '{"op":"step_census","ticks":3600}'
  echo '{"op":"supply_plan"}'
} | "$bin" > target/working-street.jsonl
jq -c 'if .result=="census" then [.tick,.status,.supply.carried,.supply.delivered]
  elif .result=="supply_plan" then .plan.stock
  elif .error then error(.error) else empty end' target/working-street.jsonl
jq -r 'select(.result=="capture").png_base64' target/working-street.jsonl |
  for yaw in 0 90 180 270; do
    for span in 36 84 204; do
      read -r png && printf '%s' "$png" | base64 -d > "target/street-$yaw-$span.png"
    done
  done
```

At tick 360 two carriers have grain. At 9,840 the bakery has flour but
no fuel. Eight units have changed hands and the store has two loaves.
Restock at the bakery. At 11,889 expect `complete`, ten transfers and
four loaves at the store. Transfers include ingredients as well as bread.
These are the planted street's
timings, not the [terrace production trial](#run-a-production-chain).

Show the 84 m views first, in shuffled order. Ask someone to point out
the mill, bakery and store and trace the route between them. Record
mistaken identities and where the route disappears. Use 36 m to inspect
the mill and 204 m for distant cues. Repeat after changing **one** cue,
then check the [forest town](#walk-the-kit-town) for repetition and
occlusion. Recheck loaded access and the same delivery counts. A passing
replay does not establish human recognition.

**Why rotate?** On `34163b4`, the street mill's sails are edge-on at 90°
and 270°. In the forest town all 1,600 mills in seeds 0–99 had south-facing
doors. At `mill-7` on seed 17 (target `[32.5,-25.375]`, target height 4 m,
84 m span, 49° tilt), the sails appear edge-on at 0° and 180°. Summing
distinct `(size, wall_height, roof_rise)` tuples **within each town** gave
11,199 for 11,200 buildings. That leaves little exact whole-building
reuse. It tells us nothing about whether a player recognises a mill.

To repeat the count, expect `[100,11200,11199,1600,1600]`: towns,
buildings, distinct dimension combinations, mills and mills facing south.

```sh
jq -c 'range(100) as $s | .recipe.seed=$s' scenes/forest.jsonl |
  target/debug/strategy-engine |
  jq -c '[.plan.sites[] | select(.construction)] |
    [length, (unique_by([.size,.wall_height,.roof_rise]) | length),
     ([.[] | select(.landmark=="sails")] | length),
     ([.[] | select(.landmark=="sails" and .door=="south")] | length)]' |
  jq -s '[length, (map(.[0])|add), (map(.[1])|add), (map(.[2])|add), (map(.[3])|add)]'
```

#### Separate building copies

Use these three fixed stops at tick zero for the next reuse comparison.
The [building count](../src/kit/tests.rs) excludes props. Triangle and
byte counts include the static pages for buildings, tree instances,
ground and ribbons. Page totals exclude [shared tree templates](#compare-tree-detail):
13,312 bytes per renderer in the builds below, 12,820 with distant detail.
All three views keep that geometry resident. Draws
are per capture on Metal, not a sum across the stops.

```sh
bin=target/release/strategy-engine
cargo test --locked --release --lib separate_building_copies -- --nocapture
for scene in town forest; do
  {
    cat "scenes/$scene.jsonl"
    echo '{"op":"capture","camera":{"target":[25,-22],"target_y":3,"span":36,"yaw":-19,"tilt":35,"size":[1440,900]}}'
    echo '{"op":"capture","camera":{"target":[17,-17],"target_y":3,"span":84,"yaw":-21,"tilt":49,"size":[1440,900]}}'
    echo '{"op":"capture","camera":{"target":[0,0],"target_y":3,"span":204,"yaw":0,"tilt":72,"size":[1440,900]}}'
  } | "$bin" | jq -c 'select(.result=="capture") | .stats |
    [.last_static,.scene_vertex_bytes,.scene_index_bytes,.draw_calls]'
done
```

| Seed 17, 112 buildings | Pieces | Uploaded triangles | Vertex bytes | Index bytes | Draws: street / settlement / regional |
| --- | ---: | ---: | ---: | ---: | ---: |
| Town, `bf0241b` | 21,320 | 273,672 | 2,923,952 | 2,932,368 | 25 / 27 / 22 |
| Town, kit (`bca2f19`) | 24,324 | 269,240 | 3,019,328 | 2,879,184 | 25 / 27 / 22 |
| Forest, `bf0241b` | 21,320 | 280,088 | 2,932,544 | 2,932,368 | 32 / 59 / 68 |
| Forest, kit (`9b4bf2b`) | 24,324 | 275,656 | 3,027,920 | 2,879,184 | 33 / 60 / 68 |
| Forest, kit (one pass, `bca2f19`) | 24,324 | 275,656 | 3,027,920 | 2,879,184 | 33 / 60 / 70 |

Regenerating forest seed 17 moves ten trees (four roadside) and no
rocks. The three stops change 25,840 / 10,758 / 9,318 RGB pixels against
`9b4bf2b`. The fir beside the mill at the first stop came from the western
crossroads. The tree pages change, not the amount of resident geometry.

More open bays add 1,680 pieces and 20,160 triangles to either town
versus `f68b33b`. Relative to `bf0241b`, each town still uploads 4,432
fewer triangles but **42,192 more bytes** of combined vertex and index
data. Each building still has its own geometry at every zoom.

#### Building visibility

Can the player still see the table through an open door and lift the
roof without losing anything? Run the captures above. For the two extra
ward views use `target`, `span`, `yaw`, `tilt` of `[-59,-51],42,13,35`
and `[60,48],42,-16,37`, again at `target_y:3`. The
[graphics tests](../src/render/tests/buildings.rs) use those five views.

```sh
cargo test --locked --lib building_visibility -- --ignored --test-threads=1
cargo test --locked --release --lib building_visibility -- --ignored --test-threads=1 --nocapture
cargo test --locked --release --lib benchmark_building -- --ignored --nocapture --test-threads=1
```

**Noon, roofs on, seed 17, tick zero.** Static triangles per pass and draws
at 960 × 600. Before = `01764e9`, including distant trees. Resident bytes
and triangles do not change. The last column is the extra camera + sun
work relative to splitting at every omission, with tree detail held fixed.

| Scene and span | Camera | Sun | Draws (camera + sun) | Triangles restored |
|---|---:|---:|---:|---:|
| Town street 36 | 45,644 → 33,750 | 127,752 → 112,858 | 13+12 → 14+17 = 31 | 840 + 2,622 |
| Town settlement 84 | 118,688 → 99,652 | 262,694 → 242,722 | 15+12 → 17+15 = 32 | 2,218 + 480 |
| Town regional 204 | 268,106 → 245,354 | 268,106 → 256,106 | 11+11 → 11+11 = 22 | 0 + 0 |
| Town ward 1 | 44,290 → 40,454 | 79,410 → 73,856 | 7+9 → 9+11 = 20 | 3,318 + 4,244 |
| Town ward 16 | 41,352 → 33,190 | 75,690 → 72,820 | 9+11 → 10+12 = 22 | 1,790 + 2,016 |
| Forest street 36 | 44,402 → 30,382 | 124,954 → 109,844 | 13+20 → 14+25 = 39 | 840 + 4,532 |
| Forest settlement 84 | 119,326 → 100,074 | 268,826 → 248,854 | 24+36 → 25+39 = 64 | 4,128 + 480 |
| Forest regional 204 | 264,552 → 241,800 | 275,588 → 263,588 | 33+37 → 33+37 = 70 | 0 + 0 |
| Forest ward 1 | 38,954 → 35,118 | 82,590 → 77,036 | 8+20 → 10+22 = 32 | 3,318 + 4,244 |
| Forest ward 16 | 35,252 → 27,090 | 63,330 → 60,460 | 7+10 → 8+11 = 19 | 1,790 + 2,016 |

At **1440 × 900** only the two regional rows differ. Both passes keep
the full tree lists. Town: 269,240 → 246,488 camera and 269,240 → 257,240
sun. Forest: 264,620 → 241,868 camera and 275,656 → 263,656 sun. Draws
and building savings match at both widths. At 960 px the coarse lists
save another 1,134 triangles per pass in town and 68 in forest.

Across one frame at each stop the draw cap keeps 244,498 of the original
283,374 triangle savings (86%) and reduces draws from 405 to 351
(main: 318). Both regional views keep the full saving. Street and
settlement still cost extra draws. **No consistent frame-time gain**:
the benefits are the regional reduction and a layout reusable by either
geometry design.

**What gets submitted.** [At upload](../src/render/mesh.rs), keep each
building shell contiguous and put fitted hearths, then furnishings,
at the end of the page index buffer. Keep shells and hearths in spatial
order: the sun needs every in-volume hearth. Sort furnishings once by
door side and distance to the jamb. Dropping the baked noon exposure key
changed no triangles or draws at the ten views above at 10:00, noon or
14:00. Never sort or upload on a time edit. Still test each group
independently against the current direction.
Furnishings include tables, legs, contents, rugs and trim. Floorboards,
foundations, doors, hardware and roof attachments stay with the shell.
No duplicate indices, new GPU buffers, per-frame uploads or changes to
CPU query geometry. A shared box-record index stream can keep this order
directly; instanced boxes can use the same contiguous groups in instance
units, keeping non-box pieces, moving quads and removable caps separate.

- [Clip](../src/render/visibility.rs) the full assembly box, padded by 2 cm,
  separately against the camera and sun. Before merging ranges, whole
  buildings and their adjacent rejected props alone account for 11,198 /
  12,836 (camera / sun) on the street and 15,278 / 9,052 at settlement in
  town; 13,324 / 14,962 and 17,404 / 9,052 in forest. This includes 28
  triangles of adjacent props in both settlement camera counts.
- A camera cutaway restores the whole room. Otherwise test each group
  against the single doorway. Both leaves share this opening. Treat the
  **entire opening as clear**, even at 0°. From the nearest point of the
  group to the jamb plane let the distance be `d`, from its lowest point
  to the header `h`, and from its widest lateral extent to the opposite
  post `w`. Reduce `d` and increase `h,w` by 2 cm. For a ray towards the
  eye with outward, up and lateral components `f,u,t`, draw if `d <= 0`
  or if `f > 0`, `d*u <= h*f` and `d*abs(t) <= w*f`. Missing any one of
  the latter three tests excludes every point behind the plane. Ignore
  the sill. No camera history, size threshold or dependence on leaf pose.
- [Window and slit panes](../src/geometry/house.rs) are solid blocks.
  [Shading](../src/render/settlement.wgsl) writes alpha one, with
  [depth writes](../src/render/mod.rs) in both passes. The rule depends on
  the fitted kit’s continuous opaque envelope. Keep legacy and incomplete
  assemblies in full; revisit before adding transparency or another opening.
  Streamed pages use the same path; current Highlands plots are legacy.
- The sun always sees the physical roof. Test furnishings along the sun
  ray. Keep the hearth: removing it changed **226 raw shadow texels**
  in each regional view (town and forest) even when no colour changed.
  At noon no building is clipped there and no table admits sun. A west-facing
  room can admit sun: its table must stay, but it need not add a draw.

**Bound per building page, per pass.** Trim invisible prefixes and
suffixes for free. Keep the largest internal gaps across shells and both
tails together. Require 1,024 triangles before a surviving shell or prop,
2,048 before a room. On the lifted page smaller room gaps may compete
for the same slots. Fill the other gaps by drawing extra geometry, never
by dropping a survivor. Subtract the lifted roof last.

Count only internal rejected **cell** gaps of at least 2,048 triangles
between nonempty runs before individual building tests. Call that count
`k`. Restoring detached rooms to their cells can only lengthen those
gaps, so the reference paid for at least `k + 1` draws on a nonempty
page. Keep at most `min(6, k + 2)` gaps: **at most seven draws, at most
two more than the reference**. A page with no surviving cells or fixed
geometry emits nothing. The one camera page with a lifted roof can split
once more (eight draws, at most three extra). No per-frame heap storage:
the linear walk keeps up to six gaps on the stack.

**Draw stress.** The tests count both passes per page at the origin, target
height 3 m, nine spans × nine tilts × 24 yaws. Counts below are total
draws: reference → unbounded → bounded.

| Span, tilt, yaw | Town | Forest |
|---|---:|---:|
| 160, 30°, 345° | 22 → 55 → 24 | 72 → 105 → 74 |
| 120, 32°, 180° | 35 → 64 → 34 | 82 → 111 → 81 |

New peaks: 36 in town (36 m, 30°, 45°), 82 in forest (120 m, 30°, 0°).
On one 48-house page, rotate through all four door sides and depths 4.5,
5.21, 5.23 and 6 m. At 24 m, 30°, 0° the unbounded page took 13 camera
and seven shadow draws instead of one each. At 180 m the new sun pass
retains six west-facing tables and skips 42 without an extra draw.
The graphics selection of the verification pass compares colour and depth
over three span/tilt pairs and four cardinal yaws at 10:00, noon and 14:00
(36 views). The ignored release test uses all 12 yaws at 30° intervals
(108 views). A separate test checks two streamed grids with a house over
the seam at noon. The steep streamed view saves 432 camera and 240 shadow
triangles.

A separate release fixture builds 25 flat 48 m streamed grids of eight
houses each, with no terrain or prop draws. At 420 m, yaw 0°, tilt 35°
and 65°, it takes 25 camera + 25 sun draws, unchanged from the reference;
the unbounded version took 75 + 50 and 25 + 50 respectively. Check the
21,000 shadow triangles saved too (25 × 7 hidden tables × 120). A whole
room tail fits inside the gap threshold; removing the sort still gave
50 draws but saved only 12,000 triangles.

**Moving light.** At 960 × 600 the camera rows stay fixed. For the ten
views the tests pin both passes at 10:00 and 14:00 against the same
page limits. At regional zoom each scene saves 2,160 shadow triangles
with one extra draw at 10:00, versus 12,000 with no extra draw at noon
and 14:00. This is not a uniform saving across the day.

For the room guard, the graphics selection of the verification pass checks
four elevation/azimuth pairs (30°/0°, 15°/0°, 8°/45°, 3°/180°) at three
stops in both scenes. It compares all 24 views. In **each** scene keep
drawing the stale guard until it changes both depth and colour. In a
separate east-facing house, an open door admits a 15° ray from the east.
Expect the room guard to keep the table for that sun and skip its 120
triangles for a west sun. At 36 and 84 m, lifting `mill-7` must change
colour but preserve raw shadow depth and meet the lifted page draw bound.
The ignored release test
sweeps five elevations (60°, 30°,
15°, 8°, 3°) and six azimuths (−57°, 0°, 45°, 90°, 115°, 180°) at the
same stops. Before the [receiver fit](#fit-the-daylight-shadow-map),
all 180 views matched the all-room reference on Metal.
Keeping the noon direction only in the doorway test changed depth in
82 views and colour in six. These are diagnostic directions, not extra
supported hours.

**Checks.** The reference keeps original index order, cell clipping and
roof cuts. Compare resolved RGBA and every bit of the 2048² Depth32Float
sun texture, not two neighbouring frames. Separate Metal builds of
`01764e9` and this renderer matched byte for byte at the five fixed stops
and both draw-stress views at 320, 960 and 1440 px in both scenes (42
pairs). The in-process reference also had zero changes over
2,260 pairs (five views × two widths × two scenes × roofs on or each of
112 cutaways). Count the draws per page in each cutaway too, allowing
the extra split only on the camera page containing the lifted roof.
The same image check passed on the saved `9b4bf2b` planting;
regenerating the forest instead would compare different trees. Another
3,436 pairs cover houses, bakery, mill and store, all four door directions
including near 10 km, paired leaves in 5° steps through 90° at fixed
views on axis and ±2°, ±5° and ±15° off axis, a full orbit in 15° steps,
tilt 30–80°, spans 4–512 m and 0.05° steps across both unmerged and final
submission changes. These samples do not cover every seed or adapter.
The tests check that removing furniture or the `home2-8` hearth changes a 30°
doorway view. They check a 10° opening at 15° off axis, a legacy single
leaf and an incomplete kit with the physical roof removed. Use the same
`--drive` [zoom trace](#compare-static-geometry-at-different-zoom-levels)
to inspect the result interactively or offscreen.

**Cost on Metal.** Release M5 Pro, three runs, reference → bounded.
The [range probe](../src/render/tests/buildings.rs) times two passes over
indexed pages, 20 warm-up pairs then 200 measured pairs of 100 walks.
The table gives the median of the three runs’ p50/p95 values. The frame
probe alternates first position, warms 30 pairs and measures 120 pairs
at 960 × 600, including submission and a wait for completion without
readback, UI or presentation. The last column gives each run’s change
in median frame time (positive means slower).

| Scene, span | Range selection (ns/frame) | Completed frame Δ (µs) |
|---|---:|---:|
| Town 36 | 910/1,044 → 3,035/3,630 | −5, +37, −26 |
| Town 84 | 921/1,340 → 4,152/6,780 | +4, +29, +8 |
| Town 204 | 883/1,257 → 4,611/7,175 | −19, +36, +17 |
| Forest 36 | 1,047/1,653 → 3,206/9,909 | +3, −18, +17 |
| Forest 84 | 1,057/1,126 → 4,283/7,106 | +4, −7, −7 |
| Forest 204 | 1,015/1,088 → 4,771/8,260 | −24, +11, −97 |

Range selection adds about 2–4 µs at the median. Frame timings were
noisy even with no other test running here: the forest regional reference
median ranged from 869 to 1,962 µs. No consistent frame-time gain.

### Compare local and shared mills

Open `--viewer scenes/town.jsonl`, choose **Frame sites**, then press
**P**. Click a building in the scene to inspect it. **Map settings → Town**
stages the same generator on any recipe; **Replace map** discards current
edits and traffic. **Reset layout** restores the file including its trial
and any [temporary road closure](#close-a-road-to-new-trips) in the replay.

The `town` landscape lays out four market streets and three cross streets.
Each of 16 wards gets a bakery, mill, store and 0–4 extra `homes`. The
first ward uses the village IDs. The others add `-2` through `-16` in row
order. Roads are pinned; footpaths are derived as usual. Trees (0–240)
and rocks (0–64) are town totals. Switching back to a smaller landscape
in the editor clamps the staged counts to its limits.

[The example](../scenes/town.jsonl) generates 112 buildings, 200 trees
and 36 rocks, then dispatches 512 people per ward. These are deliberately
oversubscribed origins, not a population density model. To compare the
same orders with everyone on a street going to its easternmost mill,
change only the destinations:

```sh
for target in local shared; do
  {
    jq -c --arg mode "$target" '
      if .op == "traffic" and $mode == "shared" then
        .flows |= (to_entries | map(.value + {to: ("mill-" + (((.key / 4 | floor) + 1) * 4 | tostring))}))
      else . end' scenes/town.jsonl
    echo '{"op":"step_census","ticks":3600}'
  } | target/release/strategy-engine | jq -c 'select(.result=="census") | [.arrived,.on_road,.work.finished,.work.units_done]'
done
```

| Destinations | Arrived at tick 3,600 | On road | Finished jobs | Units | Last finish tick |
| --- | ---: | ---: | ---: | ---: | ---: |
| 16 local mills | 1,041 | 443 | 828 | 4,534 | 22,620 |
| 4 shared mills | 263 | 547 | 208 | 1,145 | 84,049 |

The shared streets have **more walkers visible but less work done**.
This comparison changes both distance and contention. It doesn't isolate
one cause. Both runs eventually finish all 8,192 jobs and 40,960 units.

Double the local crews to test the 16,384-person limit. This counts
residents, not simultaneous walkers. Expect all jobs finished at tick
43,612 with 81,920 units.

```sh
{
  jq -c 'if .op == "traffic" then .flows[].count = 1024 else . end' scenes/town.jsonl
  for i in $(seq 1 13); do echo '{"op":"step_census","ticks":3600}'; done
} | target/release/strategy-engine | tail -1 | jq -c '[.tick,.status,.arrived,.work.units_done]'
```

For timing and regression tests:

```sh
cargo test --release --locked --test town
for n in 1 4; do
  STRATEGY_WORKERS=$n cargo test --release --locked --test town benchmark_town_work -- --ignored --nocapture
done
cargo test --release --locked --lib benchmark_town_frames -- --ignored --nocapture
target/release/strategy-engine --drive scenes/town.jsonl < tests/traces/town.jsonl |
  jq -c '[.recipe.landscape,(.world.sites|length),.traffic.tick,.editor_error]'
```

The first test exercises 100 seeds at maximum scenery density. The work
probe reports setup separately from 480 individual steps, checks a batched
replay at tick 3,600 and runs through completion. The frame probe measures
240 [GPU-synchronized frames](#measure-completed-viewer-frames) after
framing the town and warming up with the local orders. The viewer trace
stages a meadow, replaces it, builds a town again and restores the original
shift before starting playback.

### Walk under a roadside tree

Open [the forest town](../scenes/forest.jsonl) and choose **Frame sites**.
Find the northern market street. Can you trace it past the mill without
lifting the roofs? Try the same seed with **Forest** off and **Roadside**
at zero in **Map settings**, then **Replace map**.

`roadside` takes the first 0–64 of the town's `trees` slots, never more
than the total. `forest: true` groups the rest along the north edge. In
the Highlands, `forest` raises the crowns but keeps the usual scatter;
`roadside` is town only. Both settings default to off. Save the plan to
keep each tree's size, species, `high_crown` flag and local seed. Roadside
planting leaves a 7 m wide strip clear of trunks along each approach,
including the door. If the market street fills up, try the cross streets.

The [viewer trace](../tests/traces/forest.jsonl) picks `tree95`, varies
it and restores the original. Expect one page per edit, no rerouting.
The same ten trees move on regeneration (no rocks); `tree95` stays at
[−8, −72.25]. The scene under the UI returns pixel for pixel to its
starting image. Isolate planting (`9b4bf2b` → `bca2f19`): on Metal, each
of the three composited captures changes 4,877 pixels on regeneration
but matches exactly on a saved map. **Frame sites** also blends crowns
with distant detail, even on a saved map.

The remaining controls require the recipe. Turn off Forest, drag Roadside
to zero, replace the map and reset it. Watch the raised tree count go from
240 to zero and back. Both resets restore `tree2` at [37.5, −19.75].
On the street below `tree1`, check for rain cover, sweep along the verge,
then turn into the trunk. Expect foliage, a clear sweep and a trunk hit.

```sh
bin=target/release/strategy-engine
"$bin" --drive scenes/forest.jsonl < tests/traces/forest.jsonl |
  jq -c '[.selected,.world.sites.tree95.asset_seed,.stats.last_upload,([.world.sites[] | select(.high_crown)] | length),.editor_error]'
for planted in false true; do
  {
    jq -c --argjson on "$planted" 'if $on then . else del(.recipe.forest,.recipe.roadside) end' scenes/forest.jsonl
    echo '{"op":"capture","camera":{"target":[0,-41],"span":174,"yaw":0,"tilt":63,"size":[1440,900]}}'
    echo '{"op":"capture","camera":{"target":[0,-51],"span":44,"yaw":0}}'
    echo '{"op":"capture","camera":{"target":[0,-46],"span":24,"yaw":0}}'
    echo '{"op":"capture","camera":{"target":[0,-73],"span":24}}'
    echo '{"op":"capture","camera":{"target":[-12,-51],"target_y":2.4,"yaw":25,"tilt":32,"span":28,"size":[1440,900]}}'
  } | "$bin" | jq 'select(.result=="capture") | .stats'
done
{
  cat scenes/forest.jsonl
  echo '{"op":"shelter","at":[37.3,1,-49.65],"drift":[0,0]}'
  echo '{"op":"sweep","from":[36,1.72,-49.65],"to":[38,1.72,-49.65],"size":[0.8,3,0.8]}'
  echo '{"op":"sweep","from":[37,1.72,-50.25],"to":[37,1.72,-48.75],"size":[0.8,3,0.8]}'
} | "$bin" | tail -3
cargo test --locked --lib forest -- --nocapture
cargo test --release --locked --lib forest_sweep -- --ignored
cargo test --locked --test regions high_crowns
cargo test --locked --lib vary_one_tree -- --ignored --test-threads=1 --nocapture
```

To isolate saved planting, use release builds of `9b4bf2b` (`old`) and
`bca2f19` (`one_pass`), both before distant detail.
On the same graphics host, expect identical replies including all three PNGs:

```sh
"$old" < scenes/forest.jsonl | jq '.plan' > target/forest-map.json
head -8 tests/traces/forest.jsonl | "$old" --drive target/forest-map.json > target/forest-before.jsonl
head -8 tests/traces/forest.jsonl | "$one_pass" --drive target/forest-map.json | cmp target/forest-before.jsonl -
```

The tests probe all 112 doors and forecast walks from the bakery with a
0.6 × 1.8 m walker for seeds 0–199. The ignored sweep adds 200–1,999.
The wider 0.8 × 3 m box follows every pinned road segment, down the
centre and 0.6 m to either side. Repeat at 64 roadside trees and 64 rocks
on seed 17. Another test varies all 240 trees through 20 seeds each as
both oak and fir. The paths should stay put.

With 240 trees and 36 rocks, count trunks in the same 72 × 26 m patch
(x −36 to 36, z −86 to −60). Seed 17 goes from 11 to 173 trees, or
59 to 924 per hectare. This compares two planting patterns, not the
maximum possible density. The 150-tree regression floor is unchanged.

#### One-pass forest planting

The [forest recipe](../scenes/forest.jsonl) reserves 48 roadside slots.
On seed 17, removing the second placement saves 43,344 plot-pair
checks directly (112 buildings × 387 neighbours). Different scatter
rejections save a further 4,156. Each prop is assembled only after
placement succeeds.

| Work | Seed 17, `9b4bf2b` → one pass | Seeds 0–99, `9b4bf2b` → one pass |
|---|---:|---:|
| Building assemblies | 224 → 112 | 22,400 → 11,200 |
| Prop attempts | 1,295 → 1,220 | 138,085 → 135,149 |
| Plot-pair checks | 255,648 → 208,148 | 26,573,947 → 22,116,768 |
| Median generation time | 2.052 → 1.589 ms | 218.9 → 176.8 ms |

Provisional release timings on a busy Mac, with no other benchmark
running here. Time just `Session::execute(Command::Generate)` in a fresh
session with one worker, without JSON, rendering or test counters.
Alternate build order per seed, discard two warm-ups, then take 120
samples of seed 17 (p95 2.227 → 1.695 ms) and seven whole sweeps.

Across those 100 seeds, 706 of 24,000 trees moved (620 roadside) and
25 of 3,600 rocks moved. With only Forest, 239 trees and two rocks
moved; with only Roadside, 1,061 trees and 198 rocks moved. None were
lost. The buildings, entrances, roads and paths matched throughout.
For each setting, `generate` and `inspect` replayed byte for byte with
one and four workers. With both off the results also matched `9b4bf2b`.

#### Forest camera stops

The 388 sites, ground and ribbons use 3,027,920 vertex bytes with both
settings on and 3,027,536 with both off. Each uses 2,879,184 index bytes
for 275,656 full-detail static triangles in release on Metal. Smaller spatial
[upload pages](#measure-the-static-mesh) still cost draws. Compare the
same five stops above, with the same tree count throughout:

| Target and span | Draws, both off: one pass → visibility | Forest draws, `9b4bf2b` → one pass → visibility | Changed forest pixels from planting |
|---|---:|---:|---:|
| Overview [0, −41], 174 m | 21 → 24 | 70 → 71 → 74 | 11,254 |
| Market [0, −51], 44 m | 20 → 26 | 48 → 48 → 54 | 16,169 |
| Approach [0, −46], 24 m | 19 → 25 | 35 → 34 → 39 | 24,874 |
| Stand [0, −73], 24 m | 13 → 18 | 46 → 47 → 52 | 29,534 |
| Street [−12, −51], 28 m | 20 → 28 | 47 → 47 → 53 | 61,825 |

Look east of the north–south road in the approach and street views.
The oak (`tree20`) moved from [1.6484375, −39] to the southern market
at [28, 47]. Its shadow goes with it. The road and entrances stay put.

### Compare tree detail

Can you still tell a rounded oak from a tiered fir, follow the road
between the trunks and see where the shadow falls as you zoom out?

```sh
cargo test --locked --lib tree_shader_uses
cargo test --locked --lib projected_crown_size
cargo test --locked --lib render::tests::vegetation -- --ignored --test-threads=1
cargo test --release --locked --lib tree_transition_frames -- --ignored --nocapture
cargo test --release --locked --lib benchmark_tree_reuse -- --ignored --nocapture --test-threads=1
```

**Two species, two levels each.** An oak has five rounded clusters
and four limbs; a fir has four conical skirts. These different face
layouts each have two index lists. A 208-byte instance retains the
actual dimensions, raised crown, limb slope, layer centres, tints, rotations
and seven radial rolls per layer. No seed buckets. CPU probes expand
the full blocks and indexed faces from those same controls, in the
original order. Draws use 16-byte corner records plus the instance
stream. Both passes use tree vertex entries instead of interpreting
the first instance as a door boundary. Lighting and finishes are shared.

Rust supplies the face and direction indices and specializes the WGSL
shape constants at pipeline creation. Keep the CPU's f32 operation order,
including the rounded shoulder weight and its complement. Moving the
addition of the base to the end would change pick geometry. The shader
uses `rounded()` before subtracting the shared camera origin. This
signed-zero barrier passed exact readback on Metal and Mesa lavapipe
but is **not guaranteed**. WGSL has no precise qualifier,
Naga emits no NoContraction and Metal fast math may erase the barrier.
If a driver folds it away, expect up to about 1.4 mm of corner drift
at 9,900 m; `tree_vertices_match_full_precision_picks` and
`shared_tree_budget` catch the resulting drift and shifted pixels.

Static page bytes below count instances as vertices; they have no
per-instance indices. Add **once per renderer** 4,496 vertex bytes,
2,724 index bytes (both levels, 16-bit) and 5,600 bytes for 100 sets of
seven directions, already included in `estimated_renderer_bytes`. These
stay until renderer drop. Pages leave with the region or are replaced
on edits. The region worker prepares instance streams; moving the camera
generates no shapes.
For the 147 oaks and 93 firs alone, 958,176 bytes of separate copies
become 49,920 + 12,820 = **62,740 bytes** (63,232 before distant detail).
Vary and reset `tree95`: each edit sends one [bounded page](#measure-the-static-mesh),
**1,664 bytes instead of 53,664**. No terrain, ribbon or route changes.

**Choosing a level.** Project the crown envelope in **physical pixels**:
the plot's shorter side in metres × target width in pixels / camera span
in metres. The widest fir skirt radius is half that plot width; the oak
beam radius is 0.035 times it. Both are in the instance. Orthographic
pan, yaw, tilt, the sun projection and previous frames play no part.

- From 20 to 16.125 pixels, blend each crown with smoothstep. On the
  oak's four side clusters move each shoulder and its rim point to the
  same mid-height, keeping the wider rim's X/Z. Preserve the rounded top:
  merge pairs 0/1, 2/3 and 4/5 on both top rings. Fir skirts retain
  7, 5, 5 and 4 spokes from bottom to tip. Pair 0/1 and 3/4 on the
  middle skirts; use the oak top pairs on the tip. Keep all undersides.
- At **≤16 pixels for the largest tree on a species page**, both passes
  switch index lists. The 0.125 pixel margin covers CPU/GPU rounding.
  No hysteresis: even repeated crossings only change whether we submit
  zero-area triangles. A small tree beside a large one reaches exactly
  the same shape as it would alone. Oak: **200 → 132 triangles**.
  Fir: **68 → 54**.
- As before, shrink oak limbs from one pixel to zero at 0.3 pixels,
  using 2√2 × beam radius × target width / span. Drop another 48
  triangles only when every limb on the page has disappeared. At
  960 × 600 the smallest generated oak (2.25 m) would need a 712.8 m
  span, beyond the 512 m limit. At 160 × 100 and 320 m, the 240 trees
  submit 17,370 triangles per pass, down from 28,668 with only limb
  removal. Picking, collision, rain and clearance keep full detail.

**When pages switch.** The viewer scales the scene viewport by
`pixels_per_point`. A 916-point viewport at 2× renders 1,832 pixels
across, not 916. The [benchmark](../src/render/tests/vegetation.rs)
brackets each page switch at ±0.01 m. Each distinct switch span is
listed in metres, including pages that may be outside the camera.

| Scene | 960 px | 1,440 px | 1,832 px |
|---|---|---|---|
| Forest | 195, 210, 225, 240, 255 | 292.5, 315, 337.5, 360, 382.5 | 372.125, 400.75, 429.375, 458, 486.625 |
| Highlands | 165, 225 | 247.5, 337.5 | 314.875, 429.375 |
| Town | 165, 225 | 247.5, 337.5 | 314.875, 429.375 |

At 1,832 px all forest pages switch before the 512 m limit, but the
4.25 m crowns start blending at 389.3 m and only switch at 486.625 m.
At 320 m that viewport still uses **all long lists**. At 960 × 600,
centre [0, −41], tilt 63°, each short list saves 68 triangles per oak
and 14 per fir. These are cumulative savings against forced long lists
with the same planting and projection:

| Forest span m | Pages switching or entering view | Saved camera/shadow | Draws |
|---|---|---:|---:|
| 174 | None | 0/0 | 71 |
| 195 | `tree48` (shadow only) | 0/68 | 71 |
| 210 | `tree13` | 68/136 | 73 |
| 225 | `tree10`, `tree37`, `tree44` | 272/340 | 71 |
| 240 | Eight oaks and eight firs; `tree8` and `tree48` outside camera | 860/996 | 72 |
| 254.9 | Both oaks now in view; no new switch | 996/996 | 73 |
| 255 | Remaining 134 oaks and 85 firs | 11,298/11,298 | 73 |

With [one-pass planting](#one-pass-forest-planting), `tree166` and
`tree211` enter the western cell and `tree235` leaves. That pushes
`tree10` onto the second, 3.75 m page. In the northeast, `tree203`
leaves and `tree144` moves up to the third oak page. Its 4.25 m crown
delays all twelve oaks from 240 to 255 m. The two remaining 4 m pages
gain `tree20` (oak) and `tree2` (fir). The last switch now saves
**10,302 of 11,298 triangles per pass**.

**Cost before switching.** A morphing tree on a long list still submits
all its indices. Per distinct foliage vertex address, counting shader
calls rather than hardware invocations, an oak goes from 80 to 92
`crown_point` calls (+15%): the 12 paired points on the top ring and
shoulder need a second lookup. Folding the side clusters reuses the
same radial roll but computes a shoulder for 28 more rim vertices.
A fir goes from 57 to 85 calls (+49%): 8 + 8 + 12 paired points across
the upper skirts, counting both paints. Unchanged large neighbours
do not pay these extra lookups.

**Checks.** The [page test](../src/render/tests/vegetation/coverage.rs)
compares pixels alone and with a 4.25 m neighbour. The
[streamed test](../src/render/tests/vegetation/streamed.rs) substitutes
region-worker tree buffers in the Range, with and without raised crowns,
while holding terrain, camera and light fixed. Compare colour and shadow
depth during the blend and at distance, and regroup each species across
the switch. The public stream camera stays at 24 m.
The [forest switch test](../src/render/tests/vegetation/distant.rs)
holds projected shapes fixed and forces long lists. At twelve spans
including 254.9, 255 and 255.1 m, short lists give identical colour and
shadow depth. Also check edits and an offscreen caster against separate
CPU expansions at both levels. Shrink the reference beams about their
inner faces even before a page drops them. At Forest 320 the 27 oaks
on 3.25 m plots have 0.9652 px beams and retain 99.28% of their length.
`tree_vertices_match_full_precision_picks` checks exact retraction geometry;
`shared_tree_budget` checks raster error, which can miss a small displacement.

**Fixed stops with the [town kit](#separate-building-copies).**
Separate release builds of `bca2f19` → `01764e9` (distant detail), both with
one-pass planting and before [building visibility](#building-visibility).
C/S = camera/shadow; one number means equal in both passes. No arrow
means unchanged.
Count distinct tree vertex indices per submitted instance, not GPU
invocations. The benchmark measures baseline vertices by forcing the
full lists on the same pages outside timing (`uncut`); triangle counts
match the baseline binary. Scene triangles include all static geometry;
draws cover both passes together.

| Scene, span m | Tree vertices C/S | Scene triangles C/S | Tree triangles saved per pass | Draws | p50/p95 ms |
|---|---:|---:|---:|---:|---:|
| Forest 24 | 15,002/30,913 | 28,800/71,902 | 0 | 45 | .913/1.004 → .871/1.118 |
| Forest 174 | 35,447/36,933 | 218,064/275,656 | 0 | 71 | .974/1.129 → .942/1.049 |
| Forest 320 | 36,933 → 30,633 | 275,656 → 264,358 | 11,298 | 74 | 1.043/1.167 → 1.057/2.091 |
| Highlands 26 | 4,701/18,794 | 10,370/29,467 | 0 | 16 | .839/.964 → 1.044/1.298 |
| Highlands 106 | 23,161 | 34,930/34,958 | 0 | 18 | .973/1.075 → .887/.967 |
| Highlands 212 | 23,161 → 22,923 | 34,958 → 34,720 | 238 | 18 | .827/.944 → .790/.995 |
| Town 25 | 3,696/11,116 | 30,832/108,212 | 0 | 23 | .880/1.046 → .684/.796 |
| Town 84 | 11,921/29,518 | 120,068/262,694 | 0 | 28 | 1.101/1.227 → .953/1.143 |
| Town 186 | 30,361 → 29,227 | 269,240 → 268,106 | 1,134 | 22 | 1.127/1.248 → .775/.922 |

| Scene | Static vertex bytes | Static index bytes |
|---|---:|---:|
| Forest | 3,027,920 | 2,879,184 |
| Highlands | 144,576 | 154,200 |
| Town | 3,019,328 | 2,879,184 |

No change to static page bytes, four bind-group sets or 144 dynamic
bytes per frame. No walkers or static reuploads. Add the fixed template
cost once per renderer (13,312 → 12,820 bytes). At 320 m, the forest's
240 trees alone go from 35,724 to 24,426 triangles **per pass**.

**Provisional timings**, Metal, M5 Pro, 960 × 600. Four runs per build,
alternating which ran first, one benchmark at a time, one thread. Report
the median of the four p50s and p95s. Each build alternates its shared
renderer with the old copy layout, 30 warmup and 120 measured pairs per
stop. Time submission through GPU completion, without simulation, UI,
readback or presentation. Only shared times shown. Other worktrees were
active on the Mac. Even the unchanged copy control at Forest 320 ranged
from 0.489 to 1.447 ms p50; these runs cannot establish a frame-time win
or regression.

**Visual check.** Use the [forest](../scenes/forest.jsonl) with roofs
on. Start near [0, −73], yaw 0°, tilt 40°, span 24 m. Then centre
[0, −41], tilt 63° and zoom slowly from 150 to 320 m. Compare against
`bca2f19` at the **same** span. At 960 × 600 on Metal, 24 m matches
exactly. At 174 m some small trees already blend even though no page
has switched. At 320 m, 17,549 pixels differ (mean absolute RGB change
0.356/255). Oak highlights and fir edges look more angular enlarged.
Judge species, moving highlights, shadows and the road at output size;
the index switch test cannot establish whether the earlier blend looks
natural. Dropping an interior fir skirt failed the pick check at 30°
tilt, as did folding and merging all oak rings together at 50°. Folding
even the oak's top made its silhouette look flatter, so keep both top rings.

```sh
{
  cat scenes/forest.jsonl
  jq -nc '24,174,195,210,225,240,254.9,255,255.1,320 | . as $span |
    {op:"capture",camera:({span:$span,yaw:0} +
      (if $span==24 then {target:[0,-73],tilt:40}
       else {target:[0,-41],tilt:63} end))}'
} | target/release/strategy-engine | jq -c 'select(.png_base64)'
```

The transition test writes `evidence/tree-reuse/` under
`CARGO_TARGET_DIR` (default `target`). Compare frames 00–16 for
`full` (copies), `shared` (original tree templates) and `adaptive`
(current renderer). In `{960,1440}-{zoom,pan}-{start,end,skirt}`
look at the 1 m oak just east of the forest and the shadows under the
stand. The added oak is on its own ordinary page so both endpoints fit
within the 512 m span limit, even at 1440 × 900. Check the centre pick
lands on it. Target [42, −76], height 0.75 m, yaw 0°, tilt 30°. Zoom
±1 m in 0.125 m steps; pan x ±0.5 m at each threshold. The `skirt`
views retain the former 28 pixel cutoff as a regression check.

Largest adjacent-frame mean absolute RGB change (0–255), copies → adaptive,
at [0, −41], tilt 63°, for the widest crowns:

| Physical width | 20 px, start | 18 px, morph | 16.125 px, merged | 16 px, index switch |
|---|---:|---:|---:|---:|
| 960 | 2.000806 → 2.000310 | 1.793214 → 1.795904 | 1.568602 → 1.569366 | 1.536403 → 1.536384 |
| 1,440 | 1.863034 → 1.863889 | 1.686133 → 1.686538 | 1.429792 → 1.430317 | 1.409961 → 1.409428 |

The test also keeps the original forest stops at 112 and 168 m and
the single-tree zoom and pan checks above. Across all 23 sequences,
both shared paths stay within 5% of the largest adjacent step for copies.

**Check precision and coverage.** For a 4 m oak, seed 0, centre and target
[x, −x], height 4 m, yaw 15°, tilt 30°, 960 × 600, compare to `bca2f19`.
The four close-ups below match exactly on Metal. Against an independent
copy layout, the worst case at x = −9,900 m uses 20 channel levels
of absolute error across the entire image. Keep the Metal limit at 24.
Lavapipe used 36 at 1,500 m. On other backends allow at most the
equivalent of one full-contrast 4× MSAA sample (192 RGB levels across
the frame, down from 345). For the copy comparison and rotated readback
only, target 2 m at x = 0 to see more of the trunk. All 2,400 world
corners must match bit for bit. On Metal, `project` and `tree_project`
differed by up to 1.34 × 10⁻⁷ in clip Y (0.000041 pixels) and 5.96 × 10⁻⁸
in Z. Require exact X and W and bound Y and Z separately.

```sh
jq -nc '([0,6],[1500,6],[9900,4],[-9900,4]) as [$x,$span] | [$x,-$x] as $at |
  {op:"site",id:"tree",center:$at,size:[4,4],prop:"oak",asset_seed:0},
  {op:"capture",camera:{target:$at,target_y:4,span:$span,yaw:15,tilt:30}}' |
  target/release/strategy-engine | jq -r 'select(.png_base64) | .png_base64'
```

The [coverage test](../src/render/tests/vegetation/coverage.rs) draws
only the tree pages over black through both production passes. For each
pixel, a centre pick and a covered sample must agree within one pixel
on each axis. A fine tip missed by all adjacent centres must hit at
an MSAA sample in the pixel. The 885 views cover both species, low and high crowns,
slope allowances, tilts 30°, 50°, 80°, near and transition views out to
±9,900 m. Eight more views place a 2.25 m oak or fir on the
[chalk span](../scenes/spans.jsonl) or a 16-step terrace. In both camera
and shadow passes, expect 200/68 triangles (oak/fir) at 120 m (18 px,
mid-blend) and 132/54 at 180 m (12 px, short lists). Check foliage at
the picked pixel with the actual raised ground drawn too.

The [vertex test](../src/render/tests/vegetation/vertices.rs)
checks all 25,728 indexed corners of 64 trees, including hidden faces,
against the full pick mesh and 17,856 coarse corners against a separate
expansion of the physical rings, without tolerance. Check crown and
caster bounds, paint bytes, full 32-bit finish flags, origin subtraction
and both entry points with distinct matrices.
Include all four quadrants, elevations 0–16 m and crown rises 0–3 m.
Repeat a 1 m oak with partly and fully retracted limbs. Allow 2 µm
only for the 144 partly retracted beam corners; collapsed limbs are exact.
At 16.5, 18 and 19.5 pixels, compare 38,592 more corners with a separate
CPU smoothstep and double-precision interpolation. Test both 4 m ordinary
trees (seed 0) and 3.25 m raised crowns (seed 17) with different origins.
Only foliage coordinates the CPU morph moves may differ by one f32 step
or 2 µm, whichever is larger. Each fixed axis stays bit-exact. Near
10 km a step is about 0.98 mm. Neither this nor the coverage sweep
guarantees every sample: in an extra 15.51 px view at [−9900, 9900],
a fir tip covered a sample that picking missed even with full geometry.

## Author a map

Open [courtyard.json](../scenes/courtyard.json) with
`target/debug/strategy-engine --viewer scenes/courtyard.json`. A map has a
required `sites` object keyed by ID, optional `roads` mapping IDs to point
lists or [single-level roads](#put-two-roads-through-the-same-vertex),
an optional `auto_roads` boolean (default false) and optional
[time of day](#set-resident-time) in `environment`. Each site holds
the fields of a `site` command without `op` or `id`. For sites with doors:

- `wall_height` is 2.6–6 m (default 3). `roof_rise` is 0.5–4 m above
  the walls. Omit it to fit the roof to the depth; using its slider sets
  an explicit rise. The footprint sliders cover 1–20 m.
- Optional [`construction`](#reroll-one-street) fits shared bays, paired
  doors and named finishes. It requires at least 4 m on each side and
  both heights except for an [open hall](#load-an-open-hall), which has
  no roof rise. Omit the kit for the original single door and variations.
- `door_angle` is the authored hinge position from 0° (closed, default)
  to 90° (fully open). Single doors swing outwards and paired kit doors
  swing inwards. It is part of the plan, not a play save.
- `landmark` selects `sails`, `twin_stacks` or `lantern` for a building
  at least 4 m on both sides. Omit for a plain roof. Marked gable ridges
  run parallel to the entrance wall, and automatic rise uses the perpendicular
  depth. The sails are static. Kits are part of the roof for picking,
  collision, rain, shadows and cutaways. Names do not select a kit.
- `disconnected: true` excludes this entrance from roads and paths.
  The building still blocks routes. An enabled entrance without a reachable
  road also has a null path, but no opt-out flag.

Without a door, set `prop` to `oak`, `fir` or `boulder`; omit it for a
basin. Trees scale to the smaller dimension. By default the parcel
reserves the crown as well as the trunk. Set `high_crown: true` on an
oak or fir to lift the limbs and foliage above traffic. Only the trunk
reserves ground clearance. Crowns may overlap one another but must
stay outside the top-down bounds of the whole building, including the
roof, open door and attachments. Standard kit plots also keep the full
75 cm setback clear of crowns for a future set of sails. On [close-eaved
plots](#walk-the-kit-town) only the actual assembly must clear crowns;
check each change against the trees. Reserve half the tree width in each
direction for every crown variation, regardless of species or seed.
The plan preview shows the solid trunk through the translucent crown.

On slopes, keep limbs and foliage at least 3.4 m above the highest
ground vertex under that square plus a 1 m margin for a passing body.
Generation skips sites where that ground rises more than 3 m above the
root. Rerolling relief keeps the tree in place and lengthens the trunk
as needed, even beyond that limit.

`asset_seed` sets local shape and colouring
on props, and finish on original buildings. The `vary` command generates new
wall and roof heights and rerolls kit bays, roof form and finishes, retaining
the archetype, landmark, hinge and entrance.

The viewer's **Copy map JSON** and Rust's serialized `session.world` contain
the authored layout only. Reload either as a plan, not an `inspect` reply.
For agents, send the plan in one line and then use ordinary edits:

```sh
{
  jq -c '{op:"map",plan:.}' scenes/courtyard.json
  echo '{"op":"inspect"}'
  echo '{"op":"site","id":"fountain","center":[0,-6],"size":[4,4]}'
  echo '{"op":"inspect"}'
} | target/debug/strategy-engine |
  jq 'select(.result == "snapshot") | {roads, generated_roads, paths}'
```

Expect one curved connector, then one straight segment. Both times
`roads` is empty: no authored road was changed. When `auto_roads` is on,
the solver starts at pinned roads and stair landings, or the first usable
entrance in ID order if neither exists.
It repeatedly joins the nearest reachable approach to that network.
The 2 m wide connectors round corners only when the samples keep clearance.
Door paths then target the combined network. A lone site without a road
or landing has no connection. This is a greedy solver for small layouts, not
a guarantee of optimal routes or a way to join separate pinned networks.
Tight spaces can leave an approach without enough room for a road.

### Walk a hill road

The [hill road](../scenes/hill-road.jsonl) goes from one flat doorstep
to another across a ridge. The plan saves only the two endpoints and
`native_width` (0.1–2 m). This opts one straight ground road into
following the resident relief. The usual 1 m site and span setbacks
still apply. Ordinary roads, paths and automatic connectors still need
level ground outside the bands.

```sh
target/release/strategy-engine < scenes/hill-road.jsonl |
  jq -c 'select(.position) | [.result,.tick,.level,.position,.status]'
```

The six ground waypoints in `route` have no extra junctions on the hill.
The graph compares horizontal lengths. The forecast and walker cover
50.169247 m in 3D at 2 m/s, reaching the east house on tick **1506**.
On ticks 375, 750 and 1125 the centre heights are about 1.4252, 1.8679
and 1.4949 m. To see the walker on the slope, replay the first six
lines and append:

```jsonl
{"op":"capture","camera":{"target":[28,10.25],"span":64,"yaw":0,"tilt":32,"size":[1080,540]}}
{"op":"native_road","id":"climb","native_width":2,"points":[[7,10.25],[50,10.25]]}
{"op":"step","ticks":1}
```

Expect a width refusal naming `climb`, then tick 751 on the original
1.3 m road. The batch exits nonzero. A wet footprint fails first. For
each facet touched by the swept square body, half the width times
`|dh/dx| + |dh/dz|` must stay below the walking clearance (about
0.22 m). No ground is cut or raised.

**Which trips follow the hill?** A door-to-door trip, including a traffic
lane, follows the native road only on ground legs whose two graph endpoints
lie on the stroke. Check those endpoints before merging nearby junctions
in the route reply. A spur meeting the trip at just one point does not
count. Custom `points`, `on` and `via` walks still follow ground relief
without a road.

Replay `cargo test --locked --test relief native_road_survives_chained`.
Two joins 8 nm apart leave the eastbound waypoint 16 nm off the hill
road. The carrier still climbs: at tick 500 its centre is 1.6247 m high
eastbound and 1.6084 m westbound. Either direction takes 1,588 ticks.

A relief profile fits **4,096 points**, including facet cuts and both
indoor endpoints on a door-to-door trip. A flat trip without spans,
stairs or a native leg needs no such profile. Replay
`cargo test --locked --test relief unrelated_native_road`: 4,095 graph
waypoints plus two indoor points arrive at tick **4,045**, unchanged
after adding a remote hill road or a spur.

**How far can one stroke reach?** Replay the
[diagonal hill road](../scenes/diagonal-hill-road.jsonl):

```sh
target/release/strategy-engine < scenes/diagonal-hill-road.jsonl |
  jq -c 'select(.position) | [.result,.tick,.position,.status,.distance]'
cargo test --locked --test relief native_road_window
```

The 1.2 m road runs from [−50, −50] to [50, 50]. The walk climbs the
west and east ridges (centre heights 2.0658 m at tick 1,000 and 1.8777 m
at tick 3,462). Expect 148.719677 m door to door, still moving at tick
4,461 and arrived at **4,462**. Widening to 1.3 m fails the slope test.

Only **504 cells** need testing, not all 10,404 in the 102 × 102 box.
In each one-metre row, count the columns reached by the swept square,
including its corners, even where the rounded paint misses. The count is
conservative: when a grid-aligned edge lies within 10 nm of a grid line,
the padding can include a whole extra row or column. It never extends
beyond the old box: `floor(min − width/2)` to `ceil(max + width/2)` on each axis.
The total must fit **2,048 cells** (4,096 terrain facets) before clipping.
Actual paint still has a separate **4,096 triangle** limit.
Older builds refuse a `map` plan containing a stroke that fits only under
the swept rule, consistent with the exact-build policy for saves.

On flat ground at 45°, a 1.3 m road from [100.65, 100.65] now reaches
[144.351, 144.351] despite the 46 × 46 box. Along X from 100.65 the
paint limit still allows 679 m at Z = 100 or 508 m at Z = 100.5, but
not another whole metre. A 3 × 683 strip fails the cell check first.

### Walk onto a dry landing

How much ground has to be raised to reach a level lip? On the [dry
approach](../scenes/dry-landing.jsonl), seed 73 starts the centre rail
at 1.361894 m. The road climbs to elevation 2.35 m. That is not
2.35 m of fill: the largest increase is 1.781714 m at `[97,-86]`.

```sh
cargo build --locked
target/debug/strategy-engine < scenes/dry-landing.jsonl |
  jq -c '[.result,.elevation,.tick,.distance,.status]'
cargo test --locked --test relief landing::
```

The 2 m wide walker and forecast cover 8.053192 m and arrive at tick
**242**. The first four lines leave the walker at the toe end of the road.
To see the masonry, frame the terrain, zoom into the northeast quarter
and orbit before starting the walk:

```sh
scene=$(mktemp -d)
head -4 scenes/dry-landing.jsonl > "$scene/start.jsonl"
target/debug/strategy-engine --drive "$scene/start.jsonl" <<'EOF' | jq -r 'select(.png_base64) | .png_base64' | base64 -d > "$scene/landing.png"
{"op":"click","label":"Frame terrain"}
{"op":"advance","frames":100}
{"op":"scroll","at":[926,219],"delta":865}
{"op":"advance","frames":100}
{"op":"key","key":"E","hold":38}
{"op":"advance","frames":60}
{"op":"key","key":"P"}
{"op":"advance","frames":118}
{"op":"capture"}
EOF
```

`fills` is an optional saved plan field, provisional pending owner
confirmation. For example, `[{"toe":[95,-96],"end":[97,-86],"top":2.35}]`
runs from the west corner of the toe to the east corner of the opposite
end on the metre grid. Each X rail tapers north or south from native
ground to the level last 2 m. Check every metre vertex, not just the
corners: a bump inside the rectangle can require a cut.

The upper surface owns its closed edges. A walker may enter over the
toe and use the full width on top. Crossing a retained side is refused
even where its wall is zero metres high. `surface` and dry `water` use
the raised ground. `pick`, `sweep` and `shelter` see the rendered faces,
including the walls. A pick normally matches the `f32` mesh. Aim a
pixel exactly at `top` on either side of the level lip or its far end
and the pick keeps that exact point, unless something closer hides it.
In the viewer, the `f32` camera can aim exactly at the rim only with
exactly representable values; the editor drag preview and navigation
zoom anchor use the same rule.
After the first line of the scene, compare these two requests:

```jsonl
{"op":"surface","at":[95,-88]}
{"op":"pick","camera":{"target":[95,-88],"target_y":2.35,"yaw":37,"tilt":30,"span":12,"size":[100,100]},"pixel":[50,50]}
```

Both report `relief` at 2.35 m, with `ground` exactly `[95,-88]` in
the pick. Moving the aim one float outside the lip still picks the
hillside. The landing provides no deck seat, crossing link or water
clearance. Use a resident map: baked and streamed scenarios with fills
are refused. A rejected map or relief edit keeps the original walk.
If two fills fail for different reasons, the refusal reports the first
failing fill in authored order.

| Request | Refusal (example IDs `stone` and `rise`) |
| --- | --- |
| Missing relief or hydrology present | `retained fill requires dry relief` |
| More than 16 fills | `at most 16 retained fills per resident map` |
| Invalid rectangle, band or nonfinite top | `fill needs a 2..16 m eastward width and 3..64 m length in one relief band` |
| Change relief so an existing fill no longer fits | `relief change leaves a retained fill outside its band` |
| Touch another fill or a span base | `retained fill intersects a structure` |
| Cut any native vertex | `retained fill would cut native ground` |
| Raise any vertex by more than 2 m | `retained fill exceeds 2 m above native ground` |
| Map covers a plot or its setback | `site stone: retained fill would displace a plot` |
| Place a site on a fill | `retained fill would displace a plot` |
| Walk through a side | `walking footprint crosses a retained side` |
| Paint a native road through a side | `road rise: native road crosses a retained side` |
| Reuse the native scenario bake | `invalid scenario bake: bake incompatible with authored plan` |

`inspect` keeps the authored order and stores either sign of zero as
`0.0` for `top`. Only a nonempty list adds bytes to the `plan` fingerprint:
after relief and before the hydrology flag, tag 255, count, then `toe`,
`end` (i32 pairs) and `top` (f64) for each fill. Sort by `toe`, then
`end`, then `top` bits. Reordering the same fills preserves the digest.

### Compare the ridge and flat walks

Can a walker on the native crest reach the same XZ at the same tick
as one on flat ground? Run these **separate worlds** in one session:

```sh
target/release/strategy-engine <<'EOF'
{"op":"generate","recipe":{"landscape":"highlands","seed":73,"homes":0,"trees":0,"rocks":0}}
{"op":"travel","route":{"on":{"level":"ground","points":[[22,-3.987118138533175],[22,0],[22,4]]}},"speed":2,"width":0.6,"height":1.8}
{"op":"step","ticks":120}
{"op":"map","plan":{"sites":{}}}
{"op":"travel","route":{"on":{"level":"ground","points":[[18,0],[26,0]]}},"speed":2,"width":0.6,"height":1.8}
{"op":"step","ticks":120}
EOF
```

Both walkers reach `[22,0]` at tick 120, with centres about 13.507 and
1.120 m high. This is not a cave yet. The [controls](../tests/terrain/crest.rs)
also pin the unsplit walk: omit the middle waypoint and z at tick 120
is `2.220446049250313e-16`, not zero.

## Inspect a generated pass

Open `--viewer scenes/highlands.jsonl`. **Frame terrain** shows the whole
96 × 96 m patch. **Reroll ridges** increments only the relief seed. Trees
and rocks retain their coordinates, species and asset seeds, but move
vertically with the ground at their centres. Rerolling doesn't recheck
tree slope preferences or fit every root or rock face. **Reset layout**
restores the original plan. Replay [the controls](../tests/traces/highlands.jsonl):

```sh
target/release/strategy-engine --drive scenes/highlands.jsonl < tests/traces/highlands.jsonl |
  jq -c 'select(.png_base64) | [.world.relief.seed, (.world.sites|length), .camera.span, .editor_error]'
```

Expect seeds 73, 73, 74, 73 and 212 props throughout. To scatter new
scenery as well, use **Next → Replace map**. A `highlands` recipe accepts
0–4 test plots (`homes`), 0–240 trees and 0–64 rocks. It generates a
north–south road but no fixed landmarks.

Start an empty session to probe just the terrain:

```jsonl
{"op":"relief","plan":{"seed":73,"peak":14,"half_pass":10}}
{"op":"surface","at":[29,0]}
{"op":"sweep","from":[0,1,0],"to":[60,1,0],"size":[0.5,1.8,0.5]}
{"op":"relief","plan":{"seed":73,"peak":7,"half_pass":10}}
{"op":"surface","at":[29,0]}
```

The sample drops from 6.648 m to 3.324 m. The box first touches the east
slope after 9.984 m, before its centre leaves the pass. Each metre cell
splits along its northwest–southeast diagonal. Height queries interpolate
within the rendered triangle; picks and sweeps test the raised surface,
not a solid volume under it. The SVG draws contours every 2 m.

The same fields go under `relief` in a map plan: unsigned 32-bit
`seed`, `peak` (1–16 m), `half_pass` (4–18 m) and optional `side`
(96, 192 or 384 m; omitted at the 96 m default). The plan stores the
parameters rather than baked vertices. Replay on the same build. The
centre strip (|x| ≤ half_pass) and ground outside the patch are level.
Roads and paths avoid both entire side bands, even their flat areas.
Rigid plots require 2 m extra clearance. An incompatible road, plot or
existing terrace rejects the edit without changing the map or trial.
There is no grading. The viewer keeps the full terrain in memory.

### Find a dry crest

This private test searches the east ridge at z = 0 without changing the map:

```sh
cargo test --locked --lib terrain::relief::crest::
```

On dry Highlands seed 73 (96 m), expect x = 22 and uninterrupted cover
from x = 16 through 30. All five vertices across z = −2…2 must reach
4 m in each column, with four covered metres on each side of the centre.
The test checks both facets in every cell around a 0.6 m walk from z = −4
to 4, including the end caps. This is stricter than checking only the
facets a road touches. The lowest qualifying integer x wins.

Leave 6 m at each end of the strip between the pass and the east edge.
Refuse hydrology, more than 27 possible centres or no match. The search
does not check sites, lay a road or carve a tunnel.

### Zoom from a region to a single ridge

Open [the range](../scenes/range.jsonl) in the viewer. Choose **Frame
terrain** and zoom into the northeast corner. **Map settings → 192 m**
stages a smaller highlands recipe. **Replace map** applies it and **Reset
layout** restores the 384 m square. Both larger sizes generate additional
ridges at the same one-metre resolution, not a stretched version of the
96 m hills. The prop limits stay the same, so the forest gets sparser.

```sh
target/release/strategy-engine --drive scenes/range.jsonl < tests/traces/range.jsonl |
  jq -c 'select(.png_base64) | [.world.relief.side,.camera.span,.stats.last_static]'
cargo test --locked --release --lib benchmark_relief -- --ignored --nocapture
```

In the [replay](../tests/traces/range.jsonl), framing the range submits
296,539 of 306,055 full-detail triangles to each pass (114 coarse oaks
and 126 coarse firs). Zooming to a 36 m view submits
5,056 for the camera and 21,861 for shadows. The entire mesh stays resident.
Use [the orbit benchmark](#compare-static-geometry-at-different-zoom-levels)
to compare actual draw times with and without clipping.

The 192 and 384 m fields share the engine worker pool (`STRATEGY_WORKERS`,
default up to four). The original 96 m field always runs inline.
`benchmark_relief` times only the 384 m height samples, normalization and
tile bounds. It alternates inline and four-worker runs for 50 pairs after
five warmup pairs, excluding pool creation, scattering and mesh upload.
The regression test compares every height between both schedules.

### Compare the crossing with the spring

On seed 26, is the proposed bridge footprint as steep as the spring?
Read both windows from the same resident session:

```sh
{
  cat scenes/readiness.jsonl
  echo '{"op":"calm_reach","min":[174,32],"max":[186,48]}'
  echo '{"op":"calm_reach","min":[88,39],"max":[89,40]}'
} | target/release/strategy-engine
```

- **Crossing:** `wet_samples: 92`, `max_grade: 1.8966081829902314e-7` m/m,
  `first_over_limit: null`. This does not certify a bridge or a terminal basin.
- **Spring:** four wet vertices. The first `surface_grade` over the
  [provisional limit](hydrology.md#where-a-rapid-is-allowed) is also the
  maximum: 0.165416 m/m. From `[89,39]` to `[88,40]` the surfaces are
  1.1822834312915802 and 1.416216641664505 m, separated by √2 m.

Use inclusive integer `[x,z]` bounds within the resident relief. Missing
relief, reversed bounds or a box extending past the frame return an error
without changing the trial. A dry box has zero wet samples; without a wet
pair the maximum is zero and `first_over_limit` is `null`.

Scan north to south (increasing z), then west to east (increasing x) in
each row. At each wet `water` vertex, compare wet neighbours inside the
box in east, southwest, south, southeast order. This visits each pair once,
including both diagonals. Divide the absolute surface difference by 1 m
or √2 m. Keep counting and measuring after the first grade over the limit.
The largest resident box (384 m square) needs at most 148,225 `water` reads,
590,592 pair comparisons and two rows of 387 optional elevations including
the dry padding.

### Follow a spillway downstream

Open `--viewer scenes/river.jsonl`. The first view looks down on the spring.
Choose **Frame terrain** and follow the stream east to the lake. To change
the release, edit the plan or replay the same scene in a session:

```sh
bin=target/release/strategy-engine
cat scenes/river.jsonl tests/traces/river.jsonl | "$bin" |
  jq -c 'select(.result=="water") | [.at,.surface_elevation,.depth,.current,.wetness,.discharge_lps]'
"$bin" --drive scenes/river.jsonl < tests/traces/river-view.jsonl |
  jq -c 'select(.png_base64) | [.camera.target,.camera.span,.editor_error]'
```

The [trace](../tests/traces/river.jsonl) opens spillway 1 from 1,450 to
2,600 litres/s. At `[96,-76]` and a quarter metre on either side, discharge
rises by 1,150 litres/s and the current speeds up. The bank at `[82,-74]`
gets wetter without going underwater. The probes behind the spring and
across the pass stay dry.

```jsonl
{"op":"water","at":[96,-76]}
{"op":"hydrology","plan":{"spillway":{"id":1,"at":[48,-40],"release_lps":2600},"runoff_mm_day":20}}
{"op":"water","at":[96,-76]}
```

The same `hydrology` object is optional on a Highlands recipe or beside
`relief` in a map. The spillway uses a stable positive 32-bit integer ID,
a position on the 4 m grid and 50–8,000 litres/s. Runoff is 0–100 mm/day.
Leave at least 12 m from the pass and the outer edge, and room for three
drainage links. Only a fresh generation scatters scenery. On wet forest
maps at least 192 m across, scenery grows in stands with a 16 m clearing
around the spring. Edits refit crowns and roots in place; flooding any
owned footprint rejects the edit and preserves the previous map and walk.

For an in-line lake, replay [a second scene](../scenes/river-lake.jsonl):

```sh
cat scenes/river-lake.jsonl tests/traces/river-lake.jsonl | "$bin" |
  jq -c 'select(.result=="water" or .result=="capture") | del(.png_base64,.stats)'
```

The [trace](../tests/traces/river-lake.jsonl) samples the inlet (1.106 m),
the thread and the bay (both 0.802 m, no current at the far shore), then
the channel below the sill (−0.298 m). The last two replies include
overhead and low-angle PNGs; omit the filter to keep the image data.

#### Refit a tight section on the last reference profile

Can the spring serve both low and high releases without moving it?
Run these lines through `target/release/strategy-engine`:

```jsonl
{"op":"map","plan":{"sites":{},"relief":{"seed":38,"side":192,"peak":14,"half_pass":10},"hydrology":{"spillway":{"id":1,"at":[72,40],"release_lps":1450},"runoff_mm_day":20}}}
{"op":"water","at":[72,40]}
{"op":"hydrology","plan":{"spillway":{"id":1,"at":[72,40],"release_lps":50},"runoff_mm_day":20}}
{"op":"water","at":[72,40]}
{"op":"hydrology","plan":{"spillway":{"id":1,"at":[72,40],"release_lps":8000},"runoff_mm_day":20}}
{"op":"water","at":[72,40]}
```

The reference now fits. The three spring discharges round to 1,450, 50
and 8,000 L/s. Low flow keeps the original bed and about 0.476 m depth,
but the current slows. High flow fits a deeper bed, about 1.869 m here.
This is not a blanket override: at seed 102, `[-72,20]`, the 8,000 L/s
edit still fails near `[-77,29]` and leaves the previous flow in place.

#### Where the river goes

A priority flood on the 4 m grid finds an outlet and sums upstream
catchment area. A deep flat against the protected pass can be rerouted
on the interior flank. Cache this second graph with the same uncut terrain.
The 12 m setback only starts the outlet search. Follow high receivers
farther down the slope, as close as 4 m to the frame, and turn a steep
last link square to it. Cut the receiving basin to a stage of −0.06 m or
lower. Reject if any dry bed on the map is lower than that stage by more
than 0.00001 m. This includes the whole 12 m shore buffer: terrain outside
the cut is nonnegative. Never substitute an earlier pool, cut the frame
or flood the pass.

Fit the course to the 1 m bed triangles, which may lie below zero. Where
a hollow fills, the lowered saddle sets a level in-line lake. Try both
lake profiles before any drainage cut. Classify each flat once from
submerged stations and submerged native samples within 2 m.
Flood connected low ground beyond the usual channel
width, then carry flow over the sill. The spillway is not a dam: backwater
cannot rise to the source ground level. Try at most eight profiles
with different outlet cuts, smoothing and incision. The last reference
profile can [refit one tight section](hydrology.md#over-rejected-channels)
within its remaining budget. This is a steady model, not erosion, a
filling simulation or a viewer slider.

The closest bend may not feed a bay. Carry the saddle's stage across
submerged ground from the level reach. Do not steal a different reach's
inner 3 m to do it. An inherited shore may touch only its own level
(within 0.00001 m). A sloping section must connect outwards to the thread
through wet neighbours on the local bend. Reject contacts between remote
turns at different stages. On a calm reach (all contacts at grades
≤0.3 m/m), each four-connected still pocket stays within a 3 cm band,
and within 3 cm of the channel wherever they touch, diagonals included.
On cascades the metre grid can leave steep steps on a flooded bank.
Site a mill or bridge on a [calm reach](hydrology.md#where-a-rapid-is-allowed).

“Drains downhill” refers to the **surface**. At fitted stations (roughly
metre spacing), it cannot rise downstream beyond 0.00001 m rounding.
Depth must be at least 7 cm. Probe the normal in 15 cm steps on each side
for at least 45 cm total contiguous wet span. The spring may cross up to
14 cm of native grit in the first metre. The finished channel bed may
rise at most 14 cm above its running low. Reset that low in each in-line
lake: its submerged floor must be allowed to rise towards the saddle.

`water` reports `bed_elevation`, `surface_elevation` and their difference
`depth` in metres. `discharge_lps` is the through-flow of the local reach
(release plus accumulated runoff), **not** litres per sample to sum across
the lake. `current` in m/s `[east,south]` follows that reach. It slows
in deep water and dies away at the terminal shelf. At wet vertices
outside the connected channel section it is exactly zero. Choose the
course at 1,450 L/s, then size the thread for the requested flow.
A release edit must preserve each [pool's native footprint
and level](hydrology.md#which-hollows-fill) or fail, including pockets
at the end of a slope. Excavated depth can change. A low release can
reuse the reference cut if a narrower one fails. Integrate
current on the finished bed, including the thread across a lake, up to
the final 6 m receiving shelf. Reject a fit that cannot transport the
flow within the [section tolerance](hydrology.md#release-and-speed)
at <5 m/s. Actual flow drives current and wetness. Dry ground has a
null surface, zero depth, current and discharge, but can retain wetness
(0 to 1). A span's bank slab is dry with **zero wetness**. Its top is
the bed even where the slab crosses the relief frame. A tunnel keeps
its ground bed, not the deck above it.

At a shared rim, `surface` gives the deck priority for walking. `water`
samples the ground, including the bank's closed edge. Run
`cargo test --locked --test hydrology bank_bed` for a 5 m south bank
from z=44 to 55 on a 96 m map. At [0,44], the walker is on `pass`
and the bed is 5 m. One f64 step toward the deck the bed is 0 m;
one step toward the bank the walker is on `ground` and the bed stays
5 m, as it does at z=46, 48 and 50.

Valid banks sit on dry cells. Run `cargo test --locked --lib bank_replaces`
for a synthetic slab over flowing water at [44,0]. The bed becomes 5 m;
depth, wetness, current and discharge all drop to zero.

Flood only through shared edges. A dry neighbour, diagonals included,
must be at or above the adjacent stage to within 0.00001 m. At a dry
corner store the highest incident stage minus bed, never positive. Each
wet-to-dry edge clips at **its own wet endpoint's level**; two edges
meeting at the same dry corner can have different stages. Queries use
the same clipped triangles. Check shoreline positions within 0.00003 m
on resident maps and stage within 0.00001 m, including the no-climb check.

Cut at most 4.5 m, at most 11 cm in the last metre of support. Added
grade is at most 0.48 m/m where both local eight-neighbour slopes are
at most 0.22. It ramps to 0.90 at native slopes of 0.40 and above
(1.273 m cut difference diagonally). Natural cliffs remain. Wetness
fades from real water by at most 0.25 per metre.

#### If the spillway is rejected

The error names a failed fit, preferring a conflict between reaches when
one was found. Other profiles can fail for different reasons.

| Message or reason | What to change |
|---|---|
| Requires Highlands / relief | Generate Highlands or define relief before editing water. |
| ID, release, runoff or grid | Use the ranges above and an interior multiple of 4 m on both axes. |
| Spillway id does not match the current control | Keep the current ID when editing an existing spillway. |
| Excluded band, no outlet or fewer than three reaches | Move farther from the pass and frame, with room downstream. |
| Descending channel at the spring | Move one grid point up to an open, downhill start. |
| Cut exceeds 4.5 m (including “without ponding”) | Choose a lower saddle or a source above the obstructing rim. |
| Water would escape, uncontained spillway or uncontained section after bank restoration | Water leaves the corridor sideways, often on an interior side slope. Move into the valley bottom or choose a route with higher banks on both sides. At 384 m, seed 4, [−136,76], inspect [−143,82]. |
| Bank too steep at the edge / for corridor taper | Leave room for the bank to taper within 3 m of the frame / farther inside the map. At 96 m, seed 0, [−28,8], the edge failure is at [−46,−3]. |
| No low terminal basin | Choose a tributary that reaches a lower foothill, or use a wider map. A thin lip near the border cannot hold the river. |
| Overlapping or unconnected sections, cross-channel fall, water disconnected from its section | Choose a wider divide between the lake and the next bend. |
| Wet pocket disconnected from the controlling sill | Move the source to a basin with an uninterrupted wet path to its outlet. This can also appear with “release does not fit the reference course”. |
| Cannot carry release at 5 m/s / wider section required / release needs a wider section | Choose a wider course or reduce the release. The last message concerns the stored speed after rounding. |
| Opposed section | Choose a less folded course; the section has no net downstream transport area. |
| No free section | Move the spring upstream so the channel has a measurable section before the receiving shelf. |
| Release flux did not converge / abrupt section velocity | The joint fit failed, not proof of insufficient area. Try a gentler bend. |
| Release would change the lake footprint / does not fit the reference course | Keep the prior release or move the source. Do not drain a lake to make the edit fit. |
| Fit work limit exceeded | Try a shorter course or a smaller basin. See the [limits](hydrology.md#checks-and-cost). |
| Lake footprint too large | Choose a smaller catchment. Flood expansion beyond the corridor is limited to 8,192 extra points per 384 m of side, minimum 8,192. |
| Disconnected bank or pinched cross-section | Avoid a narrow ridge or sharp bend. |
| Shallow or rising bed, invalid stage or descending channel near a point | Choose a steadier descent; inspect the indicated lip. |
| River or relief intersects a site or road | Move the conflicting footprint or the source before retrying. |
| No clear plot | Reduce scenery density or choose a drier course. |

See the [paired measurements](hydrology.md). Run
`cargo test --locked --release --lib -- --ignored --nocapture bank_survey spillway_survey`
for whole-map adjacency, clipped shores and spillway acceptance. Use
`SECTION_STATS=1` for current angles, speeds and stage steps. Add
`release_matrix` for direct-versus-edit comparisons on every accepted
site or `stress_spills` for cold solves on varied landforms. Run the
[longest-course work census](hydrology.md#checks-and-cost) alone with
`STRATEGY_WORKERS=1 cargo test --locked --release --lib long_course_work -- --ignored --nocapture`.
To compare all water replies on 384/1083 at three releases and two runoff
rates, set `STRATEGY_WET_BASELINE` to the release executable from `3d728fa`
and run `cargo test --locked --release --test hydrology long_flank -- --ignored`.
Run
`cargo test --locked --lib carve_support_fades` for the boundary over 64 seeds.

`surface`, terrain picks and `sweep` test the bed, not the water. A
`travel` or `forecast` leg from `[96,-84]` to `[96,-70]` fails even though
both endpoints are dry: the walking box needs a bridge or ford. A 0.35 m
wide walker can follow the bank from `[94,-71]` to `[100,-71]`.

Run `cargo test --locked --release --lib benchmark_hydrology -- --ignored --nocapture`
for the 384 m landform, drainage solve and carving times (20 samples after
five warmups). For the dry regression, set `STRATEGY_DRY_BASELINE` to the
pre-hydrology executable on the same graphics host, then run
`cargo test --locked --release --test hydrology dry_plans_bytes -- --ignored`.
It compares generated plans, static vertex and index bytes, capture stats and pixels.

### Follow water across region edges

Bake two releases into separate files, then sample the same banks:

```sh
cargo build --locked --release
bin=target/release/strategy-engine
dir=$(mktemp -d)
for release in 1450 2600; do
  jq -c ".recipe.hydrology.spillway.release_lps=$release" scenes/river.jsonl > "$dir/source.jsonl"
  "$bin" --bake-regions "$dir/source.jsonl" "$dir/$release.sqlite"
  "$bin" --regions "$dir/$release.sqlite" < tests/traces/river-regions.jsonl |
    jq -c 'select(.result=="water") | [.at,.owner,.depth,.current,.wetness,.discharge_lps]'
done
"$bin" --drive "$dir/1450.sqlite" < tests/traces/river-survey.jsonl |
  jq -c 'select(.png_base64) | [.camera.target,.camera.target_y,.regions.ready]'
cargo test --locked --lib survey_river -- --ignored
```

The [probes](../tests/traces/river-regions.jsonl) straddle the edge at
`[96,-76]` and all four regions meeting at `[144,-48]`. Expect the same
1,150 litres/s increase in each channel sample. The bank at `[82,-74]`
gets wetter. The [survey](../tests/traces/river-survey.jsonl) opens at
the spillway, jumps to the edge and corner, then returns Home to the pass.
The local verification pass compares the four scene textures to the
resident map pixel for pixel, including the clipped shoreline.

Run `cargo test --locked --test regions both_releases_match` to compare
the two bakes with a live resident edit. At x=95.75, 96 and 96.25 along
z=−76, channel wetness rises from about 0.867 to 0.940. After opening
the spillway, move `tree125` two metres west from [96,−97.25]. The
pinned pass stays put and all 14 water replies still match the 2,600 L/s
bake after removing the region owner. The packages are read-only here;
the spillway and tree edits run in the resident session.

For a submerged seam, bake [the lake](../scenes/river-lake.jsonl).
Focus at [96,96], settle, then query water at [95.75,90], [96,90] and
[96.25,90]. Both owners give the same 0.802 m water level. Across this
corner, 390 probes per release (50, 1,450 and 8,000 L/s) matched the
resident replies apart from the owner field. Repeat around [144,144] on
side 384, seed 44, source [132,4]: 435 matches including the repaired bay
at x=153…157, z=134…142.

Version 2 packages store signed bed heights and, on wet maps, signed
depth, two current components, wetness and discharge at each metre,
including the halo (4 m for forests, 1 m otherwise). Nonpositive depth
marks dry corners. Each edge clips at the incident wet stage, just like
the resident map. Queries return zero on land. A region with all zero water
samples stores an empty blob. A below-zero bed with an empty blob is
invalid. At open, the full height range must fit the survey’s 95 m
prefetch radius at maximum span. Dry recipes store no water. Version 1 opens
as dry without migrating the package or changing its saves.

**Changing a release requires a new bake.** Opening a package never
recomputes the channel, even after the carving rules change. Door and prop
overrides stay with the old file; matching site IDs across bakes is not
supported.

### Stream a mountain pass and revisit a save

Can a tree stay gone after we leave its region, evict it and return?
Bake the [range](../scenes/range.jsonl) **once**. Use a fresh path: baking
never overwrites a file. A running stream locks the package exclusively;
give parallel experiments separate copies made while it is closed.

```sh
cargo build --locked --release
bin=target/release/strategy-engine
dir=$(mktemp -d)
"$bin" --bake-regions scenes/range.jsonl "$dir/map.sqlite"
"$bin" --regions --render "$dir/map.sqlite" < tests/traces/regions.jsonl |
  jq -c 'if .result=="regions" then [.revision,.ready,(.resident|length),.evicted,.gpu_bytes] else del(.png_base64,.stats) end'
# Reopen without a graphics adapter; expect true, then false.
head -3 tests/traces/regions.jsonl | "$bin" --regions "$dir/map.sqlite" |
  jq 'select(.sites) | (.revision==1), (.sites|has("tree140"))'
"$bin" --regions --schema
```

The [trace](../tests/traces/regions.jsonl) starts with 9 of 64 regions
and 732,872 bytes of static page data instead of 5,568,148
for the whole scene. It removes `tree140`, pins its region while crossing
a four-way seam, then releases the pin, travels to the far corner and
returns. Compare captures 1 and 2 for the missing tree and shadow. Frames
2 and 4 should match exactly. The graphics test also compares all four
PNGs against full-map renders at the same camera and checks a fresh reopen.

- **Source and bake.** Input is a single Highlands `generate` command.
  At 96, 192 or 384 m the baker slices the same world as the editor.
  [Larger maps](#cross-three-kilometres) are baked in strips. The SQLite
  package records the recipe, fixed roads and paths, site plans keyed by
  ID and 48 m terrain regions with one metre of extra samples on each side,
  or four metres with Forest so the full crown can be refitted at a seam.
  Use trusted local bakes. IDs are stable **within this bake**.
  Do not copy saves between seeds or
  assume a migration across builds. The source and baked rows stay unchanged.
- **Working set.** `focus` takes world `at:[x,z]` in metres and replaces
  the optional `pins` (up to four actor positions). Returned region keys
  count from zero at the negative corner. Pinned regions take priority,
  then the centre and its eight neighbours, clipped at the map edge.
  Keep already loaded regions within a 5×5 square to avoid reloading
  when moving back and forth. At most 29 regions are resident plus one
  load in flight. The exterior ground and pass network stay resident.
- **Frame loop.** Call `pump` once per frame. Neither it nor `focus` waits
  for the worker reading SQLite and building meshes. One pump publishes
  at most one region, dropping obsolete results. Check `ready`, `missing`,
  `pending`, `published`, `discarded` and `evicted`. This bounds region
  count, not upload time. `gpu_bytes` counts resident static pages only.
  It excludes the [tree templates](#compare-tree-detail) shared across
  regions and driver overhead. It is zero without `--render`.
  Use blocking `settle` for repeatable tests, not in a frame loop.
- **Queries.** `inspect` includes only resident sites. `surface` returns
  bed elevation and a centred gradient using the extra samples. `water`
  returns the same fields as in a resident world plus the owning region.
  Both reject absent regions instead of inventing ground. `capture` requires
  `--render` and a ready window. The lens is fixed at 24 m, roofs on.
- **Save barrier.** `save` writes one transaction of 1–308 distinct site
  overrides, even for absent regions: door angle (0–90 degrees) or prop
  removal/restoration. Any invalid edit rejects the batch. Success advances
  the revision, evicts affected regions and invalidates older pending work.
  Pump or settle before capturing again.

This is not a save of a running trial. Pins are explicit, not driven by
live actors. The JSON/JSONL editor and simulation still use a fully
resident world.

### Survey a streaming map in the viewer

Open a **.sqlite** bake instead of the source JSONL. The viewer reads
saved overrides, but its controls never edit the package. As with
`--regions`, it needs exclusive read/write access. Close one session
before opening the next, or start with separate copies.

```sh
cargo build --locked --release
bin=target/release/strategy-engine
dir=$(mktemp -d)
"$bin" --bake-regions scenes/range.jsonl "$dir/map.sqlite"
"$bin" --drive "$dir/map.sqlite" < tests/traces/survey.jsonl |
  jq -c 'select(.png_base64) | [.camera.target,.regions.requested,.regions.covered,(.regions.resident|length),.regions.evicted]'
"$bin" --viewer "$dir/map.sqlite"
```

**Click or drag on the grid** to jump. Teal cells are resident, grey
cells are requested, gold is the worker's current load. The white frame
shows the displayed footprint on a horizontal plane at the camera target.
Use WASD or right drag to pan, Q/E or middle drag to orbit, scroll to
zoom about the centre, Home to return to the pass. F4 shows live counts.
The target follows ground height, with a 60° tilt and a 4–72 m view width
(the maximum is lower in portrait). For a full 3D view of maps up to
384 m use the resident JSONL viewer instead.

The [survey trace](../tests/traces/survey.jsonl) jumps to a four-region
corner at [96, −96], pans across a seam, orbits, zooms and returns. Compare
the first three captures: the pass, the **same pass** with a loading label,
then the ridge. In the loading frame, the requested target moves but the
displayed camera does not. The test compares the actual scene texture under
the overlays against full-map renders for all six captures.

- The viewer requests at least the central 3×3, expanding for visible
  terrain, offscreen shadow casters, overlapping sites and up to 8 m of prefetch.
  It retains up to 5×5 regions. Each frame publishes at most one region.
  F4 and `regions.gpu_bytes` count currently loaded geometry even when
  the last complete image is held. This is not a hardware VRAM reading.
- In both full and compact replies, `regions` replaces the editor's
  `world`. `camera` is null until the first complete view. `covered`
  means the requested view can be drawn; `ready` means even the prefetch
  queue is clear. Use `settle` before comparing final frames, not a fixed
  delay: worker completion and intermediate frame counts vary. Native
  `--screenshot` also waits for a settled survey.
- This is a read-only survey, not streamed simulation or map editing.
  Save through the [region commands](#stream-a-mountain-pass-and-revisit-a-save)
  between visits.

```sh
cargo test --locked --lib survey_holds_last_image -- --ignored
cargo test --locked --release --lib benchmark_survey -- --ignored --nocapture
```

The benchmark pans out and back over 600 virtual frames after settling.
It measures UI, streaming updates, drawing and GPU completion, not desktop
presentation, JSON or PNG readback. It reports held frames, published
regions (including startup), peak static geometry bytes and frame percentiles.

### Cross three kilometres

The [long range](../scenes/long-range.jsonl) is 3,072 m on each side.
Its 4,096 regions contain 19,456 trees and rocks and four houses. Click
the shaded overview to pick a destination, or run the same viewer offscreen:

```sh
cargo build --locked --release
bin=target/release/strategy-engine
dir=$(mktemp -d)
"$bin" --bake-regions scenes/long-range.jsonl "$dir/map.sqlite"
"$bin" --drive --compact "$dir/map.sqlite" < tests/traces/long-range.jsonl |
  jq -c 'select(.png_base64) | [.camera.target,.regions.peak_resident,.regions.peak_gpu_bytes,.regions.uncovered_frames]'
cargo test --locked --release --lib long_range_survey -- --ignored --nocapture
```

The [trace](../tests/traces/long-range.jsonl) starts at the pass, jumps
west, pans 3,168 m in four legs and returns Home. The release test checks
that the final scene matches the first pixel for pixel. It also checks
the peaks across **all** survey frames, not just captures: at most 25
resident regions and under 4 MiB of static geometry for this trip.

The test repeats the trip on [a river map](../scenes/long-river.jsonl).
It starts at the spillway, presses Home, then uses the unmodified trace.
The third pan crosses water 0.404 m deep near [91,39.7]. On seed 26
the river runs from [88,40] through 2,028 stations over 2,626.19 m
to [1524,−808]. The 57,999 wet points occupy 118 regions, ten more
than half flooded. One and four workers produced identical 60,366,848-byte
packages. The wet pan peaked at 25 regions and 2,940,248 bytes.

Currents at dry corners no longer help carry the flow. On the former
seed 73, springs at [96,60] and [100,60] cannot carry the release at
5 m/s at [228,−84] and [275,−183] respectively. [104,60] still rejects
an excessive cross-channel fall near [1009,−616]. Check all three.

Like resident placement, the baker excludes standing water, not damp
ground. On seed 26, 47 of 19,460 sites have wetness > 0 and depth 0
at the centre (55 of 19,460 on the seed 73 river at `dff2942`).
Whether scenery belongs on damp banks is a shoreline decision.

**Never copy `saves` rows into a different bake.** They apply to whatever
now has that ID. A 25° door override can open a different house and a
removal can fell a different tree. No bake identity guards this yet.

Compare scene textures, not screenshots including F4 and the changing
resident count. Run
`cargo test --locked --release --lib long_basin_course -- --ignored --nocapture`
for the route and sector counts. To replay the pan:

```sh
"$bin" --bake-regions scenes/long-river.jsonl "$dir/wet.sqlite"
(echo '{"op":"settle"}'; echo '{"op":"key","key":"Home"}'; cat tests/traces/long-range.jsonl) |
  "$bin" --drive --compact "$dir/wet.sqlite" |
  jq -c 'select(.png_base64) | [.camera.target,.regions.peak_resident,.regions.peak_gpu_bytes]'
```

`uncovered_frames` counts viewer redraws without coverage, including
startup, jumps and input events that do not advance the virtual clock.
Subtract the second capture's count from the sixth to measure redraws
held during the pan. This is not a duration in simulation ticks.
Offscreen `--drive` keeps at most three frames in flight so long replays
cannot indefinitely queue GPU work. A ten-second wait for the oldest
frame fails the replay rather than dropping input.

Highlands sides **768, 1536 and 3072** are exclusive to `--bake-regions`.
Open the resulting SQLite package, not the recipe. The baker first finds
one peak for the whole field. Wet maps share a global 4 m drainage
graph, with one optional pass-flank reroute. The baker fits the river
to the same one-metre ground triangles as the
resident map and checks both banks before splitting the river at seams.
It keeps only that carved strip, not the drainage graph, while writing
one row of 48 m regions at a time. Neighbours share identical edge
samples. Run `cargo test --locked --lib strip_carving_matches` to compare
the two bakes at every station and every lattice point, including halos.
`cargo test --locked --lib inundated_seam` also compares a reopened 192 m
map with a lake across a 48 m boundary (seed 36, 8,000 L/s).
The overview samples elevation every 12 m; the actual ground still uses
one-metre cells.

On these larger maps `trees` and `rocks` are counts **per 384 m square**.
A slot assigned to a region over half submerged tries a drier region of
the same square if one exists. It still needs a legal dry footprint.
`homes` is still the total along the central pass. Placement checks
clearance across region and sector borders. The building check works
because all plots are in the pass and known before planting. Scattered
settlements would need neighbouring building bounds too.
Use `inspect` for local IDs
before saving changes; for example, `tree2_3` is tree slot 3 in sector 2.

### Compare resident and streamed routes

The [route contract](../tests/cross_region_routes.rs) runs without a GPU:

```sh
cargo test --locked --test cross_region_routes
```

The test sets `homes` to 4 in [range](../scenes/range.jsonl). In either
direction between `plot1` and `plot2`, the resident walker covers 18 m,
reaches the four-region corner on tick 270 and arrives on tick 540.
Two carriers finish delivering their crates on tick 591. The
[layered crossing](#put-two-roads-through-the-same-vertex) checks that a
shared point does not connect two levels. The test checks the survey's
exact command set and rejects every resident-only order. Both homes
disappear on eviction and return unchanged. The byte comparison pins
vertex order within the single road and the order of the four paths.
Check road array order when a bake can include more than one road.

The [graph input tests](../src/network/inputs.rs) compare the original
snapshot traversal with owned roads and links. Run them, then check which
level the bank-to-bank route takes at the tunnel:

```sh
cargo test --locked --lib network::inputs
{ head -1 scenes/grade.jsonl; echo '{"op":"route","from":"west","to":"east"}'; } |
  cargo run --locked --quiet | jq -c '.via[]? | select(.at == [0,0])'
```

Expect one point on `pass`, none on `ground`. Raw nodes / directed arcs
are 10 / 26 on highlands, 26 / 86 on town, 128 / 128 on avenues and
24 / 84 on the layered ridge. Coincident endpoints count separately.

Measure the [readiness layout](../scenes/readiness.jsonl) before graph
allocation with `cargo test --locked --lib network::preflight -- --nocapture`.
Of 720 points, 45 belong to 16 roads. The other 675 belong to 225 door
approaches; attaching just the queried pair keeps unrelated doors from
changing the route. Including the two ridge strokes gives 31 segments,
56 overlapping bounding-box pairs, 72 endpoint contacts and no same-level
interior crossings. Expect 62 nodes, 134 cuts and 206 directed arcs.

On a 64-bit build, 24,552 bytes is an upper bound on cumulative heap
requests during graph construction, not a measured peak or a package size.
It includes the spatial index, temporary arrays, cut sorting and adjacency
growth; it excludes decoded inputs, door paths and later route searches.
The 280-stroke fan has a 10,466,352-byte bound and fails a 4 MiB allowance
without allocating. These are graph tests, not authored package support.
Navigation v1 still applies its 32-point, four-path and 4 MiB header checks
first. With `p` points there are at most `p − 1` segments, so the bound
stays below `2048 × p²` bytes (at most 333,264 versus 2,097,152 at 31
segments) and a valid v1 package cannot trigger `navigation graph requires ...`.
Resident maps retain the indexed build and the million-overlap ceiling.

Bake keyed Highlands navigation and require it on open:

```sh
cargo build --locked --release
bin=target/release/strategy-engine
dir=$(mktemp -d)
jq -c '.recipe.homes=4' scenes/range.jsonl > "$dir/pass.jsonl"
"$bin" --bake-regions --navigation "$dir/pass.jsonl" "$dir/pass.sqlite"
"$bin" --regions --navigation "$dir/pass.sqlite" </dev/null
sqlite3 -readonly "$dir/pass.sqlite" 'SELECT count(*),sum(vertices),sum(length(points)) FROM nav_lines;'
cargo test --locked --lib regions::navigation
```

Expect 64 regions, a silent open and `5|18|288` (lines, points, bytes).
The tests compare every ordered endpoint pair with the resident graph.
Ordinary bakes omit navigation. Requiring it then fails with `package has
no navigation section`. With the section, ask before focusing any region:

```sh
echo '{"op":"route","from":"plot1","to":"plot2"}' |
  "$bin" --regions --navigation "$dir/pass.sqlite"
```

Expect `result: "route"` and six `via` entries, all on `level: "ground"`.
Their `at` pairs are `[2.5,-6]`, `[1.75,-6]`, `[0,-6]`, `[0,6]`,
`[-1.75,6]`, `[-2.5,6]`. Without `--navigation` this command fails.
Eviction, saved door angles and removed props leave the itinerary unchanged.
It checks neither body clearance nor permission to travel.
`--regions --navigation` and `--regions --render` cannot be combined,
so `route` and `capture` cannot both succeed in one session.

The streamed `route` action checks both IDs when it decodes the JSON line
and refuses malformed ones with
`id must be 1..64 ASCII letters, digits, underscores or hyphens`.
The resident command instead reports `no connected path for <id>`, or
`choose two different buildings` when the IDs are identical.

Three controls explain what the simulation must preserve:

- The straight walk from [1, −192] to [−1, 192] must keep exactly two
  points. Its one leg needs no sum. With seven collinear waypoints at
  region edges, adding the eight lengths in order loses one unit in
  the last place (2⁻⁴⁴ m) on leg seven. At 46.08062499576149 m/s, chosen
  for that rounding boundary, the unsplit walk takes 501 ticks and the
  split walk takes 500. Changing the summation alone can change arrival
  ticks here and on the ridge stairs. That's a replay change, not evidence
  of a new waypoint. Update the tick expectations deliberately.
- At all 99 samples from x = 96.01 to 96.99 m, z = 30.77 m, survey and
  resident elevations differed by less than 10⁻¹⁰ m. The test checks three.
  Keep the survey as it is, but use the whole map's origin for simulation.
- On the 3 km map, 1,693 prop bounds reach another region. On the small
  fixture, a 5 cm box swept 50 cm west of the boundary hits `tree108`
  foliage even though the tree belongs to the region to the east. Loading
  only the region under the box misses the tree. The ID is specific to
  seed 73 and the current scatter order; changing that order can rename it.

### Probe physical terrain and obstacles without a camera

Use the four-home `pass.sqlite` [baked above](#compare-resident-and-streamed-routes),
before removing any props. The headless `--navigation` mode accepts a
read-only `probe`. It needs neither `focus` nor `settle`.

```sh
"$bin" --regions --navigation "$dir/pass.sqlite" <<'EOF'
{"op":"probe","query":{"kind":"sample","at":[96.01,30.77]}}
{"op":"probe","query":{"kind":"sweep","from":[-96.5,32,-99],"to":[-96.5,0,-99],"size":[0.05,0.05,0.05]}}
{"op":"inspect"}
EOF
cargo test --locked --lib regions::physical
```

At revision 0 expect ground elevation `0.09442711934447255`, relief and
zero water depth. The sweep first hits `tree108` foliage owned by `[2,1]`,
even though the box stays in `[1,1]`. Inspect still shows no focus, no
resident regions, no pending load, zero publications and zero GPU bytes.

Like resident `surface`, `sample` reads only relief, ignoring site footprints
and tree crowns. It always reports `"level":"ground"`; resident `surface`
omits `level` on maps without spans.

`sample` uses the resident map origin for triangle weights, including on
either side of a seam. The older `surface` survey keeps its local arithmetic.
`sweep` reports the first impact per obstacle (all relief counts as one),
ordered by fraction of the original segment, terrain before site IDs on
ties. Streamed sweep hits omit `level` because baked region packages have no
spans. These are geometry queries, not a forecast or permission to travel.

Simulation and presentation each have one outstanding read and a separate
reply slot on the storage worker. Between CPU pages the worker services a
waiting load or save. Only the headless command waits for the probe. If a
save overtakes it, the entire read fails with `stale physical read`.

The CPU cache holds two FIFO pages of at most 1 MiB each (308 sites per
page). A probe visits at most 512 pages and collects at most 4,096 contacts
before merging relief. Exceeding a limit fails the read, never truncates it.
The 2 MiB work budget charges a 512 KiB decode reserve, the query, contact
vector growth and ID capacity, excluding SQLite, thread and transport costs.
The revisit test pins 12 loads, 63,894 cached bytes and 527,216 charged
work bytes on the 64-bit test build.

### Forecast a crossing without loading the view

Use the same unedited four-home `pass.sqlite`. Compare a full crossing
with a walk past the tree from the probe:

```sh
"$bin" --regions --navigation "$dir/pass.sqlite" <<'EOF'
{"op":"forecast","route":{"points":[[1,-192],[-1,192]]},"speed":46.08062499576149,"width":0.6,"height":1.8}
{"op":"forecast","route":{"points":[[-96.5,-102],[-96.5,-99]]},"speed":3,"width":0.3,"height":3}
{"op":"inspect"}
EOF
```

Expect `arrived` at tick 501 with two points, then `blocked` at tick 45
by `tree108` foliage after `2.2079152112785554` m. Inspect still shows no
focus or resident regions. These are predicted ticks: no trial starts.
Use `travel` to start the walk and `step` to advance it.

The command runs on the storage worker at one save revision. Like `probe`,
it rejects points outside the package. Across the entire forecast it allows
16,384 page visits (including cached height reads), 4,096 contacts and
4 MiB of work: 2 MiB for the probe, 1 MiB for profiles and cuts, and up to
1 MiB for decoded route storage. These limits exclude the two cached pages,
the reopened graph, SQLite and transport. Exceeding a limit returns an
error, not a shortened trip.

### Step a walker across unloaded regions

Use the unedited four-home `pass.sqlite` [baked above](#compare-resident-and-streamed-routes).
The camera stays off. Each `step` reports the complete motion, so compare
the tick, position and status with the prediction:

```sh
"$bin" --regions --navigation "$dir/pass.sqlite" <<'EOF'
{"op":"forecast","route":{"points":[[1,-150],[1,150]]},"speed":60,"width":0.6,"height":1.8}
{"op":"travel","route":{"points":[[1,-150],[1,150]]},"speed":60,"width":0.6,"height":1.8}
{"op":"step","ticks":150}
{"op":"step","ticks":150}
{"op":"inspect"}
EOF
```

Expect `moving` at tick 0, `[1,1.1200000071525573,0]` on the seam at
tick 150 and `arrived` at tick 300, exactly as forecast. Inspect shows no
focus, no resident regions and zero uploads.

Without `--navigation`, expect `travel requires --regions --navigation`,
`step requires --regions --navigation`, `traffic requires --regions --navigation`
and `clear_motion requires --regions --navigation`. For any unknown streamed `op`,
the `unknown variant ..., expected one of ...` error lists `travel`, `step`,
`traffic`, `convoy`, `census`, `resident`, `lane_distance`, `step_census` and
`clear_motion` among the accepted operations.

`travel` prepares the full profile and first stop under the forecast limits.
The storage worker fetches cold pages before the command succeeds. A missing
or invalid page leaves any previous walk untouched. For a missing page,
`probe`, `forecast` and `travel` report `missing terrain region [x, z]`.
A camera `settle` still reports `region [x, z]: Query returned no rows`.

`step` accepts 0–3,600 ticks. Each tick checks at most 4,095 legs in a
profile of at most 98,304 bytes (4,096 positions). It reads no pages
and allocates no heap memory.
Command decoding and reply serialization are outside that loop.

A 512-byte mask records the regions read, including neighbouring owners
whose obstacles reach the walk. While moving, a save touching any of them
fails as a whole with `cannot save a region used by the active walk`.
Disjoint saves do not interrupt the walk. A successful save after arrival
or blockage clears the finished trial.

### Run opposing traffic off camera

Use the same unedited four-home `pass.sqlite`. Park the view far from
the plots. The first walker crosses both the east–west and north–south
region boundaries. The second approaches the same pass in the opposite
direction after preparing for 360 ticks. Hold the shuttle for 30 ticks:

```sh
"$bin" --regions --navigation "$dir/pass.sqlite" <<'EOF'
{"op":"focus","at":[180,180]}
{"op":"settle"}
{"op":"traffic","flows":[{"from":"plot1","to":"plot2","count":1,"interval_ticks":24},{"from":"plot3","to":"plot4","count":1,"interval_ticks":24,"orders":[{"job":"wait","prepare_ticks":360,"unit_ticks":1,"units":1}]},{"from":"plot1","to":"plot4","count":1,"interval_ticks":24,"trips":2}]}
{"op":"step","ticks":50}
{"op":"convoy","lane":2,"action":"hold"}
{"op":"step","ticks":30}
{"op":"convoy","lane":2,"action":"release"}
{"op":"step_census","ticks":370}
{"op":"resident","id":1}
{"op":"step_census","ticks":472}
{"op":"inspect"}
EOF
```

At tick 450, resident 1 is waiting with `wait_ticks: 21`. Expect `complete`
with three arrivals at tick 922. The plots remain unloaded. Change
`prepare_ticks` to 355 and the opposing walkers stall instead at tick 594.
As in resident `traffic`, an occupied space makes a walker wait; there are
no supply grants to keep the whole pass clear.

`traffic` replaces the current trial only after every outbound and
return leg is ready. `step`, `step_census`, `census`, `resident`,
`lane_distance` (single trips only), convoy hold/release and `clear_motion`
work as in the resident session. `avoid` needs an authored-road snapshot
and returns `avoid not supported on a streamed session yet`. The whole-plan
`fingerprint`, `candidate_route` and `candidate_impact` still require a
resident session. Worker counts in a parallel census are scheduler telemetry,
not replay state.

The [forecast limits](#forecast-a-crossing-without-loading-the-view) apply
once per setup, **not per lane**: 16,384 page visits, 4,096 contacts and
4 MiB of workspace including up to 1 MiB for decoded flows. Allow another
4 MiB for 16 distinct directed profiles at 256 KiB each. Equal endpoints
in the same direction and body width share one profile, including returns.
A seventeenth fails with `traffic exceeds shared profile budget`. These
bounds exclude the resident engine’s lane, agent and grid storage (up to
256 flows and 16,384 walkers). A replacement keeps the old trial live
until it succeeds.

One 512-byte mask guards the union of all lane dependencies, even during
holds and return trips. While the trial is moving, conflicting saves fail
as for a solo walk and disjoint saves leave it running. Once a supply trial
is in shortage, stalled or complete, any successful save clears it, just as
in a resident session. Ticks allocate no memory and read no pages.

### Deliver stock across an unloaded pass

Use the same unedited four-home `pass.sqlite`. Two crews leave opposite
ends of the pass. One carries ore to a mill at `plot2`; the other needs
the same road to deliver coal. No `focus` or `settle` is required.

```sh
"$bin" --regions --navigation "$dir/pass.sqlite" < tests/terrain/pass-supply.jsonl
```

At tick 270 the ore is crossing the seam, not yet in the mill. The coal
is reserved at `plot3` while its crew yields. Read `custody_trace` to see
both tickets. The mill receives the ore at 540, starts work at 541 and
finishes one bar at 561. The coal reaches `plot4` at 1,081. Both crews
are home at 2,164. `supply_plan` now shows one bar at `plot2` and one
coal at `plot4`. Set `right_of_way` to `false` in the plan to see both
carriers stall at tick 258 before either delivery.

`supply` prepares every loaded trip and empty return, including requests
waiting for stock. It checks each production building on its own simulation
page and guards that page against saves even when no carrier visits it.
`restock`, `reorder`, `supply_plan` and `custody_trace` use the resident
[stock rules](#dispatch-from-finite-stock). Replacing a trial starts a
new custody log. Evicting a region does not.

Without `--navigation`, `supply`, `restock`, `reorder` and `supply_plan`
each report `<op> requires --regions --navigation`. For compatibility,
`custody_trace` still reports
`custody trace unsupported outside a resident session` in that mode.
With navigation, malformed custody requests keep the streamed decoder’s error.

The traffic budgets above cover the whole plan, including stations. Each
distinct directed endpoint pair needs two profiles: loaded outbound and
empty return. At most eight pairs fit. A ninth fails with
`traffic exceeds shared profile budget`; too many page visits fail with
`forecast exceeds page budget`.

The plan-size checks run before any page read. More than 1 MiB of decoded
plan storage fails with `supply exceeds setup work budget`. A bad goods ID,
missing crew or invalid station input count can fail after earlier reads.
The resident limits on crews, requests, stock bins, production and custody
history still apply. The optional `track_distance` and `surface_distance`
commands remain resident-only.
The tests reconstruct the baked plan separately to compare all nine
fingerprint sections; the streamed session never loads a whole plan.

### Import a dry crossing

Can a carrier cross the four-region corner on the lower road without
jumping to the deck? Import the ridge and its road commands once. The
first line of `stair-delivery.jsonl` adds the bypass; the replay contains
the supply order, not a live edit.

```sh
cargo build --locked --release
bin=target/release/strategy-engine
dir=$(mktemp -d)
{
  head -1 scenes/ridge.jsonl
  cat tests/terrain/layered-roads.jsonl
  head -1 tests/terrain/stair-delivery.jsonl
} > "$dir/plan"
rev=$("$bin" --import-crossing "$dir/plan" "$dir/ridge.pkg" | jq -er .revision)
replay=tests/terrain/crossing-replay.jsonl
cat "$dir/plan" "$replay" | "$bin" | tail -n +5 > "$dir/resident"
for n in 1 4; do
  STRATEGY_WORKERS=$n "$bin" --regions --crossing "$rev" "$dir/ridge.pkg" \
    < "$replay" > "$dir/stream-$n"
  cmp "$dir/resident" "$dir/stream-$n"
done
jq -c 'select(.result=="custody_trace") | [.tick,.requests[0].delivered]' "$dir/stream-1"
```

Skip only the resident’s four `applied` replies. All 20 replay replies
match byte for byte: traffic, steps, route, forecast, supply, all nine
fingerprint sections and custody traces. At 360 both walkers are at
`[0,0]`, one on `ridge` and one on `ground`; both arrive at 720 without
waiting. The north-to-east route changes level only from `[-7,21]` to
`[-7,5]`. The forecast arrives at 2,551. The two-carrier order credits
its first ore on that tick. Expect `[360,0]`, `[720,0]`, `[2551,1]`,
`[3151,2]`. These small trials do not force parallel dispatch.

Keep the revision returned at import separately from the package. It
binds the source bytes and the index, including every page digest. A
different revision or a Highlands package fails on open; a changed page
fails on its next load. This checks integrity, not authenticity. A writer
who replaces both file and receipt can also replace the plan fingerprint;
open does not reconstruct the plan from every page to verify it.

Use regular files. Like the fixture reader, import and open now refuse
symlinks, even to regular files. A non-regular source fails with
`expected regular crossing source`; a non-regular or oversized package
fails with `expected regular crossing package up to 1114124 bytes`.
A short header, index or cold page read returns `truncated crossing package`.
Extra or missing page bytes at open give `wrong crossing package length`.
The directory must list distinct 48 m cells in key order within the 8 × 8
grid, with lower bounds no greater than upper bounds on each axis. Otherwise
open returns `invalid crossing page directory`.

After validation, import reserves `NAME.staging` beside `NAME` with
exclusive creation and normal file permissions. It writes and syncs the
complete file before hard-linking it to `NAME`, then removes the staging
name. The filesystem must support hard links: a link error is returned,
never retried with a replacing rename. Cleanup cannot mask a write, sync
or link error. No directory sync or power-loss recovery is promised.

Neither name may exist, even as a dangling symlink. An occupied destination
or staging name gives `File exists (os error 17)` on macOS. A concurrent
import or a crash can leave `NAME.staging` occupied. There is no retry;
verify that no import is active before removing an abandoned staging file.

If the link succeeds but removing `NAME.staging` fails (for example, in
an append-only directory), import exits 1 with the OS error and prints no
receipt. `NAME` is complete and `NAME.staging` still points to it. A retry
gives `File exists (os error 17)`. Once no import is active and you can
delete files, remove **both** names and import again to get a receipt.

An empty path or missing parent gives `No such file or directory (os error 2)`.
For an unprivileged user, a non-writable parent now gives
`Permission denied (os error 13)` before `File exists (os error 17)`,
even when `NAME` already exists. The existing file is untouched.
On macOS, allow eight bytes for `.staging`: with a 255-byte filename
limit, a destination name of 248–255 bytes fails with
`File name too long (os error 63)` and creates neither file.

This read-only format accepts one `map` followed only by `road` commands:
one east–west dry span with optional stairs, no relief, water, terraces,
banks or explicit site levels. A fixed `environment.minute` is fine. A
running clock fails import with `environment progression is not supported`:
the plan fingerprint is fixed at import. Keep IDs within 64 ASCII bytes,
site and span centres and road points within ±192 m, and at most 64 sites
up to 8 m per side. Source and index are each limited to 64 KiB. Allow 26
road points (including generated roads), plus 32 doorway path points.

The span and connections stay indexed. The cache holds at most two owner
pages of site plans (16 KiB encoded, 1 MiB assembled per page). Each
setup allows 16,384 page visits including cache hits, 4,096 contacts (best
terrain contact per cast plus site contacts), and 16 distinct legs by
direction and width. These limits do not bound process RSS or demonstrate
whole-map streaming.

Ticks do not read pages. In addition to the replay commands, `resident`,
`census`, `supply_plan` and `clear_motion` are available. This is not a
save format or a Highlands session. There is no rendering, editing or
crossing schema flag; `--regions --schema` describes Highlands.

## Cross a terrace

The optional plan field `"terrace":{"edge_z":-3,"stair_x":2,"steps":16}`
raises the ground north of the edge (smaller z). The single flight runs
south, 2.5 m wide, with 2–24 steps of 0.5 m run and 0.18 m rise each.
Leave a 2 m setback for sites. Roads stay on their level. Paths can join
the landings even with automatic roads off. Only the inspected `stair_link`
joins levels; a custom points trial must include its two ends consecutively
in either order. The link in this example is `[[2,-4],[2,6]]`.

```sh
{
  jq -c '{op:"map",plan:.}' scenes/hillside.json
  echo '{"op":"surface","at":[2,4.75]}'
  echo '{"op":"travel","route":{"between":{"from":"bakery","to":"mill"}},"speed":2,"width":0.6,"height":1.8}'
  echo '{"op":"step","ticks":620}'
  echo '{"op":"step","ticks":480}'
} | target/release/strategy-engine | jq -c '[.result,.elevation,.tick,.position,.status]'
target/release/strategy-engine --drive scenes/hillside.json \
  < tests/traces/hillside.jsonl > target/hillside.jsonl
```

Expect 0.18 m at the bottom tread, then a walker mid-climb at tick 620
and inside the mill at tick 1,078. The viewer trace captures that climb
and focuses on the mill at 2.88 m. Each vertical rise contributes to
distance. Wide boxes start lifting sooner to keep their leading edge
clear. This is a prescribed flight, not free movement over arbitrary steps.

To shift the flight without changing the level heights, send
`{"op":"move_stairs","x":9}`. Inspect now reports `[[9,-4],[9,6]]`.
Site setbacks, pinned roads and coordinate bounds still apply. In the
viewer, grab a tread (`pick` returns `terrain:"stairs"` and no site).
The drag follows the projected wall, independent of orbit. Run the
[stairs trace](../tests/traces/stairs.jsonl) with `--drive scenes/hillside.json`.
It checks a rejected drop near the fountain, then moves the flight to
x ≈ 9 m. The trip forecast changes from tick 1,078 to 1,213, matching
the new walk. Esc or an invalid drop restores the old flight and trial.

Replay [the roof inspector comparison](../tests/traces/landmarks.jsonl)
on the same map with `--drive`. The six captures show the mill, its plain
alternative, the restored sails, a quarter turn, a lantern and twin stacks.
At a fixed camera, restoring the sails should restore the viewport exactly.
Only the inspector hover state may differ. The plain and marked sites have
the same door, footprint and connections.

## Cross above a tunnel

Can two deliveries cross without either crew waiting? The [ridge scene](../scenes/ridge.jsonl)
starts two walkers 12 m from the crossing. The west–east road runs over
the north–south tunnel. They meet at `[0,0]` on tick 360, with body
centres at 6.12 and 1.12 m. Both arrive on tick 720 with zero wait.

```sh
cargo build --locked
bin=target/debug/strategy-engine
{
  cat scenes/ridge.jsonl
  echo '{"op":"step","ticks":360}'
  echo '{"op":"step","ticks":360}'
} | "$bin" | jq -c 'select(.agents) | [.tick,.status,.agents]'
"$bin" --drive scenes/ridge.jsonl < tests/traces/ridge.jsonl > target/ridge.jsonl
jq -r 'select(.png_base64) | .png_base64' target/ridge.jsonl |
  for name in ridge tunnel; do
    read -r png && echo "$png" | base64 -d > "target/$name.png"
  done
{ head -1 scenes/ridge.jsonl; echo '{"op":"preview"}'; } | "$bin" |
  jq -r 'select(.svg) | .svg' > target/ridge.svg
```

The [trace](../tests/traces/ridge.jsonl) pauses at the crossing. **Reveal
tunnel: ridge** hides the cap and the strip of road on it for the camera, not
for the sun, rain or movement. Look for two blue tunics, one in shadow.
**Restore: ridge** brings the cap back at the same tick. The SVG shows
the lower road dashed. For a single `capture` or `pick`, use
`"cutaway":"ridge"` to name this cap.

Append these probes to the scene in a normal session:

```jsonl
{"op":"surface","at":[0,0],"level":"ground"}
{"op":"surface","at":[0,0],"level":"ridge"}
{"op":"pick","camera":{"tilt":75,"yaw":0},"pixel":[480,300],"cutaway":"ridge"}
{"op":"shelter","at":[0,1,0]}
{"op":"shelter","at":[0,6,0]}
{"op":"sweep","from":[0,1,0],"to":[0,6,0],"size":[0.4,0.5,0.4]}
{"op":"travel","route":{"on":{"level":"ground","points":[[0,-8],[0,0],[0,8]]}},"speed":2,"width":0.6,"height":1.8}
{"op":"step","ticks":240}
```

Expect elevations 0 and 5 m, a ground pick, cover at `y=3.25` inside the
tunnel and none above. The box centre hits at 3 m. Omitting `level` at
an ambiguous sample or using bare `points` with a waypoint there is an
error. Use `on` for waypoints on a named level. At unique points the
engine can infer the level; a leg cannot change height by crossing an
edge. A ground walk must fit through the mouths or it hits rock.
On these maps `level` accompanies surface and terrain pick replies,
walks, forecasts and positioned traffic agents. Every hit from a sweep,
shelter, doorway, blocked walk or forecast also carries `level`: the
terrain surface struck or the support of the site hit. For example,
`doorway` on `west` reports `vertical.level: "ridge"` for its roof.
The hit level may differ from the walker's support. Body positions remain
`[x,y,z]`; a pick reports the actual face hit, including cliff sides.

The `spans` object maps **author-chosen IDs** to authored ridge crossings.
`ridge` is the name of this one, not a kind of terrain. `ground`
is reserved for the existing base surface. Run `target/debug/strategy-engine
< scenes/spans.jsonl` to query [two spans](../scenes/spans.jsonl): `chalk`
returns 4 m, `basalt` 6 m, and `ground` under `basalt` 0 m.
Here is the ridge plan fragment:

```json
{"spans":{"ridge":{"center":[0,0],"size":[36,12],"height":5,"clear_height":3.25,"opening_width":5,"stair_x":-7}}}
```

- Size is 16–256 m along the deck by 6–64 m along the passage. The centred opening
  must be at least 2.5 m wide, with ≥4 m of solid shoulder on each side.
  Height is 3.5–8 m. Leave ≥0.25 m of cap above the opening and more
  clearance than a 3 m body plus its floor offset (about 0.22 m).
- Use up to 16 spans on a resident map. Leave **more than 0.5 m** along
  at least one axis between a span's base and any other span's base or
  any part of a terrace (shelf, flight or landing), even at corners.
  The only exception is a [declared flush face](#walk-from-a-terrace-onto-a-deck).
  The plan compares unpadded coordinates in `f64`; exactly 0.5 m fails.
  In the drawn mesh the gap can be smaller by the rounding of the two
  facing coordinates (at most half a local `f32` spacing per face).
  Bases include any banks, stairs and bounding squares of the round road caps
  extending 2 m beyond each mouth and stair toe. Leave more than 4.5 m
  between facing mouths. A terrace **or** seeded relief can share the map.
  Keep the base out of ungraded relief bands, even on locally flat patches.
  Sites keep 2 m clear of the rim and stairs, and without an explicit
  level also keep 2 m clear of the opening. Roads with no
  declared level keep 1 m clear.
- `inspect` shows `crossings.ridge.ground` and `.upper`. Paths can join
  their ends; crossing in projection does not make a junction. Optional
  `stair_x` fits a 2.5 m wide stair on the south edge of a solid shoulder.
  On this ridge only the full `.stairs` link from `[-7,5]` to `[-7,21]` changes
  surfaces. The upper shelf owns the top edge; the lower tread owns
  each internal boundary. The toe itself (`[-7,20]`) is `ground` at 0 m.
  A walker changes to `ridge` when rising from the foot, not before.
  The same landing convention applies to terrace stairs.

To see two rocks at the same point, run the [stacked prop replay](../scenes/stacked-props.jsonl):

```sh
{
  cat scenes/stacked-props.jsonl
  echo '{"op":"capture","camera":{"target":[2.75,2.75],"yaw":0,"tilt":30,"target_y":3,"span":18}}'
} | target/debug/strategy-engine > target/stacked.jsonl
jq -c '.site_supports // .hit // .site // empty' target/stacked.jsonl
jq -r '.png_base64 // empty' target/stacked.jsonl | base64 -d > target/stacked.png
```

`inspect.site_supports` puts **high** on `pass` at 5 m and **low** on
`ground` at 0 m. Both sit at [2.75, 2.75], beside the two crossing lines.
Each through-road reserves the same 1 m setback as an authored road
on its level. Moving low to [0, 0] blocks the ground crossing; moving
high there blocks the deck crossing. Both edits are refused.
An authored road can run under a deck rock or over a ground rock in
either placement order. Roads stay on one surface: shoulders belong to
the deck, banks to ground, and only separate stair or grade links change
levels. Plots without a level keep their 2D setbacks.
The same pixel picks high, then low with the cap lifted.
The ground walk stops at low, the deck walk at high. The last sweep hits
high even though it starts outside the span. The capture shows both.
Explicit levels require dry spans without relief or a terrace. A boulder's
parcel and rock must fit their support; touching the
underside is allowed, protruding through it is not. Lifting the cap hides
rocks overlapping it from the eye, not from light, rain or walkers.

### Drag under a visible deck

Leave the cap on. Zoom in until the lower boulder is visible through
the opening. Drag it toward the road, then across the deck outline:

```sh
bin=target/debug/strategy-engine
"$bin" --drive scenes/stacked-props.jsonl <<'EOF' > target/stacked-drag.jsonl
{"op":"scroll","at":[776,380],"delta":260}
{"op":"advance","frames":100}
{"op":"drag","from":[776,447],"to":[754,447]}
{"op":"drag","from":[776,447],"to":[764,423]}
{"op":"click","label":"Reveal tunnel: pass"}
{"op":"drag","from":[776,447],"to":[764,423]}
{"op":"click","label":"Restore: pass"}
{"op":"drag","from":[776,260],"to":[784,280]}
{"op":"drag","from":[784,280],"to":[772,256]}
EOF
jq -c 'select(.selected) | [.selected,.editor_error,.world.sites[.selected].center]' target/stacked-drag.jsonl
```

The first drop would block the crossing. The second reports
`Ground hidden by span pass`. Both leave **low** at [2.75, 2.75].
Reveal the tunnel and repeat the second stroke: **low** moves to
about [2.8100, 1.8961]. Restore the cap, move **high** clear of its own
road and repeat the same 12 px left, 24 px up stroke. It ends at
[2.7192, 2.5912] on the deck.

For an explicit ground site, the pointer must clear the deck, its
shoulders and the span’s stairs. Revealing the tunnel removes only the
cap. A blocked preview leaves the last good preview in place; releasing
there restores the original layout and trial. On visible ground the grab
follows the first bank or floor hit, down the vertical bank face rather
than back across the top. Deck sites stay on their own plane past the edge;
unlevelled sites still follow visible terrain. Plot checks still apply.

At the initial view of `scenes/underpass-house.jsonl`, drag from
[868, 420] to [859, 399]. With the cap on, the house stays at [7, 4]
and traffic stays at tick 2432. Reveal the tunnel and repeat to move it
to [7.0890, 2.6256]. Run `cargo test --locked --lib drag_levelled_sites
-- --ignored` to check the opening, front face and deck before release,
then repeat with the cap lifted on both maps.

### Deliver from a house under the deck

Run the [underpass replay](../scenes/underpass-house.jsonl). To see the
street and the open door, lift the span cap but leave the roof on:

```sh
target/debug/strategy-engine < scenes/underpass-house.jsonl |
  jq -c '.paths.low // .lanes[0].manifest // .agent // .site // .terrain // empty'
{
  head -1 scenes/underpass-house.jsonl
  echo '{"op":"capture","cutaway":"pass","camera":{"size":[960,640],"target":[4,3],"target_y":1.5,"span":24,"yaw":-35,"tilt":55}}'
} | target/debug/strategy-engine | jq -r '.png_base64 // empty' | base64 -d > target/underpass.png
```

The same pixel picks the 7 m deck, then **low** on the ground. Its west
door at [4.5, 4] connects to the ground street at [0, 4], not to the deck
spur above the door. A crate travels 27 m to **store** at 2 m/s, arrives
at tick 810 and the empty carrier returns at 1,621. The second delivery
finishes at 2,432. The walker overhead arrives at 960 with or without low.

Check the selection brackets with the roofs on:

```sh
target/release/strategy-engine --drive scenes/underpass-house.jsonl <<'EOF' > target/underpass-selection.jsonl
{"op":"drag","from":[762,319],"to":[762,319]}
{"op":"capture"}
{"op":"click","label":"Reveal tunnel: pass"}
{"op":"drag","from":[865,350],"to":[865,350]}
{"op":"capture"}
EOF
jq -r 'select(.png_base64) | .png_base64' target/underpass-selection.jsonl | tail -1 | base64 -d > target/low.png
```

The first capture marks the boulder on the deck. After revealing the
tunnel, the gold corners frame the base of **low**, not the deck 7 m
above it (93 pixels higher at this zoom).

Use `"level":"ground"` for a house inside the opening. The plot, actual
assembly (including the open leaf, eaves and chimney) and 1.5 m doorstep
with a 0.5 m path radius must clear the opening walls. The roof must stay
strictly below the underside. `Span::validate` already clears a 3 m body
above the 18 cm floor and 4 cm gap. The crate carrier in `traffic.rs` is
0.8 m wide and 1.8 m tall. A south-facing door here lets a carrier in
straight but catches the loaded turn west: `forecast` names low's door
and dispatch refuses the blocked leg **only if at least one endpoint has
an explicit level**. With both sites unlevelled, a connected but blocked
trip starts and then stalls, even if the map has a span elsewhere.
Explicit deck doors remain unsupported.

Run `cargo test --locked --test terrain underpass` for the two dispatch
cases and a blocked approach. A 1 m ground boulder at [1.75, 3.75] lies
beyond the apron. Forecasting the original straight approach hits the
rock; asking for a new route between the houses takes a 29 m detour
(870 ticks). Removing the rock restores the 27 m delivery.

### Carry a crate up the span stairs

Can the north house send a crate to the west house? Run with and without
the stairs, keeping both approach roads:

```sh
bin=target/debug/strategy-engine
for edit in . 'del(.plan.spans.ridge.stair_x)'; do
  {
    head -1 scenes/ridge.jsonl | jq -c "$edit"
    echo '{"op":"supply","plan":{"crews":[{"home":"north","count":1}],"stock":[{"site":"north","good":"ore","units":1}],"requests":[{"from":"north","to":"west","good":"ore","units":1}]}}'
    if [ "$edit" = . ]; then echo '{"op":"step_census","ticks":2131}'; fi
  } | "$bin" | jq -c 'select(.result=="census" or .result=="error")'
done
```

With stairs, `supply.delivered` is 1 at tick 2,131. Without stairs the
order fails with `no road connection from north to west: no connected
stairs between ground and ridge`. No trial starts.
The [terrain tests](../tests/terrain.rs) compare the
carrier and a single walker at every tick. To watch the climb, run
`"$bin" --drive scenes/ridge.jsonl < tests/traces/climb.jsonl`.
The [trace](../tests/traces/climb.jsonl) clears the two-way trial,
selects **north → To west**, zooms out to include the landing and
captures the walker on the lower treads at tick 1,400.

At tick 360, a fresh Metal `capture` at 916 × 740 with the default 44 m
span used 229,408 static mesh bytes (14,760 terrain, 14,456 ribbons, 200,192
sites), 12 draws and 208 dynamic bytes. The shoulders use the shared rock
finish; the cap masonry and treads use stone. Lifting the cap reduced camera
triangles from 9,772 to 9,726; the shadow pass kept all 9,772.
Measure fresh draws rather than cached viewer frames:

```sh
{
  cat scenes/ridge.jsonl
  echo '{"op":"step","ticks":360}'
  echo '{"op":"capture","camera":{"size":[916,740]}}'
  echo '{"op":"capture","camera":{"size":[916,740]},"cutaway":"ridge"}'
} | target/debug/strategy-engine | jq -c 'select(.stats) | [.backend,.stats]'
```

### Turn a ridge a quarter turn

Can the north crew cross the west road without joining it? In
[the turned scene](../scenes/turned-ridge.jsonl), set `orientation` on
the span, not the roads. It names the **deck** axis. Omit it for
`east_west` (also omitted on save). `north_south` puts the passage on
the east–west axis. Both use `size: [length along deck, depth along passage]`
and world `[x,z]` coordinates. The turned ridge rejects `stair_x`,
`west_bank` and `east_bank`. Turning the span does not turn the sites
or the road points for you.

```sh
bin=target/debug/strategy-engine
{
  cat scenes/turned-ridge.jsonl
  echo '{"op":"inspect"}'
  echo '{"op":"step","ticks":360}'
  echo '{"op":"pick","camera":{"yaw":90,"tilt":75},"pixel":[480,300]}'
  echo '{"op":"pick","camera":{"yaw":90,"tilt":75},"pixel":[480,300],"cutaway":"ridge"}'
  jq -nc 'null,"ridge" | {op:"capture",cutaway:.,camera:{yaw:-60,tilt:54,span:46,target_y:3,size:[1104,800]}}'
  echo '{"op":"step","ticks":360}'
} | "$bin" > target/turned.jsonl
jq -c '.crossings.ridge // (if .agents then [.tick,.agents] elif .result=="pick" then [.level,.elevation] else empty end)' target/turned.jsonl
jq -r 'select(.png_base64) | .png_base64' target/turned.jsonl |
  for name in turned-ridge turned-tunnel; do
    read -r png && printf '%s' "$png" | base64 -d > "target/$name.png"
  done
```

`ground` runs from `[-7,0]` to `[7,0]`; `upper` runs from `[0,-3.5]`
to `[0,3.5]`. Both roads explicitly visit `[0,0]`. At tick 360 the
walkers share that point, 5 m apart vertically. Compare the
[intact ridge](../scenes/turned-ridge.jpg) and
[revealed tunnel](../scenes/turned-tunnel.jpg). The centre pick changes
from `ridge` at 5 m to `ground` at 0 m. The shadow stays; both walkers
arrive on tick 720 without waiting.

To exercise **Reveal tunnel: ridge** and **Restore: ridge** in the viewer,
look down the passage first so the near shoulder won't hide the walker:

```sh
{
  echo '{"op":"key","key":"Q","hold":43}'
  echo '{"op":"advance","frames":60}'
  cat tests/traces/ridge.jsonl
} | "$bin" --drive scenes/turned-ridge.jsonl > target/turned-drive.jsonl
```

### Put two roads through the same vertex

One road has one `level`: `ground` or a span ID. With spans, the plan,
**Copy map JSON** and `inspect` store each road as
`{"level":"ridge","points":[[-9.25,0],[0,0],[9.25,0]]}`.
`generated_roads` and non-null `paths` use the same shape: the level
covers **every** vertex. Use the object as the value of `on` for an
explicit walk. Without spans these entries stay point arrays on ground.

Old plans such as [ridge](../scenes/ridge.jsonl) use bare point arrays.
Like `road` without `level`, they are accepted under the old rule: keep
the whole ribbon clear of rims, openings and flights. That makes its
surface unique; resolve it once on entry and save the ID. A crossing
needs an explicit level even if **both ends** are unambiguous. Ground
roads may pass through the opening but not rock or stairs. A deck road
must keep its centre line 1 m inside the deck, including its ends.
Both `road` and `map` reject a bad level or segment without changing the trial.

```sh
bin=target/debug/strategy-engine
{
  head -1 scenes/ridge.jsonl
  cat tests/terrain/layered-roads.jsonl
  tail -1 scenes/ridge.jsonl
} > target/layered-roads.jsonl
"$bin" --drive target/layered-roads.jsonl < tests/traces/ridge.jsonl > target/layered-drive.jsonl
{
  cat target/layered-roads.jsonl
  echo '{"op":"route","from":"north","to":"east"}'
  echo '{"op":"step","ticks":360}'
  echo '{"op":"step","ticks":360}'
} | "$bin" | jq -c 'if .via then [.via[] | select(.at == [0,0])] elif .agents then [.tick,.arrived,[.agents[].level]] else empty end'
```

The [two edits](../tests/terrain/layered-roads.jsonl) pin `deck` and
`tunnel`. Check **Roads · Level**, **Hold convoy** → **Avoid** and
**Reveal tunnel: ridge**. Only the paint over the opening lifts with
the cap. At tick 360 the walkers share `[0,0]` on different surfaces;
both arrive at 720. The `north` → `east` route visits that vertex on
`ground`, climbs from `[-7,21]` to `[-7,5]`, then visits it on `ridge`.
The [delivery test](../tests/terrain/roads.rs) checks ore arrives on
tick 2,551 and that removing the stairs breaks the connection.

`route` returns `via: [{at,level}, …]` between door thresholds. Pass
that array as `route.via` to `forecast` or `travel`. Unlike `between`,
this omits the half metre **inside** each building. It is an itinerary,
not a clearance test: body width, contacts and the expanded 4,096-point
profile limit are checked when forecasting or walking.

### Deliver across a level rim

Can the west house send a crate east without stairs or a wait for traffic
below? The [grade scene](../scenes/grade.jsonl) puts a 16 m deck between
two flat ground terraces. Here is the west end of `spans.pass`:

```json
{"west_bank":{"length":11,"height":5,"link_z":0}}
```

- `west_bank` and `east_bank` extend **ground**, not the named deck,
  outward by `length` (2–256 m) for its full north–south depth. Each is
  one solid, horizontal slab. Its height must match the deck within
  0.000001 m inclusive; the engine uses the deck height on both sides.
  The whole bank counts towards base clearance and must fit on flat land.
  There is no link to a slope, hole, water or unsupported rim. These are
  finite terraces, not extensions of the plan’s north shelf or relief.
- `link_z` is a world coordinate at least 1 m inside both north and south
  edges. Omit it to keep the bank but close that end. The full 2 m wide
  strip and both landing caps must fit. Equal elevations alone never
  open a rim. Omit the banks for the original span format.
- In `inspect`, `crossings.pass.west` is `[[-9,0],[-7,0]]`: ground first,
  then deck, 1 m back on either side. Use both points, in either order,
  as one straight leg. The **deck owns the rim** at x = −8; likewise x = 8
  on the east. `surface`, picks and motion use this same boundary.
- Use the exact landing coordinates from `inspect`. To tolerate merged
  network endpoints, a point less than 0.0000001 m from a landing also
  matches. This does **not** move the crossing: the inserted rim point
  stays at `link_z` so even a 2 m body fits the declared strip at the rim.
  An offset approach can add a tick. For example, on the west link above,
  `[[-9,0.00000005],[-7,0.00000005]]` goes through `[-8,0]` and takes
  61 ticks at 2 m/s instead of 60. Forecast and travel use the same path.
- Stop each road at its own landing. The span supplies the 2 m connecting
  stroke, like a stair link but flat. Keeping one level per road lets
  junctions, doorway paths and paint use the existing single-surface
  rules. Only the matching ends can join; the link has no mid-strip exit.

```sh
bin=target/debug/strategy-engine
{
  cat scenes/grade.jsonl
  echo '{"op":"route","from":"west","to":"east"}'
  echo '{"op":"step","ticks":120}'
  echo '{"op":"step","ticks":240}'
  echo '{"op":"step","ticks":240}'
  echo '{"op":"step","ticks":120}'
} | "$bin" | jq -c 'if .via then .via elif .agents then [.tick,.agents,.lanes[0].manifest] else empty end'
sed 's/: ridge/: pass/g' tests/traces/ridge.jsonl |
  "$bin" --drive scenes/grade.jsonl > target/grade-drive.jsonl
```

The carrier stays at one height. Its centre is on `pass` for ticks
120–600 inclusive and `ground` otherwise while walking. At 360 both
walkers are at `[0,0]`, 5 m apart vertically. **Reveal tunnel: pass**
lifts the cap and its paint, not the road at either rim. Both walkers
arrive without waiting and the crate is delivered at 720. Replaying
`via` from threshold to threshold takes 690 ticks. The [test](../tests/terrain/grade.rs)
compares both directions with stepped `between` and traffic on every tick.
The local verification pass also compares the reported level with `surface`
at each sampled position on 16,392 seeded grade routes, including stops
on the rim. Run the larger
262,152-route sweep with
`cargo test --release --test terrain sampled_levels -- --ignored --nocapture`.

Try these commands after the first line of `scenes/grade.jsonl`:

```jsonl
{"op":"surface","at":[-9,0]}
{"op":"surface","at":[-8,0]}
{"op":"forecast","route":{"via":[{"at":[-9,0]},{"at":[-7,0]}]},"width":0.6,"height":1.8,"speed":2}
{"op":"forecast","route":{"via":[{"at":[-9,0]},{"at":[-8,0]}]},"width":0.6,"height":1.8,"speed":2}
```

Both points are 5 m high, but the first belongs to `ground` and the rim
to `pass`. The complete crossing arrives on `pass` at tick 60. Stopping
at the rim instead of the deck landing fails with `no connection`
(nonzero batch exit).

Close just the west end. Expect `no road connection from west to east`
and a nonzero batch exit, even with both ground roads still present:

```sh
{
  head -1 scenes/grade.jsonl | jq -c 'del(.plan.spans.pass.west_bank.link_z)'
  echo '{"op":"route","from":"west","to":"east"}'
} | "$bin"
```

### Turn a bank delivery

The [turned delivery](../scenes/turned-grade.jsonl) uses `orientation: "north_south"`,
`north_bank` and `south_bank`. Use world `link_x` instead of `link_z`, at least
1 m in from either side. For this 12 m wide deck, even x = ±5 fits on
a 2 m long bank. Don't mix end names or link axes. The deck owns both
rims at z = ±8.

```sh
bin=target/release/strategy-engine
{
  cat scenes/turned-grade.jsonl
  echo '{"op":"inspect"}'
  echo '{"op":"step","ticks":360}'
  echo '{"op":"capture","camera":{"yaw":-60,"tilt":54,"span":46,"target_y":3,"size":[1104,800]}}'
  echo '{"op":"step","ticks":360}'
} | "$bin" > target/turned-grade.jsonl
jq -c '.crossings.pass // (if .agents then [.tick,.agents,.lanes[0].manifest] else empty end)' target/turned-grade.jsonl
jq -r 'select(.png_base64) | .png_base64' target/turned-grade.jsonl | base64 -d > target/turned-grade.png
```

`north` is `[[0,-9],[0,-7]]`, `south` is `[[0,9],[0,7]]`. At tick 360
the [carrier crosses above the west road](../scenes/turned-grade.jpg)
at the same point as the lower walker. Both arrive at 720 without waiting;
the manifest shows one crate delivered.

Close each link separately. Both batches below should exit nonzero:
the landing is still `ground` at 5 m, but there is no road connection
from north to south.

```sh
for bank in north_bank south_bank; do
  {
    head -1 scenes/turned-grade.jsonl | jq -c --arg b "$bank" 'del(.plan.spans.pass[$b].link_x)'
    echo '{"op":"surface","at":[0,-9]}'
    echo '{"op":"surface","at":[0,9]}'
    echo '{"op":"route","from":"north","to":"south"}'
  } | "$bin"
done
```

### Walk from a terrace onto a deck

In [terrace-rim](../scenes/terrace-rim.jsonl), `pass.north_terrace_x: 1`
connects the plan's 20-step shelf to the north end of a `north_south`
deck. The faces must meet exactly, with no gap or overlap. Use the shelf
height (3.6 m here). Both the decimal height and `steps × 0.18` are
accepted; the physical top uses the latter on both sides.

Keep the link at least 1 m inside each side of the deck. No north bank
or span stairs. Only the deck's north face may touch the shelf; all
other base clearances still apply, including the terrace stairs.
`inspect.crossings.pass.north` is `[[1,-9],[1,-7]]`, ground first.
End each road at its landing. A road may neither cross this face nor
run along it. Within the face width, a vertex or parallel segment within
`1e-8` m of a landing line counts as touching it, matching the network’s
join tolerance. Only an endpoint at the exact landing is allowed; a road
1e-6 m farther out can run parallel without joining. A skew segment cannot
join mid-segment. Starting at `[-5,-9.000000000001]` is also refused:
inside the face width the starting vertex itself counts as contact.
Only the complete landing pair transfers a walker.

For a straight approach to the landing, measure the largest gap from the
landing line **inside the face width** (x = −6 to 6). A road that stays
within `1e-8` m over that whole stretch runs along the rim, even if its
far endpoint is outside the tolerance.
Try these ground roads after the first line of `scenes/terrace-rim.jsonl`:

```jsonl
{"op":"road","id":"lane","level":"ground","points":[[-7,-9],[1,-9]]}
{"op":"road","id":"lane","level":"ground","points":[[-7,-9.000000000001],[1,-9]]}
{"op":"road","id":"lane","level":"ground","points":[[-7,-11],[1,-9]]}
```

The first two fail with `end the road at the north terrace landing of span pass`.
The third returns `applied`. Moving the start to `[-100,-9.00000002]`
instead fails: only the last 7 of 101 horizontal metres lie inside the
face, so the gap there is at most `2e-8 × 7/101` m (about `1.39e-9` m).

```sh
bin=target/release/strategy-engine
{
  cat scenes/terrace-rim.jsonl
  echo '{"op":"step","ticks":120}'
  echo '{"op":"pick","camera":{"target":[1,-8.000001],"target_y":3.6,"yaw":90,"tilt":75,"span":16,"size":[64,64]},"pixel":[32,32]}'
  echo '{"op":"pick","camera":{"target":[1,-8],"target_y":3.6,"yaw":90,"tilt":75,"span":16,"size":[64,64]},"pixel":[32,32]}'
  echo '{"op":"pick","camera":{"target":[1,-7.9999995],"target_y":3.6,"yaw":90,"tilt":75,"span":16,"size":[64,64]},"pixel":[32,32]}'
  echo '{"op":"capture","camera":{"yaw":-38,"tilt":54,"span":46,"target_y":3,"size":[1104,800]}}'
  echo '{"op":"move_stairs","x":1}'
  echo '{"op":"step","ticks":600}'
} | "$bin" > target/terrace-rim.jsonl
jq -c 'if .agents then [.tick,.agents,.lanes[0].manifest] elif .result=="pick" then [.level,.terrain,.ground,.elevation] else .error // empty end' target/terrace-rim.jsonl
```

Expect a **nonzero** batch exit for the rejected stair move. At [tick
120](../scenes/terrace-rim.jpg), the walker is on `pass` at `[1,-8]`.
The three picks look along the rim. Expect `ground`/`terrace` at `[1,-8.000001]`,
then `pass`/`span` both on the edge at `[1,-8]` and at `[1,-7.9999995]`.
All three hit at about 3.6 m. A 1 cm box sweep overlaps both sides; it is
not a point probe. The same trial delivers one crate at tick 720.

The pixel aim is the point at ray parameter `t = 1`. If that is the
first hit, consider only visible slabs that the ray enters at `t = 1`.
Prefer a footprint containing the aim, then the deck on a shared rim.
If only the edge clips, report the point on that face instead of a
point just outside it. A top hit reports the slab’s height, so a centre
aim at `[1,-8]`, `target_y: 3.6`, yaw 0°, tilt 30° and span 44 m gives
`pass`/`span` at `20 × 0.18` = `3.5999999999999996` m. Aiming one
`f64` step north at the exact top gives `ground`/`terrace` instead.

At other depths the reported point is reconstructed from the ray.
An oblique ray aimed just above **or below** the top can still give
a different owner from `surface` at the rounded coordinates. Try this:

```jsonl
{"op":"pick","camera":{"target":[-6,-8],"target_y":3.6,"yaw":22,"tilt":75,"span":4,"size":[100,100]},"pixel":[50,50]}
{"op":"surface","at":[-6,-8]}
```

The aim is about `4.4e-16` m high, enough to land about `1e-16` m
north of the rim. `pick` reports `ground`/`terrace` at elevation
`3.599999999999998`, but even `f64` rounds the reported Z back to −8.
`surface` at that point returns `pass`/`span`.

A ray just beyond the shelf can hit a vertical face later. A stair
also has a visible front face above its walkable toe. Compare each
pick with `surface` at the reported point:

```sh
{
  head -1 scenes/terrace-rim.jsonl
  echo '{"op":"pick","camera":{"target":[6.0000000000002665,-7.999999999999998],"target_y":3.5999999999999996,"yaw":95,"tilt":30,"span":44,"size":[100,100]},"pixel":[50,50]}'
  echo '{"op":"surface","at":[6.000000000000014,-7.999999999999975]}'
  head -1 scenes/ridge.jsonl
  echo '{"op":"pick","camera":{"target":[-7,20],"target_y":0.1,"yaw":0,"tilt":30,"span":44,"size":[100,100]},"pixel":[50,50]}'
  echo '{"op":"surface","at":[-7,20]}'
} | target/debug/strategy-engine
```

The first ray hits `pass`/`span` just after the aim (`t ≈ 1.0000000000000027`).
The reported X of `6.000000000000014` falls outside the wall at X = 6,
where `surface` returns `ground`. In the second case the two queries
intentionally name different owners: `pick` sees `ridge`/`stairs` at
0.1 m on the riser; `surface` gives the walking support at the toe,
`ground` at 0 m.

### Retry a terrace landing

Can the shelf still send a crate south when the shortest road would run
along the shared face? Remove the pinned roads and move the two houses:

```sh
{
  head -1 scenes/terrace-rim.jsonl | jq -c '.plan |= (
    .auto_roads = true | .roads = {} | .spans.pass.north_terrace_x = -5 |
    .sites.north.center = [-8,-13.25] | .sites.south.center = [-12,9])'
  echo '{"op":"inspect"}'
  tail -1 scenes/terrace-rim.jsonl
  echo '{"op":"step","ticks":900}'
} | target/release/strategy-engine | jq -c '.generated_roads // .agents // empty'
```

The 3 m shortcut east to `[-5,-9]` is forbidden. Look for a 4 m road
west from `[-8,-9]` to the stair at `[-12,-9]` and arrival at tick 806.
After a rim rejection, `auto_roads` tries the nearest landing it can reach
directly on the same level without hitting an obstacle or violating a rim.
The retry competes at the full distance to that landing, keeping the
site's original tie order. If no landing qualifies, omit the connector.
Only shorten a winning retry: promoting a shorter join earlier can
divert the next house away from the only road to another landing. The
[four-house test](../tests/terrain/turn.rs) checks arrival at tick 482.

How much of the road to the stair still needs building? Give the shelf
a 5 m spur from the landing:

```sh
{
  head -1 scenes/terrace-rim.jsonl | jq -c '.plan |= (
    .auto_roads = true | .terrace.stair_x = -18 |
    .spans.pass.north_terrace_x = -5 | .sites.north.center = [-8,-13.25] |
    .sites.south.center = [-18,9] |
    .roads = {spur:{level:"ground",points:[[-18,-9],[-13,-9]]}})'
  echo '{"op":"inspect"}'
  tail -1 scenes/terrace-rim.jsonl
  echo '{"op":"step","ticks":1000}'
} | target/release/strategy-engine | jq -c '.generated_roads // .agents // empty'
```

Look for `[[-8,-9],[-13,-9]]`, not a 10 m road duplicating the spur.
The crate still arrives at tick 986. A detached spur at `[[-13,-9],[-13,-11]]`
would strand the delivery, so the retry runs all the way to the stair.

For each segment serving the landing, try the nearest point on that
segment. A join must be visible, rim-safe, on the same level and strictly
shorter than the straight retry. Ties keep the landing, then the first
road in build order. Finish the full roads first so even later entrances
compete against the same roads as before. Shorten in build order using
only earlier roads. **Existing plans can generate different roads.**
A feeder can touch the landing and then return to the retry elsewhere.
Check every segment, including later roads. Keep the full retry if the
part being removed might contain a junction, unless earlier pavement
already covers it. In the [generated feeder test](../tests/terrain/turn.rs),
joining `r2` at `[-23.25,-11]` passes the door checks but loses the
junction with `s4`'s feeder at `[-32,-9]`. Keeping the full road limits
`b1` → `s4` to 40.355 m instead of 65.293 m, measured horizontally
between doors.

**Extra walking must not exceed pavement saved.** For a direct retry
of length D, a join of length J and a walk of length F along existing
roads to the landing, require `J + F - D <= D - J`. With no lost junctions
a shortest path can replace that stretch at most once.

A door can still move along the retry. Reserve half the unused allowance
`2(D - J) - F` for each end of a trip. Charge the change in distance
along the retry, the increase in approach length and up to 0.75 m for
the door swing. If either projection needs a detour, changes roads away
from a shared junction or exceeds its allowance, keep the full roads
on that level. This bounds the extra route length for **any** door pair
or door to landing by the total new pavement saved on the plan. It is
a horizontal centre-line distance bound, not a guarantee about ticks or traffic.

In the [returning feeder test](../tests/terrain/turn.rs), the door
allowance alone rules out joining `h` at `[-26,-19]`: the shelf
door is charged 1.290 m against a 0.338 m limit. Even if feeders
were exempt from the junction check, `c` would still arrive at tick
1,278 after 42.6 m, not tick 1,759.

- The oblique join at `[-17,-12]` saves only 0.513 m (`10 - √90`)
  but adds 2.649 m (`√90 + √10 - 10`). Build the full 10 m instead.
- Bend the 5 m spur into a U with two 2.5 m sides. Exactly 5 m of
  extra walking is allowed: arrival at tick 1,136. At 2.501 m per side
  the retry goes straight to the stair again: tick 986.
- The [deck test](../tests/terrain/turn.rs) joins the existing road via
  `[3,-8]` and arrives at tick 1,139. **The same plan, including that
  road**, took 1,088 ticks on the previous build with the full retry.

The router keeps its reverse search and corner budget until a road is
added. A new segment farther away than the rejected shortcut can't beat
that first choice. A tie reopens it: roads precede portals. Using just
the full price as the cutoff can repeat a failed solve without changing
the roads; the solve count below catches that extra work.

```sh
cargo test --locked --lib rim_retries_share_the_unchanged_road_set -- --nocapture
cargo test --locked --test terrain terrace_rim_retry_
```

On the eight-house shelf, expect five 24 m links and three 6 m links
without overlap: at most eight routers, ten solves, seven feeder checks
and 416 point-to-segment projections during generation. The two-house
tie needs two routers, three solves, no feeder checks and 32 projections.

Each retry landing classifies an earlier stroke at most once. Record
where it touches the landing, or where a generated branch ends on an
earlier feeder and how far remains from there. A single pass along a
stroke gives the walking distance from each projection without a graph
search. This is a known walk, not necessarily the shortest one. We don't
follow arbitrary chains of authored roads. Checking branch ends against
earlier strokes, scanning for junctions and comparing doorstep projections
before and after shortening can still take quadratic work on one landing.

### Decimal terrace faces

An exact binary match still wins. If the centre Z and length are both
whole centimetres, the declared terrace edge may also match their exact
centimetre difference (centre minus half the length). Only this attached
face uses the declared edge. The free south bank still uses the binary
sum, hence the long decimals for its road ends below.

```sh
{
  head -1 scenes/terrace-rim.jsonl | jq -c '
    .plan.terrace.edge_z = -7.9 |
    .plan.spans.pass.center = [0,0.2] |
    .plan.spans.pass.size = [16.2,12] |
    .plan.roads.north_lane.points[1] = [1,-8.9] |
    .plan.roads.deck.points = [[1,-6.9],[1,0],[1,7.299999999999999]] |
    .plan.roads.south_lane.points[0] = [1,9.299999999999999]'
  echo '{"op":"surface","at":[1,-7.9]}'
  echo '{"op":"pick","camera":{"target":[1,-7.9],"target_y":3.6,"yaw":90,"tilt":75,"span":10,"size":[100,100]},"pixel":[50,50]}'
  echo '{"op":"route","from":"north","to":"south"}'
} | target/release/strategy-engine
```

Expect `applied`, then both `surface` and `pick` on `pass` (`span`) at
Z = −7.9. Change only pixel X to 50.000001 to hit `ground` (`terrace`)
0.0000001 m north of the line. The route crosses
from `[1,-8.9]` on ground to `[1,-6.9]` on `pass`. Changing `0.2` to
`0.204` rejects the map: a real 4 mm gap is not a rounding error.

## Capture a view

Append these lines to a running market scene to compare two views of the
same approach. No command changes the camera of a subsequent request.

```jsonl
{"op":"capture","camera":{"target":[-6,1],"span":22,"yaw":0,"size":[800,600]}}
{"op":"capture","camera":{"target":[-6,1],"span":22,"yaw":90,"size":[800,600]}}
```

All camera fields are optional. The defaults are shown in `--schema`.

- `target` is the [x,z] at image centre. Set `target_y` (−16 to 16 m,
  default 0) to aim above or below the base plane, for example at a riverbed.
  `yaw` orbits that point in degrees. At 0° north is up;
  at 90° the camera looks from the east.
- `span` is the image width in metres (4–512). Increase it to zoom out.
  The view tilts further down as it widens unless you supply `tilt`
  (30–80° below horizontal).
- `size` sets width and height in pixels (64–2048 each).

The reply contains `result: "capture"`, the resolved `camera`, the wgpu
`backend`, `stats` and `png_base64`. Decode the last field as standard base64, or use
the [shell example](../README.md#capture-the-same-layout-in-3d). Read stdout
while submitting commands: a PNG reply can exceed the OS pipe buffer.
Only capture opens a graphics device. An unavailable adapter is an error,
not an empty picture. In Rust, use `Session::execute` for commands and
`session.world.snapshot()` for a GPU-independent layout.

### Set a resident weather preset

Can a delivery keep its place when the wind and rain settings change?
Start with a calm, dry preset, then replace it at tick 43.

```sh
{
  head -1 scenes/production.jsonl | jq -c '.plan.environment.weather={seed:0,wind_cm_s:[0,0],rain_permille:0}'
  tail -n +2 scenes/production.jsonl
  echo '{"op":"step","ticks":43}'
  echo '{"op":"fingerprint"}'
  echo '{"op":"set_weather","weather":{"seed":7,"wind_cm_s":[-800,800],"rain_permille":1000}}'
  echo '{"op":"fingerprint"}'
  echo '{"op":"inspect"}'
  echo '{"op":"step","ticks":1}'
} | target/release/strategy-engine | jq -s '
  [.[] | select(.result=="fingerprint")] as [$a,$b] |
  [$a.tick,$b.tick,($a.sections.plan!=$b.sections.plan),
   (($a.sections|del(.plan))==($b.sections|del(.plan))),
   .[-2].environment.weather,.[-1].tick]'
```

Expect `43, 43, true, true`, the new preset and `44`. Only the `plan`
section and combined fingerprint change. No time passes during the edit.

Opt in with a complete `environment.weather` object. `wind_cm_s` is
`[east,south]` in centimetres per second, each integer from −800 to 800.
`rain_permille` is an integer from 0 to 1000. `seed` is a required unsigned
32-bit integer reserved for later variation; nothing samples it yet.
There is no weather clock. Wind changes the [rain probe's direction](#reverse-wind-across-a-roof),
not pictures, sound, movement or river flow. Neither the seed nor
`rain_permille` switches the [host rain fixture](#sample-vertical-rain-at-a-cutaway) on or off.

`set_weather` replaces all three fields or refuses the entire edit. On a
map without a preset it returns `set_weather requires a map with environment.weather`.
Zero wind and zero rain still count as configured. Re-sending the inspected
plan as `map` keeps the preset. `reset`, `generate` and a new map without it
return to unconfigured weather. Omit the field rather than passing `null`.
`--regions` rejects resident `map` and `set_weather` commands. `--drive` has
its own action set and rejects both commands on every input, including
resident scenes.

The saved form (`seed`, `wind_cm_s`, `rain_permille` and the `weather.v1`
suffix) was confirmed by the owner on 2026-12-21.
Fingerprint v2 appends the length-prefixed label `weather.v1` after the
plan's site-level pairs, then seed (u32), east and south (i16 each) and rain
(u16), all little-endian. Unconfigured plans append no bytes.

The preset in #194 changed the protocol.
The command and journal schemas gain `weather` and `set_weather`; unknown
operations and unknown environment fields now list the additional names.
Wind-driven rain adds no further schema changes.

### Set resident time

Keep the roofs on. Can you follow the same road and find the mill as the
shadows shift? `set_time` takes an **integer civil minute since
midnight, 0 through 1439 inclusive** (00:00–23:59). The clock stays fixed
unless the plan [opts in](#advance-time-with-a-trial). Start at walk tick
180 and compare the same view at noon, dusk, night and noon again:

```sh
{
  cat scenes/walk.jsonl
  echo '{"op":"capture"}'
  echo '{"op":"set_time","minute":1020}'
  echo '{"op":"capture"}'
  echo '{"op":"set_time","minute":1320}'
  echo '{"op":"capture"}'
  echo '{"op":"step","ticks":0}'
  echo '{"op":"set_time","minute":720}'
  echo '{"op":"capture"}'
} | target/debug/strategy-engine > target/daylight.jsonl
jq -s '[.[] | select(.result=="capture")] | [.[0]==.[3], (map(.png_base64) | unique | length)]' target/daylight.jsonl
```

Expect `[true,3]` and the same motion at tick 180. The command returns
`applied` and changes illumination only. Routes, the live trial, shelter and
driven rain probes are unchanged. Invalid times are errors, never clamped;
the previous plan and trial survive a rejected edit or map load.

Run `cargo test --locked --test agents daylight` to check the saved
environment and `set_time` schemas. Both advertise integers from 0 to
1439. Both `map` and `set_time` reject `"600"` but accept `600`.
The decoder rejects the string before `Session::execute`. On Ridge at
tick 120, compare `inspect` and `fingerprint` before and after each
rejection. Both replies must match and one more step must reach tick 121.

The session samples daylight once per prepared frame, before choosing
which walkers can cast shadows into view. Does drawing change the trial?
Replay Town at 10:00, with and without a capture after each step:

```sh
{
  head -n 1 scenes/town.jsonl
  echo '{"op":"set_time","minute":600}'
  tail -n +2 scenes/town.jsonl
  for tick in 60 120; do
    echo '{"op":"step","ticks":60}'
    echo '{"op":"capture"}'
    echo '{"op":"fingerprint"}'
  done
} > target/town-draw.jsonl
grep -v '"op":"capture"' target/town-draw.jsonl | target/debug/strategy-engine > target/no-draw.out
target/debug/strategy-engine < target/town-draw.jsonl | grep -v '"result":"capture"' > target/draw.out
cmp target/no-draw.out target/draw.out
```

Expect no output from `cmp`: all other replies, including fingerprints
at ticks 60 and 120, match byte for byte. Repeat at 720 and 840.

The saved plan contains `"environment":{"minute":600}` at 10:00. Missing
`environment` or a missing saved `minute` means noon (720). Omit the
default environment on save. The command still requires `minute`.
**Copy map JSON** or
the full viewer `world` preserves the setting, not a running trial. Replay
the commands for that. `reset` and a new `generate` start at noon;
**Reset layout** restores the opened scene, including its time, trial
and initial road closure, if any.
SQLite surveys and `--regions` remain noon-only: neither protocol accepts
`set_time` or `map`. The streamed caster coverage proof is still for noon.

**F6** opens or hides the time controls. Use the presets, slider or
one-minute buttons. The [viewer replay](../tests/traces/daylight.jsonl)
uses the same controls as the window:

```sh
target/debug/strategy-engine --drive scenes/walk.jsonl \
  < tests/traces/daylight.jsonl | jq -c 'select(.png_base64) | [(.world.environment.minute // 720), .motion.tick]'
```

Expect minutes 720, 600, 840, 1020, 1320, 720, all at tick 180. In a paused viewer
the release frame redraws once without a static upload. The following
layout returned by `click` is already cached (zero draws). A standalone
`capture` still builds its own geometry. The lighting key uses the same
frame snapshot for traffic, culling, shadows and shading.

#### Advance time with a trial

Can the same walker reach the mill at the same time on a 30 Hz and a
144 Hz display? Add `"progression":{"rate":901}` inside a resident plan's
`environment`. The rate is civil seconds per simulated second (integer
1–65,535; 1 means real time while playing). Each accepted 60 Hz tick adds
that many sixtieths of a civil second. Carry every 3,600 into a minute,
wrap at midnight and save the unused `remainder` (0–3,599, initially 0).
`set_time` sets the exact minute and clears the remainder, not the rate.

```sh
{
  cat tests/progression.jsonl
  echo '{"op":"step_census","ticks":60}'
  echo '{"op":"inspect"}'
} | target/debug/strategy-engine | jq 'select(.result=="snapshot") | .environment'

for hz in 30 144; do
  printf '%s\n' '{"op":"key","key":"F6"}' '{"op":"key","key":"P"}' \
    "{\"op\":\"advance\",\"frames\":$hz}" '{"op":"capture"}' |
    STRATEGY_DRIVE_HZ=$hz target/debug/strategy-engine --drive tests/progression.jsonl |
    jq 'select(.png_base64) | [.traffic.tick,.world.environment]'
done
```

Expect tick 60 at 10:15: the [two-door replay](../tests/progression.jsonl)
starts at minute 599, and 3,550 + 60 × 901 = 16 × 3,600 + 10. Both displays
and the headless step save minute 615, rate 901 and remainder 10.
The first arrival takes 690 ticks. A one-walker trial stops there even
if asked for 3,600. With four walkers the clock keeps running between
departures because the trial still takes ticks.

Run `cargo test --locked --lib daylight_clock_ -- --ignored --test-threads=1`
with a graphics adapter to inspect the triggering paint. With **F6** open,
press **N** or release **+1 N**. Tick 1 shows 10:00, not 09:59, before
the driver's next repaint. With **F4** and **Play** on, a second layout
pass at tick 1 keeps the first pass's exact step time once. The next
paint at the same virtual time has no step to report.
When a daylight preset, the **±1m** buttons or the slider changes the time,
the heading now shows the new time rather than the old one on that same
paint; protocol replies never end on that paint.

Only `step` and `step_census` contribute, including those issued by Play
and single-step. No trial, no ticks. Pausing, closing the program, reads,
captures and rejected commands add nothing. Replacing a trial preserves
the clock. Opening a copied map resumes the saved phase on the next trial;
**Reset layout** restores the opened phase. The [fingerprint](#compare-two-deliveries)
includes the phase and rate in `plan` because both survive trial replacement.
Only opted-in plans change encoding: a reserved minute (65,535), rate and
remainder precede the minute, all u16 little-endian. Fixed plans still
hash just the minute here. Streamed sessions accept no progression.

On Metal at 44 m (916 × 740), that first second drew 30 of 30 frames
and 60 of 144. Each redraw used 8 draws, 8,664 triangles and 176 dynamic
bytes (144 for the scene, 32 for the walker). Start instead at tick 690:
at 60 Hz the next second drew only 15 changed lights, each 6 draws,
8,448 triangles and 144 bytes. No static upload in either interval.
The scene cache ignores the remainder; a cached frame uses zero scene
draws and upload bytes. These counts exclude UI and PNG readback.

#### Check the queue at night

The [schedule](../src/environment.rs) is **provisional**, not an approved
look or a calendar. Interpolate linear RGB and horizontal metres per metre
of rise. Keep 10:00–14:00 unchanged. Fade the sun from 14:00 to 18:00,
holding its elevation at 15° from 17:00 (Dusk). Only while the direct
key is zero, 18:00–19:00, turn the light direction to the moon. Fade it
in by 20:00. Night (22:00) uses option B: ambient floor (.085,.108,.150),
moon (.16,.19,.23), elevation 53°, azimuth 46° from +Z towards +X.
Reverse the sequence from 04:00, with the morning azimuth and Dawn at
07:00. Check all 1,440 minute transitions, including midnight: ≤.00384
direct and ≤.0018 ambient per channel, ≤.38° turn when lit, ≤3.6° when
both keys are zero. Morning blue has the steepest ambient change:
(.58 − .15) / 240 ≈ .001792 per minute. No second pass, map or local light.

```sh
{
  cat scenes/town.jsonl
  echo '{"op":"step","ticks":900}'
  for m in 720 1020 1320; do
    printf '{"op":"set_time","minute":%s}\n' "$m"
    echo '{"op":"capture","camera":{"target":[-58,-50],"target_y":1,"span":36,"yaw":-19,"tilt":45,"size":[1440,900]}}'
  done
} | target/release/strategy-engine > target/queue.jsonl
cargo test --locked --lib -- --ignored --test-threads=1 --nocapture daylight_moon_contrast daylight_low_sun_contacts
```

For Ridge use `scenes/ridge.jsonl`, 360 ticks and only `size` in the
camera. The [test](../src/render/tests/night.rs) uses a separate shader
to mark fully covered walkers, grass and paths. Read median display luma
(.2126 R + .7152 G + .0722 B, 0–255) from the **normal** image. Nearby
ground is grass or path half a projected metre up, down, left or right
of a walker pixel. Compare lit and shadowed grass over the whole view
using the two visibility endpoints. Metal, 22:00, roofs on:

| Scene | Walker (pixels) | Nearby (pixels) | Lit grass | Shadowed grass |
| --- | ---: | ---: | ---: | ---: |
| Town queue | 44.39 (13,905) | 71.89 (29,746) | 76.10 | 47.51 |
| Ridge crossing | 57.65 (502) | 71.03 (1,344) | 75.86 | 47.79 |

Require ≥400 pixels per group, nearby minus walker ≥10 and lit minus
shadowed grass ≥25. These checks measure contrast, not whether a person
can find the crossing. Compare RGBA and depth against all casters at
Dawn, Dusk and Night. At 36 m in Town, the 320×200 night check also pins
83,686 shadow triangles and 30 total draws, including the camera pass.

**Ambient only.** Repeat the Town queue replay above with
`for m in 1079 1080 1110 1140 1141`. From 18:00 through 19:00 and
05:00 through 06:00, inclusive, the direct key is exactly zero. Skip
the shadow pass and collect traffic for the eye alone. Keep the 2 m
guard for a traffic body or load straddling the image edge. Always
submit the single solo walker: a 2 × 3 m body on stairs can leave a
boot visible beyond that guard (176 dynamic bytes including the uniform).
At 18:00 in the Town queue expect
zero static shadow triangles instead of 68,702, 9 draws instead of 21,
and 944 dynamic bytes instead of 1,584 (25 walkers instead of 45).
The shadow pass returns at 19:01. Run
`cargo test --locked --lib daylight_ambient_only -- --include-ignored --test-threads=1`
to check both turns. A nonzero green key too small to affect sky colour
forces the full pass for a byte comparison of the resolved image.

At 320 × 200 the eye takes 9 draws. With the forced pass, expect 19
total at 05:00, 05:30 and 19:00, and 21 at 06:00, 18:00 and 18:30.
The test also pins 19 draws at 04:59 and 19:01 and 21 at 06:01 and 17:59.
Raise only the direct green term from zero to 1/1,024: at least 1,000
pixels must brighten in green alone, by at most **two sRGB levels**.
At 04:59, 06:01, 17:59 and 19:01, redraw the same frame with direct light
removed. Keep the sky and walkers fixed. The redraw must use **9 draws
and zero static shadow triangles**. With the scheduled key, at least
1,000 pixels per RGB channel must brighten, by at most **three levels**.
Neither comparison allows darkening or a change in alpha.

For scale, take a white surface at the night floor (.085 red, .108 green)
and use the shader's minimum sky factor (.68) and maximum sun factor
(1.06). The 17:59 red term (.88/240) would add about 2.25 sRGB levels
before rounding, versus 0.53 for the green control. Both comparisons
peaked at two levels on Metal after the multisample resolve.

Check the traffic guard without a GPU:

```sh
cargo test --locked --lib -- daylight_ambient_only_culls_offscreen_traffic daylight_traffic_reaches_a_receiver
```

Centre the 8 × 5 m view at the ridge walker's height. At 30° tilt,
moving the camera 2 m north or south shifts the walker 1 m vertically
in the image. At each edge, ambient light keeps the walker 1.99 m
outside but drops it at 2.01 m. The adjacent minutes with direct light
keep both. At noon, a separate walker 1.12 m above a −9 m floor stays
in the shadow submission out to 4 + 2 + 2.12 × 1.4 = 8.968 m from centre,
where 2.12 m is the 1.12 m above the floor plus the 1 m head allowance
in the `traffic_view` radius.

At the two brightest 15° presets, repeat the [physical workshop
check](#fit-the-daylight-shadow-map). Missed shadows on Metal at
36 / 84 / 204 m, with blocked samples per stop in parentheses:

| Minute | Eave | Foot | Closed floor |
| --- | ---: | ---: | ---: |
| 420 | 20 / 28 / 34 (304) | 6 / 0 / 27 (2,486) | 0 / 0 / 0 (2,560) |
| 1020 | 3 / 6 / 12 (1,196) | 0 / 0 / 0 (2,560) | 0 / 0 / 0 (2,560) |

Of 74 lit foot samples at dawn, 0 / 11 / 0 read shadowed. At dusk all
foot samples are blocked. Allow two extra errors per eave or foot count
for raster rounding, none at the door. The 28/304 dawn eave miss rate at settlement zoom is higher
than on the midday arc. This is a regression bound, not visual approval.

#### Compare night lamps

At 22:00, compare `target/{queue,gate,crossing}-unlit.png` with the
corresponding `-lit.png` side by side. Keep roofs on. Town’s west store
entrance stands in for a gate; Ridge stands in for a river crossing.
Neither is a new asset or evidence that a player can navigate at night.

```sh
cargo build --locked --release
{
  cat scenes/town.jsonl
  echo '{"op":"step","ticks":900}'
  echo '{"op":"set_time","minute":1320}'
  echo '{"op":"capture","camera":{"target":[-58,-50],"target_y":1,"span":36,"yaw":-19,"tilt":45,"size":[1440,900]}}'
  echo '{"op":"capture","camera":{"target":[-73,-56],"target_y":4,"span":21,"yaw":-25,"tilt":45,"size":[960,600]}}'
  cat scenes/ridge.jsonl
  echo '{"op":"step","ticks":360}'
  echo '{"op":"set_time","minute":1320}'
  echo '{"op":"capture","camera":{"size":[1440,900]}}'
} > target/lamps.jsonl

compare_lamps() {
  label=$1
  shift
  target/release/strategy-engine "$@" < target/lamps.jsonl |
    jq -r 'select(.result=="capture").png_base64' |
    for view in queue gate crossing; do
      read -r png && printf '%s' "$png" | base64 -d > "target/$view-$label.png"
    done
}
compare_lamps unlit
compare_lamps lit --emission-fixture scenes/emission.json
```

Look for a brighter rooftop tip and panes beside the doors, not a pool
of light. In Ridge the underpass, stairs and overlying road stay dark.
The [fixture](../scenes/emission.json) is session-wide for resident
`capture` only. Both `lantern_caps` and `door_glass` are required. Set
either to false to isolate the other. Both can be false only with the
optional `warm_dusk` preview enabled. Unknown fields, duplicate keys and
files over 256 bytes are errors. You cannot combine `--emission-fixture`
with `--wear-fixture`, `--scenario` or `--support-fixture`. The library also
rejects loading wear after emission or emission after wear. The first
fixture stays active; use separate sessions to compare them. Nothing
goes into the plan or fingerprint.

At the current ambient night floor (18:00–06:00 inclusive) the shader
adds a provisional linear `0.5 × (1, .6, .25)` only to those faces.
No local lights, extra pass, shadow map or geometry. Town reuses 1,920
finish bytes (8 corners × 16 caps and 224 panes at 112 entrances),
already counted in the 5,706,688 site bytes on the first upload.
The fixture retains one scene like the viewer. Repeating the capture
or changing only time uploads zero static bytes. The dynamic cost is
still `144 + 32 × submitted walkers` bytes.

The [pixel test](../src/render/tests/emission.rs) projects the boxes
on the CPU. At 36 m in Town, require unchanged pixels outside the masks
and ≥50 display luma gain on at least 1,000 pane and 50 cap pixels
(Metal at 22:00: 2,128 and 166). Check the same thresholds at 06:00 and
18:00. At 06:01, noon and 17:59 require identical RGBA.

Check the entrance panes without a GPU:

```sh
cargo test --locked --lib emission_follows_east_and_west_entrances_near_the_map_limit
```

At `x = ±8191.00048828125` m the house straddles the change in `f32`
spacing at 8192 m. Snapping its origin moves the panes by 1/2048 m
relative to the saved centre. For both east and west entrances, all eight
corners of each of the two front panes must still carry the lamp finish.

#### Preview a warmer dusk

Can you still pick out carriers in shade while the last sun warms the
roofs? Compare the same Town queue at tick 900. Keep the camera and
the trial fixed, and change just one setting per pair:

```sh
cargo build --locked --release
{
  cat scenes/town.jsonl
  echo '{"op":"step","ticks":900}'
  for m in 840 930 1020 1050 1079 1080 1140 1170 1320; do
    printf '{"op":"set_time","minute":%s}\n' "$m"
    echo '{"op":"capture","camera":{"target":[-58,-50],"target_y":1,"span":36,"yaw":-19,"tilt":45,"size":[1440,900]}}'
  done
} > target/dusk.jsonl
for name in emission dusk-lit dusk-unlit; do
  target/release/strategy-engine --emission-fixture "scenes/$name.json" < target/dusk.jsonl |
    jq -r 'select(.result=="capture").png_base64' |
    for time in 1400 1530 1700 1730 1759 1800 1900 1930 2200; do
      read -r png && printf '%s' "$png" | base64 -d > "target/$time-$name.png"
    done
done
```

Compare `emission` with [dusk-lit](../scenes/dusk-lit.json) for colour.
Only 14:01–17:59 changes. The proposed 17:00 linear RGB key is
(.225, .11, .04) direct and (.19, .16, .24) ambient, interpolated from
14:00 and back to the same 18:00 floor. Sun direction, moon and the
ambient-only interval stay fixed. Compare `dusk-lit` with
[dusk-unlit](../scenes/dusk-unlit.json) for lamps: identical before 18:00
in this sequence, then lit caps and entrance panes only. The three runs
must agree on draw counts, upload bytes and fingerprints. These are
resident capture proposals, not approved colours or saved weather.

#### Preserve the 10:00–14:00 arc

The original arc stays between **41.975°** and 52.265° elevation. At the
[three stops](#separate-building-copies), the original 2048² map sampled
ground every 5.4 / 11.0 / 25.0 cm along the lowest rays. In a release
Metal sweep of all 241 minutes, we traced an 80×32 grid along the upper
south wall of a closed workshop. Count a miss when a CPU ray hits the roof
first but the four depth comparisons give at least half light. These are
contact samples, not fractions of the screen.

| Span | Noon | Worst over 241 minutes | Ceiling | 30°, azimuth −57° |
| --- | ---: | ---: | ---: | ---: |
| 36 m | 8/2,006 (0.40%) | 35/1,222 (2.86%) | 4% | 15/1,158 |
| 84 m | 15/2,006 (0.75%) | 40/1,222 (3.27%) | 6% | 27/1,158 |
| 204 m | 64/2,006 (3.19%) | 119/1,792 (6.64%) | 12% | 45/1,158 (3.89%) |

The roof covers fewer samples as the ray turns, so part of the percentage
increase comes from the smaller denominator. The 2 cm grid also quantizes
the result: 119 misses equal 1.49 full rows, about 3 cm of wall on
average, not a bound on the widest local gap. Keep noon, both endpoints
and peaks before and after fitting (601, 631 and 676) in the
[depth test](../src/render/tests/daylight.rs).

At 14:00 the sun grazes the south wall. Both the graphics selection of
the verification pass and the release sweep also sample a west wall at
noon and 14:00, under the eave opposite an east entrance.
Before fitting, a 1024² control missed 84/1,009 at 84 m and doubling the
slope bias missed 576/1,009 at 204 m. Both passed on the south wall alone.

| West wall | Noon | 14:00 | Ceiling |
| --- | ---: | ---: | ---: |
| 36 m | 40/1,762 | 2/1,009 | 4% |
| 84 m | 64/1,762 | 14/1,009 | 6% |
| 204 m | 84/1,762 | 39/1,009 | 12% |

**Image check.** Render Town and Forest, roofs on, at 1440×900. Compare
2048² against 4096² with the same light, bias and geometry. At 64 points
on each of `home2-7`, `home4-7` and `mill-7`, project the east roof edge
along the light ray onto the ground. Take 24 samples across each strip:
25 cm either side of the projected shadow (one regional texel per side),
40–120 cm below the south wall top, and 0–32 cm out from its base.
Count each pixel once per band. Drop the sunlit roof skin and the hidden
regional upper wall: the old probes there read zero at all three times.

Four isolated rows gave a misleading baseline. At 84 m the upper wall
already failed the original 3-level / 10% limit at noon (3.083, 108/703
above 8). At minute 676 it reached 6.080 when the moving edge crossed
the rows. The denser strips measure the area affected, not whether the
edge happens to land on one of four lines.

Each cell gives the mean maximum RGB-channel difference in 8-bit levels
and the percentage of pixels above 8/255 (Metal). Show the larger value
for each metric across Town and Forest. The last column also maximizes
across minutes; the two peaks need not coincide.

| Span, band | Noon | 10:00 | 14:00 | Worst over 241 minutes |
| --- | ---: | ---: | ---: | ---: |
| 36 m cast edge | 0.88 / 4.02% | 0.53 / 2.50% | 0.95 / 3.76% | 1.23 / 5.32% |
| 36 m upper wall | 1.80 / 8.79% | 0.61 / 2.89% | 0.13 / 0.39% | 1.93 / 8.92% |
| 36 m wall base | 0.18 / 0.74% | 0.26 / 1.18% | 0.51 / 1.81% | 0.54 / 1.81% |
| 84 m cast edge | 1.45 / 6.63% | 1.14 / 5.29% | 1.57 / 6.60% | 2.21 / 10.87% |
| 84 m upper wall | 2.73 / 13.10% | 1.09 / 3.71% | 0.27 / 0.60% | 2.97 / 13.97% |
| 84 m wall base | 0.45 / 1.09% | 0.61 / 3.08% | 0.83 / 3.26% | 0.87 / 3.44% |
| 204 m cast edge | 2.89 / 14.81% | 2.12 / 10.21% | 0.98 / 4.79% | 2.96 / 15.22% |
| 204 m wall base | 2.07 / 9.48% | 1.19 / 4.90% | 1.58 / 6.54% | 2.49 / 13.07% |

Apply the **same limits at every minute of this arc, including noon**, to each band
and scene separately. Mean / fraction above 8: 2.5 / 12.5% at 36 m,
4 / 20% at 84 m, 5 / 25% at 204 m. Larger texels affect more of a strip;
even at regional zoom at least three quarters of its pixels must stay
within 8 levels. These regression limits leave room for raster rounding,
not a halving of resolution: before fitting, a 1024² control failed the 36 m upper wall
at minute 665 (3.64 / 15.28%, versus 1.80 / 8.79% at stock noon).
The graphics selection of the verification pass checks noon, both
endpoints and interior peaks before (665, 741, 829) and after fitting
(703, 729, 726). The release command below checks all 241 minutes for
both the image and south-wall eave tests.

The fitted 30° regional probe passes at −57°, but misses 68/624 at
azimuth 0°. Do not extrapolate the midday gates to other directions.

The graphics selection of the verification pass checks both endpoint
directions independently of the shadow maps.
Trace the two authored rays from the ground around offset buildings and
count both false dark and false light against bare-ground pixels. Derive
the rays from azimuth (from +Z towards +X) and elevation: −30.256437° /
41.979921° at 10:00 and −81.724107° / 41.975309° at 14:00. On plain
south and west walls with an sRGB 216 swatch, check red against the
normal's dot product with the ray, allowing one output level for rounding.
West predicts 179.20 and 215.21: at least 34 levels apart after both
allowances, well below clipping. This catches a rotated shader light even if the shadows
are correct. Compare Town and Forest colour and raw depth with all clipping
disabled, including off-camera tree casters. The [room controls](#building-visibility) also
exercise lights outside the authored schedule.

Keep one 16 MiB Depth32Float map and `144 + 32 × submitted poses` bytes per
draw update. Orthographic clip W is always one, so the two redundant matrix
rows carry the extra light values. The [WGSL readback test](../src/render/tests/vegetation/vertices.rs)
checks W at all seven projection sites and all nine light components
bit-for-bit, using a rotated camera. Revisit this layout
before a perspective or cascaded light projection. No cache or byte budget
is relaxed at noon.

```sh
cargo test --locked --lib -- --include-ignored --test-threads=1 daylight packed_light traffic_retains_an_invisible_walker building_visibility_sun_sweep building_visibility_mixed
cargo test --locked --release --lib -- --ignored --test-threads=1 daylight_contacts daylight_eave building_visibility_sun_sweep building_visibility_mixed
cargo test --locked --test agents daylight -- --include-ignored --test-threads=1
cargo test --locked --test regions streamed_protocols
```

#### Fit the daylight shadow map

Can you follow the same roof shadow down to the road at both ends of
the day? Keep roofs on, at settlement zoom:

```sh
{
  cat scenes/town.jsonl
  for m in 600 840; do
    echo "{\"op\":\"set_time\",\"minute\":$m}"
    echo '{"op":"capture","camera":{"target":[17,-17],"target_y":3,"span":84,"yaw":-21,"tilt":49,"size":[1440,900]}}'
  done
} | target/release/strategy-engine | jq -c 'select(.result=="capture") | .stats.last_static | [.camera,.shadow]'
cargo test --locked --lib daylight_low_sun_contacts -- --ignored --nocapture
```

Expect [99652,140644] then [99652,183414] static triangles. With the
original square these were [99652,255048] and [99652,255644]. Fewer
triangles can still take more draws: 13 → 23 and 9 → 16 for these
shadow passes. The page limits remain unchanged.

Check the image perimeter separately from the all-caster comparison,
which otherwise uses the fitted box on **both** sides:

```sh
cargo test --locked --lib -- --include-ignored --test-threads=1 --nocapture daylight_edge_receivers daylight_traffic_reaches daylight_lit_walls building_visibility_east_sun
```

At 10:00 and 14:00 in Town (84 m, 960×600), draw every caster into the original
square and compare against normal fitted submission. A test shader reports
receiver coverage and visibility instead of shaded colour. All 3,116 outer
pixels must be covered by both maps. Where the square is fully shadowed
within three pixels in each direction, expect less than half light in the
fit. On Metal, 108 perimeter pixels qualify at 10:00 (require ≥100) and
204 at 14:00 (require ≥200). The afternoon case includes shadows from
outside the camera view. A separate traffic check puts the floor at −9 m
and tests both the 14:00 submission bound and a 15° shadow from an
offscreen walker.

Project the visible rectangles at floor and ceiling into light space.
Blend from the square to a box centred on their midpoint over the first
18 cm change in horizontal shadow displacement per metre of rise from
noon. Use **one margin for both boxes** at each instant: 10 cm plus
0.2% of each half-width at noon, 0.3% halfway and 0.4% at full fit.
Pad before blending. The square encloses the shifted fit even when one
axis has no slack. Preserve the padded square's depth for upstream
casters and use the same matrix for submission and sampling.

Run `cargo test --locked --lib shadow_fit` to check the 36 m, 84 m and
survey lenses through all 1,440 minutes, including moonlight and both
ambient-only turns: the projection still exists without a depth pass. Doubling
the light direction must preserve the matrix exactly. With the 36 m target
centred between −16 and 22 m, both X half-widths at 14:00 are 50.099 m;
the old 0.2% square was 49.999 m. At midnight the fitted half-widths
are 50.276 × 22.112 m; at 11:40 the partial fit gives 40.380 × 33.236 m.
At noon, even when the padded bounds exceed the camera extent, the
matrix must match the original square bit for bit.

**Common reference.** The 4096² check above changes its bounds too:
at 84 m the 10:00 wall-base mean rose from 0.25 to 0.61. To isolate
the fit, also compare both 2048² images to **one** original-bounds
8192² reference per view. Pool Town and Forest samples from the same
strips; mean max-channel difference, original → fitted:

| Span | 10:00 edge | 10:00 base | 14:00 edge | 14:00 base |
| --- | ---: | ---: | ---: | ---: |
| 36 m | 1.037 → 0.482 | 0.250 → 0.226 | 0.935 → 0.848 | 0.555 → 0.473 |
| 84 m | 2.282 → 1.126 | 0.648 → 0.521 | 2.011 → 1.215 | 0.985 → 0.796 |
| 204 m | 3.781 → 2.177 | 3.085 → 2.368 | 1.641 → 0.790 | 3.863 → 1.575 |

**Physical check.** Use the 7 × 6 m workshop with a west door closed,
2.3 m roof rise and the same three camera stops centred on it. Start
a 300 m ray 0.2 mm toward the source. Compare first hits to the raw
depth's four LessEqual taps. Eave misses by stop, original → fitted:

| Elevation / azimuth | Blocked per stop | 36 m | 84 m | 204 m |
| --- | ---: | ---: | ---: | ---: |
| 30° / −57° | 1,158 | 23 → 15 | 43 → 27 | 209 → 45 |
| 15° / −57° | 436 | 1 → 0 | 12 → 0 | 177 → 7 |
| 8° / −57° | 214 | 23 → 0 | 40 → 9 | 132 → 19 |
| 30° / 0° | 624 | 0 → 0 | 152 → 0 | 80 → 68 |
| 15° / 0° | 232 | 0 → 0 | 0 → 0 | 232 → 0 |
| 8° / 0° | 72 | 68 → 0 | 72 → 0 | 72 → 0 |

The 8°/−57° targets remain ≤10 at settlement and ≤20 at regional.
For each other eave cell and each foot cell, allow two more errors than
the repeated Metal counts for raster rounding near half visibility. At
azimuth 0° the foot rows at 36 / 84 / 204 m were:

| Elevation | False light / blocked per stop | False dark / lit per stop |
| --- | --- | --- |
| 30° | 15, 27, 42 / 403 | 22, 104, 223 / 2,157 |
| 15° | 19, 19, 0 / 57 | 0, 122, 263 / 2,503 |
| 8° | No blocked samples | 0, 160, 320 / 2,560 |

These are regression limits, not approval of the remaining errors. Across
these elevations plus 60° and 3°, count false light on blocked ground
7–37 cm from the east foot and on the interior floor by the door; count
false dark on the lit roof. These are sample counts, not screen areas.

| Azimuth | Eave | Foot | Closed floor | Lit roof |
| --- | ---: | ---: | ---: | ---: |
| −57° | 661 → 122 / 11,094 | 109 → 95 / 38,265 | 6 → 0 / 38,400 | 3 → 0 / 38,400 |
| 0° | 704 → 178 / 8,394 | 503 → 317 / 4,653 | 0 → 0 / 38,400 | 186 → 18 / 38,400 |

At 10:00 the physical foot has fewer false dark samples (37 → 11)
but more false light (20 → 33) out of 7,680. Both counts are zero at
14:00. A finer map is not physical truth.

**Cost and resolution.** Diagnostic release Metal grid, constant noon
colours, −57°, both scenes and all three stops. Count pixels differing
by >8 from the original-bounds 8192² reference. Ground pitch along
rays and GPU times are medians of six views. Timestamp just the shadow
pass, five warmups then 21 samples per view. Times are **provisional**
under varying contention, not evidence of a speedup or a budget.

| Elevation | Ground pitch (m) | >8 pixels | GPU p50 (ms) |
| --- | ---: | ---: | ---: |
| 60° | .085 → .053 | 128,715 → 94,137 | .334 → .157 |
| 30° | .147 → .058 | 149,045 → 100,369 | .365 → .132 |
| 15° | .284 → .070 | 107,015 → 71,305 | .276 → .143 |
| 8° | .528 → .091 | 52,380 → 35,456 | .262 → .184 |
| 3° | 1.404 → .164 | 25,368 → 15,654 | .213 → .260 |

**Motion remains open.** Hold Forest at (0,−73), target height 1 m,
52 m span, yaw 0°, tilt 63°, 1440×900. Over 901 frames at 30 Hz drift
azimuth +3° and elevation −3°, centred on each direction with its
colours fixed. Among 710,929 fully covered foliage pixels count changes
>8 and consecutive opposite changes of mean RGB each exceeding 4.
Both include real movement. Mean counts per frame:

| Centre | Foliage >8 | Strong reversals |
| --- | ---: | ---: |
| 10:00 | 297.21 → 302.92 | 2.48 → 1.36 |
| 14:00 | 268.57 → 261.26 | 1.32 → 1.97 |
| 8° / −57° | 314.47 → 256.07 | 2.16 → 4.86 |

The fit increased reversals in the afternoon and at 8°. Check with
a person before approving the look in motion. These diagnostic lights, larger
references and timestamp probes are not runtime options.

### Inspect painted surfaces

Follow the road to the mill with the roofs on. Then look for tile rows,
timber grain, plaster and stone courses on the same street:

```sh
cargo build --locked --release
{
  cat scenes/village.jsonl
  echo '{"op":"capture","camera":{"span":64,"tilt":57,"yaw":-12,"size":[1440,900]}}'
  echo '{"op":"capture","camera":{"target":[7,-7],"target_y":4,"span":25,"tilt":31,"yaw":-19,"size":[1440,900]}}'
} | target/release/strategy-engine | jq -r 'select(.result=="capture").png_base64' |
  for view in settlement street; do
    read -r png && printf '%s' "$png" | base64 -d > "target/$view.png"
  done
```

For the [town](../scenes/town.jsonl), use a 186 m span, then aim the
street view at `[25,-23]` with `target_y: 2`. Inspect at output size and
reduced size. Compare consecutive frames of this slow orbit and pan for
crawling mortar, flickering leaves and changes of scale across roof seams:

```sh
{
  cat scenes/town.jsonl
  jq -nc 'range(12) as $i |
    ({yaw:(-21+0.32*$i),target:[17,-17]},
     {yaw:-21,target:[17+0.086*$i,-17+0.041*$i]}) |
    {op:"capture",camera:(. + {span:84,tilt:49,size:[1120,700]})}'
} | target/release/strategy-engine | jq -r 'select(.result=="capture").png_base64' |
  for i in $(seq 0 11); do
    for move in orbit pan; do
      read -r png && printf '%s' "$png" | base64 -d > "target/$move-$i.png"
    done
  done
cargo test --locked --lib render::atlas::
cargo test --locked --lib -- --ignored --test-threads=1 painted_metres brush_crosses door_quads partial_door_pixels
```

For the [forest](../scenes/forest.jsonl), look between the trunks at
`[0,-73]` (24 m span, tilt 40°, yaw 0°). Compare the crowns with the
[roadside view](#walk-under-a-roadside-tree). Check for stripes on steep
facets. To look for doubled edges on individual brush marks, repeat the
[workshop cutaway](#compare-a-cutaway-with-a-physical-edit) at spans 4,
6 and 12 with a 1,440 × 900 camera.

The [finish definitions](../assets/finishes.json) are compiled into the
binary. Rebuild after edits. `finish_code("tile")` resolves a name to the
fourth paint byte. The street kit pairs colours with named surfaces:
timber and plaster use separate grain and wash layers, oak goes on
door boards and plain keeps glass and iron flat. Built-in geometry also
uses [constants](../src/geometry/finish.rs).
`finish_codes_are_stable_and_invalid_definitions_fail` checks them and the
shader's special cases against the file. The other three bytes tint the
finish. Plain (0) stays flat. Grass (1) and scree (10) keep their broad
procedural washes and slope response rather than repeating a small stamp.

Each painted finish combines a palette with a list of names drawn from
eleven fixed pattern functions. There are no per-layer parameters. These
generated strokes stand in for hand-painted art. At load time each finish
gets a 4 m square: 64 texels across gives room for several courses without
a texture per building. The baker averages base tones within that square,
rounds to one of 65 swatches and derives roughness and normals at each
scale. Cavity is averaged from the base map so it doesn't disappear with
distance. CPU tests check palette membership, footprint averages and
isolation of each pair of slices.

Both passes subtract a common origin snapped to whole 4 m repeats.
Axis-aligned walls keep level courses. Slopes unfold at surface scale,
not ground scale. Thin trim takes a strip at the same scale. Leaf clusters
unfold per facet, even on vertical faces. Door quads sit at the end of
each solid page's vertex buffer. The solid draw's first instance marks that boundary.
The vertex shader passes the moving bit alongside the finish without
interpolation, even when only part of a pixel covers a door edge.
From the four corner indices the shader interpolates a unit square and
recovers its dimensions in metres from screen derivatives. Boards,
braces and fittings turn together, regardless of finish.

The shader holds the centre of a magnified texel and blends continuously
at its edges. From one texel per pixel it uses trilinear filtering with
the longer screen derivative as the footprint. The atlas ramp tests change
the atlas bytes, not the shader. They read back lit ramps on a wall and
pitched roof at four yaws (exactly 16 steps per metre on each axis),
check both triangles of moving door faces out to the 10 km boundary
(including both sides of each kit leaf at 0°, 45° and 90°),
and pan over the tile repeat at several scales. Changing neighbouring
slices must not change the edge pixels. Changing cavity must change them.

The edge-on door test compares the shipped shader with a probe that
marks the world-mapped branch in magenta. At a 64 m span the moving
leaf must match pixel for pixel. Treating the same blocks as a static
wall must reveal the marker in every view.

## Read frame and renderer counters

Press **F4** in the focused viewer. The panel requests continuous UI
updates while visible. Its graph holds 240 update intervals, newest at
right. The line marks 16.7 ms. Gold bars exceed 33.3 ms. Bars clip at
50 ms, but the rate calculation uses the full interval. After 100 samples,
the 1% low reports frames per second over the slowest 1% of intervals
(rounded up). Hiding the panel or losing focus clears the history.

CPU update includes input, sidebar, simulation and annotations, excluding
the profiler itself. Step is the portion spent advancing the movement
trial. CPU render includes scene preparation, encoding, submission and
placing the scene image in egui. Neither is GPU time. The interval includes
other work and waits between updates. Idle cached frames still draw the UI.
GPU timings are unavailable. Only the SQLite survey reports streaming counts.

To compare the same settlement counters without a desktop:

```sh
{
  cat scenes/walk.jsonl
  echo '{"op":"capture"}'
  echo '{"op":"clear_motion"}'
  echo '{"op":"capture"}'
} | target/release/strategy-engine | jq 'select(.result=="capture") | .stats'
```

- `draw_calls` and `triangles` count submissions in both light and camera
  passes. `bind_group_sets` counts calls to bind a group, not allocations.
  Clearing the walker removes two draws, two bindings and 216 triangles.
- `dynamic_upload_bytes` includes the 144-byte uniform and a 32-byte
  pose per visible walker. The two passes share one immutable 12,096-byte
  template, including 4,320 bytes for the pack. Loaded and unloaded groups
  each take one draw per pass; no extra per-carrier upload is needed.
  Add `scene_vertex_bytes` and `scene_index_bytes` for the static mesh
  page size shown in F4. Include [tree templates](#compare-tree-detail)
  once when budgeting total geometry. Session captures build a fresh mesh.
  The viewer replaces only changed buffers. A cached image has zero draws and
  dynamic uploads. `last_upload` persists until the next static update.
- `atlas.estimated_resident_bytes` counts 567,944 bytes of texture data,
  uploaded once per renderer. The 64 × 64 Rgba8Unorm array has 26 layers
  (tint/roughness and normal/cavity for each code, including the unused
  plain, grass and scree pairs), each with seven levels down to 1 × 1. F4 shows the
  estimate in MiB, not measured VRAM.
- `estimated_renderer_bytes` counts the atlas, those buffers (walker capacity
  even when unused), a 2,048² depth map, 4× colour and depth and resolved colour
  at the requested size. This is a logical allocation estimate. It omits
  driver overhead, UI, staging/readback, swap chain and resources still in
  flight. It cannot establish the full game's VRAM budget.

### Compare static geometry at different zoom levels

Open `--viewer scenes/town.jsonl`, turn on **F4**, choose **Frame sites**,
then zoom onto one street and orbit. **Last mesh** shows the percentage
of uploaded static triangles submitted to the camera and shadow map for
the displayed image. A house outside the view may still cast a shadow
into it. The two percentages are independent, not parts of a total.

```sh
target/release/strategy-engine --drive scenes/town.jsonl < tests/traces/visibility.jsonl |
  jq -c 'select(.png_base64) | [.camera.span,.stats.last_static,.traffic.tick]'
cargo test --locked --release --lib benchmark_visibility -- --ignored --nocapture
```

The [trace](../tests/traces/visibility.jsonl) goes from a 44 m view to the
entire town and back to a single street without advancing the simulation.
`last_static.uploaded` counts full-detail triangles including each instance,
not the number of indices stored. It stays constant at 269,240. At the
916 px wide stop, both fir pages switch (81 firs × 14 fewer triangles),
leaving 268,106 triangles per pass. The [building guard](#building-visibility)
then skips 22,752 camera and 12,000 shadow triangles, so the two passes
submit 245,354 and 256,106. Both fall again on the street. These counts
exclude walkers and survive cached frames, when current draws and uploads
are zero.

The renderer groups sites by 16 m cells with bounds expanded to the actual
assemblies. It tests these groups and 8 m terrain tiles against each pass
separately. Ground and road ribbons stay in the draw. Gaps of less than
2,048 rejected triangles stay batched on ordinary pages. On [building
pages](#building-visibility) shells and rooms share a capped split budget.
This saves vertex work, not resident memory.

The release benchmark compares the same uploaded mesh with and without
clipping. It alternates order at each angle, warms up for 30 pairs and
times a full orbit of 120 pairs at 960 × 600. Reported p50/p95 times
include submission and a wait for GPU completion for both passes, without
simulation, UI, readback or presentation. Compare timings as well as
triangle counts: at wide zoom the extra checks may save little or nothing.

### Measure the static mesh

A scene triangle references three 32-bit indices. Each index points to a
16-byte vertex (position plus paint or a [tree corner](#compare-tree-detail)).
A ridge sample has one vertex even
at a tile seam. Static axis-aligned blocks share eight corners, while
rotated faces preserve their own corner calculations. Door blocks use
four ordered corners per face even when closed. Neighbouring rock triangles
can share exact matches, never just nearby positions.

```sh
{
  cat scenes/highlands.jsonl
  echo '{"op":"capture","camera":{"span":106,"tilt":46,"yaw":0}}'
} | target/release/strategy-engine | jq '
  select(.result=="capture") | .stats |
  {mesh_bytes:(.scene_vertex_bytes + .scene_index_bytes),
   unindexed_bytes:(.last_static.uploaded * 3 * 16)}'
cargo test --locked --release --lib benchmark_scene_upload -- --ignored --nocapture
```

Compare the two byte counts for the same triangles. Neither is total
device residency. The release benchmark compares 50 fresh uploads with
50 updates to one tree after five warmups each. Both start with an edited
world and wait for device completion. The fresh build includes routing;
neither times world generation, drawing or presentation.

Replay [a tree edit and reset](../tests/traces/edit-tree.jsonl):

```sh
target/release/strategy-engine --drive scenes/range.jsonl < tests/traces/edit-tree.jsonl |
  jq -c '[.selected,.world.sites.tree140.asset_seed,.stats.last_upload]'
```

The initial upload covers terrain, road and path ribbons, and all occupied
site pages. **Vary asset** and **Reset layout** each replace one page
with no rerouting (11,440 bytes each for `tree140`, previously 35,792
and 35,840). The counts measure new buffer contents, not allocation
overhead or the cost of retaining unchanged pages. An emptied page drops
out without uploading a replacement. More pages mean more draws when
zoomed out; they aren't individual draw calls per tree.

The viewer still scans the ordered plots on an edit. Moving an obstacle,
changing an entrance or editing a road can affect distant connections,
so those edits rebuild the ribbon layer. Changing the terrain also rebuilds
the ground. Each site page keeps the references to the immutable models
it drew: a change to any member replaces the whole page.

- Solid plots batch across 64 × 128 m, keeping 16 m visibility groups.
  With trees, one solid page and no relief field, pack up to 64 KiB of
  plane or terrace and ribbons into the solid draw. Changing a building
  can reupload that prefix; varying a tree leaves it alone. This keeps
  the village with a walker at eight draws instead of twelve.
- Separate trees by species. Ordinary trees use 256 m squares, up to 64
  per page. Raised trees use 64 m squares, up to 12 per page. Fill by
  culling group first. Reuse vacancies without shuffling old neighbours.
  The dense page maximum falls from 64,128 bytes for 12 oaks to 2,496
  for either species. In the forest trace, varying and restoring `tree95`
  each uploaded **1,664 bytes instead of 53,664**, one page and no
  ground or ribbons. A move across cells still touches two pages and
  rebuilds ribbons; removal touches one and rebuilds ribbons.

### Measure completed viewer frames

```sh
cargo test --release --locked --lib benchmark_highroad -- --ignored --nocapture
cargo test --release --locked --lib benchmark_town_frames -- --ignored --nocapture
```

The first benchmark uses the real offscreen viewer and [highroad](../scenes/highroad.json).
It compares one walker with 50 on the same road. For each run it warms
up for 1,440 frames, drains the queue and measures 240 frames with
a GPU completion wait after each frame. It prints p50, p95, p99 and max
wall times in ms for the full frame and its CPU simulation step. The waits
are test-only. Includes the 916×740 scene and 1,160×740 composite, not
window presentation, PNG readback or JSON encoding. This measures serialized
latency, **not** display FPS or per-pass GPU time. Compare several release
runs on the same hardware; don't require a machine-specific time to pass.

The test asserts eight settlement draws for both runs and 176 vs 1,744
dynamic bytes per frame. Both runs reuse the route swept at setup,
once per solo walker or shared lane. Scene setup and the initial sweep
are outside the timed interval.

The second frames the [town](../scenes/town.jsonl) after 3,200 ticks and
warms up for 90 frames. Compare the same 240 completed frames and the
last draw counters. Expect 24 draws and six group bindings. The atlas
doesn't add a per-frame upload.

## Compare a cutaway with a physical edit

Set `cutaway` to a building ID on a single `capture` or `pick` request.
The capture echoes the ID. Other buildings keep their roofs. Omit the
field for a normal view. Unknown IDs and sites without doors are errors.
No view setting is written to the plan or carried to the next request.

Replay the [workshop](../scenes/workshop.json) with a fixed camera:

```sh
{
  jq -c '{op:"map",plan:.}' scenes/workshop.json
  echo '{"op":"capture","camera":{"yaw":-22,"tilt":70,"span":15.5,"size":[736,638]}}'
  echo '{"op":"capture","cutaway":"hall","camera":{"yaw":-22,"tilt":70,"span":15.5,"size":[736,638]}}'
  jq -c '.sites.hall + {op:"site",id:"hall",door_angle:0}' scenes/workshop.json
  echo '{"op":"capture","cutaway":"hall","camera":{"yaw":-22,"tilt":70,"span":15.5,"size":[736,638]}}'
} | target/debug/strategy-engine |
  jq -r 'select(.result == "capture") | .png_base64' |
  for view in roof lifted closed; do
    read -r png && echo "$png" | base64 -d > "target/room-$view.png"
  done
```

The first two views should match [the comparison](../scenes/workshop.jpg):
different visible parts, same shadow on the grass. In the third, look for
the loss of direct light on the boards inside the west door. The room
uses the original walls, not a replacement model. Houses at least 3 m
on each side fit a hearth; at 4.5 m they also fit a table and rug.

### Load an open hall

Can rain reach the boards when the walls still stand? Start with a gable,
lift it for the camera, then load the [same hall without a roof](../scenes/open-hall.jsonl).

```sh
{
  jq -c '.plan.sites.hall |= (.construction.roof="gable" | .roof_rise=2)' scenes/open-hall.jsonl
  echo '{"op":"capture","camera":{"size":[320,200],"span":14,"tilt":80,"yaw":0}}'
  echo '{"op":"rain_sample","at":[-2,1,0]}'
  echo '{"op":"capture","camera":{"size":[320,200],"span":14,"tilt":80,"yaw":0},"cutaway":"hall"}'
  echo '{"op":"rain_sample","at":[-2,1,0]}'
  echo '{"op":"shelter","at":[-2,1,0]}'
  cat scenes/open-hall.jsonl
  echo '{"op":"capture","camera":{"size":[320,200],"span":14,"tilt":80,"yaw":0}}'
  echo '{"op":"rain_sample","at":[-2,1,0]}'
  echo '{"op":"shelter","at":[-2,1,0]}'
  echo '{"op":"shelter","at":[-2,1,0],"drift":[1,0]}'
  echo '{"op":"sweep","from":[-2,8,0],"to":[-2,0,0],"size":[0.2,0.2,0.2]}'
} | target/debug/strategy-engine --rain-fixture 1 |
  jq -c 'select(.result != "applied") | [.result,.stats.last_static,.cover.part,.wet,.hit.part]'
```

The gable shades the table even when lifted. Its shadow pass keeps 944
triangles and both rain samples hit the roof (`wet:false`). Without a
physical roof the room stays visible to both passes (962 triangles each).
Vertical rain reaches the boards (`wet:true`); the separate `shelter` probe
with drift hits the west wall. The falling box reaches the floor with its
centre at 0.28 m. With `--rain-fixture 0` all three samples stay dry.

Compare the same two plans in the [offscreen viewer](#drive-the-viewer-without-a-window):

```sh
jq -c '.plan.sites.hall |= (.construction.roof="gable" | .roof_rise=2)' scenes/open-hall.jsonl > target/gable-hall.jsonl
probe='{"op":"rain_sample","at":[-2,1,0]}'
for scene in target/gable-hall.jsonl scenes/open-hall.jsonl; do
  printf '%s\n' '{"op":"click","label":"hall"}' "$probe" '{"op":"key","key":"L"}' "$probe" |
    target/debug/strategy-engine --drive --rain-fixture 1 "$scene" |
    jq -c 'if .result=="rain_sample" then [.cover.part,.wet] else [.cutaway,.editor_error] end'
done
```

**L** lifts the gable for the camera only: both samples say `["roof",false]`.
The open hall refuses **L** with `no roof to lift: hall`; both samples say
`[null,true]`. With `--rain-fixture 0` the cover stays the same and all
four samples are dry. The [test](../tests/agents/rain.rs) compares each
sample byte for byte with the resident reply.

The refusal leaves the cutaway unset, or keeps the previous roof lifted
if there was one. **Frame room** still works. There is no roof-toggle
command: **L** changes only the view.

Save `construction.roof:"open"` on a plain `house` kit. Keep its finishes,
including the unused tile choice. Omit `roof_rise`, `eave_lip` and
`landmark`. The gables, roof panels, cap and upper chimney are absent;
the walls, doors, hearth and furniture remain. `vary` cannot rebuild a
roof by accident. Generation never rolls an open hall.

**Changed replies.** The command and journal schemas add `open` to `Roof`.
An unknown roof such as `broken` now reports ``unknown variant `broken`, expected one of `gable`, `hip`, `open` ``.
Existing gable and hip tags stay 0 and 1; open appends tag 2 to the plan fingerprint.

| Request | Refusal |
| --- | --- |
| Non-house kit or a landmark | `open roof requires a plain house without a landmark` |
| Set a roof rise or lip | `open roof cannot have roof_rise or eave_lip` |
| `vary` | `cannot reroll an open hall` |
| **L** or `cutaway` on `capture` or `pick` | `no roof to lift: hall` |
| Add `open` to generated roof choices | `house.roofs cannot generate an open hall` (prefix changes to `mill` or `store` for those kits) |

## Pick a site

Use the same camera as the capture. Pixel coordinates start at the top
left of the scene image and exclude the editor sidebar. Use fractional
coordinates for subpixel queries. The right and bottom bounds are exclusive.
There is no implicit half-pixel shift. `pick` takes `target`, `target_y`
and `pixel` in `f64` and returns `ground` and `elevation` in `f64`, even
on a miss. The CPU casts from this aim, not the rounded rendering matrix.
`yaw`, `tilt`, `span` and the viewer and capture cameras remain `f32`.

Replay the [decimal terrace face](#decimal-terrace-faces) to compare a
centre pick at `[1,-7.9]`, 3.6 m up, with `surface`. At yaw 90° the ray
runs along the rim: changing pixel X moves the point across it.

```jsonl
{"op":"pick","camera":{"target":[-6,2],"size":[800,600]},"pixel":[400,300]}
```

In the market scene this returns `site: "fountain"` and a ground point near
`[-6,2]`. The nearest visible `part` is one of `floor`, `wall`, `roof`, `door`,
`interior`, `basin`, `trunk`, `foliage` or `rock`. A miss returns null for both site and part.
Use the same `cutaway` as the capture. A roof can hide the ground beneath it;
selection tests the actual triangles, not the footprint at the ground point.
Roads and paths are not selectable. To replay a move, send the same `site`
ID with a new centre and all the other original site fields. A clockwise quarter
turn swaps the dimensions and advances the door north → east → south → west.

Try the starting [highlands](../scenes/highlands.jsonl) view:

```sh
{
  cat scenes/highlands.jsonl
  echo '{"op":"pick","camera":{"target_y":4,"yaw":338,"span":87,"tilt":42,"size":[916,740]},"pixel":[140,255]}'
} | target/release/strategy-engine | jq -c 'select(.result=="pick")'
cargo test --release --locked --test generation benchmark_picking -- --ignored --nocapture
```

Expect foliage on `tree17`, with the ray reaching the ridge behind it
at about 10.70 m. In the 1160 × 740 driver, the equivalent click is at
[384,255] including the sidebar. **Focus** centres the fir at its own
base elevation (7.83 m), not the ground behind the canopy.

The release benchmark times 2,160 CPU picks per landscape: a 24 × 15
pixel grid at six headings in a dense town and on the highlands. It
includes terrain and site intersections, not generation, JSON, rendering
or input latency. The picker still scans site bounds; only intersecting
assemblies need their triangles built and tested.

## Check support without removing a part

Which beam depends on the post? Load the [test rig](../scenes/support.json)
instead of a map. Replay from the fixture, a regular file of at most
32 KiB. Until the first removal, `preview` and `inspect` show only the
16 × 16 m parcel and fingerprints omit the rig geometry. Ordinary sites
have no authored support groups.

```sh
target/release/strategy-engine --support-fixture scenes/support.json <<'EOF'
{"op":"support","site":"rig"}
{"op":"support","site":"rig","without":"post"}
{"op":"support","site":"rig","without":"left"}
{"op":"support","site":"rig","without":"right"}
{"op":"support","site":"rig","without":"neighbour"}
{"op":"shelter","at":[0,1,-2]}
EOF
```

Each `groups` entry names a slot within the site. Edges run from each
`parents` ID to that slot. A root or a group with **any** attached parent
stays attached. Among groups whose parents have been visited, the smallest
ID goes first. The rig allows 32 groups, four parents and four children per
group. Each block is at least 0.1 m per side within x,z ±8 and y 0–8 m.

`unsupported` lists only newly unsupported slots, never the omitted one.
Expect `[]`, `["beam"]`, `[]`, `[]`, `[]`. The neighbour touches the beam
but does not carry it. The control beam has two independent supports.
Nothing moves: the shelter probe still hits the beam at y = 2.5 m.

## Drop one beam and try the path again

Can a 0.6 m walker still get through after the post goes? Replay on the
unrecorded fixture. This is a physical edit, not a cutaway.

```sh
target/release/strategy-engine --support-fixture scenes/support.json <<'EOF'
{"op":"support","site":"rig","without":"post"}
{"op":"shelter","at":[0,1,-2]}
{"op":"pick","camera":{"target":[0,-2],"target_y":2.75,"span":10,"yaw":0,"tilt":45},"pixel":[480,300]}
{"op":"pick","camera":{"target":[0,-2],"target_y":2.75,"span":10,"yaw":0,"tilt":45},"pixel":[480,470]}
{"op":"forecast","route":{"points":[[0,-4],[0,0]]},"width":0.6,"height":1.8,"speed":2}
{"op":"remove_support","site":"rig","slot":"post"}
{"op":"support","site":"rig"}
{"op":"inspect"}
{"op":"fingerprint"}
{"op":"shelter","at":[0,1,-2]}
{"op":"pick","camera":{"target":[0,-2],"target_y":2.75,"span":10,"yaw":0,"tilt":45},"pixel":[480,300]}
{"op":"pick","camera":{"target":[0,-2],"target_y":2.75,"span":10,"yaw":0,"tilt":45},"pixel":[480,470]}
{"op":"travel","route":{"points":[[0,-4],[0,0]]},"width":0.6,"height":1.8,"speed":2}
{"op":"step","ticks":120}
EOF
```

Before removal, the forecast arrives. The beam covers `[0,1,-2]` at
y = 2.5 m and the upper pick hits `rig`. Removing `post` drops only
`beam`: its centre becomes `[0,0.25,-2]`, bottom y = 0, `on:null`
(ground). Cover clears and only the lower pick hits. The walker stops at
tick 44, z ≈ −2.55 m (−2 − 0.25 − 0.3). No reroute. To see the change,
insert this line before and after the edit, and again after `step`:

```json
{"op":"capture","camera":{"span":14,"yaw":153,"tilt":36,"target_y":1.2}}
```

Support is authored, not inferred from contact. A block resting on the
beam whose only parent is elsewhere stays in mid-air when the beam falls.
One pass over the bounded graph predicts the loss. At most one block
sweeps straight down, once, to the highest remaining solid or the ground.
The removed post cannot obstruct the fall, even if it overlapped the beam.
Side contact does not catch it; equal heights choose the smallest
slot ID. Settlement is immediate. The engine rebuilds the rig once, not
on ticks. `support` reports removed and settled slots; `without` still
previews loss without testing whether an edit would be accepted.

After the first removal `inspect.damaged_rig` shows the slots. The
`support` reply’s `digest` is the new `support` section of fingerprint
v2: authored geometry, edges, states, rest positions and bearings. With
no trial, the damaged rig returns `plan` and `support` at tick 0. With
traffic, `support` follows `custody` in the combined hash. Intact worlds
omit it. Solo motion still has no fingerprint.

`remove_support` is a fixture action, not a saved command. No slot or
journal format changes. Repeat from the original fixture, not the parcel
export. A finished walker still counts as an active trial until `clear_motion`.
Refusals leave the live world and any trial untouched:

| Condition | Error |
|---|---|
| Recording, slot, journal or ordinary CLI | `remove_support requires an unrecorded support fixture` |
| Crossing or streamed session (`--regions`) | ``unknown variant `remove_support`, expected one of …`` |
| Missing site or ordinary building in the rig session | `site has no authored support groups` |
| Unknown ID | `unknown support group` |
| Removed or settled slot | `support group is no longer attached` |
| More than one new fall | `cannot settle multiple support groups` |
| A settled block’s recorded bearing would disappear or fall | `cannot wake a settled support group` |
| Initial penetration of a surviving block | `fall starts inside another block` |
| Solo body in the sweep | `support fall is occupied` |
| Any other active trial, including all traffic | `remove_support requires no active trial` |

## Lift or remove the same roof

Can you tell inspection from damage? Pass the [fitted house](../scenes/support-roof.json)
to the same 32 KiB fixture loader. A single `Site` object instead of a
block array gives `rig` one root, `roof`. Use a fitted house without a
landmark; the entire assembly must fit within ±8 m. A normal `map` of
the same house has no removable slots.

```sh
cargo build --locked --release
target/release/strategy-engine --support-fixture scenes/support-roof.json > target/roof.jsonl <<'EOF'
{"op":"support","site":"rig","without":"roof"}
{"op":"capture","camera":{"tilt":76,"yaw":0,"span":16,"size":[640,448]}}
{"op":"pick","camera":{"tilt":76,"yaw":0,"span":16,"size":[640,448]},"pixel":[240,224]}
{"op":"shelter","at":[-2,1,0]}
{"op":"capture","camera":{"tilt":76,"yaw":0,"span":16,"size":[640,448]},"cutaway":"rig"}
{"op":"pick","camera":{"tilt":76,"yaw":0,"span":16,"size":[640,448]},"pixel":[240,224],"cutaway":"rig"}
{"op":"shelter","at":[-2,1,0]}
{"op":"remove_support","site":"rig","slot":"roof"}
{"op":"capture","camera":{"tilt":76,"yaw":0,"span":16,"size":[640,448]}}
{"op":"pick","camera":{"tilt":76,"yaw":0,"span":16,"size":[640,448]},"pixel":[240,224]}
{"op":"shelter","at":[-2,1,0]}
{"op":"fingerprint"}
EOF
jq -c '.stats.last_static // del(.png_base64)' target/roof.jsonl
jq -r 'select(.png_base64).png_base64' target/roof.jsonl |
  for view in intact lifted removed; do
    read -r png && printf '%s' "$png" | base64 -d > "target/$view.png"
  done
```

At noon, check the floor at pixel `[240,224]` and the grass to the right
of the house (columns 560–575, rows 141–151).

| State | Visible and picked | Cover at `[-2,1,0]` | Grass | Camera / sun triangles |
|---|---|---|---|---:|
| Intact | Roof | Roof at 5.5 m | Shaded | 2528 / 2624 |
| Cutaway | Floor | Same | Same | 2642 / 2624 |
| Removed | Floor | None | Lit | 2642 / 2642 |

A cutaway hides the roof only for that camera or pick. Removal discards
the whole roof section, including gables and upper chimney. Both passes
then draw the exposed room. No debris falls (`settled:null`). The fitted
plan stays intact; `inspect.damaged_rig` and the fingerprint’s `support`
section record the loss. Damage is not saved. Replay from the fixture,
not the exported plan. Re-placing `rig` with the original house in a
`site` command restores the roof and drops the support slots. Re-placing
the block rig also drops its slots. The [same edit refusals](#drop-one-beam-and-try-the-path-again)
apply. A cutaway after removal succeeds but hides nothing; an authored
[open hall](../scenes/open-hall.jsonl) refuses it with `no roof to lift: hall`.

| Object passed to `--support-fixture` | Load refusal |
|---|---|
| Missing construction, non-house kit or landmark present | `support fixture requires a plain fitted house` |
| Side over 16 m or assembly outside ±8 m | `house outside support fixture` |
| Building settings but no door | `building settings require a door` |
| Open hall (the `plan.sites.hall` object, not the map command) | `support fixture requires a fitted roof` |

## Test passage and rain cover

The renderer, picker and physical queries share one assembly per placed
site. A valid replacement builds a new assembly. Only the plan is exported.
The checks are read-only and need no GPU. Camera cutaways never affect them.

```sh
{
  for angle in 0 70 90; do
    jq -c --argjson angle "$angle" '.sites.hall.door_angle = $angle | {op:"map",plan:.}' scenes/workshop.json
    echo '{"op":"doorway","id":"hall","width":0.6,"height":1.8}'
  done
} | target/debug/strategy-engine |
  jq -c 'select(.result == "doorway") | [.hit.part, .vertical.part, .driven.part]'
```

Expect `["door","roof","door"]`, `["door","roof",null]`, then
`[null,"roof",null]`. A null hit means clear passage; null cover means
exposure. A contact reports the site, part, distance travelled in metres
and position (box centre or rain interception point).

`doorway` sweeps a square footprint straight from 1.5 m outside to 0.5 m
inside, with its bottom 4 cm above the 18 cm floor. Width is 0.1–2 m and
height is 0.5–3 m. The two rain checks start at the inside endpoint, 0.55 m
above ground, for vertical rain and rain falling inward at 45°. This tests
one approach, not whether a different path exists. The reply includes
`from`, `to`, `size` and `sample` for repeating the individual checks.

For arbitrary locations use **[x,y,z]** in metres, Y up, coordinates within
±20,000 m. For example, with the west-facing workshop door open:

```jsonl
{"op":"sweep","from":[-5,1.12,0],"to":[-3,1.12,0],"size":[0.6,1.8,0.6]}
{"op":"shelter","at":[-3,0.55,0]}
{"op":"shelter","at":[-3,0.55,0],"drift":[1,0]}
```

- `sweep` tests an axis-aligned box between two centre positions. Each
  full dimension is 0.01–100 m. Initial overlap and touching count. The
  complete segment is tested, not a series of discrete samples.
- `shelter` takes optional horizontal `drift` [x,z] in metres per metre
  of **fall** (each component −10 to 10). Positive X means rain moves east.
  The engine traces the reverse direction to find the nearest cover.
- Both test all generated site parts, including trim, furniture and basins,
  and raised terrain (site `$terrain`, part `terrace`, `stairs`, `span` or `relief`).
  Roads, footpaths and the base plane are not obstacles. There is no
  material permeability, general step solver or deflection model. The current
  implementation scans site bounds before testing individual parts.

### Sample vertical rain at a cutaway

Use `--rain-fixture 1` for steady rain or `0` for a dry control.
Rain falls vertically without a preset or with zero wind, as in this example.
Only a standalone resident session or `--drive [--compact]` accepts this
flag, before the optional resident scene path. It cannot be combined with
other fixtures, streamed regions, `--slot`, `--scenario` or `--journal`.
Without the flag, the two hosts reject the probe with
`rain_sample requires --rain-fixture 0 or 1`. This includes sessions with
support, wear or emission fixtures and `--drive` on a `.sqlite` survey,
even though those hosts won't accept the flag. The survey driver's
direct `rain_sample` call instead reports `rain_sample requires a resident scene`.
Normal schemas are unchanged.

Send an object, not a positional array. For example,
`echo '["rain_sample",[0,1,0]]' | target/debug/strategy-engine --rain-fixture 1`
returns `rain_sample requires a JSON object` (exit 1). The same holds for
`["rain_sample"]`, with either flag value or no flag.

```sh
bin=target/debug/strategy-engine
roof='{"op":"rain_sample","at":[-11,1,1]}'
street='{"op":"rain_sample","at":[0,1,-3.45]}'
{
  jq -c '{op:"map",plan:(. + {environment:{minute:1320}})}' scenes/courtyard.json
  printf '%s\n' "$roof" "$street" '{"op":"remove","id":"bakery"}' "$roof"
} | "$bin" --rain-fixture 1

printf '%s\n' '{"op":"key","key":"F6"}' '{"op":"click","label":"Night"}' \
  '{"op":"key","key":"F6"}' "$roof" "$street" '{"op":"key","key":"L"}' "$roof" "$street" |
  "$bin" --drive --rain-fixture 1 scenes/courtyard.json |
  jq -c 'select(.result == "rain_sample")'
```

Each reply echoes `at` in world metres and reports `raining`, `cover`
(the full `shelter` hit along the rain ray or null) and `wet`: rain reaches
that point **now**. Here the bakery roof intercepts the vertical ray at
y ≈ 4.74545 m; the street is wet. Lifting the roof with **L** changes neither
sample. Removing the building exposes the first point. With `0`, cover stays
the same but both points are dry.

The [offscreen test](../tests/agents/rain.rs) compares raw sample replies
at 30 and 144 Hz with worker limits 1 and 4, including during an orbit.
Reads don't paint or advance the trial. The flag belongs to the process,
not the world: replacement maps use their own geometry and wind. No plan,
fingerprint, journal or slot carries the flag. This fixture adds no visible
rain, sound, accumulation or simulation effects.

### Reverse wind across a roof

Which side of the bakery stays dry? [`wind_cm_s`](#set-a-resident-weather-preset)
gives the direction the air moves **toward**: +x east, +z south.
`[800,0]` carries rain east, leaving the east side of the bakery dry.

Rain falls at a fixed 8 m/s. Divide each wind component by 800 to get
metres of horizontal travel per metre of fall. There is no normalization:
`[800,800]` moves rain 1 m east and 1 m south, about 1.41 m horizontally
per metre of fall. The engine traces back upwind to the first obstruction,
even with `--rain-fixture 0`.

`rain_sample` ignores `seed` and `rain_permille`. No rain is drawn and
surfaces don't become wet. The fall speed and derived drift aren't saved
or fingerprinted. `shelter` still uses only its own `drift`, vertical by
default; `rain_sample` accepts no `drift`.

```sh
bin=target/release/strategy-engine
east='{"op":"rain_sample","at":[-6,1,1]}'
west='{"op":"rain_sample","at":[-18,1,1]}'
jq -c '{op:"map",plan:(. + {environment:{weather:{seed:7,wind_cm_s:[800,0],rain_permille:0}}})}' \
  scenes/courtyard.json > target/east.jsonl
{
  cat target/east.jsonl
  printf '%s\n' "$east" "$west"
  echo '{"op":"set_weather","weather":{"seed":7,"wind_cm_s":[-800,0],"rain_permille":0}}'
  printf '%s\n' "$east" "$west"
} | "$bin" --rain-fixture 1 | jq -c 'select(.result=="rain_sample") | [.cover.part,.wet]'

printf '%s\n' '{"op":"click","label":"bakery"}' "$east" "$west" \
  '{"op":"key","key":"L"}' "$east" "$west" |
  "$bin" --drive --rain-fixture 1 target/east.jsonl |
  jq -c 'select(.result=="rain_sample") | [.cover.part,.wet]'
```

Expect `["roof",false]`, `[null,true]`, then the opposite order after
reversal. At the sheltered point the ray rises 3 m while crossing 3 m
to the gable, hitting y ≈ 4 m. The viewer keeps the eastward wind:
expect the first pair twice. **L** lifts the drawing, not the roof.

## Replay a walk

Run [walk.jsonl](../scenes/walk.jsonl) and append the following lines.
After 180 ticks the body has covered 6 m. At 414 it should still be moving.
One more tick should return `arrived`. The last line checks a closed door
at 120 m/s: even a two-metre tick must stop at first contact.

```jsonl
{"op":"step","ticks":234}
{"op":"step","ticks":1}
{"op":"travel","route":{"doorway":"mill"},"speed":120,"width":0.6,"height":1.8}
{"op":"step","ticks":1}
```

Choose one route:

- `{"path":"bakery"}` follows the inspected path **in reverse**, from the
  road to the threshold, then 0.5 m inside. A missing path is an error.
  Turns leave 1.5 m of straight approach for the hinge where space permits.
  A connection is not a guarantee of clearance.
- `{"doorway":"mill"}` uses the exact segment of the doorway probe.
- `{"between":{"from":"bakery","to":"mill"}}` walks from 0.5 m inside
  the bakery out to the road, follows the shortest connected road centre
  line to the mill path, then walks to 0.5 m inside the mill.
- `{"points":[[0,0],[1,0],[1,3]]}` visits 2–4,096 ground coordinates
  in order, within ±10,000 m, with no consecutive duplicates. On relief,
  the engine inserts waypoints at facet crossings to follow the surface.
  The 4,096-point limit also applies after inserting relief facets, grade
  boundaries and stair steps. A wide box can hit a steep slope.
- `{"on":{"level":"ridge","points":[[-4,0],[0,0],[4,0]]}}` names
  the support for every waypoint at a [layered crossing](#cross-above-a-tunnel).
- `via` names the support per waypoint. Omit `level` only at an unambiguous
  point. In the [ridge scene](../scenes/ridge.jsonl) this route starts
  inside the tunnel, visits both stair landings in order and arrives
  directly above its start on tick 1,831:

```json
{"op":"travel","route":{"via":[{"at":[0,0],"level":"ground"},{"at":[0,7]},{"at":[-3.75,7]},{"at":[-3.75,21]},{"at":[-7,21]},{"at":[-7,5]},{"at":[-7,0]},{"at":[0,0],"level":"ridge"}]},"speed":2,"width":0.6,"height":1.8}
```

Only a complete pair of stair or [grade](#deliver-across-a-level-rim)
landings changes surfaces. Otherwise,
`travel` and `forecast` refuse a valid route for lack of support **if and
only if** some part of the walker's square footprint lacks walkable ground
on its level along the reachable path. The body sweep follows the actual
elevation, including each relief facet. Its first hit ends the check:
neither the rest of that leg nor later legs need support. All waypoints
and level changes must still be valid.

The [support check](../src/terrain.rs) covers the entire swept
footprint, not just the centre or a few samples. A `surface` error, solid
rock, a stair flight or an overhang beyond a shelf or span edge means no
support. The toe itself belongs to ground. Touching a blocking face is
legal; crossing it is not. A footprint may share an edge with a stair
flight only if that flight's own treads block the body at the same instant.
At a corner, each flight must pass this test, regardless of which hit is
reported. Another obstacle cannot make a cleared low tread into support.
The [regression tests](../tests/terrain/support.rs) compare both outcomes
against independent surface queries up to the raw sweep stop.

Speed is 0.1–120 m/s. Width (0.1–2 m) sets both horizontal dimensions;
height is 0.5–3 m. The box stays at the same raised height as the doorway
probe. At startup the engine sweeps each reachable segment once, from
waypoint to waypoint. Stepped travel stops at that exact full-segment
contact, not a new sweep between rounded tick positions. A grazing hit
therefore has the same tick, obstacle, position and distance in `forecast`
and `step`, regardless of how ticks are batched.
The motion reply gives 3D centre positions, total distance and status.
`blocked` includes the first `hit` with distance from the **route start**.
An initial collision on supported ground blocks at tick zero. Both terminal
states freeze the clock.

There is no random input or wall clock. Replaying a command prefix in a
fresh process on the same build restores the trial. A rejected command or
query leaves it intact. Committing a layout edit clears it; `step` then
requires a new `travel` or `traffic`. Map exports contain no runtime state.

### Inspect foot contacts

In a session, use `pose` with `id: 0` for solo travel or the resident
index for traffic and supply. Read ticks 68–83 climbing the ridge:

```sh
{
  head -n 1 scenes/ridge.jsonl
  echo '{"op":"travel","route":{"points":[[-7,21],[-7,5]]},"speed":2,"width":0.6,"height":1.8}'
  echo '{"op":"step","ticks":67}'
  for tick in $(seq 68 83); do
    echo '{"op":"step","ticks":1}'
    echo '{"op":"pose","id":0}'
  done
} | target/release/strategy-engine |
  jq -c 'select(.result=="pose") | [.left.planted,.right.planted,.left.position,.right.position]'
```

The right foot starts planted. At tick 72 both touch down; the left
stays at `[-7.096, 10/28, 19.05]` through tick 79. At 80 the right
is planted again. Positions are world `[x,y,z]` metres. The body’s
`position` stays `null` for queued, idle and arrived residents; their
feet are reported at rest on the route, not added to the road.

Provisional contacts alternate every 0.24 m of accepted travel. Through
each step, the swing lifts `0.07 × 4t(1−t)` metres above its own surface
for fraction `t`. Waiting or blocking sets both feet down. Samples stop
at the leg start, end or earlier collision. On stairs a 0.045 m half-boot
gets 0.005 m margin at each riser. Horizontal measurements scale down
below 0.6 m width. The read itself neither advances nor draws the walker.

On flat ground, check a transfer of support that rounds just past step
15 if computed by dividing the accepted distance by 0.24:

```jsonl
{"op":"travel","route":{"points":[[0,0],[8,0]]},"speed":2,"width":0.6,"height":1.8}
{"op":"step","ticks":107}
{"op":"pose","id":0}
{"op":"step","ticks":1}
{"op":"pose","id":0}
{"op":"step","ticks":1}
{"op":"pose","id":0}
```

At tick 107 the right foot is about 0.03349 m up. At 108 both report
`planted: true` and exactly zero height. At 109 the left is about
0.03349 m up. When speed and the capped width round-trip in micrometres,
the boundary check uses integer products and accepted ticks, not time
spent waiting. Finer inputs keep their original fractional phase rather
than rounding into contact. Horizontal samples always use the committed
distance.

### Draw the ridge footfalls

Capture the same walker twice, with the camera fixed behind the stairs:

```sh
{
  head -n 1 scenes/ridge.jsonl
  echo '{"op":"travel","route":{"points":[[-7,21],[-7,5]]},"speed":2,"width":0.6,"height":1.8}'
  for ticks in 72 3; do
    echo "{\"op\":\"step\",\"ticks\":$ticks}"
    echo '{"op":"pose","id":0}'
    echo '{"op":"capture","camera":{"target":[-7,19],"target_y":1.15,"span":4,"yaw":15,"tilt":30,"size":[800,600]}}'
  done
} | target/release/strategy-engine > target/boots.jsonl
jq -r 'select(.png_base64) | .png_base64' target/boots.jsonl |
  for tick in 72 75; do
    read -r png && printf '%s' "$png" | base64 -d > "target/boots-$tick.png"
  done
```

Compare `target/boots-72.png` and `target/boots-75.png`. Both soles start
on the second tread. The body rises 0.10 m; the left sole stays put and
the right lifts about 0.068 m. The two `pose` replies in `target/boots.jsonl`
give the unrounded contacts. The colour and sun passes share the same
[32-byte instance](#read-frame-and-renderer-counters).

Each foot uses one word, low bits first: signed 10-bit forward and lateral
offsets in 1/1024 m, then signed 12-bit height from the box bottom in
1/2560 m. Round to nearest (ties away from zero), clamping each horizontal
axis to [−0.5, 0.4990234375] m and height to [−0.8, 0.799609375] m. Within
range the maximum rounding errors are 0.00048828125 m per horizontal axis
and 0.0001953125 m vertically, before heading and world-space float error.

### Queue a group

On [highroad](../scenes/highroad.json), send:

```jsonl
{"op":"traffic","flows":[{"from":"bakery","to":"mill","count":50,"interval_ticks":24}]}
{"op":"step","ticks":1560}
{"op":"step","ticks":3600}
```

Or use [the viewer trace](../tests/traces/highroad.jsonl) with
`--drive scenes/highroad.json`. **Send 50** uses standard 0.6 × 1.8 m
bodies at 2 m/s, released 24 ticks apart regardless of the probe sliders.
All 50 are on the road at tick 1,560. At tick 4,619 the trial freezes
with 50 arrivals. Inspect `traffic` on driver frames or the `traffic`
reply in a session. The agent array is in stable priority order. Compare
the last agent's `arrived_at` with its scheduled `release` plus the
lane's unobstructed duration: the extra 833 ticks are its `wait_ticks`.

Use 1–256 flows, 1–16,384 agents total and intervals of 1–3,600 ticks. Each
lane shares a static forecast. Agents wait off the road until their
entrance clears, reserve space for turns, and leave the scene on arrival.
The model is single-file: no passing, steering or automatic rerouting.
Opposing flows can stall. A physical obstruction leaves the front walker
`blocked` at the lane forecast's hit; a head-on jam leaves walkers
`waiting`. A stalled trial stops when nothing can advance. Successful
layout edits discard the trial. A cancelled drag restores it.

### Measure thousands of walkers

[The avenues fixture](../scenes/avenues.jsonl) sends 128 people down each
of 64 parallel roads. In the viewer, choose **Frame sites**, then **P**.
The sidebar reports road occupancy, queues and how many CPU workers
actually ran the last tick. Home returns to street scale. At tick 3,200
all 8,192 are on the road, not just scheduled. To reproduce without a window:

```sh
{
  cat scenes/avenues.jsonl
  echo '{"op":"step_census","ticks":3200}'
} | target/release/strategy-engine | jq 'select(.result=="census")'

for n in 1 4; do
  STRATEGY_WORKERS=$n cargo test --release --locked --lib city_ticks -- --ignored --nocapture
done
cargo test --release --locked --lib benchmark_avenues -- --ignored --nocapture
```

The first probe times 480 individual steps and checks serial replay at
tick 3,680 and after all arrivals. The second uses the same synchronized
[frame method](#measure-completed-viewer-frames) with 90 warmup frames
at each zoom. It checks all 8,192 poses fit in two walker draws at wide
zoom (26 draws including terrain, ribbons and site pages);
a closer view only submits potential visible bodies and shadow casters.
The pose buffer grows in powers of two from 128. Simulation doesn't
depend on the camera. Neither benchmark times JSON output or route setup.

A local grid narrows collision checks. Only independent groups of routes
(districts) step concurrently. Group lanes by connected components of
overlapping swept segments, including reverse legs and original routes
behind detours. Long legs group adjacent segments into at most 64 boxes;
false positives only reduce parallelism. Within each group, collisions
still use input priority. Resident and lane IDs never move.

At setup, on a destination change or after a diversion, regroup the
lanes. Up to four lanes compare directly. For more, sort lane envelopes
along X or Z. Choose the axis with lower mean coverage: the sum of lane
envelope widths on that axis divided by its full extent (highest upper
bound minus lowest lower bound).
Staggering parallel streets can spread their starts far apart even when
their lengths overlap. This estimate can be fooled by outliers; dense
layouts can still require every pair.

Stop only at a strict gap. Touching envelopes still need the 3D segment
test. Districts retain minimum-lane order and input order within each
district. The sweep stores only X and Z: 10 KiB of span entries for 256
lanes instead of 14 KiB on a 64-bit build.

Run `cargo test --locked --lib traffic::space::regroup -- --nocapture`.
Count endpoint comparisons (including the sort) and corridor checks,
not the shared final ordering. On 256 disjoint streets with starts
staggered by 9 m along the road and rows 8 m apart, choosing the widest
spread of starts took 65,535 checks, against 32,640 for all pairs. The
new sweep took 2,458 in either orientation. On 128 streets shared by
pairs of lanes, checks fell from 67,244 to 2,864. The 8,192-check budget
applies only to the listed layouts and allows for differences in sorting.
The tests compare district sizes and lane order with an all-pairs scan
and check for allocations during regroup.

For timings on unstaggered streets, run
`cargo test --locked --lib measure_regroup -- --ignored --nocapture`.
Provisional debug medians under load (seven batches, setup excluded)
were 10.16 ms for all pairs vs 0.327 ms for the sweep on 256 lanes.
On three lanes both methods made three checks (1.81 µs vs 2.30 µs).
Timings are not pass criteria.

Traffic ticks must not allocate, even when a crew changes destination.
The verification pass counts allocations on each step through departures,
stair crossings, district changes, shortage and restock. Run just this
check with `cargo test --locked --test traffic_allocations`.
The inline checks exclude setup, orders between ticks and JSON. Separate
one- and four-worker processes count all allocations across the live
split through tick 721, including submission of those measured batches
to a warmed pool. Cold worker startup and arbitrary Rayon batch submissions
are not allocation-free guarantees.

In the avenues fixture, replace the last flow with a copy of the first:
only that pair shares a district (63 total). A trip from the bakery to
mill-16 in the town fixture links some wards but leaves 13 districts.
The tests compare their internal state to one serial collision grid,
including clocks and route progress deliberately absent from JSON.
Small trials (under
2,048 people) run inline. A single district also runs inline unless at least
2,048 people are preparing or working at the start of the step request.
Personal task updates can split even when movement can't. Parallel updates
share a pool of up to four workers by default; set `STRATEGY_WORKERS`
to 1–64 before launch. The census includes timing-dependent worker usage;
traffic replay state does not. This deliberately favourable layout tests
throughput, not a town where everyone competes for the same bridge.

### Compare fixed wear grades

Is the west approach busier than the east one? This is a fixed colour
test, not a traffic counter. Give the resident session a `map` first.

```sh
{
  head -1 scenes/grade.jsonl
  echo '{"op":"capture","camera":{"size":[832,832],"yaw":0,"tilt":60,"span":26,"target_y":5.015625}}'
  echo '{"op":"capture","camera":{"size":[832,832],"yaw":0,"tilt":60,"span":26,"target_y":5.015625},"cutaway":"pass"}'
} | target/release/strategy-engine --wear-fixture scenes/wear.json > target/wear.jsonl
jq -sr '.[1].png_base64' target/wear.jsonl | base64 -d > target/deck.png
jq -sr '.[2].png_base64' target/wear.jsonl | base64 -d > target/tunnel.png
```

The west bank at `[-9,0]` darkens more than the east at `[8,0]`.
The dark square on `pass` at `[0,0]` lifts with the cap. Compare with
the same replay without the flag and file: the road directly below is
unchanged. Also check the north door path and the grass at `[3,3]`.
The pixel test requires the drop in mean RGB on the west bank to exceed
the east by more than 15 byte values. Colour and strength are provisional.

The [fixture](../scenes/wear.json) names a level (`ground` or a span ID),
the lower `[x,z]` corner of a half-open metre cell and a grade from 1 to 3.
Use 1–64 unique cells, at most 16 KiB and four tile layers. Cells must
fit the relief square, or ±10,000 m without relief. A bad fixture stops
startup. A successful `map`, `relief`, `generate` or `reset` clears both
the fixture and its cached renderer. Nothing is saved.

`stats.last_upload.wear_bytes` counts 256 bytes of deck bounds plus
16 bytes of addressing and 48 × 48 single-byte grades per tile and level.
The two layers cost 4,896 bytes once (9,536 maximum), then zero. This
buffer is included in `estimated_renderer_bytes`; no texture row padding,
extra vertices, draws or walker bytes. Ordinary captures omit the field.

### Measure distance travelled

Which road stays busy when a convoy stops? The `lane_distance` reply
contains `tick`, `lanes_um` in zero-based input order (1–256 lanes) and
`total_um`. Each walker contributes their accepted 3D route distance,
rounded once to integer micrometres, including the last fraction before
arrival or obstruction. Subtract two readings for an interval. Waiting,
queueing and drawing add nothing. This measures travel, not surface wear.

```sh
{
  cat scenes/avenues.jsonl
  echo '{"op":"step_census","ticks":3200}'
  echo '{"op":"lane_distance"}'
  echo '{"op":"convoy","lane":0,"action":"hold"}'
  echo '{"op":"step_census","ticks":264}'
  echo '{"op":"lane_distance"}'
} | target/release/strategy-engine | jq -c 'select(.result=="lane_distance") | [.tick,.lanes_um[:2],.total_um]'
```

Expect `[3200,[7150933376,7150933376],457659736064]` and
`[3464,[7150933376,8277333376],528622936064]`. Lane 0 stays still;
each other lane adds 128 × 264/30 metres. Start a new trial to reset.
Supply and shuttles require `track_distance` before the first step or
diversion. Otherwise `lane_distance` refuses with
`lane_distance requires single-trip traffic or track_distance at tick zero`.
No tracking is available for solo travel or streamed surveys.

### Follow a diverted crew

Which road did the carriers actually use? On the ridge, divert the first
two outbound carriers but leave the last order and all returns alone:

```sh
{
  head -1 scenes/ridge.jsonl
  cat tests/terrain/{layered-roads,stair-delivery,distance-detour}.jsonl
} | target/release/strategy-engine | jq -c 'select(.result=="surface_distance") | [.tick,.lanes_um,.total_um]'
```

The two readings at tick 160 both give 9,666,666 µm. The detour shares
the walked prefix. At completion expect `[[285000000,255000000]]`: two
100 m trips and one 85 m trip out, three 85 m trips home. The 540 m
total includes six metres on `ground` and six on `ridge` at `xz:[0,0]`.
`cells` lists only positive distances, ordered by level then X and Z.
Cells own `[x,x+1) × [z,z+1)` in world metres, even at a region edge.
The split follows the 3D route and its level changes, including risers.
It subtracts rounded cumulative endpoints, not separately rounded steps.

Tracking reserves at most 4,096 directed routes across lanes, including
possible reassignments, and 65,536 surface intervals. Activation or a
new detour over budget fails without changing the trial. Each turn stores
the completed count against the actual route before restoring or swapping
it. `surface_distance` uses 128-bit integer µm; the compact `lane_distance`
refuses totals over 64 bits. Reads do not advance or change the trial.
Only tracked trials append `surface_distance.v1`, the directed cut tables
and retired counts to the v2 `lanes` fingerprint section. Untracked
fingerprints are unchanged. This measures movement, not visible wear.

Run `cargo test --locked --test surface_distance tracking_is_explicit`
to fill the 4,096 routes, then refuse a bypass. The held carrier moves
zero metres in 30 ticks. Release it and step 225 ticks: it reaches
`[-4,0]` on the original shortcut, with 7,500,000 µm outbound and no
credit on the bypass at `[-3,1]`.

`cargo test --locked --lib traffic::distance` also checks that a refused
level change preserves seven retired 23 m trips. At a closed mill door
the lead walker’s travel clock stops at tick 2,582 even as the follower
keeps walking through tick 2,612.

The editor skips `lane_distance` and `surface_distance` when loading a
trace, even where a live session would refuse the read. Keep `track_distance`
in the trace: it changes the trial, not the saved plan. A future journal
or save of a running trial must preserve tracking or refuse the save.

### Follow individual work orders

[Shift](../scenes/shift.jsonl) sends 12 residents to the mill with
alternating jobs. Start the viewer with this file and press **P**, or run:

```sh
{
  cat scenes/shift.jsonl
  echo '{"op":"step_census","ticks":60}'
  echo '{"op":"resident","id":1}'
  echo '{"op":"step_census","ticks":1740}'
  echo '{"op":"step_census","ticks":900}'
} | target/release/strategy-engine | jq 'select(.result=="census" or .result=="resident")'

target/release/strategy-engine --drive scenes/shift.jsonl < tests/traces/shift.jsonl |
  jq -c '[.traffic.tick,.traffic.arrived,.traffic.work,.playing]'
```

At tick 60, resident 1 is ready to bag but waits for resident 0 to finish
preparing at tick 120. At 1,800 everyone has arrived but eight still have
work left. Playback stops at tick 2,337 with 84 units across 12 finished
jobs. The traffic clock doesn't stop just because the road is empty.

Add `orders` to an ordinary flow. One order per person gives a custom
roster; shorter patterns repeat in order. An omitted or empty list means
travel only. Each order has a scenario-defined `job` ID, optional
`prepare_ticks` (default zero), positive `unit_ticks` and positive `units`.
The resident ID is the zero-based agent index across flows, stable within
the trial. Inspect `agent.task` for the order index, phase, completed
units and ticks left on the current preparation or unit.

- Everyone prepares from tick zero. Departure needs both readiness and
  the scheduled departure slot. Earlier residents keep priority within
  a lane. Preparing and ready residents both count as queued.
- A travelling task can be waiting or blocked: check `agent.state`.
  No output accrues until arrival. A crate is delivered on arrival;
  only then does the first production interval begin.
- Arrivals include both working and finished residents. An obstruction
  doesn't stop other residents from finishing. Units count completed
  intervals, **not** persistent inventory. The engine executes assigned
  jobs, not an economy, resource recipes or a save system.

For large runs, `step_census` advances the same clock as `step` without
serializing thousands of agents. The release benchmark below times 480
single ticks after warmup and compares serialized state with serial replay.
It alternates two jobs on the avenues and separately sends everyone to one
stair flight on the hillside. Compare `on_road`, `queued`, `work` and
`task_workers_last_tick` as well as time. A fast queue isn't a fast delivery.

```sh
for n in 1 4; do
  STRATEGY_WORKERS=$n cargo test --release --locked --lib benchmark_shifts -- --ignored --nocapture
done
```

### Make the return trip

Add `"trips":3` to an ordinary flow to repeat its assignment three times
(default 1, range 1–256). At the end of each outbound leg the group waits
until its final arrival and all destination work is done. It then walks
back empty at normal body width. Only when everyone is home does fresh
preparation start. The final trip ends at the destination. This policy
prevents a single-file group meeting itself head-on; separate flows can
still block one another. It is not autonomous job selection.

In [the shuttle](../scenes/shuttle.jsonl), watch resident 0 on the stairs:

```sh
{
  cat scenes/shuttle.jsonl
  for ticks in 640 1380 920 3600 300; do
    echo "{\"op\":\"step_census\",\"ticks\":$ticks}"
    echo '{"op":"resident","id":0}'
  done
} | target/release/strategy-engine | jq -c 'select(.result=="resident") |
  [.tick,.trip,.from,.to,.carrying,.agent.task.units_done]'

target/release/strategy-engine --drive scenes/shuttle.jsonl < tests/traces/shuttle.jsonl |
  jq -c 'select(.png_base64) | [.traffic.tick,.traffic.lanes[0].manifest,.traffic.work]'
```

Four loaded walkers climb at tick 640. At 2,020 the same four are on
their way down without packs. At 2,940 they are carrying four more.
The last work finishes at 6,737: 12 deliveries, 36 completed units, four
residents. The original `from` and `to` on a lane name the outbound route.
Its `forecast` and the resident query follow the **current** direction.
`trip` counts outbound runs from 1. `returning` in the census counts
people assigned to a return leg, including those waiting at either end.
Arrival count, release and wait times describe the current leg. The
manifest and work units accumulate; only the last run credits finished jobs.

### Dispatch from finite stock

In [the supply trial](../scenes/supply.jsonl) three carriers serve two
requests. The mill has just one of the two timber crates the store wants.
Rather than wait for more, the crew returns empty and switches to grain.

```sh
{
  cat scenes/supply.jsonl
  echo '{"op":"step_census","ticks":1620}'
  echo '{"op":"resident","id":0}'
  echo '{"op":"step_census","ticks":3600}'
  echo '{"op":"step_census","ticks":600}'
  echo '{"op":"supply_plan"}'
  echo '{"op":"restock","stock":{"site":"mill","good":"timber","units":1}}'
  echo '{"op":"step_census","ticks":1200}'
} | target/release/strategy-engine | jq -c 'select(.result=="census" or .result=="resident" or .result=="supply_plan")'

target/release/strategy-engine --drive scenes/supply.jsonl < tests/traces/supply.jsonl |
  jq -c 'select(.png_base64) | [.traffic.tick,.traffic.status,.traffic.supply.requests,.editor_error]'
```

At tick 1,620 three carriers are descending the stairs with grain.
At 5,638 all three are home. The bakery has five grain and the store one
timber. The clock stops at `shortage`, not a road jam. **Restock +1** on
the first request and **P** finish the missing delivery and return at
6,691. **Order +1** instead adds demand (`{"op":"reorder","request":0,"units":1}`).

Which crew gets the last grain when two crews leave the same mill?

```sh
{
  head -1 scenes/supply.jsonl
  cat tests/dispatch/competing.jsonl
  echo '{"op":"step","ticks":3600}'
} | target/release/strategy-engine | jq -c 'select(.supply) |
  [.tick,.status,[.lanes[] | [.delivery.request,.active]],.supply.stock]'
```

At tick zero crew 0 claims two grain for the store (request 0). Crew 1
claims the one remaining grain for the bakery (request 1), leaving four
unclaimed. At `shortage` (tick 3,279) the mill has zero, the store two and
the bakery one. `cargo test --locked --test dispatch` also compares the working
street's raw replies with the compiled baseline at worker limits 1 and 4.

What if a rule refuses the second load? Replay the test-only rule:

```sh
cargo test --locked --lib refused_dispatch_is_atomic_with_production_due
```

At tick 1 the mill would finish three planks and start its next batch.
Crew 0 asks for one plank. Crew 1 sees two left but has only one carrier.
Taking two returns `crew 1: load exceeds stock, demand or crew capacity`;
taking zero returns `crew 1: cannot skip the last eligible request`.
Neither refusal publishes the batch, stock changes, turns or tickets.
The traffic reply, custody log and fingerprint match a run stopped just
before dispatch. The test retries explicitly, never by automatic fallback.

Replay the session boundary with `cargo test --locked --lib traffic::supply::retry`.
The tests inject a refusal, not a new JSON command. A four-tick `step`
stops at tick 1 when crew 1 refuses tick 2. A `step_census` refusal leaves
it there again, with six planks pending. Remove the refusal and the next
`step` finishes three planks at tick 2 and reserves two. The second batch
finishes at tick 4. Stock, custody and every fingerprint section match an
uninterrupted run through tick 6.

- Give each crew a home and a positive headcount. Each home needs at least
  one outgoing request. Use 1–256 crews and requests, at most 16,384 people
  and up to 2,816 stock rows for site/good pairs used by requests or
  production. Goods are IDs. Each request and the total of current stock
  plus all planned outputs must fit in unsigned 32 bits.
- Crews claim in input order. Each takes the first outstanding request at
  home with available stock. One batch goes to one destination, up to one
  crate per person. Spare members stay idle until that crew is back.
  Deliveries can supply another crew from the next tick.
- The census's `supply.available + supply.reserved + supply.carried` equals
  starting stock plus restocks plus `produced` minus `consumed`.
  Reservations are still at the source but
  cannot be claimed again. `delivered` counts transfers, **not** extra goods.
  For balances by site read `supply.stock` on a full traffic reply. Lane
  manifests cover the current batch; `resident.request` names its job.
- **Copy supply plan** or the `plan` from `supply_plan` can seed a fresh
  `supply` command on the same layout. It preserves stock, unfilled requests
  and remaining batches, not elapsed time or history. Export fails while
  crews are out or batches are running.
  Clearing the trial, starting another or editing the map discards the live
  ledger. For exact mid-trip replay, keep the command stream.

### Run a production chain

In [the production trial](../scenes/production.jsonl), two grain make
one flour at the mill. One flour and one fuel make two bread at the
bakery. Six carriers connect the stations; the recipes are scenario
data, not built-in building behaviour.

```sh
{
  cat scenes/production.jsonl
  for n in 563 1 300 3600 3600 1000; do
    echo "{\"op\":\"step_census\",\"ticks\":$n}"
  done
  echo '{"op":"restock","stock":{"site":"bakery","good":"fuel","units":1}}'
  echo '{"op":"step_census","ticks":3600}'
} | target/release/strategy-engine | jq -c 'select(.result=="census") |
  [.tick,.status,.supply.processing,.supply.consumed,.supply.produced,.supply.delivered]'
target/release/strategy-engine --drive scenes/production.jsonl < tests/traces/production.jsonl |
  jq -c 'select(.png_base64) | [.traffic.tick,[.traffic.supply.production[].due],.editor_error]'
```

The second grain arrives at 563. The mill consumes both at 564 and
releases flour at 864, not a tick earlier. At 8,911 the bakery still
has flour, but lacks fuel. Add one fuel and let the oven run even though
all six carriers are idle. At 11,747 all four bread are in the store.

Use up to 256 entries in `plan.production`. Each runs one batch at a time
at a building, with 1–8 distinct local inputs, one output, positive
quantities and a positive duration in ticks. `batches` is a finite count.
Each tick publishes all due outputs, starts eligible jobs in list order,
then admits freight. A start takes **all** inputs or none. Goods arriving
during movement become available for the next tick. The full reply gives
each station's `finished` batch count and absolute `due` tick (null if
idle). Processes model elapsed time, not worker staffing or a labour cost.

### Run the readiness reference replay

Can the bakery supply the store while a second convoy is still leaving the
lodge? The [saved plan](../scenes/readiness.jsonl) puts two generated towns
east of the 384 m Highlands relief. The east town’s market roads start at
x = 401 m, 209 m beyond the relief’s east edge at x = 192 m. The tree-lined
approach runs straight for 2.19 km from the lodge, then turns west for an
11 m spur (2,201 m total). A separate road crosses under the dry ridge
between the towns.

The [test](../tests/agents/readiness.rs) rebuilds the plan from seeds 17,
18 and 26 and compares every byte, including the final newline. Keep the
saved copy for direct session and viewer use. It uses 988 of the scenario
loader’s 1,024 opening braces, leaving 36.

```sh
cargo test --locked --release --test agents readiness::
```

The long replay runs in release and is ignored in debug. To inspect the
[same commands](../tests/dispatch/readiness.jsonl) yourself:

```sh
set -e -o pipefail
bin=target/release/strategy-engine
root=$(mktemp -d)
mkdir "$root/gate"
cp scenes/readiness.jsonl "$root/gate/plan.jsonl"
echo '{"op":"describe_scenario","revision":"gate"}' | "$bin" --scenario "$root" |
  jq -e .manifest > "$root/gate/manifest.json"
for n in 1 4; do
  STRATEGY_WORKERS=$n "$bin" --scenario "$root" < tests/dispatch/readiness.jsonl > "$root/$n"
  jq -c 'select(.result=="census") | [.tick,.on_road,.queued,.supply.delivered]' "$root/$n"
  jq -c 'select(.result=="fingerprint")' "$root/$n" > "$root/$n.fp"
done
cmp "$root/1.fp" "$root/4.fp"
rm -r "$root"
```

| Tick | On road | Queued | Delivered units (cumulative) |
|---:|---:|---:|---:|
| 360 | 12 | 16,368 | 0 |
| 1,360 | 31 | 16,349 | 2 |
| 3,360 | 70 | 16,311 | 3 |
| 5,860 | 119 | 16,264 | 7 |
| 9,210 | 185 | 16,195 | 8 |
| 12,610 | 250 | 16,128 | 10 |

At tick 360 set the clock to 22:00. Residents 0 and 1 carry grain units
0 and 1. Both fingerprints (360 and 12,610) must match across worker limits.
Only `worker_limit`, `workers_last_tick` and `task_workers_last_tick` may
differ in census replies. Four workers allowed does not mean four were busy.

The release selection also restores the recorded prefix into a fresh session at
22:00 on tick 360. Both sessions must show all 16,380 active tickets: two
grain and ten timber loads carried, and 16,368 timber loads reserved. The
oldest retained event is #12,296. A reservation missing from the ring still
has an active ticket with a null sequence.

By 12,610 both machines have finished two batches. The ten deliveries are
four grain, two flour and four bread. All four bread are in the store.
Of 16,378 timber loads, 250 are carried and the rest reserved; none has
arrived. This is a resident test with a fixed night setting, not streaming,
rain or a restart from a save. Each process replays from tick zero.

#### Match the first bread credit at night

Keep the same plan and 16,384 residents. Instead of setting the time at
tick 360, start at 17:00 with [progression](#advance-time-with-a-trial), rate 91
and remainder 2,200. Run the [offscreen comparison](../src/viewer/drive/night.rs):

```sh
for n in 1 4; do
  STRATEGY_WORKERS=$n cargo test --locked --lib daylight_first_bread_at_night -- --ignored --test-threads=1
done
```

At tick 5,474 the headless reply shows no bread delivered or in the store.
At **5,475** both counts reach one. The minute changes on that tick:
2,200 + 5,475 × 91 = 139 × 3,600 + 25, or **19:19** with remainder 25.
The viewer replays through 5,465,
selects bread and plays 5 frames at 30 Hz or 24 at 144 Hz. Both match the
headless clock, light and nine fingerprint sections. Compare scene PNGs
at both limits and the full viewer PNG with one worker; the sidebar shows
how many workers actually ran, which can vary with a pool.

#### Follow grain through dusk

Follow resident 0 from the store to the mill on the same readiness plan.
Start at 10:31 with rate 1,800 (one minute every two ticks). Run the
[offscreen replay](../src/viewer/drive/night.rs) at 30 and 144 Hz:

```sh
for n in 1 4; do
  STRATEGY_WORKERS=$n cargo test --locked --lib daylight_grain_through_dusk -- --ignored --test-threads=1
done
```

Compare the displayed time, frame light, carrier and delivery against the
headless replay at ticks 896/898/900 (17:59–18:01) and 1,016/1,018/1,020
(18:59–19:01). The light is ambient only from 18:00 through 19:00. Lift
the mill roof with L at both endpoints: the scene changes, but `shelter`
at [232.25, 2.5, 35] still hits the same roof. At 19:01 direct moonlight
begins and the mill receives its first grain.

### Profile the readiness delivery from two cameras

Does a shot of the bakery still exercise the convoy on the lodge road?
Replay the [town](../tests/traces/readiness-town.jsonl) from tick zero,
then the [road](../tests/traces/readiness-road.jsonl) from a fresh replay
of the same dispatch through tick 9,210. Both use a 58 m span, roofs on,
centred at [214.34, 39.43] m and [361.48, −2047.06] m respectively.
The virtual 6 Hz display advances ten simulation ticks per playing frame;
it is **not** a measured frame rate. This block runs the offscreen check
with a wgpu adapter, then exports compact replies and one row per paint:

```sh
set -e
cargo test --locked --release --test agents readiness::profile:: -- --include-ignored --test-threads=1

cargo build --locked --release
bin=target/release/strategy-engine
dir=$(mktemp -d)
for view in town road; do
  end=2; first=107; last=1387
  if [ "$view" = road ]; then end=14; first=1094; last=1435; fi
  { cat scenes/readiness.jsonl; sed -n "2,${end}p" tests/dispatch/readiness.jsonl; } > "$dir/$view.jsonl"
  STRATEGY_WORKERS=1 STRATEGY_DRIVE_HZ=6 STRATEGY_GPU_PROBES=0 \
    "$bin" --drive --compact "$dir/$view.jsonl" < "tests/traces/readiness-$view.jsonl" > "$dir/$view.out"
  jq -c 'select(.replay_state) | [.census.tick,.census.on_road,.census.queued,
    .census.supply.delivered,.replay_state.walkers]' "$dir/$view.out"
  jq -cs --argjson first "$first" --argjson last "$last" '
    reduce .[].samples[]? as $s ({}; .[$s.serial|tostring]=$s) | map(.) | sort_by(.serial) |
    if map(.serial)==[range($first;$last+1)] then .[] else error("paint gap") end
  ' "$dir/$view.out" > "$dir/$view.samples"
done
```

The first four columns match the six stops above. The fifth counts
walkers packed for rendering, not necessarily visible through every
obstruction. At 12,610 both cameras report the same fingerprint and
four bread in the store, but town packs **0** walkers and road **46**.
Of the last 340 advancing paints, **42** in town and **340** on the
road redrew the scene (`upload_bytes.dynamic > 0`). These count changes
to the prepared walker frame for the culled walkers. A walker can move
without entering or leaving the view. The UI is submitted on every paint.

The 240-paint ring wraps. Keep the latest observation of each serial
from reads that overlap by 32 paints; never add their lengths. Expect
1,281 town paints (1,261 advancing) and 342 road paints (340 advancing). The
[test](../tests/agents/readiness/profile.rs) checks every tick range,
both fingerprints against a four-worker scenario, and exact replies
including captures with recording on and off. Both viewers use one
worker because the sidebar shows the number of workers used on the last
tick. No elapsed time or hardware budget is asserted.

### Compare two deliveries

Does stopping when the second grain arrives change the mill at tick 564?
Run two fresh sessions with the same release build. Expect `true`:

```sh
compare_mill() {
  {
    cat scenes/production.jsonl
    printf '{"op":"step","ticks":%s}\n' "$@"
    echo '{"op":"fingerprint"}'
  } | target/release/strategy-engine
}
{ compare_mill 564; compare_mill 563 1; } |
  jq -se 'map(select(.result=="fingerprint")) |
    length==2 and .[0].tick==564 and .[0]==.[1]'
```

`{"op":"fingerprint"}` returns `version`, `tick`, a `combined` SHA-256 digest
and `sections`. Compare the same version and build. If the combined digests
differ, compare `plan`, `initializer`, `clock`, `residents`, `lanes`, `supply`,
`production`, `work` and `custody` to locate the drift. The combined hash starts with
the domain prefix, version and `combined`, then includes each section name
and its 64-character hex digest in the order above (tick is in `clock`).
The comparison includes hidden movement and dispatch state, not worker
counts, scratch space or the camera.
The query requires a resident `traffic` or `supply` trial. It can detect
drift or damage against a known reference, not prove authorship or restore
a trial. A fingerprint is not a save.

Run `cargo test --locked --test agents fingerprint` and
`cargo test --locked --lib fingerprint`. On the avenues, expect equal
fingerprints at tick 128 with worker limits 1 and 4. Both runs have 64
districts. The library test runs the binary's `step_census` path through
`Session::execute`. With one worker it checks for join attempts across the
isolated test process, including inside an installed pool. With four,
the first tick must split all 64 districts, and the two halves must meet on
separate workers. The test doesn't count how many stay busy afterwards.
On the river,
loading the wet map directly or adding the same `hydrology` to a fresh
dry map gives identical fingerprints at tick 60. Reflecting the spillway
from `[24,-16]` to `[-24,-16]` changes only `plan` and `combined`.

#### Replay a recorded delivery without switching

Can the grain crews finish after the fuel shortage, and can we check that
without moving the live carriers? Run `cargo build --locked --release`,
then use the same executable throughout:

```sh
set -e -o pipefail
bin=target/release/strategy-engine
root=$(mktemp -d)
street() { cat scenes/street-verge.jsonl; tail -1 scenes/production.jsonl; }
step() { printf '{"op":"step","ticks":%s}\n' "$1"; }
{
  street; step 360
  echo '{"op":"convoy","lane":0,"action":"hold"}'
  echo '{"op":"convoy","lane":0,"action":"release"}'
  step 3600; step 3600; step 3600
  echo '{"op":"restock","stock":{"site":"bakery","good":"fuel","units":1}}'
  step 3600
  echo '{"op":"export_journal"}'
} | "$bin" --journal | jq -ce 'select(.result=="journal") |
    {op:"replay_journal", trace}' > "$root/replay"

{ street; step 29; cat "$root/replay"; step 0; } | "$bin" --journal |
  jq -se '.[-2].result=="replayed" and .[-2].checked==9 and
    .[-2].target=={epoch:1,tick:11889,last_applied_seq:3} and .[-1].tick==29'

jq -c '.trace.checks[2].sections.custody = ("0" * 64)' "$root/replay" > "$root/bad"
rc=0
{ street; step 29; cat "$root/bad"; step 0; } | "$bin" --journal > "$root/out" || rc=$?
test "$rc" = 1
jq -se '.[-2].error | select(startswith("tick 360 seq 1 custody:"))' "$root/out"
tail -1 "$root/out" | jq -e '.tick==29'
rm -r "$root"
```

Expect `true`, a `tick 360 seq 1 custody: expected …, actual …` error,
then `true`. The second session reaches completion at tick 11,889; both
comparisons leave the live delivery at tick 29. This is a comparison, not
a checkpoint, slot, restore or rewind.

- `--journal` opts into recording (`Session::recording()` in Rust). Use
  `--journal --schema` for the extra queries. Each accepted `traffic` or
  `supply` starts a fresh epoch. Export before replacing a run. Keep the
  authored plan separately. A replay requires its fingerprint and the exact
  executable, not the original process, worker count or live trial.
- `export_journal` returns the accepted initializer, then numbered `convoy`,
  `reorder`, `restock`, `set_time`, `set_weather` and `track_distance` orders.
  Replay on the **initial** plan:
  time and weather edits update later plan checks, not the starting identity.
  The cursor is `(epoch, tick, last_applied_seq)`.
  Movement at a tick finishes **before** its orders. At 360 the hold is
  sequence 1 and the release is 2. At 9,840 the checks before and after
  fuel differ even though the tick does not. Rejected orders and reads
  consume no sequence. `step` and `step_census` record the actual clock
  reached, not the requested duration.
- The trace includes an explicit target even with no orders. Its head binds
  the version, build, plan, compact typed inputs, order count and byte length,
  checked cursors and combined fingerprints, and target. `replay_journal`
  validates the history, then compares every section and the combined digest
  on a candidate at start, every clock stop and after each order. The prior
  check doubles as the next order’s before check. An error identifies the
  first **checked** divergence, not necessarily the first bad tick. This
  detects drift, not malicious authorship.
- Limits per trial: 256 orders and 256 KiB of compact order JSON, a separate
  256 KiB initializer, 256 advancing clock stops and 11,889 elapsed ticks
  (the first completion above). An overrun refuses the command before applying
  it and freezes the exportable prefix. Subsequent play is unrecorded until
  the next accepted start. During that gap, `export_journal` returns the
  `stopped` reason alongside the frozen trace (`journal_stop()` in Rust).
  Editing the layout, starting a solo walk or clearing motion ends the
  recording; `export_journal` then reports `"stopped":"recorded trial ended"`.
  Journal-mode input is limited to 2 MiB per line.

#### Switch to a verified delivery

Save the **resolved map** with the trace. Here the first line of
`production.jsonl` is already a map. Try a damaged restore over the working
street, advance the street one tick, then switch to the intact delivery:

```sh
set -e -o pipefail
bin=target/release/strategy-engine
root=$(mktemp -d)
{
  cat scenes/production.jsonl
  echo '{"op":"step","ticks":360}'
  echo '{"op":"export_journal"}'
} | "$bin" --journal | jq -ce --slurpfile source scenes/production.jsonl '
    select(.result=="journal") |
    {op:"restore_journal",plan:$source[0].plan,trace}' > "$root/switch"

rc=0
{
  cat scenes/street-verge.jsonl; tail -1 scenes/production.jsonl
  echo '{"op":"step","ticks":29}'
  jq -c '.trace.checks[1].sections.custody = ("0" * 64)' "$root/switch"
  echo '{"op":"step","ticks":1}'
  cat "$root/switch"
  echo '{"op":"step","ticks":0}'
} | "$bin" --journal > "$root/out" || rc=$?
test "$rc" = 1
jq -se '.[-4].error | select(startswith("tick 360 seq 0 custody:"))' "$root/out"
jq -se '.[-3].tick==30 and .[-2].result=="restored" and .[-2].paused and
  .[-2].target=={epoch:1,tick:360,last_applied_seq:0} and .[-1].tick==360' "$root/out"
rm -r "$root"
```

Expect `tick 360 seq 0 custody: expected …, actual …` then `true`. The
failed switch leaves the old trial and recorder alone. The good one
replaces the whole session, including the clock, with a freshly assembled
map and verified trial. Recording continues from the supplied trace.
**Paused** means no automatic time: only an explicit step advances play.
The delivery's own status (running, shortage, etc.) is unchanged.

`restore_journal` is one command. Rust's `prepare_restore(plan, trace)`
holds exclusive access until `publish()` or cancellation by dropping the
handle. Neither an edit nor a step can interleave. The executable identity
and process worker pool are shared, not the old trial, renderer or jobs.
The same input and replay limits apply as above (at most 513 checks);
the resolved plan is also limited to 1,024 sites, roads and spans total
and 4,096 road points. These bound work, not wall-clock seconds. No disk
slot or checkpoint is involved.

#### Follow a grain ticket

Version 2 adds `custody` last. The version is part of every digest, so
even a section with unchanged contents differs from version 1. Try
resident 1's first pickup on the [working street](#read-a-working-street):

```sh
{
  head -4 tests/dispatch/working-street.jsonl
  for n in 29 1 1089 1; do
    printf '{"op":"step","ticks":%s}\n' "$n"
    echo '{"op":"fingerprint"}'
  done
} | target/release/strategy-engine | jq -c 'select(.result=="fingerprint") |
  [.tick,.version,.sections.custody]'
cargo test --locked --lib traffic::custody
```

Request 0, unit 1, attempt 1 is reserved at tick 0, still reserved at 29
and carried at 30.
At 1,119 the mill accepts it and gets the credit. Expect three different
custody digests, then the **same** digest at 1,120: milling starts and the
crew turns home empty. A ticket identifies demand, not a particular grain
before pickup. Source and destination come from the request.

Only the trial holds the active tickets, serial and retry state, and last
4,096 events. Reservations follow crew order; after movement, pickups and
hand-offs follow resident ID order. The fingerprint includes the oldest
retained sequence (zero until wrap) and the events in order. To read them
without advancing the trial:

```sh
{
  head -4 tests/dispatch/working-street.jsonl
  for n in 30 1089; do
    printf '{"op":"step","ticks":%s}\n' "$n"
    echo '{"op":"custody_trace","since":0}'
  done
} | target/release/strategy-engine | jq -c 'select(.result=="custody_trace") |
  [.tick, [.active[].resident], [.events[] | select(.resident==1) |
    [.sequence,.stage,.previous,.next]]]'
```

At tick 30, residents 0 and 1 are active. Resident 1 has rows 1 (reserved,
source → source) and 3 (carried, source → resident). At 1,119 neither is
active. Expect two more rows for resident 1: 6 (at_destination, resident →
destination) and 7 (delivered, destination → destination). Bin IDs index
the trial's fixed `supply.stock` list; here grain goes from store 0 to mill 1.

`limit` is 1–256 events (default 64), from the newest page, returned in
sequence order. Set `since` to the first sequence wanted, inclusive. If
`truncated` is true the log has wrapped: earlier cursors start at `oldest`.
Every page includes all active tickets in resident order, with `sequence`
null if the last transition has fallen out of the ring. Per request,
`unclaimed` + active quantity + `delivered` equals `units`. No reassignment yet.

In a paused supply replay, click **Delivery requests** or press **F7**.
The panel shows the same active tickets and newest 64 events, with
tickets written as `request/unit/attempt`. Look for `R1 · 0/1/1`.
Press **N** at tick 29 to see event #3 replace #1 in the active list.
At 1,118 press **N** again: the active list empties and the history
ends with #6 and #7. The following offscreen check opens the panel at
both boundaries and compares its labels with the session replies:

```sh
cargo test --locked --lib delivery_panel_matches_session -- --ignored --test-threads=1
```

### Share a single-file road

[Two depots](../scenes/crossing.jsonl) need the same stair. Run once
without right of way, then with the default supply rule:

```sh
for mode in false true; do
  {
    jq -c --argjson on "$mode" 'if .op=="supply" then .plan.right_of_way=$on else . end' scenes/crossing.jsonl
    for n in 610 1130 3000; do
      echo "{\"op\":\"step_census\",\"ticks\":$n}"
    done
  } | target/release/strategy-engine | jq -c 'select(.result=="census") |
    [.tick,.status,.supply.yielding_crews,.supply.reserved,.supply.carried,.supply.delivered]'
done

target/release/strategy-engine --drive scenes/crossing.jsonl < tests/traces/crossing.jsonl |
  jq -c 'select(.png_base64) | [.traffic.tick,[.traffic.lanes[].yield_to],.editor_error]'
```

Without a reservation the groups stall at tick 558 with all six goods
on the road. With reservations the mill sends grain first. At 610 the
bakery's bread is still reserved at the source. When the last grain
arrives, the bread goes uphill before the first crew can return. At
1,740 the viewer shows **Waiting for convoy 2** and the selected crew's
route in cyan. Both crews are home at 4,676. Session `yield_to` on a lane
or resident is the **zero-based** lane they are waiting for.

This is deliberately conservative. Supply crews sharing any stretch of
the same 3D centreline take turns for the **whole leg**, including empty
returns. This also keeps same-direction groups from interleaving at tight
turns. A convoy already admitted keeps its place even on hold. Earlier
requests for passage go first, then crew index. A detour cannot take a
road another crew already holds. Separate routes can run concurrently.
A point intersection alone does not grant right of way; collisions and
other jams are still possible. Plain `traffic` remains an unregulated test.

To scale the experiment to 16 wards with 256 carriers in each direction:

```sh
for n in 1 4; do
  STRATEGY_WORKERS=$n cargo test --release --locked --test crossing benchmark_crossing -- --ignored --nocapture
done
```

The benchmark times 480 simulation steps after tick 3,120, excluding
setup, drawing and JSON. At 3,600 there are 8,192 residents, 350 on the
road and 16 crews yielding. It also checks all 8,192 deliveries and
empty returns by tick 51,111.

### Divert a loaded convoy

The [fork scene](../scenes/diversion.jsonl) starts at tick 160. Four crates
are already on the road. In the viewer, **Hold convoy** stops this group,
not the clock. **Avoid bridge** excludes the named middle road for this
leg alone. Compare the old route (gold) with the detour (cyan) before
choosing **Release convoy**. **P** controls the clock independently.

```sh
{
  cat scenes/diversion.jsonl
  echo '{"op":"lane_distance"}'
  echo '{"op":"convoy","lane":0,"action":"hold"}'
  echo '{"op":"convoy","lane":0,"action":{"avoid":"bridge"}}'
  echo '{"op":"step","ticks":120}'
  echo '{"op":"lane_distance"}'
  echo '{"op":"convoy","lane":0,"action":"release"}'
  echo '{"op":"step","ticks":360}'
  echo '{"op":"step","ticks":820}'
  echo '{"op":"lane_distance"}'
} | target/release/strategy-engine | jq -c '
  if .result=="lane_distance" then [.tick,.total_um]
  elif .result=="traffic" then
    [.tick,.lanes[0].held,.lanes[0].forecast.distance,.lanes[0].manifest,.work.units_done]
  else empty end'

target/release/strategy-engine --drive scenes/diversion.jsonl < tests/traces/diversion.jsonl |
  jq -c 'select(.png_base64) | [.traffic.tick,.traffic.lanes[0].manifest,.editor_error]'
```

The route grows from 23 m to 35 m. Expect `[160,15333332]` before the
diversion, `[280,15333332]` after the hold and `[1386,140000000]` at
completion. Each of the four carriers walks 35 m, including the shared
approach just once.
At 640 all four crates are on the far side of the well. The last of eight
work units finishes at 1,386, versus 840 if you simply play the original.

The session numbers lanes from zero in input order; the viewer numbers
convoys from one. Held bodies still occupy road space. Departures wait,
but preparation, work at the destination and other convoys can continue.
Check `held_lanes` in the census or `held` on an individual resident.

You can divert a held convoy once per leg, before any arrivals or physical
blockage. The shortest route excluding that authored road must be clear
of static obstacles and follow the entire path already walked. Try holding
at tick 225 instead: the leader can still turn. At 226 the order fails
without changing the held convoy. The road remains available to other
flows and on later legs. This is not a map edit or automatic hazard detection.

### Close a road to new trips

Can a grain carrier still get to the mill and come home without the bridge?
Start with **only the layout** from the fork scene. Replay the
[temporary closure](../tests/traces/road-closure.jsonl):

```sh
{ head -1 scenes/diversion.jsonl; cat tests/traces/road-closure.jsonl; } |
  target/release/strategy-engine | jq -c '
    if .result=="road_closure" then .
    elif .result=="forecast" then [.tick,.distance]
    elif .result=="traffic" then [.tick,.agents[0].position,.lanes[0].returning,.status]
    else empty end'
cargo test --locked --test agents road_closure
```

```jsonl
{"op":"road_closure","id":"bridge","action":"close"}
{"op":"road_closure","id":"bridge","action":"open"}
```

Closing returns `{"result":"road_closure","id":"bridge","closed":true,"rerouted":[],"past_fork":[],"stranded":[]}`.
Opening returns the same fields with `closed:false`. The lists are empty
when there is no trial. This replay explicitly discards the trial and its
stock with `clear_motion` after the crew comes home. That is not necessary
for traffic or supply. Solo travel still requires clearing first.

The indoor endpoints are 23 m apart. The ridge adds two 6 m sides. At
2 m/s and 60 ticks/s expect **690 → 1,050 → 690** for the three forecasts.
The carrier crosses [0, −6] at ticks 525 and 1,576, credits one unit at
1,050 and completes the return at 2,102, including the two turnaround ticks.

- Close one authored road ID, not a span, stair, generated street or
  physical area. `inspect.closed_road` appears only while closed. Pavement
  and door paths remain in place. Closing `avenue1` on [avenues](../scenes/avenues.jsonl)
  disconnects its doors; *removing* it would attach them to `avenue2`.
  A generated street ending on a closed road stays in the network as a
  dead end. Doors do not reconnect to another road. The preview SVG and
  rendered scene still draw the closed road.
- The exclusion applies in both directions to `route`, door-to-door
  `forecast` and `travel`, candidate trips, traffic, supply and returns.
  A convoy's `avoid` excludes an additional road. Explicit point routes
  still test geometry, not road admission. A closure may leave no route.
  The viewer’s **Avoid** menu still lists the closed road. Choosing it
  for a held convoy gives `avoiding bridge does not change this route`
  if `bridge` is already closed.
- The policy lives in the resident session, not the exported plan or
  the trial. It survives `clear_motion`. Reopen the ID before replacing or
  removing it. A successful `map`, `generate` or `reset` starts with all
  roads open. The policy does not change the plan digest.
  In contrast to the protocol `reset`, the viewer’s **Reset layout**
  restores the initial closure along with the opened scene.
- Journal and recorded scenario sessions, including reopened slots,
  refuse both actions with `road_closure unsupported in recorded sessions`
  before recording anything. `--journal --schema` lists `road_closure`
  because it describes the shared command set, not which commands the
  recorder accepts. No slot, journal replay or checkpoint carries a closure.
  `--regions` refuses with `road_closure unsupported outside a resident session`.

### Close a road during a delivery

Can we keep the two loads already on the bridge and send the other two
around the ridge? Replay [the live order](../tests/traces/live-closure.jsonl)
without clearing the trial:

```sh
{ head -1 scenes/diversion.jsonl; cat tests/traces/live-closure.jsonl; } |
  target/release/strategy-engine | jq -c '
    if .result=="road_closure" then .
    elif .result=="surface_distance" then [.tick,.lanes_um]
    elif .result=="traffic" then [.tick,.supply.requests[0].delivered,.status]
    else empty end'
cargo test --locked --test agents closure::live
```

At tick 270 the close order returns:

```json
{"result":"road_closure","id":"bridge","closed":true,"rerouted":[{"lane":0,"returning":false,"ids":[2,3]}],"past_fork":[{"lane":0,"returning":false,"ids":[0,1]}],"stranded":[]}
```

The fork is 7.5 m from the bakery. Count accepted movement, not time
spent waiting or held. At exactly 225 walking ticks the leader can still
turn; at 226 it cannot. At 270 the four have walked 9, 8, 7 and 6 m.
The command takes no step and leaves all 30 m of surface credit intact.
At 525, look for two residents on z = 0 and two on z = −6. One load
has arrived by 700; the last bridge carrier arrives at 720 and releases
that corridor on the same tick. The other loads arrive over the ridge.
All four return by the ridge: expect 116 m outbound, 140 m homeward,
four credits and no outstanding tickets at completion (tick 2,337).

- Both actions replan future trips, including return legs and supply
  requests. `rerouted` includes queued residents whose route changes.
  `past_fork` lists those newly committed to finish the old leg; another
  order does not turn them back. Arrived residents keep their credit and
  appear in neither list. Each group gives the lane, direction and all IDs.
  The lane forecast shows the new route. A hold or release still acts on
  the whole lane; a new `avoid` on a split leg gives `cannot divert a split leg`.
- **Check `stranded` before assuming the order applied.** Any entry means
  nothing changed: `closed` shows the previous state and both other lists
  are empty. Each entry gives `lane`, `request` (null when inapplicable),
  `returning`, `error` and active `tickets`. A disconnected or blocked
  route, conflicting right of way or invalid distance accounting refuses
  the whole order. No stock or reservation is discarded. This refusal is
  a `road_closure` result, not an `error`: it does not change the process
  exit code. Preflight checks more than current walkers. An idle lane,
  return leg or unassigned request can veto a closure even when nobody
  on the road needs that route.

The `lanes` fingerprint can include three closure suffixes:

- `road_closure.v1` and the road ID appear only while closed.
- `walked_prefix.v1` records the old leg’s group when an accepted order
  finds someone past the fork. The lane keeps that history until its next
  turn, even after the last arrival releases the road.
- `closure_distance.v1` starts with the first accepted close while tracking
  distance, or when tracking starts with a road closed. It stays until the
  trial is discarded, even if nobody uses that road.

For example, close and reopen the unused `ridge` at tick 160. Only an
untracked trial restores the original fingerprint. With `track_distance`
at tick zero, the traffic and distance replies still match a run that
never closed the road, but the `lanes` hashes differ.

#### CHANGED REPLIES — owner to confirm

Both `--schema` and `--journal --schema` change the `road_closure` command
description to “Close or reopen one authored road, rerouting live crews up
to the fork.” Only `--schema` includes the revised `RoadClosure` reply:
`rerouted`, `past_fork` and `stranded` lose `maxItems: 0`. Their items
reference the new `Carriers` (first two lists) and `Stranded` definitions.
The reply description now explains that a nonempty `stranded` means
nothing was committed. Recorded sessions still refuse the command.

Even without a closure, moving an occupied destination now [refuses the
edit](#what-an-edit-does-to-a-live-delivery) instead of ending the trial.

### What an edit does to a live delivery

This describes today's behaviour, not a promise that edits will always
end a trial. Can the four grain carriers still reach the mill if the
bridge disappears? Run the [session checks](../tests/agents/closure.rs)
or replay the [removal](../tests/traces/close-bridge.jsonl) directly:

```sh
cargo test --locked --test agents closure::
rc=0
{ head -1 scenes/diversion.jsonl; cat tests/traces/close-bridge.jsonl; } |
  target/debug/strategy-engine > target/close-bridge.out || rc=$?
test "$rc" = 1
jq -c '[.result,.tick,.distance,.error]' target/close-bridge.out
```

At tick 160 all four tickets are carried. Removing the bridge returns
`applied`, then census, custody and fingerprint each return an error
(hence exit 1). The route and 35 m / 1,050 tick forecast via the ridge
describe a **new trip**. No carriers were transferred. Even resubmitting
the identical mill or cutting the only connection ends the trial. A
rejected layout instead leaves the next tick's replies byte-for-byte
identical to an untouched session.

Moving the mill with `site` from x = 14 to 16 while its crew is away
returns `cannot move destination mill until crews are home`, even without
a road closure. Previewing that move is still allowed. From the first
departure through tick 1,560 the delivery stays intact. The same move
applies when the fourth carrier reaches home at 1,561, one tick before
the idle crew is retired. A queued crew that has not left does not count.

To keep the delivery running, [divert a held convoy](#divert-a-loaded-convoy)
before it passes the fork. This excludes one road for one leg, not for
other lanes. It does not rebuild access paths: avoiding `avenue1` on
[avenues](../scenes/avenues.jsonl) fails, while removing it connects
the first pair of doors to `avenue2`.

### Preview a trip without changing a live delivery

Could a new carrier reach the mill if the bridge disappeared? Send one
`candidate_route` with `from`, `to`, speed (m/s), width and height (m).
For `edit` use the exact `site` command to replace an existing site or
`remove` to delete one authored road. Both `candidate_route` and
`candidate_impact` require a resident session. A streamed `--regions`
session refuses them with `candidate route unsupported outside a resident
session` or `candidate impact unsupported outside a resident session`.

For example, to preview a trip on a resident map:

```json
{"op":"candidate_route","edit":{"op":"remove","id":"bridge"},"from":"bakery","to":"mill","speed":2,"width":0.8,"height":1.8}
```

Try [five alternatives](../tests/traces/candidate-route.jsonl) at tick
160, then step the original four carriers:

```sh
cargo build --locked --release
{
  head -1 scenes/diversion.jsonl
  head -3 tests/traces/close-bridge.jsonl
  cat tests/traces/candidate-route.jsonl
  echo '{"op":"step","ticks":1}'
} | target/release/strategy-engine | jq -c '
  if .result=="candidate_route" then
    [.status,.forecast.status,.forecast.tick,.forecast.hit.part,.error]
  elif .tick==161 then [.tick,.lanes[0].forecast.distance]
  else empty end'
```

Match on the reply's top-level `status`:

- `routed` gives the new `route`'s `via` and the full motion `forecast`.
  Without the bridge, expect `arrived` at 1,050. Moving the mill 2 m
  instead gives 750. Closing its door still gives a route but the body
  is `blocked` by the door at 659.
- `route_error` gives `error` for a valid edit but no usable route or
  forecast (here, `mill disconnected from roads`). An unknown `from` or
  `to`, or `from == to`, also gives `route_error`.
- `invalid_edit` gives the live edit's `error` (here, `sites require 1.5 m
  of clearance`). Removing an absent road ID gives `invalid_edit` with
  `unknown id`. Bad arguments are ordinary command errors.

`candidate_route` and `candidate_impact` share three command errors.
For `candidate_route`, these replace the old command-specific messages:

- Any other recognised operation in `edit`: `candidate edit must be site or remove`.
- `site` with no existing site at that ID: `candidate edit requires an existing site to replace`.
- `remove` naming a site: `candidate edit can only remove a road`.

These are independent future trips, not detours for the current crew.
Expect `[161,23]` at the end. The query consumes no tick or journal
order. It copies the layout once, not residents or custody. The itinerary
and forecast share one snapshot and one shortest-path solve.

One provisional release measurement on an Apple M5 Pro, one worker:
on the [readiness map](#run-the-readiness-reference-replay) at tick 360
with 16,384 residents, previewing the e-store move from z = 33 to 31
for lodge → e-store took 2.27 ms including JSON and pipes. This is one
sample on a shared machine, not a frame-time budget.

### Check which carriers have passed the fork

During a traffic or supply trial, send `candidate_impact` with the same
`edit` as `candidate_route`. Which of the four carriers have already
walked beyond the turn to the ridge if we remove the bridge?

```json
{"op":"candidate_impact","edit":{"op":"remove","id":"bridge"}}
```

Replay the [three observations](../tests/traces/candidate-impact.jsonl)
with the release build:

```sh
cat scenes/diversion.jsonl tests/traces/candidate-impact.jsonl |
  target/release/strategy-engine | jq -c '
    select(.result=="candidate_impact") |
    [.tick, (.lanes[0] | .extra_m, .fork_m, .before_or_at.ids, .past.ids)]'
```

The ridge adds 12 m. The fork is 7.5 m from the bakery, so the first
carrier reaches it at tick 225 and passes it at 226. At tick 270 expect
`[270,12.0,7.5,[2,3],[0,1]]`: two still on the common approach, two past.

An `evaluated` reply gives the current `tick` and one row in `lanes` per
active leg. The comparison uses the current direction, speed, body size
and any road the lane already avoids. Each row gives the `lane` index,
`affected`, units `carried` and `queued_units` for this leg only, not
future trips. Read `route` as follows:

- `unchanged`: same path and outcome, `affected:false`, no resident IDs.
- `alternative`: `extra_m` is the signed change in length. If the current
  leg is blocked, the baseline is the distance to the hit. A shared
  approach that forks gives `fork_m` from the start of the leg and two
  groups, `before_or_at` and `past`, by actual distance walked. Without
  a shared fork (for example, a straight extension), expect only `on_road`.
- `blocked` gives the body's `hit`; `no_connection` gives a routing or
  forecast `error`, such as `doorway requires a building: mill`. Both
  report `on_road` without inventing a fork.

`before_or_at` and `past` count only residents on the road; residents still
queued at the origin appear only in `queued_units`, and only on outbound
lanes with cargo.
Each group gives an exact `count` and up to 256 `ids` (lowest first).
A rejected edit gives `invalid_edit` and `error` instead of lanes.
Neither result changes the trial or records an order.

These are hypothetical layout edits, not closure orders. After a
[live closure](#close-a-road-during-a-delivery), more than one row can
have the same lane index: one for each route still in use, with its own
residents and cargo.

The query uses one scratch layout, at most one route solve per active
lane and a single pass over their residents. It groups lanes by the road
they avoid, treating lanes without a diversion as one group. It builds
at most one graph per distinct filter and keeps only one graph at a time.
Six lanes alternating between [two avoided roads and no diversion](../src/candidate/tests.rs)
need three builds, not six. The worst case is still 256 builds if every
lane has a different filter. Replies stay in lane order, with the current
group before any retained groups on a split lane.

On the [readiness map](#run-the-readiness-reference-replay)
at tick 12,610, removing `cross` in the preview leaves lane 3 with
`no_connection`, 250 timber units carried and 16,128 queued. One
provisional release sample took 6.71 ms including JSON and pipes
(shared Apple M5 Pro, one worker, 16,384 residents, one active lane).

### Haul crates through a tight entrance

Add `"cargo":"crate"` to a flow to give each walker one strapped chest.
The walker stays the same size, but the pack needs a 0.8 m square
clearance envelope rather than 0.6 m, including when reserving turns.
The collision proxy is conservative; these are not articulated cargo bodies.
Each `lanes[i].manifest` counts `at_source`, `carried` and `delivered`.
An item stays at source while its assigned agent is queued, moves with that
agent (including while blocked) and is credited only on arrival. The three
counts always sum to `count × trips`. Census cargo totals cover all flows.
This is a trial, not persistent stock.
Starting another trial or committing a layout change discards it.

```sh
{
  cat scenes/village.jsonl
  echo '{"op":"traffic","flows":[{"from":"bakery","to":"mill","count":12,"interval_ticks":24,"cargo":"crate"}]}'
  echo '{"op":"step","ticks":2000}'
} | target/release/strategy-engine |
  jq 'select(.result=="traffic") | {tick,status,load:.lanes[0].manifest}'
```

Expect 11 at source and one carried at tick zero. At tick 1,313 all 12 are
carried and none delivered. The lead pack catches the open mill door.
The [viewer trace](../tests/traces/haul.jsonl) then changes the mill depth
from 4 to 5 m, widening the entrance on its west face. Repeating the trial
delivers two crates by tick 1,150 and all 12 by tick 1,669.

```sh
target/release/strategy-engine --drive scenes/village.jsonl < tests/traces/haul.jsonl |
  jq -c 'select(.traffic) | [.traffic.tick,.traffic.status,.traffic.lanes[0].manifest]'
```

Check the two attachment points without the buildings hiding them:

```sh
cargo test --locked --lib attachments -- --include-ignored --test-threads=1
```

The graphics test uses the same haul, with a test bar on the right hand
in place of the pack for a second measurement. It projects the torso,
crate, hand and bar separately in colour and shadow. It checks the change of
heading from ticks 82 to 83, the stairs at 432 and the landing at 705.
The lead carrier hits the door at 1,041 and still carries the crate at
1,313. On the [shuttle](../scenes/shuttle.jsonl), the loaded count goes
from four at 640 to zero on the return at 2,020 and back to four at
2,940. The bar is a test fixture, not extra cargo or a clearance rule.

### Compare two door-to-door routes

For an immediate result, use `forecast` with the same arguments as
`travel`. It sweeps complete legs on a static layout, then reports the
first tick that reaches the destination or blocker at the requested speed.
The reply has `result: "forecast"` and the terminal motion fields. As with
a walk, `points` describes the planned route; `position` is where the body
actually stops. An absent connection is an error, not a physical collision.

```jsonl
{"op":"forecast","route":{"between":{"from":"bakery","to":"mill"}},"speed":2,"width":0.6,"height":1.8}
```

In the courtyard this gives tick 649. Verify against actual walking:

```sh
{
  jq -c '{op:"map",plan:.}' scenes/courtyard.json
  for run in bend straight; do
    if [ "$run" = straight ]; then
      echo '{"op":"site","id":"fountain","center":[0,-6],"size":[4,4]}'
    fi
    echo '{"op":"travel","route":{"between":{"from":"bakery","to":"mill"}},"speed":2,"width":0.6,"height":1.8}'
    echo '{"op":"step","ticks":1200}'
  done
} | target/debug/strategy-engine |
  jq -c 'select(.result=="motion" and .status!="moving") | [.status,.tick,.distance]'
```

Expect arrival at ticks 649 and 570. The first walk follows every sample
of the bend in `inspect`; the second covers 19 m. Try closing either door:
the route still exists, but the body should report which leaf blocked it.

The first trip on a snapshot builds the road graph. All further queries
on that snapshot reuse it, including return routes and other lanes.
The spatial index skips disjoint segments. To bound dense intersection
work, traversal rejects graphs with over one million segment pairs whose
bounding boxes overlap (within the 1e-8 m junction tolerance), rather
than rejecting long sparse roads by length. The graph splits at crossings, T-junctions
and collinear overlaps, not just road vertices. Crossing centre lines
connect on this flat map; touching pavement edges do not. Missing paths,
separate road networks and identical endpoints are errors, not permission
to cross grass. It doesn't search for shortcuts on other footpaths.

### Watch the trial

`--viewer scenes/walk.jsonl` opens paused at tick 180. **P** toggles
playback, **N** pauses and advances one tick. Losing focus, dragging a site
or falling more than 15 ticks behind pauses playback instead of jumping.
**Reset layout** restores the trace and its original tick.

Append a capture after any step to see the same pose without opening a
window. For example, at tick 180:

```jsonl
{"op":"capture","camera":{"target":[-8.75,2],"span":11,"size":[650,480],"yaw":-117,"tilt":36}}
```

The blue figure is a visual marker, not a rig or an extra obstacle.
It faces the current segment and swings its limbs with distance. Its
boots extend below the clearance box to meet the ground. It casts shadows
but does not intercept site picking, rain or other probes.

## Drive the viewer without a window

Use the ordinary JSONL commands for world rules. Use `--drive` to test
whether the controls work and the viewer shows the result. It needs the
default build and a wgpu adapter, but creates no desktop window. The same
viewer receives egui input and renders the 3D scene, inspector and overlays
into a private texture. It does not use the OS mouse, keyboard or clipboard.
Run one process per independent trial.

```sh
cargo build --locked --release
target/release/strategy-engine --drive --schema
target/release/strategy-engine --drive scenes/courtyard.json \
  < tests/traces/settlement.jsonl > target/review.jsonl
jq -c '[.frame,.selected,.motion.tick,.motion.status,.editor_error]' target/review.jsonl
jq -r 'select(.png_base64) | .png_base64' target/review.jsonl | tail -1 | base64 -d > target/straight.png
```

The [settlement trace](../tests/traces/settlement.jsonl) keeps both roofs
and the camera fixed. Compare the halfway captures at walk ticks 324 and
285. Where there was water, there should now be a straight road. The
walker should arrive 79 ticks earlier (570 instead of 649).

Run `cargo test --locked --test agents drive:: -- --include-ignored` to
check the times and rendered pixels. A separate [diagnostic trace](../tests/traces/courtyard.jsonl)
exercises pause, single stepping, cutaway, F4, scrolling and camera orbit.
The closed-door test uses the hinge slider to block the same route.

The optional startup file is a map, engine command trace or
[SQLite survey](#survey-a-streaming-map-in-the-viewer), as for
`--viewer`. Both also accept a [resident save](#compare-a-resumed-delivery-in-the-viewer-and-agent)
instead of a file. With no input the driver opens the terrace. Send **viewer**
actions on stdin, one JSON object per line. The following actions return a
frame. [Recording actions](#record-cpu-work-per-paint) return diagnostics.

| Action | Meaning |
| --- | --- |
| `{"op":"observe"}` | Read the last frame and visible text centres in `labels`. |
| `{"op":"inspect"}` | Read one full frame even in compact mode. No repaint or clock advance. |
| `{"op":"gpu_status"}` | Read [GPU probe support, pressure and errors](#check-gpu-probe-health) without painting or waiting. |
| `{"op":"replay_state"}` | Read a resident trial's [fingerprint, stock and walker count](#check-deliveries-off-camera) in `replay_state`. No repaint or clock advance. |
| `{"op":"click","label":"To mill"}` | Press and release at a unique exact text centre. Missing or ambiguous labels are errors. Text can be non-interactive; check the resulting state. |
| `{"op":"key","key":"E","hold":70}` | Tap an egui key or hold for 0–1,200 virtual frames. Omit `hold` for a tap. |
| `{"op":"drag","from":[702,370],"to":[655,280]}` | Left drag in full-frame pixels. This moves the courtyard fountain clear. Use equal points for a coordinate click. |
| `{"op":"scroll","at":[118,485],"delta":-510}` | Scroll the inspector or zoom at a scene pixel. Delta is in points, ±2,000. Advance to allow smoothing to settle. |
| `{"op":"advance","frames":60}` | Advance 1–1,200 display frames. Held keys also advance the clock. |
| `{"op":"settle"}` | SQLite survey only. Advance at least one display frame, then until motion and prefetch finish (10 s timeout). |
| `{"op":"capture"}` | Include `png_base64` for the whole viewer without advancing or repainting. |

The default image is 1,160 × 740. Set `STRATEGY_DRIVE_SIZE=WxH` before
starting `--drive` to change the whole image, including the sidebar.
Use decimal digits without leading zeros, a lowercase `x`, width 790–2560
and height 590–1440. Invalid sizes fail before the scene opens.
At `2560x1440`, expect `size`
`[2560,1440]` and a `[2316,1440]` scene in `camera.size`. Check `labels`
before reusing clicks. Scene presses use that full viewport. This does not
change `--viewer` or the 2,048-pixel limit on session picks and captures.
Unset `STRATEGY_DRIVE_SIZE` for `cargo test`: in-crate driver replays use
the default layout.

```sh
# Idle reference run: 8,192 walkers on the avenues, three fresh processes.
cargo build --locked --release
cat scenes/avenues.jsonl > target/wide.jsonl
echo '{"op":"step_census","ticks":3200}' >> target/wide.jsonl
for run in 1 2 3; do
  uptime
  {
    echo '{"op":"click","label":"Frame sites"}'
    echo '{"op":"advance","frames":90}'
    echo '{"op":"key","key":"P"}'
    echo '{"op":"profile_start"}'
    for batch in 1 2 3; do
      echo '{"op":"advance","frames":160}'
      echo '{"op":"profile_read"}'
    done
  } | STRATEGY_DRIVE_SIZE=2560x1440 STRATEGY_DRIVE_HZ=60 STRATEGY_WORKERS=4 STRATEGY_GPU_PROBES=0 \
    target/release/strategy-engine --drive --compact target/wide.jsonl > "target/wide-$run.jsonl" || exit 1
  uptime
  jq -c 'select(.result=="profile_read") | .samples[-160:][]' "target/wide-$run.jsonl" > "target/paints-$run.jsonl"
done
```

The `.samples[-160:]` slice assumes one paint per advanced frame.
Coordinates start at the top left of the image. `viewport`
gives the scene rectangle. Replies include the authored world, camera,
selection, cutaway, playback state, motion or traffic, comparison, profiler flag and last paint's
draw stats. An input may cause several paints at one virtual time, so the
last can be cached. Check `editor_error` for in-view rejections like an
invalid placement. Malformed actions use the normal error reply and nonzero
exit at EOF. Drain stdout as you go, especially for captures.

For long runs, put `--compact` before the optional scene path:

```sh
target/release/strategy-engine --drive --compact scenes/town.jsonl < tests/traces/compact.jsonl |
  jq -c '[.frame,.selected,.census.tick,.traffic.tick,.census.total]'
```

The [trace](../tests/traces/compact.jsonl) steps once with **N**, then
reads the same tick in compact, full and compact form. By default every
reply is full. Compact replies keep the controls, errors, camera, counters
and any requested PNG. In place of `world`, `traffic` and `comparison`
they include site and authored road counts, the selected plot, a traffic
`census` and the `pinned` flag. Solo motion includes tick, position,
distance and status (including a blocking hit) but no route points.
Use `inspect` to read individual agents, routes and both pinned forecasts.
For Rust clients, serialize `frame.compact()` or the frame itself.

Selecting a site or stairs leaves the live trial in place. A valid drag
preview suspends it without copying the crew. Escape, leaving the view
or an invalid release restores the original trial. Releasing a moved,
occupied destination restores it too, with the [same refusal as a site
command](#what-an-edit-does-to-a-live-delivery). Committing another
layout change still clears the trial.

Run [compare.jsonl](../tests/traces/compare.jsonl) with `--drive scenes/courtyard.json`.
**Pin trip** (T) keeps the original door pair, body and speed as the layout
changes. `comparison.baseline` retains the 649-tick forecast even when an edit
clears the walker. `comparison.current` first drops to 570 ticks, then reports
a door hit at tick 542 and finally an `error` when the mill opts out. Reconnecting
and walking reproduces the predicted blockage. All comparisons are relative to
the start of the trip, not the current tick. Unpinning, starting a new trial,
clearing it or resetting the layout removes the comparison. Pins are not saved.

### Record CPU work per paint

These three actions return diagnostics instead of frames, even in compact
mode. None repaints, advances virtual time or opens F4.

```sh
STRATEGY_DRIVE_HZ=30 target/release/strategy-engine --drive --compact scenes/shift.jsonl <<'EOF' | jq -c 'select(.result!="frame")'
{"op":"profile_start"}
{"op":"key","key":"P"}
{"op":"advance","frames":2}
{"op":"profile_read","after":2}
{"op":"profile_stop"}
EOF
```

Start clears the history and returns the last paint serial (2 after layout).
Expect paints 3–6: key press and release have `ticks:null`, then `[1,2]`
and `[3,4]` give the inclusive ticks actually advanced. Stop returns serial
6 and freezes the history. `profile_read` returns `samples` strictly after
`after` (default 0), oldest first, without consuming them. The last 240
paints fit; `overrun` counts evictions since start, regardless of cursor.

Caller-thread nanoseconds cover waiting for earlier submissions (`throttle_ns`),
controls and the tick batch including worker joins (`update_ns`), target,
geometry and pose preparation (`prepare_ns`), scene encoding and submission
(`scene_ns`, zero for a cached image), and remaining UI work through submission
(`ui_ns`). With `STRATEGY_GPU_PROBES=1`, `ui_ns` also includes GPU probe
polling and preparation. These are not GPU or display timings. Durations
vary by machine and load and are not a pass criterion.

`step_ns` is the caller time in accepted simulation step batches, in
nanoseconds, including worker joins. It is a **subset of `update_ns`**;
do not sum it with the five scopes above. A paint can run multiple UI
passes: each batch counts once, not once per tick or per pass. In the
example, expect zero on paints 3 and 4, then one two-tick batch each on
paints 5 and 6. Every sample has `step_ns <= update_ns`.

### Count upload bytes per paint

Does a cached street still cost upload bandwidth? Compare the idle paint,
the first carrier’s departure and the key release:

```sh
target/release/strategy-engine --drive --compact scenes/supply.jsonl <<'EOF' | jq -c 'select(.result=="profile_read") | [.initial_geometry_bytes, (.samples[] | [.serial,.upload_bytes])]'
{"op":"profile_start"}
{"op":"advance","frames":1}
{"op":"key","key":"N"}
{"op":"profile_read"}
EOF
```

`profile_read` reports `initial_geometry_bytes` as one top-level value in
every reply after the first `profile_start`. It counts the original terrain,
ribbons and sites, not a paint. Expect 187,032 bytes here (5,898,512 on
Town). In a survey this is the fixed base only. Later edits and recording
restarts do not change it. Other pre-start uploads, including dynamic and
UI writes, are not counted.

Each `samples[].upload_bytes` records logical bytes supplied during that
paint, summed across UI passes:

- `static_scene`: newly created resident terrain, ribbon and site buffers,
  including tree poses. `stats.last_upload` is still the last upload
  snapshot; do not sum it across paints.
- `dynamic`: 144 bytes for each scene uniform write plus 32 per submitted
  walker. Expect 0, 176, 0 bytes on paints 3–5 here. The earlier draw
  checks for that formula are ignored adapter tests. Only the
  [upload test](../src/viewer/drive/uploads.rs) pins it without a GPU.
- `region_pages`: newly created streamed pages. A survey can hold the last
  image with zero draws and still upload a page. An equal-size replacement
  counts in full; eviction alone costs zero.
- `ui`: vertex, index and RGBA texture payloads supplied to egui-wgpu’s
  `update_buffers` and `update_texture`, not its internal writes. A cached
  scene can still supply UI meshes on every paint.

These are not physical transfers or VRAM changes. They exclude staging,
readback and driver allocation granularity, and do not account for egui’s
internal reuse. `Buffer::size()` includes four-byte alignment padding;
every vertex and index payload here is already a multiple of four bytes.

### Distinguish a held survey image from prefetch

Jump to one corner, visit the opposite corner and return:

```sh
bin=target/release/strategy-engine
dir=$(mktemp -d)
"$bin" --bake-regions scenes/range.jsonl "$dir/map.sqlite"
"$bin" --drive --compact "$dir/map.sqlite" <<'EOF' | jq -c 'select(.result=="profile_read") | [.samples[].streaming] | [(map(.published)|add), (map(.discarded)|add), (map(.evicted)|add), (map(.reloaded)|add)]'
{"op":"settle"}
{"op":"profile_start"}
{"op":"drag","from":[206,145],"to":[206,145]}
{"op":"settle"}
{"op":"drag","from":[30,321],"to":[30,321]}
{"op":"settle"}
{"op":"drag","from":[206,145],"to":[206,145]}
{"op":"settle"}
{"op":"profile_read"}
EOF
```

Pin only the four sums `[12,0,24,4]`: four publications per visit and
no discards. Live delivery changes per-sample ages and which paint
receives each count. The first jump evicts 15 of 16 central cells;
the next two evict five and four. Only the last visit reloads cells.
Survey samples alone include `streaming`.
Counts for `published`, `discarded`, `evicted` and `reloaded` are per
paint. Reloads count publications of cells resident at `profile_start`
or already published in this recording.

`held_paints` counts consecutive paints without `covered`. Prefetch can
keep `ready` false even when the image is covered. `missing` counts
wanted cells still absent; `oldest_missing_paints` tracks the longest
current run by cell. `pending_paints` tracks the same worker key
(`pending`, or null), even across a reversal that makes it obsolete.
Runs start at one on first observation in the recording, zero when
absent. For an exact script,
`cargo test --locked --lib profile_streaming_replays_staged_corner_jumps`
delivers results between specific paints, including a stale discard.

### Match a GPU result to a recorded paint

With `STRATEGY_GPU_PROBES=1`, read the same serial twice. The GPU clock
covers only the **offscreen UI composite**: the single pass the probe
brackets. It does not measure scene passes, presentation or a whole frame.

```sh
STRATEGY_GPU_PROBES=1 target/release/strategy-engine --drive --compact scenes/shift.jsonl <<'EOF' | jq -c 'select(.gpu) | [.samples[0].serial,.samples[0].gpu,.gpu]'
{"op":"profile_start"}
{"op":"advance","frames":6}
{"op":"profile_read","after":7}
{"op":"advance","frames":6}
{"op":"profile_read","after":7}
{"op":"gpu_status"}
EOF
```

On a timestamp-capable adapter, the first read shows paint 8 as `pending`.
Later paints poll without waiting. When the result arrives, only paint 8
changes to `ready` with `gpu.ui_ns` in nanoseconds (end minus start,
scaled by the queue’s timestamp period). Paints 9–14 are `not_sampled`.
If still pending, advance again and reread with the **same** `after`: the
cursor filters paint serials, not completion order. Neither read polls.

Each probe slot remembers the serial at submission if recording. A busy
pool gives `dropped`; a bad timestamp pair gives `invalid`; an unreadable
mapping gives `map_error`. Only `ready` has a duration. Without timestamp
support, every recorded paint reports `unsupported`. With probes off,
`gpu_status` reports `disabled` and both `gpu` fields in `profile_read`
are omitted. With probes enabled, `gpu_status.gpu` gains the same
`late_dropped` counter as `profile_read.gpu`. See `ProfileReply` in
the `$defs` of `--drive --schema`.

The final two summaries match: `profile_read.gpu` and `gpu_status.gpu`
are live session counters, not counts for one page. Stop freezes samples,
including pending states. Results for paints evicted, stopped or cleared by
a restart still count toward probe health but cannot update any sample.
`late_dropped` counts those missed joins separately from `dropped`.

### Check GPU probe health

Can the offscreen viewer sample the GPU while the street stays on screen?
Set `STRATEGY_GPU_PROBES=1` at startup. Unset or `0` means off; any other
value is rejected before opening the scene. Only `gpu_status` adds `gpu`
to ordinary frames, full or compact. Reading it does not paint, poll, wait or
advance a tick. Right after `advance`, the counts can lag GPU completion
until a later paint polls the device.

```sh
printf '%s\n' '{"op":"advance","frames":62}' '{"op":"gpu_status"}' '{"op":"gpu_status"}' |
  STRATEGY_GPU_PROBES=1 target/release/strategy-engine --drive --compact scenes/town.jsonl |
  jq -c 'select(.gpu) | [.frame,.census.tick,.gpu]'
```

Expect two identical reads at frame 62 with the trial still paused.
`disabled` and `unsupported` return only `status`. The driver requests
only the basic timestamp feature if offered. It needs no in-pass commands.
With `status: enabled`, two layout paints plus 62 advances give 64 paints
and eight probe attempts. A healthy Metal run had `submitted: 8`,
`completed: 7`, `pending: 1` and all error and drop counts zero.

Every eighth UI paint tries one of eight preallocated slots. A full pool
increments `dropped` instead of waiting. Separately, `late_dropped` counts
results that can no longer join a recorded paint after eviction, stop or
restart. Probes submitted outside a recording do not count as late.

A later paint resolves the pair only after submission completes; resolving
immediately can read stale timestamps on Metal. A successful map must be
read and unmapped before reuse. `invalid` counts zero or non-increasing pairs
and non-finite or non-positive scaled durations. `poll_errors` counts failed
nonblocking polls. Each failed map or unreadable range retires its slot
for the session. At `map_errors: 8` the pool is exhausted:
`pending` stays at zero and `dropped` rises on every attempt. No extra
render passes or submissions. Pending work may remain at exit. This checks
query health, not pass durations, native present or profiler overhead.

**Allocation cost.** In a debug build on M5 Pro / Metal (wgpu 30.0.2),
after 96 warm paints of paused Town, the calling thread allocated 941
times on each of 256 paints on main (`898062e`), with probes off and with
a forced unsupported state. The slot logic and signal callbacks allocated
nothing after setup in the reordered-completion test. wgpu still allocates:
sampling added 1,216 calls over 32 probe cycles (9 on the sampled paint,
27 and 2 on the next two paints here). These counts depend on the backend,
build and workload. Repeat with `STRATEGY_GPU_PROBES=0` and `1` using
`cargo test --locked --lib gpu_probe_paint_allocations -- --ignored --nocapture`.

### Compare virtual display rates

The offscreen display defaults to 60 Hz. Set `STRATEGY_DRIVE_HZ` before
launch (integer 4–1,000, checked before opening the scene) or use
`Driver::at_rate` in Rust. This changes the duration of a display frame
for both `advance` and held keys, not the 60 Hz simulation. Try two
seconds of the same shift:

```sh
for hz in 30 60 120; do
  printf '{"op":"key","key":"P"}\n{"op":"advance","frames":%d}\n' "$((2 * hz))" |
    STRATEGY_DRIVE_HZ=$hz target/release/strategy-engine --drive --compact scenes/shift.jsonl |
    jq -c 'select(.frame > 0) | [.frame,.census.tick]'
done
```

Expect `[60,120]`, `[120,120]`, `[240,120]`. From play or resume,
each frame targets `floor(elapsed_frames × 60 / hz)` additional ticks.
At 120 Hz a tick can span two frames; there is no interpolation.
Repainting at the same time or advancing while paused adds no ticks.

Up to 15 due ticks run in one paint; 16 or more pause without catching
up. At 30 Hz a gap of seven frame periods means 14 ticks, eight means
16 and pauses. Exactly 15 would take 7½ periods, not a whole frame gap
at 30 Hz; at 4 Hz it takes one frame. A normal eight-frame `advance`
paints eight times, so it runs all 16 ticks without a stall.

F4's virtual clock label stays at the 60 Hz simulation rate. This is
**not** an FPS benchmark. CPU timings, text and pixels can vary. The driver
cannot verify native presentation, window focus, hardware gestures or feel.

### Check deliveries off camera

Does the grain still move when the street is out of view? Start at tick
3,100 with roofs on. Pause while panning, resume for a second out of sight,
then bring the street back while the simulation keeps running.

```sh
cargo build --locked --release
{
  head -4 tests/dispatch/working-street.jsonl
  echo '{"op":"step_census","ticks":3100}'
} > target/off-camera.jsonl
{
  echo '{"op":"key","key":"P"}'
  echo '{"op":"advance","frames":60}'
  echo '{"op":"replay_state"}'
  echo '{"op":"key","key":"P"}'
  echo '{"op":"key","key":"D","hold":120}'
  echo '{"op":"advance","frames":6}'
  echo '{"op":"key","key":"P"}'
  echo '{"op":"advance","frames":60}'
  echo '{"op":"replay_state"}'
  echo '{"op":"key","key":"Home"}'
  echo '{"op":"advance","frames":60}'
  echo '{"op":"replay_state"}'
} | STRATEGY_DRIVE_HZ=60 target/release/strategy-engine --drive --compact target/off-camera.jsonl |
  jq -c 'select(.replay_state) | [.census.tick,.replay_state.walkers,
    .census.supply.carried,.census.supply.delivered,.replay_state.fingerprint.combined]'
```

Expect `[3160,1,1,2,…]`, `[3220,0,2,3,…]`, `[3280,2,2,3,…]`: tick,
walkers in the displayed scene, loads carried, deliveries and fingerprint.
Flour reaches the bakery at 3,181. Baking starts and a carrier picks up
grain at 3,182; a second grain pickup follows at 3,208. No walker was
submitted during that second. A cached paint uploads nothing even if a
walker is still on screen, so `walkers` counts the last drawn scene.

Run `cargo test --locked --test agents -- --ignored --test-threads=1 off_camera`
to compare every [fingerprint section](#compare-two-deliveries), stock bin
and census field except worker telemetry against both an unrendered replay
and a camera that stays put. The test checks each away paint at 30, 60 and
144 Hz, with worker limits 1 and 4. The street runs serially; a second case
uses 8,192 loaded residents on 64 independent avenues and checks completed
packing work at ticks 4,660, 4,720 and 4,780. Both maps stay resident.

## Replay a layout in the viewer

With the default build and a desktop display, replay a command file to
inspect the resulting scene. This applies edits and movement in order, ignoring observation
commands (`inspect`, `preview`, `capture`, `pick`, `sweep`, `shelter`, `doorway`). A parse error or rejected
edit stops loading with the failing line number. Use the original JSONL
driver, not this importer, to test errors and inspect intermediate replies.

```sh
{
  cat scenes/terrace.jsonl
  echo '{"op":"site","id":"fountain","center":[0,2],"size":[4,4]}'
} > target/moved.jsonl
target/debug/strategy-engine --viewer target/moved.jsonl --screenshot target/moved.png
```

The screenshot includes the editor and closes the window. Choose a new
filename on each run; existing files are not overwritten. Omit `--screenshot`
to interact. The viewer previews each valid move via the same `site` command.
An invalid drop, release outside the scene, lost focus or Escape restores
the original record. The viewer never writes back to the input file.

## Check the Luau dependencies

The default and headless builds use compiled Rust dispatch. Enabling
`luau-dispatch` also links a VM; only explicitly selecting a local draft
uses it. Ordinary scenes, journals, published revisions and slots do not
probe for a script or start a checker. This is not a saved controller.

The [allocator tests](../tests/luau_binding/vm.rs) inject a failure at each
allocation in turn, check that a failed grow keeps the original charge
and require zero live bytes after teardown. A real cap just below the
measured load peak must report `VM memory` during load. Reusing the heap
with room to spare and a malformed chunk must then report `load`.

Fetch once per lock file while online, including before reviewing an
extracted source archive. Cargo still resolves optional dependencies:
offline default builds and tests need the `mlua-sys` and `luau0-src`
**index records** but neither crate archive nor unpacked source. The
feature and helper builds need the fetched sources, a C++17 toolchain
with exceptions, and for the helper specifically clang++ or clang-cl.

```sh
cargo fetch --locked
cargo fetch --locked --manifest-path tools/dispatch-check/Cargo.toml

cargo build --locked --offline
cargo test --locked --offline
cargo build --locked --offline --features luau-dispatch
cargo clippy --locked --offline --features luau-dispatch --all-targets -- -D warnings
cargo build --locked --offline --manifest-path tools/dispatch-check/Cargo.toml
cargo test --locked --offline --manifest-path tools/dispatch-check/Cargo.toml
export STRATEGY_DISPATCH_CHECK="$PWD/tools/dispatch-check/target/debug/dispatch-check"
cargo test --locked --offline --features luau-dispatch --lib -- dispatch:: retry::scripted
cargo test --locked --offline --features luau-dispatch --test luau_binding
```

`mlua-sys =0.14.0` with `luau` builds `luau0-src 0.24.1+luau748`
from Cargo, without JIT or a system install. The [checker](../tools/dispatch-check/)
has its own workspace and lock: `luck_type_checker =0.7.0` embeds another
VM for analysis. Never link it into the engine. Supply a trusted helper:
`STRATEGY_DISPATCH_CHECK must be an absolute path`. The engine never searches
`PATH`. The helper checks one bounded, host-wrapped module on stdin against
`DispatchV1`, with no filesystem resolver. The client requires a
successful exit and the exact protocol-2 reply within ten seconds.
Missing, mismatched, failed or slow helpers refuse the edit. The timeout
bounds authoring only, not a simulation decision. It does not authenticate
the helper or sandbox its process.

Only annotated code is checked against the type. In an unrestricted
module, `return 2` or a cast through `:: any` can pass. The host supplies
the module's `return d` and excludes casts from the draft grammar. The VM
checks that the chunk returns a function and each call returns one number.
The process test first checks a cold launch with a separate 60-second
limit because macOS can delay startup before the helper runs. The
[checker tests](../tools/dispatch-check/src/main.rs) require `missing module`
for an empty module list or a root the host does not serve.

Both locks pin registry checksums. On upgrade, repeat this partial source
comparison before changing either version assertion. Obtaining the upstream
checkout requires network access, unlike the offline tests above. Set `ref`
to a clean checkout of
[Luau 0.748](https://github.com/luau-lang/luau/tree/3d91c9d5c280c95bfc4be63aac46012cf861d394)
and `reg` to the unpacked crates.io source directory under Cargo's
`registry/src`. All 13 comparisons produced no differences. They do not
cover `Custom`, `Require` or `Inliner`:

```sh
set -e
for d in VM Compiler Ast Bytecode Common Config; do
  diff -qr "$ref/$d" "$reg/luau0-src-0.24.1+luau748/luau/$d"
  diff -qr "$ref/$d" "$reg/luck_type_checker-0.7.0/luau/$d"
done
diff -qr "$ref/Analysis" "$reg/luck_type_checker-0.7.0/luau/Analysis"
```

Matching sources do not guarantee matching build flags. Review the VM
shim declarations against the pinned headers and Luck's solver flags;
leave `LUAU_CXXFLAGS` and `LUAU_INCLUDE_DIRS` unset. If distributing
either artifact, ship the applicable MIT copyright and permission notices
for the bindings, Luck and dependencies, including the Luau (Roblox)
and Lua (Lua.org, PUC-Rio) notices. See `luau0-src/LICENSE` and the
checker's `luau/LICENSE.txt` and `luau/lua_LICENSE.txt`.

### Apply a local dispatch draft

Can we send one carrier next trip without losing the two loads in flight?
Build and export the helper above. Select a trusted `.luau` file, not
the adjacent `.jsonl`. This is the initial explicit Apply, before tick 0.
The [test street](../tests/dispatch/working-street.jsonl) is also the
[compiled reply fixture](../tests/dispatch/working-street.stdout.jsonl):

```sh
bin=target/debug/strategy-engine
tmp=$(mktemp -d)
for n in 1 4; do
  STRATEGY_WORKERS=$n "$bin" --apply-dispatch tests/dispatch/working-street.luau </dev/null > "$tmp/$n"
  cmp tests/dispatch/working-street.stdout.jsonl "$tmp/$n"
done
head -5 tests/dispatch/working-street.jsonl > "$tmp/street.jsonl"
cp tests/dispatch/working-street.luau "$tmp/street.luau"
echo "$tmp"
"$bin" --apply-dispatch "$tmp/street.luau"
```

At tick 360 both carriers have grain. In a second terminal replace the
draft in the printed directory with two lines: `--!strict` then
`return 1`. Nothing watches the file. Send these lines to the first process:

```jsonl
{"op":"apply_dispatch"}
{"op":"step","ticks":1868}
```

Expect `applied`, then tick 2,228: two grain delivered, one carrier active
on lane 0 and one grain unclaimed. Apply is a draft-only stdin operation,
not an ordinary command or a saved scene edit. `--viewer FILE.luau` and
`--drive FILE.luau` use the same adjacent scene and **Apply dispatch**
button. Apply pauses playback. Without the feature, these viewer commands
refuse with `selecting a .luau draft requires the luau-dispatch feature`.
For a case-sensitive `.luau` path, errors from running the viewer or
starting the driver print plain stderr and exit 1. This includes window and
screenshot failures and an invalid `STRATEGY_DRIVE_HZ`, checked before
feature availability. `X.LUAU` and `a.luau.jsonl` retain Rust's Debug
error format. `--apply-dispatch` prints all I/O failures plainly, even
mid-stream. A missing companion scene currently reports only the OS error.
An empty `STRATEGY_DISPATCH_CHECK=` is not an absolute path.
A rejected edit keeps the old controller and reports the reason. Expand
**Rejected script (rule kept)** for the rejected source.
Changing the controller changes the supply fingerprint's initializer,
not existing reservations, loads or tickets. Drafts append two length-prefixed
strings: `dispatch.v1` and the canonical host-wrapped module. The working-street
byte comparison covers the ten pinned replies, not a scripted fingerprint.

A scripted supply trial can run beside a damaged rig through the Rust
session API. Start with `Session::dispatch_draft`, load the support fixture,
remove the post **before** starting a trial, then start supply. The CLI
accepts only one of `--apply-dispatch` and `--support-fixture`. The combined
hash uses `plan`, `initializer` (including the draft), `clock`, `residents`,
`lanes`, `supply`, `production`, `work`, `custody`, then `support`. Run
`cargo test --locked --features luau-dispatch --test support scripted_supply`
with the checker configured above.

**DispatchV1.** A UTF-8 regular file (≤4,096 bytes) starts with `--!strict`.
Write zero or more `if CONDITION then return VALUE end` lines and one
final `return VALUE`, separating tokens with spaces. See the [reference
rule](../tests/dispatch/working-street.luau). The host supplies the typed
function; numbers are `crew`, `capacity`, `request`, `source`, `target`,
`free`, `unclaimed`, `delivered`. Crew, request and stock-bin indices
are zero based. `last_eligible` is boolean. Use these names, unsigned
32-bit literals, `true`, `false`, comparisons and `and`, `or`, `not`.
No locals, writes, captures, calls, tables, libraries or imported bytecode.
The result must be one integer between zero and the least of candidate
stock, unclaimed demand and crew capacity. Zero skips a request unless
it is the last eligible one. Each crew sees earlier tentative claims.

**Limits.** One owned interpreter per draft, no collection during play.
The 1 MiB cap covers VM allocations from creation, not compiler, checker
or native stacks. One step is one executed bytecode instruction, not a
source line or a time limit. Optimization and debug levels are both 1.
Module initialization gets 1,024 steps. Every call, including a zero-row
prewarm, gets 32. For example, repeat `if delivered == 1 then return 2 end`
before `return 1`: 30 guards pass prewarm; 31 hit `step budget`. This
boundary fails at O0. O2 is step-equivalent for the admitted examples
tested. Unit tests pin the options passed to the shim, not its bytecode.
Calls run serially before movement, not per walker: 1,024 per tick
including skips.

A successful warm call must make no positive VM allocation request. The
[allocation tests](../src/traffic/supply/retry/scripted.rs) also count Rust
allocations on the calling thread during inline wake, production and skip
steps, not the four-thread pool path. These checks cover gameplay,
not the compiler or checker. Formatting a refusal can allocate.

**Dispatch refusals.** A valid Apply can still fail on another row. The
tick is refused without retry or fallback to Rust. The error starts with
`crew N: ` (zero-based crew index), followed by one of these exact reasons:

| Reason | Trigger |
| --- | --- |
| `expected one number` | Missing, extra or nonnumeric result |
| `expected a u32 load` | Fraction, negative, nonfinite or out-of-range number |
| `load exceeds stock, demand or crew capacity` | Too many units for this row |
| `cannot skip the last eligible request` | Zero on the last eligible row |
| `VM call` | Protected execution failed |
| `step budget` | Instruction limit reached before return |
| `dispatch call budget` | Attempted decision 1,025 in one tick |
| `dispatch allocated` | Successful warm decision requested VM memory |
| `VM memory` | VM allocation failed |
| `VM stack` | Could not reserve the call's stack slots |

Staging failures use the draft name instead of a crew index. `VM memory`
includes exhaustion during load; `load` means compilation or loading failed
without a VM allocation refusal. The rollback tests inject faults after
admission to reach otherwise forbidden VM errors.

```sh
cargo test --locked --offline --features luau-dispatch --test luau_binding -- --include-ignored --test-threads=1
```

The ignored case drives the actual offscreen viewer and needs an adapter.
Try `return false` to reject a type error. Then Apply `return 99` just
before tick 2,228: playback stops at 2,227 with `crew 0: load exceeds
stock, demand or crew capacity`. Apply `return 1` and press **N** to
commit the next tick. No published script copy, journal event or restore
path exists for these local drafts.

## What we verify now

For every pull request, run this **local verification pass** on the
developer's machine (currently macOS with Metal) and report the results
in the PR. There is no longer a hosted Linux x86_64 run or a Vulkan
check on Mesa's software renderer (lavapipe).

The graphics suite compares culled and uncropped draws, incremental and
fresh uploads, streamed and complete regions, shadows, walker motion,
orbit, routing and editor replies.
It doesn't benchmark a hardware GPU or replace the full graphics run.

The `daylight` filter runs `daylight_first_bread_at_night` but doesn't
set the engine worker limit. `--test-threads=1` serializes tests, not
workers. Only the [first bread replay](#match-the-first-bread-credit-at-night)
explicitly runs with `STRATEGY_WORKERS=1` to compare the whole viewer PNG:
the sidebar's worker count can vary with a pool. Both modes compare the scene.

```sh
cargo fmt --check
cargo clippy --locked --no-default-features --all-targets -- -D warnings
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --no-default-features
cargo test --locked
cargo test --locked --release --no-default-features --lib geometry::assembly -- --ignored --nocapture
cargo test --locked --release --test agents readiness::
cargo test --locked --lib -- --ignored --test-threads=1 render::tests:: daylight vary_one_tree_and_restore survey_holds_last_image zoom_changes_static_submission_without_reloading_or_advancing survey_river
cargo test --locked --test agents -- --ignored --test-threads=1 captures_show cutaway_keeps capture_follows compact_viewer_frames rain_samples_ignore
cargo test --locked --test regions -- --ignored --test-threads=1
```

The debug tests count work on fixed scenes rather than timing them.
Counters are local to the measuring thread, not part of release
or normal engine builds. The movement test uses the serial schedule.

| Probe | Ceiling |
| --- | ---: |
| Town with a blocked bakery approach | 1,000 footprint clips |
| Same town, no pinned roads, generate the network | 4,000,000 clips |
| 96 entrances behind one 380 m wall | 400,000 clips |
| [Eight shelf entrances with rim retries](#retry-a-terrace-landing) | 8 routers, 10 solves, 7 feeder checks, 416 projections |
| Avenues ticks 481–504 | 8 bucket visits per final on-road walker per tick, averaged |
| Regroup 1–4 disjoint lanes | 0, 1, 3 and 6 checks respectively |
| Regroup 256 lanes on 256 separate or 128 shared streets | 8,192 endpoint comparisons and corridor checks combined |
| 384 m range initial static upload | 7 MiB |
| Vary tree140 and restore it | 13,312 bytes (64 instances) per edit, one page, no routing or terrain upload |
| Vary tree95 and restore it | 2,496 bytes (12 instances) per edit, one page, no routing or terrain upload |

These are regression alarms for specific workloads, not player-facing
limits. If a probe trips, compare input, output and counters before
changing the budget. Recheck the relevant release benchmark on the
same hardware; an extra draw or clip is not itself a frame-time estimate.

- Run `cargo test --locked`. The process tests launch four live engine sessions,
  compare identical runs byte for byte, and remove a road in only two of them.
  This tests isolation and replay on the same build, not cross-platform float
  determinism or simultaneous writes to a shared world.
- Placement tests exercise all four door orientations and 25 obstacle positions
  per orientation. They check actual routes exist before sampling clearance.
- Map tests sweep the fountain across the generated road, sample clearance,
  reconnect an opted-out building, check facing doors in narrow lanes and
  reject invalid replacements without mutating pinned roads or the previous plan.
- Physical tests cover all four hinge orientations, initial overlap and
  long sweeps, a falling box against a sloping roof and 635 cover samples
  across both roof pitches. The viewer checks probe refresh after edits,
  resizing, cutaways and reset.
- Viewer tests feed pointer and keyboard events to egui at simulated 2× scale.
  They cover rotation, preview, rejection, cancellation and navigation.
  Playback tests click the trial controls, feed irregular frame times and
  check focus loss, pause, single stepping and arrival against the trace.
  Camera tests compare damping at 30, 60 and 120 Hz. Check motion comfort,
  actual input latency and native device gestures on hardware.
- The default suite also checks the camera projection, rejected requests and
  WGSL validation without opening a device. On a graphics host, run
  `cargo test --locked -- --include-ignored` to also decode real PNGs,
  orbit around the bakery detour and check that moving the fountain
  changes that patch of dirt back to grass. The workshop test checks that
  a camera cutaway leaves the shadow unchanged, lowering the physical ridge
  changes the shadow, and closing the door shades a lit floorboard.
  Do not compare compressed
  image bytes across drivers. The README image is illustrative.
- Compare the SVG to [the reviewed plan](../scenes/terrace.svg). To inspect a
  proposed change, run the command below and open the result before updating
  the reference. This checks vector output, not GPU pixels.

```sh
target/debug/strategy-engine < scenes/terrace.jsonl | jq -r 'select(.result == "preview").svg' > target/terrace.svg
```

The viewer reuses uploaded geometry while navigating. Routing input changes
and fresh snapshots rebuild routes; picking skips routing. A spatial index
filters footprint checks. Blocked entrances search successively larger
discs until the shortest detour fits. Large or exhaustive searches switch
to one reverse search shared across entrances for that set of roads. When
growing roads, a new branch only invalidates a cached connection if the
branch could be closer. Disconnected or dense maps can still force an
exhaustive search. Measure the town fixture with a blocked entrance,
with and without pinned roads, separately from rendering:

```sh
cargo test --locked --release --test maps benchmark_blocked_town -- --ignored --nocapture
```

## Requirements for later features

Every new player or editor action needs a typed engine command, an observable
result and a replayable example. The UI and agent driver should call the
same handlers. A direct command tests the rule; a separate raw-input test must
cover picking, focus and mapping to that command. No hidden agent-only rule
changes. A shared-world test would need one ordered command stream with
explicit conflict handling; isolated trials do not require multiplayer netcode.

| Area | First experiment and evidence |
| --- | --- |
| Simulation and liveness | Add explicit seeds before introducing randomness. Check arrival within a bound or a reported obstruction, not just absence of crashes. Fuzz edits and save minimal failing traces. |
| Game feel and responsiveness | Drag a road through a tight gap. Show a responsive preview, explain invalid placement and preserve player intent. Measure input-to-preview delay. Compare camera damping and acceleration on identical pans and zooms. |
| Interface and accessibility | Place a building with the mouse, then rotate it by keyboard. Verify focus, remapping, text at settlement zoom, non-colour error cues and reduced motion. Check longer translated labels. |
| Geometry, nature and materials | Move and rotate a house next to stairs. Check doorway alignment, slope limits, seams, ground blending, repeated textures and vegetation obstructing paths. Verify that a walker uses the visible surface. |
| Lighting, shadows, water and camera | Capture the same bridge, road and gate at noon, dusk and night. Compare silhouette, shadow leaks, reflections and exposure with the art reference. Record moving shots for flicker and ghosting. |
| Audio and animation | Record foot contacts and surface sounds on stairs. Check that alerts remain distinct over crowds, with redundant visible cues. Review timing and perceived weight by ear and eye. |
| Performance | Record build, device, resolution, scene size and warmup. Track CPU/GPU timings, p50/p99 frame times, hitches and memory separately. Benchmark alone, not beside parallel tests. Pick budgets on target hardware before enforcing gates. |
| Fun and player agency | Have a person lay out a settlement without instructions. Can they predict where a path will go, understand a rejection and choose a different layout? Compare alternatives in blind playtests. Agent completion does not establish fun. |

Use the [concepts reference](concepts.md) to choose further comparisons.
For example, the [image stability checks](concepts.md#camera-and-image-stability)
need a moving camera. Two stills alone cannot establish that a roof won't flicker.
